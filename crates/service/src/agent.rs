//! Agent 文件协议导出 / 导入（spec 8.2、9）：Review Package 与 Agent Result。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rw_agent_bridge::{
    AgentInfo, AssessmentPackageRequest, ImportPlan, MANIFEST_FILE, ModificationPackageRequest,
    NewVersionPlan, PackageKind, ReviewPackageManifest, export_assessment_request_package,
    export_review_package, generate_package_id, import_agent_result, load_package,
    result_hash_from_json,
};
use rw_core::{
    Actor, Annotation, AnnotationId, ApprovalState, ChangeRecord, SessionId, Timestamp, Version,
    VersionId,
};
use rw_persistence::AgentImportRecord;

use crate::error::{Result, ServiceError};
use crate::service::{ReviewService, same_path};
use crate::snapshot_source::{SnapshotSource, refs_for_versions};

/// 已导出的 Review Package 摘要（包目录、Copy Prompt 文本与清单）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedReviewPackage {
    /// 包唯一标识（同时是 `packages/<package-id>/` 目录名）。
    pub package_id: String,
    /// 导出目录（位于应用数据根目录的 `packages/` 下）。
    pub directory: PathBuf,
    /// Copy Prompt 文本（与 `prompt.md` 逐字节相同）。
    pub prompt: String,
    /// Markdown Review 摘要（与 `review.md` 相同）。
    pub review_markdown: String,
    /// 包清单（`manifest.json`）。
    pub manifest: ReviewPackageManifest,
}

/// Agent Result 导入结果。
#[derive(Debug, Clone)]
pub struct AgentImportOutcome {
    /// 是否为重复导入（命中已持久化的 `(package_id, result_hash)` 幂等键，未再次应用）。
    pub duplicate: bool,
    /// 包 ID。
    pub package_id: String,
    /// 结果规范化 JSON 的 SHA-256。
    pub result_hash: String,
    /// 导入后更新/创建的目标版本（评估请求包或重复导入时可能为 `None` 或已存在版本）。
    pub version: Option<Version>,
    /// 首次导入时的校验与执行计划（重复导入为 `None`）。
    pub plan: Option<ImportPlan>,
    /// 持久化的导入记录（含测试记录 JSON 文本）。
    pub record: AgentImportRecord,
    /// 导入提示（未执行测试、启发式警告、重复导入说明等）。
    pub warnings: Vec<String>,
}

impl ReviewService {
    /// 导出 Review Package 到 `packages/<package-id>/` 并返回 Copy Prompt 文本。
    ///
    /// - `PackageKind::Modification`：需要 `target_version`，使用该目标版本的物化目录
    ///   （`versions/<session>/<label>/`）作为 Agent 可写目录，并取该源/目标版本的最新已保存
    ///   修改计划写入 `plan.json`；调用方应先用 [`ReviewService::build_plan`] 生成计划。
    /// - `PackageKind::AssessmentRequest`：`target_version` 必须为 `None`，包内只含评估请求。
    pub fn export_package(
        &self,
        session_id: SessionId,
        source_version: VersionId,
        target_version: Option<VersionId>,
        kind: PackageKind,
    ) -> Result<ExportedReviewPackage> {
        let session = self.load_session(session_id)?;
        let source = self.load_version(session_id, source_version)?;
        if source.status() == rw_core::VersionStatus::Deleted {
            return Err(ServiceError::invalid("不能从已删除版本导出 Agent 包"));
        }
        let annotations = self.inner.store.list_annotations_by_version(source.id())?;
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        let (target, plan, working_dir) =
            self.prepare_export_target(session_id, &source, target_version, kind)?;
        let package_id = generate_package_id();
        let directory = self.packages_root().join(&package_id);
        let now = Timestamp::now();
        let exported = {
            let snapshots = self.snapshots()?;
            let provider = SnapshotSource::new(&snapshots, refs_for_versions(&versions));
            match kind {
                PackageKind::Modification => {
                    let target =
                        target.ok_or_else(|| ServiceError::invalid("修改代码包需要目标版本"))?;
                    let working_dir = working_dir
                        .ok_or_else(|| ServiceError::invalid("修改代码包需要目标版本物化目录"))?;
                    let plan = plan.ok_or_else(|| {
                        ServiceError::invalid("修改代码包需要已保存的修改计划，请先调用 build_plan")
                    })?;
                    let request = ModificationPackageRequest::new(
                        package_id.clone(),
                        &session,
                        &source,
                        &target,
                        &working_dir,
                        &annotations,
                        &plan,
                        &provider,
                        now,
                    );
                    export_review_package(&request, &directory)?
                }
                PackageKind::AssessmentRequest => {
                    let request = AssessmentPackageRequest::new(
                        package_id.clone(),
                        &session,
                        &source,
                        &annotations,
                        &provider,
                        now,
                    );
                    export_assessment_request_package(&request, &directory)?
                }
            }
        };
        Ok(ExportedReviewPackage {
            package_id: exported.package.manifest.package_id.clone(),
            directory: exported.directory.clone(),
            prompt: exported.render_prompt(),
            review_markdown: exported.package.review_markdown.clone(),
            manifest: exported.package.manifest.clone(),
        })
    }

    /// 导入 Agent Result 文件（位于包目录 `results/` 下或包目录内）。
    ///
    /// 先按 `(package_id, result_hash)` 查询持久化导入记录：已导入的相同结果直接返回
    /// `duplicate = true`，不会重复创建版本或重复修改批注。首次导入会：
    /// 1. 用 `rw-agent-bridge` 严格校验并生成 `ImportPlan`；
    /// 2. 修改代码包：把目标版本物化目录回写为新提交并更新占位目标版本（快照、说明、修改记录）；
    /// 3. 追加评估、推进实现状态（Agent 不能 Resolve / Approve）、追加回复；
    /// 4. 持久化导入记录（含测试记录 JSON）与幂等键。
    pub fn import_agent_result(
        &self,
        session_id: SessionId,
        result_path: &Path,
    ) -> Result<AgentImportOutcome> {
        let _guard = self
            .inner
            .import_lock
            .lock()
            .map_err(|_| ServiceError::LockPoisoned)?;
        self.load_session(session_id)?;
        let package_dir = resolve_package_dir(result_path)?;
        let loaded = load_package(&package_dir)?;
        if loaded.manifest.session.id != session_id {
            return Err(ServiceError::invalid(
                "Agent Result 包的会话与会话参数不一致",
            ));
        }
        let package_id = loaded.manifest.package_id.clone();
        let result_text = read_text(result_path, "读取 Agent Result")?;
        let result_hash = result_hash_from_json(&result_text)?;
        if let Some(existing) = self.inner.store.agent_import(&package_id, &result_hash)? {
            return self.duplicate_outcome(session_id, existing);
        }
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        let plan = {
            let snapshots = self.snapshots()?;
            let provider = SnapshotSource::new(&snapshots, refs_for_versions(&versions));
            import_agent_result(&package_dir, result_path, &provider)?
        };
        if plan.session_id != session_id {
            return Err(ServiceError::invalid("Agent Result 的会话与该包清单不一致"));
        }
        let now = Timestamp::now();
        let human = self.human_actor();
        let mut warnings = plan.warnings.clone();
        let staged = self.prepare_import_annotations(session_id, &plan, now)?;
        let version = if let Some(plan_new) = &plan.new_version {
            let (version, mismatch) = self.apply_imported_version(
                session_id,
                &package_dir,
                plan_new,
                &plan,
                &human,
                now,
            )?;
            if let Some(message) = mismatch {
                warnings.push(message);
            }
            Some(version)
        } else {
            None
        };
        self.persist_import_annotations(&staged)?;
        let record = build_import_record(&plan, version.as_ref().map(Version::id), now)?;
        if !self.inner.store.insert_agent_import(&record)?
            && let Some(existing) = self
                .inner
                .store
                .agent_import(&record.package_id, &record.result_hash)?
        {
            return self.duplicate_outcome(session_id, existing);
        }
        Ok(AgentImportOutcome {
            duplicate: false,
            package_id: record.package_id.clone(),
            result_hash: record.result_hash.clone(),
            version,
            plan: Some(plan),
            record,
            warnings,
        })
    }

    /// 准备导出所需的源/目标版本、计划与目标物化目录。
    fn prepare_export_target(
        &self,
        session_id: SessionId,
        source: &Version,
        target_version: Option<VersionId>,
        kind: PackageKind,
    ) -> Result<(
        Option<Version>,
        Option<rw_core::ModificationPlan>,
        Option<PathBuf>,
    )> {
        if kind == PackageKind::AssessmentRequest {
            if target_version.is_some() {
                return Err(ServiceError::invalid(
                    "评估请求包不需要目标版本（target_version 必须为 None）",
                ));
            }
            return Ok((None, None, None));
        }
        let target_id =
            target_version.ok_or_else(|| ServiceError::invalid("修改代码包需要目标版本"))?;
        let target = self.load_version(session_id, target_id)?;
        if target.status() == rw_core::VersionStatus::Deleted {
            return Err(ServiceError::invalid("不能导出到已删除目标版本"));
        }
        let plans = self.inner.store.list_plans_by_target(target.id())?;
        let plan = plans
            .into_iter()
            .rev()
            .find(|stored| stored.plan.source_version() == source.id())
            .map(|stored| stored.plan);
        let working_dir = self.ensure_version_materialized(session_id, &target)?;
        Ok((Some(target), plan, Some(working_dir)))
    }

    /// 确保版本物化目录存在（缺失时重新物化）。
    fn ensure_version_materialized(
        &self,
        session_id: SessionId,
        version: &Version,
    ) -> Result<PathBuf> {
        let dir = self.version_dir(session_id, version.label());
        if !dir.exists() {
            let snapshots = self.snapshots()?;
            snapshots.materialize(version.snapshot_ref(), &dir)?;
        }
        Ok(dir)
    }

    /// 把导入的目标目录回写为快照并更新占位目标版本。
    #[allow(clippy::too_many_arguments)]
    fn apply_imported_version(
        &self,
        session_id: SessionId,
        package_dir: &Path,
        plan_new: &NewVersionPlan,
        plan: &ImportPlan,
        human: &Actor,
        now: Timestamp,
    ) -> Result<(Version, Option<String>)> {
        if plan_new.session_id != session_id {
            return Err(ServiceError::invalid("Agent 导入目标版本所属会话不一致"));
        }
        let mut target = self.load_version(session_id, plan_new.target_version_id)?;
        if target.status() != rw_core::VersionStatus::Active {
            return Err(ServiceError::invalid(format!(
                "目标版本 {} 不是活跃版本，不能导入修改",
                target.label()
            )));
        }
        let session = self.load_session(session_id)?;
        if matches!(
            session.approval().state(),
            ApprovalState::Approved { version_id, .. } if *version_id == target.id()
        ) {
            return Err(ServiceError::invalid(
                "目标版本已获人工批准，不能再由 Agent 导入修改；请先撤销批准",
            ));
        }
        let target_dir = resolve_package_path(package_dir, &plan_new.working_directory);
        let expected_dir = self.version_dir(session_id, target.label());
        let canonical_target = canonicalize(&target_dir, "定位目标版本目录")?;
        let canonical_expected = canonicalize(&expected_dir, "定位工作台版本物化目录")?;
        if !same_path(&canonical_target, &canonical_expected) {
            return Err(ServiceError::invalid(format!(
                "目标工作目录 {} 不是工作台为版本 {} 物化的目录 {}",
                target_dir.display(),
                target.label(),
                expected_dir.display()
            )));
        }
        let (commit, changed, executable) = {
            let snapshots = self.snapshots()?;
            let message = format!(
                "agent import {} for version {}",
                plan_new.package_id,
                target.label()
            );
            let commit =
                snapshots.snapshot_dir(&target_dir, Some(target.snapshot_ref()), &message)?;
            let changed = snapshots.changed_paths(target.snapshot_ref(), &commit)?;
            let executable: Vec<String> = snapshots
                .list_files(&commit)?
                .into_iter()
                .filter(|(_, exec, _, _)| *exec)
                .map(|(path, _, _, _)| path)
                .collect();
            (commit, changed, executable)
        };
        let files: Vec<String> = changed.iter().map(|change| change.path.clone()).collect();
        let mismatch = changed_files_mismatch(plan_new, &files);
        let mut annotation_ids: Vec<AnnotationId> = plan
            .implementation_updates
            .iter()
            .map(|update| update.annotation_id)
            .collect();
        annotation_ids.sort();
        annotation_ids.dedup();
        target.update_snapshot_ref(human, &commit)?;
        target.set_description(human, plan_new.description.clone())?;
        target.add_change_record(ChangeRecord::new(
            now,
            &plan_new.created_by,
            format!(
                "Agent 导入（包 {}）：{}",
                plan_new.package_id, plan_new.description
            ),
            annotation_ids,
            files,
        ))?;
        self.inner.store.update_version(&target)?;
        {
            let snapshots = self.snapshots()?;
            snapshots.set_ref("version", &target.id().to_string(), &commit)?;
        }
        write_materialize_marker(&target_dir, &commit, &executable)?;
        Ok((target, mismatch))
    }

    /// 在内存副本上预演全部批注更新（评估 / 实现状态 / 回复），避免领域状态机错误造成半应用。
    fn prepare_import_annotations(
        &self,
        session_id: SessionId,
        plan: &ImportPlan,
        now: Timestamp,
    ) -> Result<BTreeMap<AnnotationId, Annotation>> {
        let mut staged: BTreeMap<AnnotationId, Annotation> = BTreeMap::new();
        for update in &plan.assessments {
            self.stage_annotation(session_id, update.annotation_id, &mut staged)?;
            let actor = update.assessment.assessor.clone();
            if !actor.is_agent() {
                return Err(ServiceError::invalid("评估者必须为 AI Agent"));
            }
            let annotation = staged
                .get_mut(&update.annotation_id)
                .ok_or_else(|| ServiceError::invalid("暂存批注缺失"))?;
            annotation.add_assessment(&actor, update.assessment.clone(), now)?;
        }
        for update in &plan.implementation_updates {
            let Some(status) = &update.status else {
                continue;
            };
            self.stage_annotation(session_id, update.annotation_id, &mut staged)?;
            let annotation = staged
                .get_mut(&update.annotation_id)
                .ok_or_else(|| ServiceError::invalid("暂存批注缺失"))?;
            annotation.update_implementation(&update.actor, status.clone(), now)?;
        }
        for reply in &plan.replies {
            self.stage_annotation(session_id, reply.annotation_id, &mut staged)?;
            let annotation = staged
                .get_mut(&reply.annotation_id)
                .ok_or_else(|| ServiceError::invalid("暂存批注缺失"))?;
            annotation.add_reply(&reply.author, reply.body.clone(), now)?;
        }
        Ok(staged)
    }

    /// 把预演通过的批注副本写回持久层。
    fn persist_import_annotations(
        &self,
        staged: &BTreeMap<AnnotationId, Annotation>,
    ) -> Result<()> {
        for annotation in staged.values() {
            self.inner.store.update_annotation(annotation)?;
        }
        Ok(())
    }

    /// 把涉及的批注从持久层载入暂存映射（若尚未载入）。
    fn stage_annotation(
        &self,
        session_id: SessionId,
        annotation_id: AnnotationId,
        staged: &mut BTreeMap<AnnotationId, Annotation>,
    ) -> Result<()> {
        if let std::collections::btree_map::Entry::Vacant(entry) = staged.entry(annotation_id) {
            let annotation = self.load_annotation_in_session(session_id, annotation_id)?;
            entry.insert(annotation);
        }
        Ok(())
    }

    /// 构造重复导入的结果（读取已存在记录对应的版本）。
    fn duplicate_outcome(
        &self,
        session_id: SessionId,
        record: AgentImportRecord,
    ) -> Result<AgentImportOutcome> {
        if let Some(record_session) = record.session_id
            && record_session != session_id
        {
            return Err(ServiceError::invalid("该 Agent 导入记录属于其他会话"));
        }
        let version = match record.version_id {
            Some(version_id) => self.inner.store.version(version_id)?,
            None => None,
        };
        let warnings = vec!["重复导入：该 Agent Result 已经导入，本次未重复应用".to_owned()];
        Ok(AgentImportOutcome {
            duplicate: true,
            package_id: record.package_id.clone(),
            result_hash: record.result_hash.clone(),
            version,
            plan: None,
            record,
            warnings,
        })
    }
}

/// 由结果文件路径定位包目录（结果可以在包根或 `results/` 下）。
fn resolve_package_dir(result_path: &Path) -> Result<PathBuf> {
    let parent = result_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if parent.join(MANIFEST_FILE).is_file() {
        return Ok(parent.to_path_buf());
    }
    if let Some(grand) = parent.parent()
        && !grand.as_os_str().is_empty()
        && grand.join(MANIFEST_FILE).is_file()
    {
        return Ok(grand.to_path_buf());
    }
    Err(ServiceError::invalid(
        "无法从结果路径定位 Review Package 目录（未找到 manifest.json）",
    ))
}

/// 解析包内相对路径或绝对路径。
fn resolve_package_path(package_dir: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        package_dir.join(path)
    }
}

/// 规范化目录路径并附带中文上下文。
fn canonicalize(path: &Path, context: &str) -> Result<PathBuf> {
    std::fs::canonicalize(path).map_err(|source| ServiceError::io_path(context, path, source))
}

/// 读取 UTF-8 文本文件并附带中文上下文。
fn read_text(path: &Path, context: &str) -> Result<String> {
    std::fs::read_to_string(path).map_err(|source| ServiceError::io_path(context, path, source))
}

/// 对比 Agent 报告的修改/删除文件集合与快照实际差异集合；不一致时返回警告文本。
fn changed_files_mismatch(plan_new: &NewVersionPlan, actual: &[String]) -> Option<String> {
    let reported: BTreeSet<&str> = plan_new
        .modified_files
        .iter()
        .chain(plan_new.deleted_files.iter())
        .map(String::as_str)
        .collect();
    let actual_set: BTreeSet<&str> = actual.iter().map(String::as_str).collect();
    if reported == actual_set {
        None
    } else {
        Some(format!(
            "Agent 报告的变更文件（{} 个）与实际目标目录差异（{} 个）不一致，以实际快照为准",
            reported.len(),
            actual_set.len()
        ))
    }
}

/// 构造持久化的 Agent 导入记录（含测试记录 JSON）。
fn build_import_record(
    plan: &ImportPlan,
    version_id: Option<VersionId>,
    now: Timestamp,
) -> Result<AgentImportRecord> {
    let agent: Option<Actor> = plan.agent.as_ref().map(AgentInfo::to_actor).or_else(|| {
        plan.new_version
            .as_ref()
            .map(|plan_new| plan_new.created_by.clone())
    });
    let test_records_json = serde_json::to_string(&plan.test_records)
        .map_err(|error| ServiceError::invalid(format!("序列化测试记录失败：{error}")))?;
    Ok(AgentImportRecord {
        package_id: plan.package_id.clone(),
        result_hash: plan.result_hash.clone(),
        session_id: Some(plan.session_id),
        version_id,
        agent,
        accepted: true,
        errors: Vec::new(),
        imported_at: now,
        test_records_json,
    })
}

/// 更新物化目录标记文件中的提交与可执行位列表，使目标目录与导入后的新快照一致。
fn write_materialize_marker(dir: &Path, commit: &str, executable: &[String]) -> Result<()> {
    let marker = serde_json::json!({
        "format_version": 1,
        "commit": commit,
        "executable": executable,
    });
    let bytes = serde_json::to_vec_pretty(&marker)
        .map_err(|error| ServiceError::invalid(format!("序列化物化标记失败：{error}")))?;
    let path = dir.join(rw_persistence::MATERIALIZE_MARKER_FILE);
    std::fs::write(&path, bytes)
        .map_err(|source| ServiceError::io_path("写入物化标记文件", &path, source))
}
