//! Apply 编排（spec 11）：生成 Apply 计划与预检、人工审批门禁、事务写入、Undo 与历史。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rw_apply::{
    ApplyPlan, ApplyRecord, ExpectedState, FileChange, JournalState, LineEdit, PreflightReport,
    UndoReport, compose_partial, execute, load_record, preflight, sha256_hex, undo,
};
use rw_core::{
    ApprovalState, ReviewSession, SessionId, Timestamp, Version, VersionId, VersionStatus,
};
use rw_diff_engine::{DiffHunk, DiffLineKind, DiffOptions, FileStatus, TextDocument, diff_file};
use rw_persistence::{ApplyHistoryRecord, ApplyMode, StoredApplyRecord};

use crate::error::{Result, ServiceError};
use crate::service::{ReviewService, same_path};
use crate::snapshot_source::snapshot_executables;

/// Apply 选择范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyScope {
    /// 应用整个版本（全部变更文件）。
    Whole,
    /// 只应用指定文件的完整版本内容（路径必须属于该版本相对 Original 的变更集）。
    Files(Vec<String>),
    /// 只应用指定文件中选定的 Hunk（`路径 -> 稳定 Hunk ID` 列表）。
    Hunks(BTreeMap<String, Vec<String>>),
}

impl ApplyScope {
    /// 对应的 Apply 历史模式。
    pub fn mode(&self) -> ApplyMode {
        match self {
            Self::Whole => ApplyMode::Entire,
            Self::Files(_) => ApplyMode::Files,
            Self::Hunks(_) => ApplyMode::Hunks,
        }
    }
}

/// 供预览 UI 使用的 Apply 计划与预检报告。
#[derive(Debug, Clone)]
pub struct ApplyPlanPreview {
    /// 所属会话。
    pub session_id: SessionId,
    /// 被应用的版本。
    pub version_id: VersionId,
    /// 应用模式（Entire / Files / Hunks）。
    pub mode: ApplyMode,
    /// `rw-apply` 计划（工作区根目录、来源标注与文件变更）。
    pub plan: ApplyPlan,
    /// `rw-apply` 只读预检报告（外部修改、只读、占用、路径冲突等）。
    pub preflight: PreflightReport,
}

/// Apply 执行结果。
#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    /// Apply 历史记录行号（用于 Undo 与查询）。
    pub history_id: i64,
    /// `rw-apply` 生成的事务记录（含 journal 状态与逐文件哈希）。
    pub record: ApplyRecord,
    /// 写入历史表的记录内容。
    pub history: ApplyHistoryRecord,
    /// 已标记为 `Applied` 的版本（若原本已是 Applied 则保持原状态）。
    pub version: Version,
}

/// Apply Undo 结果。
#[derive(Debug, Clone)]
pub struct UndoOutcome {
    /// `rw-apply` 撤销报告。
    pub report: UndoReport,
    /// 更新为 `undone` 的历史记录。
    pub history: StoredApplyRecord,
}

impl ReviewService {
    /// 为指定版本生成 Apply 计划与 `rw-apply` 预检报告（不写用户工作区）。
    ///
    /// `expected_current` 取 Original 层字节的 SHA-256（Original 不存在的路径为 `Absent`），
    /// 因此用户在会话开始后修改过的文件会在预检中报告为外部修改。Hunk 级范围使用
    /// `rw-diff-engine` 在 Original 与版本之间计算的稳定 Hunk ID，并以 `compose_partial` 在
    /// Original 文档上合成部分内容。
    pub fn plan_apply(
        &self,
        session_id: SessionId,
        version_id: VersionId,
        scope: ApplyScope,
    ) -> Result<ApplyPlanPreview> {
        let session = self.load_session(session_id)?;
        let version = self.load_version(session_id, version_id)?;
        if version.status() == VersionStatus::Deleted {
            return Err(ServiceError::invalid("不能应用已删除版本"));
        }
        let original_commit = session.base().original_ref().to_owned();
        let version_commit = version.snapshot_ref().to_owned();
        let changes = {
            let snapshots = self.snapshots()?;
            let changed = snapshots.changed_paths(&original_commit, &version_commit)?;
            build_apply_changes(
                &snapshots,
                &original_commit,
                &version_commit,
                &changed,
                &scope,
            )?
        };
        let workspace_root = PathBuf::from(session.repo_root());
        let plan = ApplyPlan::new(workspace_root, changes)
            .with_source(Some(session_id.to_string()), Some(version_id.to_string()));
        let preflight_report = preflight(&plan);
        Ok(ApplyPlanPreview {
            session_id,
            version_id,
            mode: scope.mode(),
            plan,
            preflight: preflight_report,
        })
    }

    /// 执行 Apply：要求会话审批状态为 `Approved` 且批准版本恰好等于计划来源版本，批准人必须是当前人工用户。
    ///
    /// 事务写入通过 `rw-apply` 完成（含 journal、备份、失败回滚）；成功后记录 Apply History
    /// 并把版本标记为 `Applied`。绝不执行 Commit / Push / Reset / Checkout。
    pub fn execute_apply(&self, plan: &ApplyPlan) -> Result<ApplyOutcome> {
        self.execute_apply_with_mode(plan, None)
    }

    /// 与 [`ReviewService::execute_apply`] 相同，但保留预览中的精确 Apply 模式写入历史。
    pub fn execute_apply_preview(&self, preview: &ApplyPlanPreview) -> Result<ApplyOutcome> {
        self.execute_apply_with_mode(&preview.plan, Some(preview.mode))
    }

    /// 撤销一次已提交的 Apply：校验当前文件仍等于 Apply 后哈希，再恢复原始字节与元数据。
    pub fn undo_apply(&self, history_id: i64) -> Result<UndoOutcome> {
        let stored = self
            .inner
            .store
            .apply_record(history_id)?
            .ok_or_else(|| ServiceError::not_found("Apply 历史", history_id.to_string()))?;
        let journal_dir = PathBuf::from(&stored.record.journal_path);
        let record = load_record(&journal_dir)?
            .ok_or_else(|| ServiceError::invalid("Apply journal 记录不存在，无法撤销"))?;
        let report = undo(&record, &journal_dir)?;
        let mut updated = stored.record.clone();
        updated.state = journal_state_str(JournalState::Undone);
        self.inner.store.update_apply_record(history_id, &updated)?;
        Ok(UndoOutcome {
            report,
            history: StoredApplyRecord {
                id: history_id,
                record: updated,
            },
        })
    }

    /// 列出会话的 Apply 历史（按创建时间与行号排序）。
    pub fn list_apply_history(&self, session_id: SessionId) -> Result<Vec<StoredApplyRecord>> {
        self.load_session(session_id)?;
        Ok(self.inner.store.list_apply_history(session_id)?)
    }

    fn execute_apply_with_mode(
        &self,
        plan: &ApplyPlan,
        mode_override: Option<ApplyMode>,
    ) -> Result<ApplyOutcome> {
        let session_id = parse_plan_session(plan)?;
        let version_id = parse_plan_version(plan)?;
        let session = self.load_session(session_id)?;
        verify_apply_approval(self, &session, version_id)?;
        let mut version = self.load_version(session_id, version_id)?;
        if version.status() == VersionStatus::Deleted {
            return Err(ServiceError::invalid("不能应用已删除版本"));
        }
        let session_root = PathBuf::from(session.repo_root());
        if !same_path(&plan.workspace_root, &session_root) {
            return Err(ServiceError::invalid(
                "Apply 计划的工作区根目录与会话记录的仓库根目录不一致",
            ));
        }
        let mode = match mode_override {
            Some(mode) => mode,
            None => self.infer_apply_mode(&session, &version, plan)?,
        };
        let tx_key = format!("apply-{}", SessionId::new());
        let journal_dir = self.apply_root().join(&tx_key);
        std::fs::create_dir_all(&journal_dir).map_err(|source| {
            ServiceError::io_path("创建 Apply journal 目录", &journal_dir, source)
        })?;
        let record = execute(plan, &journal_dir)?;
        if version.status() == VersionStatus::Active {
            version.mark_applied(&self.human_actor())?;
            self.inner.store.update_version(&version)?;
        }
        let history =
            build_history_record(session_id, version_id, mode, &tx_key, &journal_dir, &record);
        let history_id = self.inner.store.record_apply(&history)?;
        Ok(ApplyOutcome {
            history_id,
            record,
            history,
            version,
        })
    }

    /// 通过比较计划内容与版本完整内容推断 Apply 模式（Entire / Files / Hunks）。
    fn infer_apply_mode(
        &self,
        session: &ReviewSession,
        version: &Version,
        plan: &ApplyPlan,
    ) -> Result<ApplyMode> {
        let original = session.base().original_ref().to_owned();
        let target = version.snapshot_ref().to_owned();
        let snapshots = self.snapshots()?;
        let changed = snapshots.changed_paths(&original, &target)?;
        let changed_set: BTreeSet<&str> =
            changed.iter().map(|change| change.path.as_str()).collect();
        let mut full_content = true;
        for change in &plan.changes {
            if !changed_set.contains(change.rel_path.as_str()) {
                full_content = false;
                continue;
            }
            let expected = snapshots.read_file(&target, &change.rel_path)?;
            if expected != change.new_content {
                full_content = false;
            }
        }
        if !full_content {
            return Ok(ApplyMode::Hunks);
        }
        let plan_set: BTreeSet<&str> = plan
            .changes
            .iter()
            .map(|change| change.rel_path.as_str())
            .collect();
        if plan_set == changed_set {
            Ok(ApplyMode::Entire)
        } else {
            Ok(ApplyMode::Files)
        }
    }
}

/// 从 Apply 计划解析会话标识。
fn parse_plan_session(plan: &ApplyPlan) -> Result<SessionId> {
    let raw = plan
        .session_id
        .as_deref()
        .ok_or_else(|| ServiceError::invalid("Apply 计划缺少会话标识"))?;
    SessionId::parse(raw).map_err(|_| ServiceError::invalid("Apply 计划的会话标识非法"))
}

/// 从 Apply 计划解析版本标识。
fn parse_plan_version(plan: &ApplyPlan) -> Result<VersionId> {
    let raw = plan
        .version_id
        .as_deref()
        .ok_or_else(|| ServiceError::invalid("Apply 计划缺少版本标识"))?;
    VersionId::parse(raw).map_err(|_| ServiceError::invalid("Apply 计划的版本标识非法"))
}

/// 校验人工审批门禁：必须已批准且恰好批准该版本，批准人为当前人工用户。
fn verify_apply_approval(
    service: &ReviewService,
    session: &ReviewSession,
    version_id: VersionId,
) -> Result<()> {
    let approval = session.approval();
    let ApprovalState::Approved {
        version_id: approved,
        ..
    } = approval.state()
    else {
        return Err(ServiceError::NotApproved(format!(
            "当前审批状态为 {}，必须先由人工批准版本",
            approval.state().as_str()
        )));
    };
    if *approved != version_id {
        return Err(ServiceError::NotApproved(format!(
            "人工批准的版本是 {approved}，不是待应用的 {version_id}"
        )));
    }
    if approval.approved_by() != Some(&service.human_actor()) {
        return Err(ServiceError::NotApproved(
            "批准人必须为当前人工用户".to_owned(),
        ));
    }
    Ok(())
}

/// 构造并写入 Apply 历史记录内容。
fn build_history_record(
    session_id: SessionId,
    version_id: VersionId,
    mode: ApplyMode,
    tx_key: &str,
    journal_dir: &Path,
    record: &ApplyRecord,
) -> ApplyHistoryRecord {
    let files: Vec<String> = record
        .files
        .iter()
        .map(|file| file.rel_path.clone())
        .collect();
    let details = serde_json::json!({
        "history_tx_id": tx_key,
        "record_id": record.id,
        "workspace_root": record.workspace_root.to_string_lossy(),
        "files": files,
    });
    ApplyHistoryRecord {
        session_id,
        version_id,
        mode,
        tx_id: record.id.clone(),
        journal_path: journal_dir.to_string_lossy().into_owned(),
        state: journal_state_str(record.state),
        created_at: Timestamp::now(),
        details_json: details.to_string(),
    }
}

/// `JournalState` 的持久化字符串表示。
fn journal_state_str(state: JournalState) -> String {
    match state {
        JournalState::Prepared => "prepared",
        JournalState::Committing => "committing",
        JournalState::Committed => "committed",
        JournalState::RolledBack => "rolled_back",
        JournalState::Undone => "undone",
    }
    .to_owned()
}

/// 按 Apply 范围把快照差异转换为 `rw-apply` 文件变更列表。
fn build_apply_changes(
    snapshots: &rw_persistence::SnapshotStore,
    original_commit: &str,
    version_commit: &str,
    changed: &[rw_persistence::PathChange],
    scope: &ApplyScope,
) -> Result<Vec<FileChange>> {
    let changed_set: BTreeSet<&str> = changed.iter().map(|change| change.path.as_str()).collect();
    let executables = snapshot_executables(snapshots, version_commit)?;
    match scope {
        ApplyScope::Whole => build_full_changes(
            snapshots,
            original_commit,
            version_commit,
            changed,
            &executables,
        ),
        ApplyScope::Files(paths) => {
            if paths.is_empty() {
                return Err(ServiceError::invalid("未选择任何文件"));
            }
            for path in paths {
                if !changed_set.contains(path.as_str()) {
                    return Err(ServiceError::invalid(format!(
                        "所选文件不在该版本相对 Original 的变更集中：{path}"
                    )));
                }
            }
            let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
            let filtered: Vec<rw_persistence::PathChange> = changed
                .iter()
                .filter(|change| selected.contains(change.path.as_str()))
                .cloned()
                .collect();
            build_full_changes(
                snapshots,
                original_commit,
                version_commit,
                &filtered,
                &executables,
            )
        }
        ApplyScope::Hunks(map) => {
            if map.is_empty() {
                return Err(ServiceError::invalid("未选择任何 Hunk"));
            }
            let mut changes = Vec::new();
            for (path, hunk_ids) in map {
                if !changed_set.contains(path.as_str()) {
                    return Err(ServiceError::invalid(format!(
                        "Hunk Apply 路径不在变更集中：{path}"
                    )));
                }
                if hunk_ids.is_empty() {
                    return Err(ServiceError::invalid(format!("未选择 {path} 的任何 Hunk")));
                }
                let executable = executables.get(path).copied().unwrap_or(false);
                changes.push(build_hunk_change(
                    snapshots,
                    original_commit,
                    version_commit,
                    path,
                    hunk_ids,
                    executable,
                )?);
            }
            Ok(changes)
        }
    }
}

/// 为整文件变更集构造 FileChange（写入版本完整字节或删除）。
fn build_full_changes(
    snapshots: &rw_persistence::SnapshotStore,
    original_commit: &str,
    version_commit: &str,
    changed: &[rw_persistence::PathChange],
    executables: &BTreeMap<String, bool>,
) -> Result<Vec<FileChange>> {
    let mut changes = Vec::with_capacity(changed.len());
    for change in changed {
        let path = &change.path;
        let original = snapshots.read_file(original_commit, path)?;
        let expected = match original.as_deref() {
            Some(bytes) => ExpectedState::Sha256(sha256_hex(bytes)),
            None => ExpectedState::Absent,
        };
        let executable = executables.get(path).copied().unwrap_or(false);
        let version_bytes = snapshots.read_file(version_commit, path)?;
        let file_change = match version_bytes {
            Some(bytes) => {
                FileChange::write(path.clone(), expected, bytes).with_executable(executable)
            }
            None => FileChange::delete(path.clone(), expected).with_executable(executable),
        };
        changes.push(file_change);
    }
    Ok(changes)
}

/// 为单个文件的选定 Hunk 合成部分内容并构造 FileChange。
fn build_hunk_change(
    snapshots: &rw_persistence::SnapshotStore,
    original_commit: &str,
    version_commit: &str,
    path: &str,
    hunk_ids: &[String],
    executable: bool,
) -> Result<FileChange> {
    let original_bytes = snapshots.read_file(original_commit, path)?.ok_or_else(|| {
        ServiceError::invalid(format!("Hunk Apply 需要文件存在于 Original：{path}"))
    })?;
    let version_bytes = snapshots
        .read_file(version_commit, path)?
        .ok_or_else(|| ServiceError::invalid(format!("Hunk Apply 不支持删除的文件：{path}")))?;
    let old_doc = TextDocument::from_bytes(&original_bytes).map_err(|error| {
        ServiceError::invalid(format!("无法解码 Original 文本 {path}：{error}"))
    })?;
    let new_doc = TextDocument::from_bytes(&version_bytes)
        .map_err(|error| ServiceError::invalid(format!("无法解码版本文本 {path}：{error}")))?;
    let diff = diff_file(
        path,
        None,
        FileStatus::Modified,
        &old_doc,
        &new_doc,
        &DiffOptions::default(),
    );
    let requested: BTreeSet<&str> = hunk_ids.iter().map(String::as_str).collect();
    let available: BTreeSet<&str> = diff.hunks.iter().map(|hunk| hunk.id.as_str()).collect();
    if let Some(missing) = requested.iter().find(|id| !available.contains(**id)) {
        return Err(ServiceError::invalid(format!(
            "文件 {path} 中不存在 Hunk ID：{missing}"
        )));
    }
    let mut edits: Vec<LineEdit> = Vec::new();
    for hunk in &diff.hunks {
        if requested.contains(hunk.id.as_str()) {
            edits.extend(hunk_line_edits(hunk));
        }
    }
    if edits.is_empty() {
        return Err(ServiceError::invalid(format!(
            "所选 Hunk 未产生任何行编辑：{path}"
        )));
    }
    edits.sort_by_key(|edit| edit.old_start);
    let composed = compose_partial(&old_doc, &edits)?;
    let expected = ExpectedState::Sha256(sha256_hex(&original_bytes));
    Ok(FileChange::write(path.to_owned(), expected, composed).with_executable(executable))
}

/// 把单个 Diff Hunk 中的删除 / 添加行转换为可交给 `compose_partial` 的行编辑。
fn hunk_line_edits(hunk: &DiffHunk) -> Vec<LineEdit> {
    let mut edits = Vec::new();
    let mut current: Option<(usize, usize, Vec<String>)> = None;
    let mut cursor = initial_edit_cursor(hunk);
    for line in &hunk.lines {
        match line.kind {
            DiffLineKind::Context => {
                flush_edit(&mut current, &mut edits);
                if let Some(number) = line.old_line {
                    cursor = to_usize(number);
                }
            }
            DiffLineKind::Deleted => {
                let start = line
                    .old_line
                    .map(|number| to_usize(number.saturating_sub(1)))
                    .unwrap_or(cursor);
                match &mut current {
                    Some((old_start, old_len, _)) if *old_start + *old_len == start => {
                        *old_len += 1;
                    }
                    Some(_) => {
                        flush_edit(&mut current, &mut edits);
                        current = Some((start, 1, Vec::new()));
                    }
                    None => current = Some((start, 1, Vec::new())),
                }
                cursor = start.saturating_add(1);
            }
            DiffLineKind::Added => match &mut current {
                Some((_, _, new_lines)) => new_lines.push(line.content.clone()),
                None => current = Some((cursor, 0, vec![line.content.clone()])),
            },
        }
    }
    flush_edit(&mut current, &mut edits);
    edits
}

/// Hunk 的 0 基初始插入游标（纯插入 Hunk 的 old_start 即插入位置）。
fn initial_edit_cursor(hunk: &DiffHunk) -> usize {
    let raw = if hunk.old_count == 0 {
        hunk.old_start
    } else {
        hunk.old_start.saturating_sub(1)
    };
    to_usize(raw)
}

/// 把 u32 行号转为 usize（安全饱和）。
fn to_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// 结束当前行编辑并压入列表。
fn flush_edit(current: &mut Option<(usize, usize, Vec<String>)>, edits: &mut Vec<LineEdit>) {
    if let Some((old_start, old_len, new_lines)) = current.take() {
        edits.push(LineEdit::new(old_start, old_len, new_lines));
    }
}
