//! Apply 预检 / 历史 / 撤销的 GPUI 无关视图模型（spec 11）。
//!
//! - [`build_apply_scope`]：把界面上的范围选择（整个版本 / 勾选的文件 / 已接受的 Hunk）转换为
//!   `rw-service::ApplyScope`，缺少选择时返回中文说明；
//! - [`build_apply_preview`]：把 `ApplyPlanPreview` 与当前审批状态转换为逐文件预检行、写入摘要与
//!   人工审批门禁说明；
//! - 历史行（`list_apply_history` 结果）、执行结果与撤销结果的展示文本。
//!
//! 本模块不依赖 GPUI，也不调用服务层，可在普通单元测试中验证。

use std::collections::{BTreeMap, BTreeSet};

use rw_service::{
    Actor, ApplyMode, ApplyOutcome, ApplyPlanPreview, ApplyScope, ApprovalState, ExpectedState,
    FileVerdict, JournalState, ReviewApproval, StoredApplyRecord, UndoOutcome, VersionId,
};

/// Apply 范围选择（界面单选）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ApplyScopeKind {
    /// 整个版本。
    Entire,
    /// 左侧列表勾选的选中文件。
    Files,
    /// Diff 中已接受的 Hunk。
    Hunks,
}

impl ApplyScopeKind {
    /// 全部范围选项（按界面顺序）。
    pub(crate) const ALL: [Self; 3] = [Self::Entire, Self::Files, Self::Hunks];

    /// 中文标签。
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Entire => "整个版本",
            Self::Files => "选中文件",
            Self::Hunks => "已接受的 Hunk",
        }
    }

    /// 范围说明（对话框中的辅助提示）。
    pub(crate) const fn hint(self) -> &'static str {
        match self {
            Self::Entire => "应用该版本相对 Original 的全部文件变更",
            Self::Files => "只应用左侧变更文件列表中已勾选的文件",
            Self::Hunks => {
                "只应用 Diff 中已标记为「接受」的 Hunk（需在 Original ↔ 版本 对比中操作）"
            }
        }
    }
}

/// 由界面选择构造服务层 Apply 范围。
///
/// `selected_files` 为左侧列表勾选的文件路径；`accepted_hunks` 为当前版本各文件已接受的
/// 稳定 Hunk ID 列表（空列表项会被忽略）。返回 `Err` 时为可直接展示的中文说明。
pub(crate) fn build_apply_scope(
    kind: ApplyScopeKind,
    selected_files: &BTreeSet<String>,
    accepted_hunks: &BTreeMap<String, Vec<String>>,
) -> Result<ApplyScope, String> {
    match kind {
        ApplyScopeKind::Entire => Ok(ApplyScope::Whole),
        ApplyScopeKind::Files => {
            if selected_files.is_empty() {
                return Err(
                    "未勾选任何文件：请在左侧变更文件列表中勾选要应用的文件（或改用「整个版本」范围）"
                        .to_string(),
                );
            }
            let files: Vec<String> = selected_files.iter().cloned().collect();
            Ok(ApplyScope::Files(files))
        }
        ApplyScopeKind::Hunks => {
            let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (path, ids) in accepted_hunks {
                let mut accepted: Vec<String> = ids
                    .iter()
                    .filter(|id| !id.trim().is_empty())
                    .cloned()
                    .collect();
                accepted.sort();
                accepted.dedup();
                if !accepted.is_empty() {
                    map.insert(path.clone(), accepted);
                }
            }
            if map.is_empty() {
                return Err(
                    "当前版本没有已接受的 Hunk：请在 Original ↔ 版本 对比中打开文件并接受 Hunk 后重试"
                        .to_string(),
                );
            }
            Ok(ApplyScope::Hunks(map))
        }
    }
}

/// 统计已接受的 Hunk 数量（用于范围按钮计数）。
pub(crate) fn accepted_hunk_count(hunks: &BTreeMap<String, Vec<String>>) -> usize {
    hunks.values().map(Vec::len).sum()
}

/// 人工审批门禁的界面说明。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApprovalGate {
    /// 是否已批准目标版本（允许执行 Apply）。
    pub(crate) ready: bool,
    /// 门禁标题（绿色通过 / 黄色阻塞）。
    pub(crate) header: String,
    /// 未通过时的详细说明（缺什么、如何补齐）。
    pub(crate) explanation: Option<String>,
}

/// 单个文件的预检展示行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApplyPreviewRow {
    /// 工作区相对路径。
    pub(crate) rel_path: String,
    /// 操作（`写入` / `删除`）。
    pub(crate) action_label: &'static str,
    /// 写入 / 删除摘要（字节数、可执行位）。
    pub(crate) change_detail: String,
    /// 预检结论标签（`OK` / `外部修改` / `冲突` / `只读` / `占用` / `非法路径` …）。
    pub(crate) verdict_label: String,
    /// 预检结论详情。
    pub(crate) verdict_detail: String,
    /// 是否可以安全写入 / 删除。
    pub(crate) ok: bool,
}

/// Apply 预览模型（文件列表、写入摘要与审批门禁）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApplyPreviewModel {
    /// 目标版本标签（如 `A2`）。
    pub(crate) version_label: String,
    /// 应用模式标签（`整个版本` / `选中文件` / `已接受的 Hunk`）。
    pub(crate) mode_label: &'static str,
    /// 用户工作区根目录（展示用）。
    pub(crate) workspace_root: String,
    /// 逐文件预检行（与计划文件顺序一致）。
    pub(crate) rows: Vec<ApplyPreviewRow>,
    /// 写入文件数。
    pub(crate) write_count: usize,
    /// 删除文件数。
    pub(crate) delete_count: usize,
    /// 写入总字节数。
    pub(crate) total_write_bytes: u64,
    /// 被预检阻塞的文件数。
    pub(crate) blocking_count: usize,
    /// 人工审批门禁。
    pub(crate) approval: ApprovalGate,
}

impl ApplyPreviewModel {
    /// 是否存在待应用的文件变更。
    pub(crate) fn has_changes(&self) -> bool {
        !self.rows.is_empty()
    }

    /// 预检是否全部通过。
    pub(crate) fn preflight_ok(&self) -> bool {
        self.blocking_count == 0
    }

    /// 是否允许执行 Apply（存在变更、预检通过且已批准该版本）。
    pub(crate) fn can_execute(&self) -> bool {
        self.has_changes() && self.preflight_ok() && self.approval.ready
    }

    /// 写入摘要文本（文件数、写入 / 删除数、字节数与预检结论）。
    pub(crate) fn summary_text(&self) -> String {
        let preflight = if self.preflight_ok() {
            "预检全部通过".to_string()
        } else {
            format!("预检阻塞 {} 个文件", self.blocking_count)
        };
        format!(
            "版本 {} · {}：共 {} 个文件（写入 {}，删除 {}，写入 {}）；{}",
            self.version_label,
            self.mode_label,
            self.rows.len(),
            self.write_count,
            self.delete_count,
            format_bytes(self.total_write_bytes),
            preflight
        )
    }
}

/// 把服务层的 Apply 计划预览与审批状态转换为界面模型。
pub(crate) fn build_apply_preview(
    preview: &ApplyPlanPreview,
    approval: &ReviewApproval,
    version_label: &str,
    version_labels: &BTreeMap<VersionId, String>,
) -> ApplyPreviewModel {
    let mut rows = Vec::with_capacity(preview.plan.changes.len());
    let mut write_count = 0usize;
    let mut delete_count = 0usize;
    let mut total_write_bytes = 0u64;
    for (index, change) in preview.plan.changes.iter().enumerate() {
        let (action_label, change_detail) = match &change.new_content {
            Some(bytes) => {
                write_count += 1;
                total_write_bytes = total_write_bytes.saturating_add(bytes.len() as u64);
                let executable = if change.executable {
                    "，可执行"
                } else {
                    ""
                };
                (
                    "写入",
                    format!("{}{executable}", format_bytes(bytes.len() as u64)),
                )
            }
            None => {
                delete_count += 1;
                ("删除", "删除该文件".to_string())
            }
        };
        let verdict = preview.preflight.files.get(index).map(|file| &file.verdict);
        let (verdict_label, verdict_detail, ok) = match verdict {
            Some(verdict) => verdict_view(verdict, &change.rel_path),
            None => (
                "未检查".to_string(),
                "预检报告缺少该文件".to_string(),
                false,
            ),
        };
        rows.push(ApplyPreviewRow {
            rel_path: change.rel_path.clone(),
            action_label,
            change_detail,
            verdict_label,
            verdict_detail,
            ok,
        });
    }
    let blocking_count = preview.preflight.blocking_count();
    let mode_label = apply_mode_label(preview.mode);
    ApplyPreviewModel {
        version_label: version_label.to_string(),
        mode_label,
        workspace_root: preview.plan.workspace_root.display().to_string(),
        rows,
        write_count,
        delete_count,
        total_write_bytes,
        blocking_count,
        approval: approval_gate(approval, preview.version_id, version_label, version_labels),
    }
}

/// 审批门禁：必须已批准且恰好批准目标版本。
pub(crate) fn approval_gate(
    approval: &ReviewApproval,
    version_id: VersionId,
    version_label: &str,
    version_labels: &BTreeMap<VersionId, String>,
) -> ApprovalGate {
    match approval.state() {
        ApprovalState::Approved {
            version_id: approved,
            by,
            ..
        } if *approved == version_id => ApprovalGate {
            ready: true,
            header: format!(
                "审批：已批准版本 {version_label} ✓（批准人：{}）",
                approver_name(by)
            ),
            explanation: None,
        },
        ApprovalState::Approved {
            version_id: approved,
            by,
            ..
        } => {
            let other = version_labels
                .get(approved)
                .map(|label| format!("版本 {label}"))
                .unwrap_or_else(|| format!("版本 {}", short_id(&approved.to_string())));
            ApprovalGate {
                ready: false,
                header: "审批：已批准的是其他版本".to_string(),
                explanation: Some(format!(
                    "当前已批准的是 {other}（批准人：{}），不是待应用的版本 {version_label}。请先在 Review 面板撤销批准，再对版本 {version_label} 重新完成人工审查与批准。",
                    approver_name(by)
                )),
            }
        }
        other => ApprovalGate {
            ready: false,
            header: "审批：尚未批准该版本".to_string(),
            explanation: Some(format!(
                "当前审批状态为「{}」。执行 Apply 需要先在 Review 面板推进审批阶段，进入「人工审查中」并点击「批准此版本」批准版本 {version_label}（审批只能由人工完成，绝不会自动批准）。",
                crate::review_model::approval_state_label(other)
            )),
        },
    }
}

/// 服务层 `ApplyMode` 的中文标签。
pub(crate) fn apply_mode_label(mode: ApplyMode) -> &'static str {
    match mode {
        ApplyMode::Entire => "整个版本",
        ApplyMode::Files => "选中文件",
        ApplyMode::Hunks => "已接受的 Hunk",
    }
}

/// 文件预检结论的中文标签、详情与是否通过。
fn verdict_view(verdict: &FileVerdict, rel_path: &str) -> (String, String, bool) {
    match verdict {
        FileVerdict::Ok => (
            "OK".to_string(),
            "工作区内容与 Original 基准一致，可安全写入 / 删除".to_string(),
            true,
        ),
        FileVerdict::ExternalModification { expected, actual } => (
            "外部修改".to_string(),
            format!(
                "工作区当前内容与 Original 基准不一致（期望 {}，实际 {}）；禁止静默覆盖",
                format_expected(expected),
                format_actual(actual.as_deref())
            ),
            false,
        ),
        FileVerdict::CaseCollision => (
            "冲突".to_string(),
            "计划内有仅大小写不同的路径，在 Windows 上会指向同一文件".to_string(),
            false,
        ),
        FileVerdict::ReadOnly => (
            "只读".to_string(),
            "目标文件带只读属性，不会自动清除只读标记".to_string(),
            false,
        ),
        FileVerdict::Locked => (
            "占用".to_string(),
            "目标文件正被其他程序占用（无法以删除共享方式打开）".to_string(),
            false,
        ),
        FileVerdict::InvalidPath { reason } => (
            "非法路径".to_string(),
            format!("{}：{reason}", rel_path),
            false,
        ),
        FileVerdict::ParentIsFile => (
            "父路径为文件".to_string(),
            "目标的某个上级路径已存在且是文件，无法创建目录".to_string(),
            false,
        ),
        FileVerdict::Io { message } => (
            "IO 错误".to_string(),
            format!("预检期间发生 IO 错误：{message}"),
            false,
        ),
    }
}

/// 期望状态的可读描述。
fn format_expected(expected: &ExpectedState) -> String {
    match expected {
        ExpectedState::Absent => "不存在".to_string(),
        ExpectedState::Sha256(hash) => format!("sha256:{}", short_hash(hash)),
    }
}

/// 实际哈希的可读描述。
fn format_actual(actual: Option<&str>) -> String {
    match actual {
        None => "不存在".to_string(),
        Some(hash) => format!("sha256:{}", short_hash(hash)),
    }
}

/// 哈希的 12 字符前缀。
fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

/// 字节数格式化。
pub(crate) fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} 字节")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// 批准人的显示名。
fn approver_name(actor: &Actor) -> String {
    match actor {
        Actor::Human { name } => name.clone(),
        Actor::Agent { name, .. } => format!("AI · {name}"),
        Actor::System => "系统".to_string(),
    }
}

/// 标识的 8 字符短前缀。
fn short_id(id: &str) -> String {
    let short: String = id.chars().take(8).collect();
    if id.chars().count() > 8 {
        format!("{short}…")
    } else {
        short
    }
}

/// Apply 执行结果视图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApplyResultView {
    /// Apply 历史行号。
    pub(crate) history_id: i64,
    /// 目标版本标签。
    pub(crate) version_label: String,
    /// 应用模式标签。
    pub(crate) mode_label: &'static str,
    /// 事务状态标签。
    pub(crate) state_label: &'static str,
    /// 逐文件结果行（`写入 path` / `删除 path`）。
    pub(crate) file_lines: Vec<String>,
    /// 结果摘要。
    pub(crate) message: String,
}

/// 由服务层执行结果构造界面模型。
pub(crate) fn build_apply_result(
    outcome: &ApplyOutcome,
    version_labels: &BTreeMap<VersionId, String>,
) -> ApplyResultView {
    let version_label = version_labels
        .get(&outcome.history.version_id)
        .cloned()
        .unwrap_or_else(|| short_id(&outcome.history.version_id.to_string()));
    let mode_label = apply_mode_label(outcome.history.mode);
    let state_label = journal_state_label(outcome.record.state);
    let file_lines: Vec<String> = outcome
        .record
        .files
        .iter()
        .map(|file| {
            let action = if file.after_exists() {
                "写入"
            } else {
                "删除"
            };
            format!("{action} {}", file.rel_path)
        })
        .collect();
    let message = format!(
        "Apply 已完成：历史 #{} · 版本 {} · {} · {} 个文件",
        outcome.history_id,
        version_label,
        mode_label,
        file_lines.len()
    );
    ApplyResultView {
        history_id: outcome.history_id,
        version_label,
        mode_label,
        state_label,
        file_lines,
        message,
    }
}

/// `JournalState` 的中文标签。
pub(crate) fn journal_state_label(state: JournalState) -> &'static str {
    match state {
        JournalState::Prepared => "准备中",
        JournalState::Committing => "写入中",
        JournalState::Committed => "已提交",
        JournalState::RolledBack => "已回滚",
        JournalState::Undone => "已撤销",
    }
}

/// 持久化历史状态字符串的规范化键。
pub(crate) fn history_state_key(state: &str) -> &'static str {
    match state {
        "prepared" => "prepared",
        "committing" => "committing",
        "committed" => "committed",
        "rolled_back" => "rolled_back",
        "undone" => "undone",
        _ => "unknown",
    }
}

/// 持久化历史状态字符串的中文标签。
pub(crate) fn history_state_label(state: &str) -> &'static str {
    match state {
        "prepared" => "准备中",
        "committing" => "写入中",
        "committed" => "已提交",
        "rolled_back" => "已回滚",
        "undone" => "已撤销",
        _ => "未知状态",
    }
}

/// Apply 历史行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApplyHistoryRow {
    /// 历史行号。
    pub(crate) id: i64,
    /// 版本显示标签（如 `版本 A2`）。
    pub(crate) version_label: String,
    /// 模式标签。
    pub(crate) mode_label: &'static str,
    /// 状态标签。
    pub(crate) state_label: &'static str,
    /// 原始持久化状态键（`committed` / `undone` / …）。
    pub(crate) state_key: &'static str,
    /// 创建时间（`YYYY-MM-DD HH:MM:SS UTC`）。
    pub(crate) created_text: String,
    /// `rw-apply` 事务标识。
    pub(crate) tx_id: String,
    /// 是否可撤销（仅 `committed` 状态）。
    pub(crate) can_undo: bool,
}

/// 把服务层历史记录转换为界面行。
pub(crate) fn build_history_rows(
    records: &[StoredApplyRecord],
    version_labels: &BTreeMap<VersionId, String>,
) -> Vec<ApplyHistoryRow> {
    records
        .iter()
        .map(|stored| {
            let record = &stored.record;
            let version_label = version_labels
                .get(&record.version_id)
                .map(|label| format!("版本 {label}"))
                .unwrap_or_else(|| format!("版本 {}", short_id(&record.version_id.to_string())));
            let state_key = history_state_key(&record.state);
            ApplyHistoryRow {
                id: stored.id,
                version_label,
                mode_label: apply_mode_label(record.mode),
                state_label: history_state_label(state_key),
                state_key,
                created_text: format_timestamp_short(record.created_at.to_rfc3339().as_str()),
                tx_id: record.tx_id.clone(),
                can_undo: state_key == "committed",
            }
        })
        .collect()
}

/// 时间戳的短显示（`YYYY-MM-DD HH:MM:SS UTC`）。
fn format_timestamp_short(raw: &str) -> String {
    match raw.split_once('T') {
        Some((date, rest)) => {
            let time = rest.trim_end_matches('Z');
            format!("{date} {time} UTC")
        }
        None => raw.to_string(),
    }
}

/// 撤销结果的展示文本。
pub(crate) fn format_undo_result(outcome: &UndoOutcome) -> String {
    let restored = if outcome.report.restored_files.is_empty() {
        "无文件变化".to_string()
    } else {
        outcome.report.restored_files.join("、")
    };
    format!(
        "已撤销 Apply #{}（状态：{}）：恢复 {} 个文件 — {restored}",
        outcome.history.id,
        history_state_label(&outcome.history.record.state),
        outcome.report.restored_files.len()
    )
}

/// Apply 历史视图中的提示（撤销结果 / 错误）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoryNotice {
    /// 提示正文。
    pub(crate) text: String,
    /// 是否为错误。
    pub(crate) is_error: bool,
}

/// Apply 对话框状态。
#[derive(Clone)]
pub(crate) struct ApplyDialogState {
    /// 目标版本。
    pub(crate) version_id: VersionId,
    /// 目标版本标签。
    pub(crate) version_label: String,
    /// 当前选择的范围。
    pub(crate) scope: ApplyScopeKind,
    /// 是否正在生成预览。
    pub(crate) loading: bool,
    /// 是否正在执行 Apply。
    pub(crate) executing: bool,
    /// 最近一次错误说明。
    pub(crate) error: Option<String>,
    /// 预览模型。
    pub(crate) preview: Option<ApplyPreviewModel>,
    /// 服务层原始预览（执行时回传给 `execute_apply_preview`）。
    pub(crate) raw_preview: Option<ApplyPlanPreview>,
    /// 执行结果。
    pub(crate) result: Option<ApplyResultView>,
}

impl ApplyDialogState {
    /// 新建 Apply 对话框状态（默认整个版本、等待预览）。
    pub(crate) fn new(version_id: VersionId, version_label: String) -> Self {
        Self {
            version_id,
            version_label,
            scope: ApplyScopeKind::Entire,
            loading: true,
            executing: false,
            error: None,
            preview: None,
            raw_preview: None,
            result: None,
        }
    }
}

/// Apply 历史视图状态。
#[derive(Clone, Default)]
pub(crate) struct ApplyHistoryState {
    /// 历史行。
    pub(crate) rows: Vec<ApplyHistoryRow>,
    /// 是否正在读取历史。
    pub(crate) loading: bool,
    /// 正在撤销的历史行号。
    pub(crate) undoing: Option<i64>,
    /// 等待二次确认撤销的历史行号。
    pub(crate) confirm_undo: Option<i64>,
    /// 撤销结果 / 错误提示。
    pub(crate) notice: Option<HistoryNotice>,
    /// 读取历史失败说明。
    pub(crate) error: Option<String>,
}

/// 当前打开的 Apply 覆盖层（互斥）。
#[derive(Clone)]
pub(crate) enum ApplyOverlay {
    /// Apply 预览 / 执行对话框。
    Dialog(Box<ApplyDialogState>),
    /// Apply 历史与撤销视图。
    History(Box<ApplyHistoryState>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_service::{
        ApplyHistoryRecord, ApplyPlan, ApplyRecord, ExpectedState, FileChange, FilePreflight,
        PreflightReport, Timestamp, UndoReport,
    };

    fn approved_approval(version_id: VersionId) -> ReviewApproval {
        let human = Actor::Human {
            name: "测试评审员".to_string(),
        };
        let at = Timestamp::from_unix_millis(1_700_000_000_000);
        let mut approval = ReviewApproval::new();
        assert!(approval.mark_ai_assessment_completed(&human, at).is_ok());
        assert!(approval.mark_implementation_completed(&human, at).is_ok());
        assert!(approval.mark_verification_completed(&human, at).is_ok());
        assert!(approval.start_human_review(&human, at).is_ok());
        assert!(approval.approve(&human, version_id, at).is_ok());
        approval
    }

    #[test]
    fn scope_building_covers_entire_files_and_hunks() {
        let mut files = BTreeSet::new();
        files.insert("src/b.rs".to_string());
        files.insert("src/a.rs".to_string());
        assert_eq!(
            build_apply_scope(ApplyScopeKind::Entire, &files, &BTreeMap::new()),
            Ok(ApplyScope::Whole)
        );
        assert_eq!(
            build_apply_scope(ApplyScopeKind::Files, &files, &BTreeMap::new()),
            Ok(ApplyScope::Files(vec![
                "src/a.rs".to_string(),
                "src/b.rs".to_string()
            ]))
        );
        assert!(
            build_apply_scope(ApplyScopeKind::Files, &BTreeSet::new(), &BTreeMap::new()).is_err()
        );

        let mut hunks = BTreeMap::new();
        hunks.insert(
            "src/a.rs".to_string(),
            vec!["h2".to_string(), "h1".to_string()],
        );
        hunks.insert("src/empty.rs".to_string(), Vec::new());
        let scope = build_apply_scope(ApplyScopeKind::Hunks, &files, &hunks).expect("hunk scope");
        match scope {
            ApplyScope::Hunks(map) => {
                assert_eq!(map.len(), 1);
                assert_eq!(
                    map.get("src/a.rs"),
                    Some(&vec!["h1".to_string(), "h2".to_string()])
                );
            }
            other => panic!("unexpected scope: {other:?}"),
        }
        assert_eq!(accepted_hunk_count(&hunks), 2);
        assert!(build_apply_scope(ApplyScopeKind::Hunks, &files, &BTreeMap::new()).is_err());
    }

    #[test]
    fn preview_rows_and_write_summary_reflect_plan_and_preflight() {
        let session_id = rw_service::SessionId::new();
        let version_id = VersionId::new();
        let plan = ApplyPlan::new(
            "C:\\repo",
            vec![
                FileChange::write(
                    "src/a.rs",
                    ExpectedState::Sha256("a".repeat(64)),
                    b"hello".to_vec(),
                ),
                FileChange::delete("src/b.rs", ExpectedState::Absent),
            ],
        )
        .with_source(Some(session_id.to_string()), Some(version_id.to_string()));
        let preflight = PreflightReport {
            files: vec![
                FilePreflight {
                    rel_path: "src/a.rs".to_string(),
                    verdict: FileVerdict::Ok,
                },
                FilePreflight {
                    rel_path: "src/b.rs".to_string(),
                    verdict: FileVerdict::ExternalModification {
                        expected: ExpectedState::Absent,
                        actual: Some("b".repeat(64)),
                    },
                },
            ],
        };
        let preview = ApplyPlanPreview {
            session_id,
            version_id,
            mode: ApplyMode::Entire,
            plan,
            preflight,
        };
        let labels = BTreeMap::from([(version_id, "A2".to_string())]);
        let draft_gate = approval_gate(&ReviewApproval::new(), version_id, "A2", &labels);
        assert!(!draft_gate.ready);
        assert!(
            draft_gate
                .explanation
                .as_deref()
                .is_some_and(|text| text.contains("人工审查") && text.contains("A2"))
        );
        let approval = approved_approval(version_id);
        let model = build_apply_preview(&preview, &approval, "A2", &labels);
        assert_eq!(model.rows.len(), 2);
        assert_eq!(model.write_count, 1);
        assert_eq!(model.delete_count, 1);
        assert_eq!(model.total_write_bytes, 5);
        assert_eq!(model.blocking_count, 1);
        assert!(!model.preflight_ok());
        assert!(!model.can_execute());
        assert_eq!(model.rows[0].verdict_label, "OK");
        assert!(model.rows[0].ok);
        assert_eq!(model.rows[1].verdict_label, "外部修改");
        assert!(!model.rows[1].ok);
        assert!(model.rows[1].verdict_detail.contains("不存在"));
        assert!(model.summary_text().contains("写入 1"));
        assert!(model.summary_text().contains("预检阻塞 1"));
        let gate = approval_gate(&approval, version_id, "A2", &labels);
        assert!(gate.ready);
        assert!(gate.explanation.is_none());
        assert!(gate.header.contains("已批准版本 A2"));
        let other_version = VersionId::new();
        let other_gate = approval_gate(&approval, other_version, "B2", &labels);
        assert!(!other_gate.ready);
        assert!(
            other_gate
                .explanation
                .as_deref()
                .is_some_and(|text| text.contains("A2") && text.contains("B2"))
        );
    }

    #[test]
    fn verdict_labels_cover_all_preflight_variants() {
        let cases: Vec<(FileVerdict, &str)> = vec![
            (FileVerdict::Ok, "OK"),
            (
                FileVerdict::ExternalModification {
                    expected: ExpectedState::Absent,
                    actual: None,
                },
                "外部修改",
            ),
            (FileVerdict::CaseCollision, "冲突"),
            (FileVerdict::ReadOnly, "只读"),
            (FileVerdict::Locked, "占用"),
            (
                FileVerdict::InvalidPath {
                    reason: "包含保留设备名".to_string(),
                },
                "非法路径",
            ),
            (FileVerdict::ParentIsFile, "父路径为文件"),
            (
                FileVerdict::Io {
                    message: "磁盘错误".to_string(),
                },
                "IO 错误",
            ),
        ];
        for (verdict, expected_label) in cases {
            let (label, detail, ok) = verdict_view(&verdict, "src/x.rs");
            assert_eq!(label, expected_label);
            assert_eq!(ok, matches!(verdict, FileVerdict::Ok));
            assert!(!detail.is_empty());
        }
    }

    #[test]
    fn history_rows_and_undo_result_are_formatted() {
        let version_id = VersionId::new();
        let record = StoredApplyRecord {
            id: 7,
            record: ApplyHistoryRecord {
                session_id: rw_service::SessionId::new(),
                version_id,
                mode: ApplyMode::Hunks,
                tx_id: "tx-7".to_string(),
                journal_path: "C:\\data\\apply\\tx-7".to_string(),
                state: "committed".to_string(),
                created_at: Timestamp::from_unix_millis(1_700_000_000_000),
                details_json: String::new(),
            },
        };
        let labels = BTreeMap::from([(version_id, "B2".to_string())]);
        let rows = build_history_rows(std::slice::from_ref(&record), &labels);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, 7);
        assert_eq!(rows[0].version_label, "版本 B2");
        assert_eq!(rows[0].mode_label, "已接受的 Hunk");
        assert_eq!(rows[0].state_label, "已提交");
        assert!(rows[0].can_undo);
        assert!(rows[0].created_text.contains("UTC"));

        let undone = StoredApplyRecord {
            id: 7,
            record: ApplyHistoryRecord {
                state: "undone".to_string(),
                ..record.record
            },
        };
        let rows = build_history_rows(std::slice::from_ref(&undone), &labels);
        assert!(!rows[0].can_undo);
        assert_eq!(rows[0].state_label, "已撤销");
        let outcome = UndoOutcome {
            report: UndoReport {
                id: "tx-7".to_string(),
                state: JournalState::Undone,
                restored_files: vec!["src/a.rs".to_string(), "src/b.rs".to_string()],
            },
            history: undone,
        };
        let text = format_undo_result(&outcome);
        assert!(text.contains("已撤销 Apply #7"));
        assert!(text.contains("恢复 2 个文件"));
        assert!(text.contains("src/a.rs"));
    }

    #[test]
    fn apply_result_view_lists_written_and_deleted_files() {
        let version_id = VersionId::new();
        let outcome = ApplyOutcome {
            history_id: 12,
            record: ApplyRecord {
                id: "tx-12".to_string(),
                workspace_root: std::path::PathBuf::from("C:\\repo"),
                session_id: Some(rw_service::SessionId::new().to_string()),
                version_id: Some(version_id.to_string()),
                state: JournalState::Committed,
                created_at_unix_ms: 0,
                completed_at_unix_ms: Some(1),
                created_dirs: Vec::new(),
                files: Vec::new(),
            },
            history: ApplyHistoryRecord {
                session_id: rw_service::SessionId::new(),
                version_id,
                mode: ApplyMode::Files,
                tx_id: "tx-12".to_string(),
                journal_path: String::new(),
                state: "committed".to_string(),
                created_at: Timestamp::from_unix_millis(0),
                details_json: String::new(),
            },
            version: rw_service::Version::new(
                rw_service::SessionId::new(),
                "A2",
                rw_service::VersionParent::Base,
                rw_service::VersionSource::Human,
                "refs/heads/snapshots/version/test",
                "说明",
                Timestamp::from_unix_millis(0),
                &rw_service::Actor::System,
            ),
        };
        let labels = BTreeMap::from([(version_id, "A2".to_string())]);
        let view = build_apply_result(&outcome, &labels);
        assert_eq!(view.history_id, 12);
        assert_eq!(view.version_label, "A2");
        assert_eq!(view.mode_label, "选中文件");
        assert!(view.message.contains("Apply 已完成"));
    }
}
