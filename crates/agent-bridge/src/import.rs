//! Agent Result 导入：读取包与结果、严格校验并输出供应用层执行的 [`ImportPlan`]。
//!
//! 本模块不访问数据库、不修改任何状态；事务性与持久化由应用层根据 [`ImportPlan`] 完成。
//! 任一条校验失败则整体拒绝（[`BridgeError::Rejected`]），不产生部分计划。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rw_ai_review::{
    AssessmentDocument, DeclaredRelation, Inference, SourceProvider, TestRecord as AiTestRecord,
    validate_document_with_authorization,
};
use rw_core::{
    Actor, AiAssessment, Annotation, AnnotationId, ImplementationStatus, ModificationPlan,
    PlanAction, PlanTask, SessionAuthorization, SessionId, VersionId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{BridgeError, ErrorCode, ImportIssue, reject_one};
use crate::manifest::{AnnotationsDocument, PackageKind, ReviewPackageManifest};
use crate::result::{
    AgentInfo, AgentResult, ChangeStatus, TestRecord, UnresolvedItem, compute_result_hash,
    parse_agent_result,
};
use crate::schema::{
    ANNOTATIONS_FILE, ANNOTATIONS_SCHEMA, MANIFEST_FILE, PLAN_FILE, REVIEW_PACKAGE_SCHEMA,
    is_safe_package_id,
};

/// 从磁盘加载并校验过的 Review Package。
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedPackage {
    /// 包目录。
    pub directory: PathBuf,
    /// 包清单。
    pub manifest: ReviewPackageManifest,
    /// 包内批注。
    pub annotations: Vec<Annotation>,
    /// 修改计划（仅修改代码包）。
    pub plan: Option<ModificationPlan>,
}

impl LoadedPackage {
    /// 包内修改计划任务列表（评估请求包或缺失计划时为空）。
    pub fn plan_tasks(&self) -> &[PlanTask] {
        self.plan.as_ref().map_or(&[], ModificationPlan::tasks)
    }

    /// 修改计划的确认人（未确认或评估请求包为 `None`）。
    pub fn plan_approved_by(&self) -> Option<&Actor> {
        self.plan.as_ref().and_then(|plan| plan.approved_by())
    }

    /// 修改计划是否已由人工确认（`approved_by` 必须为 Human）。
    pub fn plan_is_approved(&self) -> bool {
        self.plan_approved_by().is_some_and(Actor::is_human)
    }
}

/// Agent Result 导入选项。
///
/// 默认按“必须人工确认”的 Session 授权策略导入；只有调用方显式传入 Session 授权策略，
/// 才允许导入 `requires_human_decision = false` 的已授权 `accepted` 评估，或导入未经人工确认
/// 但全部任务均已授权自动执行的修改计划。
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Session 级自动执行授权策略（默认 [`SessionAuthorization::HumanConfirmationRequired`]）。
    pub authorization: SessionAuthorization,
}

impl ImportOptions {
    /// 默认导入选项：必须人工确认。
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用指定 Session 授权策略。
    pub fn with_authorization(mut self, authorization: SessionAuthorization) -> Self {
        self.authorization = authorization;
        self
    }
}

/// 导入后应创建的新版本描述（“从目标目录生成新版本”的参数）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewVersionPlan {
    /// 所属会话。
    pub session_id: SessionId,
    /// 源版本。
    pub source_version_id: VersionId,
    /// 预分配的目标版本 ID（与结果 `new_version` 一致）。
    pub target_version_id: VersionId,
    /// 目标版本标签。
    pub target_label: String,
    /// 产生该版本的包 ID。
    pub package_id: String,
    /// 目标版本的物化工作目录（新版本快照来源目录）。
    pub working_directory: String,
    /// 修改或删除的文件相对路径。
    pub modified_files: Vec<String>,
    /// 被删除的文件相对路径。
    pub deleted_files: Vec<String>,
    /// 版本说明（取结果的 `notes` 或默认说明）。
    pub description: String,
    /// 创建者（Agent 身份）。
    pub created_by: Actor,
}

/// 对单条批注的实现状态更新建议。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImplementationUpdate {
    /// 批注 ID。
    pub annotation_id: AnnotationId,
    /// Agent 报告的处理状态。
    pub change_status: ChangeStatus,
    /// 建议推进到的实现状态；`None` 表示不修改实现状态（例如 skipped / needs_clarification）。
    pub status: Option<ImplementationStatus>,
    /// 执行者（Agent）。
    pub actor: Actor,
    /// 处理说明。
    pub description: String,
    /// 涉及文件。
    pub files: Vec<String>,
}

/// 一条通过校验、待追加到批注的 AI 评估。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssessmentUpdate {
    /// 被评估批注 ID。
    pub annotation_id: AnnotationId,
    /// 评估文档 ID。
    pub assessment_id: String,
    /// 核心评估记录（可交给 `Annotation::add_assessment`）。
    pub assessment: AiAssessment,
    /// 计划修改内容（来自评估文档）。
    pub planned_changes: Vec<String>,
    /// 推断列表。
    pub inferences: Vec<Inference>,
    /// 关系声明。
    pub relations: Vec<DeclaredRelation>,
    /// 该评估触发的启发式警告。
    pub warnings: Vec<String>,
}

/// 一条待追加到批注对话的 Agent 回复。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyUpdate {
    /// 批注 ID。
    pub annotation_id: AnnotationId,
    /// 回复作者（Agent）。
    pub author: Actor,
    /// 回复正文。
    pub body: String,
}

/// 导入计划：应用层据此创建新版本、推进实现状态、追加评估 / 回复 / 测试记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportPlan {
    /// 包 ID。
    pub package_id: String,
    /// 包类型。
    pub package_kind: PackageKind,
    /// 结果规范化 JSON 的 SHA-256（64 位小写十六进制）。
    pub result_hash: String,
    /// 幂等键 `<package_id>:<result_hash>`。
    pub idempotency_key: String,
    /// 会话 ID。
    pub session_id: SessionId,
    /// 源版本 ID。
    pub source_version_id: VersionId,
    /// Agent 自述信息（如有）。
    pub agent: Option<AgentInfo>,
    /// 新版本描述（仅修改代码包）。
    pub new_version: Option<NewVersionPlan>,
    /// 实现状态更新。
    pub implementation_updates: Vec<ImplementationUpdate>,
    /// 通过校验的评估。
    pub assessments: Vec<AssessmentUpdate>,
    /// Agent 回复。
    pub replies: Vec<ReplyUpdate>,
    /// 规范化测试记录（含未执行标记）。
    pub test_records: Vec<TestRecord>,
    /// 未解决事项。
    pub unresolved_items: Vec<UnresolvedItem>,
    /// 导入提示（未执行测试、评估启发式警告、计划未确认等）。
    pub warnings: Vec<String>,
}

/// 从包目录加载并校验 `manifest.json`、`annotations.json` 与可选的 `plan.json`。
pub fn load_package(package_dir: &Path) -> Result<LoadedPackage, BridgeError> {
    let manifest_text = read_text(&package_dir.join(MANIFEST_FILE))?;
    let manifest = parse_manifest(&manifest_text)?;
    let annotations_text = read_text(&package_dir.join(ANNOTATIONS_FILE))?;
    let annotations = parse_annotations_document(&annotations_text, &manifest)?;
    let plan = load_plan(package_dir, &manifest)?;
    Ok(LoadedPackage {
        directory: package_dir.to_path_buf(),
        manifest,
        annotations,
        plan,
    })
}

/// 导入一个 Agent Result 文件并返回待应用的 [`ImportPlan`]（纯校验，不修改数据库或状态）。
///
/// `source` 为待评估版本的只读代码来源（用于校验评估证据文件与行号）；
/// 目标工作目录从 `manifest.json` 读取（相对路径按包目录解析）。
/// 默认要求修改计划已经人工确认、评估等待人工决策；需要 Session 授权自动执行时使用
/// [`import_agent_result_with_options`]。
pub fn import_agent_result(
    package_dir: &Path,
    result_path: &Path,
    source: &dyn SourceProvider,
) -> Result<ImportPlan, BridgeError> {
    import_agent_result_with_options(package_dir, result_path, source, &ImportOptions::default())
}

/// 按 [`ImportOptions`]（Session 授权策略）导入一个 Agent Result 文件并返回 [`ImportPlan`]。
///
/// 校验修改计划是否由人工确认（除非全部任务均被 Session 显式授权自动执行）、
/// `changes[]` 是否只对应已确认计划中的 `modify` 任务，以及评估是否满足当前批注状态与
/// Session 授权策略。
pub fn import_agent_result_with_options(
    package_dir: &Path,
    result_path: &Path,
    source: &dyn SourceProvider,
    options: &ImportOptions,
) -> Result<ImportPlan, BridgeError> {
    let loaded = load_package(package_dir)?;
    let result_text = read_text(result_path)?;
    let result = parse_agent_result(&result_text)?;
    let (result_hash, key) = compute_result_hash(&loaded.manifest.package_id, &result_text)?;
    let mut issues = Vec::new();
    check_result_matches_manifest(&loaded, &result, &mut issues);
    validate_annotation_refs(&loaded, &result, &mut issues);
    validate_package_specific(&loaded, &result, &mut issues);
    validate_plan_tasks(&loaded, &result, options, &mut issues);
    let mut warnings = result.warnings.clone();
    let (assessments, assessment_warnings) =
        validate_assessments(&loaded, &result, source, options, &mut issues);
    warnings.extend(assessment_warnings);
    if !issues.is_empty() {
        return Err(BridgeError::Rejected(issues));
    }
    let actor = effective_actor(&result);
    if loaded.manifest.kind == PackageKind::Modification
        && loaded.plan.as_ref().is_some_and(|plan| !plan.is_approved())
    {
        warnings.push("修改计划尚未经人工确认，按 Session 授权策略自动执行".to_owned());
    }
    if loaded.manifest.kind == PackageKind::Modification && result.modified_files.is_empty() {
        warnings.push("modified_files 为空：Agent 未报告任何文件修改".to_owned());
    }
    build_plan(
        &loaded,
        &result,
        actor,
        &result_hash,
        &key,
        assessments,
        warnings,
    )
}

fn effective_actor(result: &AgentResult) -> Actor {
    result
        .agent
        .as_ref()
        .map(AgentInfo::to_actor)
        .unwrap_or_else(|| Actor::agent("external-agent", None))
}

fn build_plan(
    loaded: &LoadedPackage,
    result: &AgentResult,
    actor: Actor,
    result_hash: &str,
    key: &str,
    assessments: Vec<AssessmentUpdate>,
    warnings: Vec<String>,
) -> Result<ImportPlan, BridgeError> {
    let manifest = &loaded.manifest;
    let mut implementation_updates = Vec::new();
    let mut replies = Vec::new();
    let mut new_version = None;
    if manifest.kind == PackageKind::Modification {
        let target = manifest.target_version.as_ref().ok_or_else(|| {
            reject_one(
                ErrorCode::SchemaInvalid,
                Some("manifest.target_version".to_owned()),
                "修改代码包缺少 target_version",
            )
        })?;
        for change in &result.changes {
            let status = implementation_status_for(&change.status, target.id, &change.description);
            implementation_updates.push(ImplementationUpdate {
                annotation_id: change.annotation_id,
                change_status: change.status,
                status,
                actor: actor.clone(),
                description: change.description.clone(),
                files: change.files.clone(),
            });
        }
        new_version = Some(NewVersionPlan {
            session_id: manifest.session.id,
            source_version_id: manifest.source_version.id,
            target_version_id: target.id,
            target_label: target.label.clone(),
            package_id: manifest.package_id.clone(),
            working_directory: target.working_directory.clone(),
            modified_files: result.modified_files.clone(),
            deleted_files: result.deleted_files.clone(),
            description: version_description(result),
            created_by: actor.clone(),
        });
    }
    for change in &result.changes {
        let body = change.description.trim();
        if !body.is_empty() {
            replies.push(ReplyUpdate {
                annotation_id: change.annotation_id,
                author: actor.clone(),
                body: body.to_owned(),
            });
        }
    }
    Ok(ImportPlan {
        package_id: manifest.package_id.clone(),
        package_kind: manifest.kind,
        result_hash: result_hash.to_owned(),
        idempotency_key: key.to_owned(),
        session_id: manifest.session.id,
        source_version_id: manifest.source_version.id,
        agent: result.agent.clone(),
        new_version,
        implementation_updates,
        assessments,
        replies,
        test_records: result.tests.clone(),
        unresolved_items: result.unresolved_items.clone(),
        warnings,
    })
}

fn implementation_status_for(
    status: &ChangeStatus,
    target_version: VersionId,
    description: &str,
) -> Option<ImplementationStatus> {
    match status {
        ChangeStatus::Modified => Some(ImplementationStatus::Implemented {
            version_id: target_version,
        }),
        ChangeStatus::Failed => Some(ImplementationStatus::Failed {
            reason: description.trim().to_owned(),
        }),
        ChangeStatus::Skipped | ChangeStatus::NeedsClarification => None,
    }
}

fn version_description(result: &AgentResult) -> String {
    match &result.notes {
        Some(notes) if !notes.trim().is_empty() => notes.trim().to_owned(),
        _ => "Agent 修改结果".to_owned(),
    }
}

fn check_result_matches_manifest(
    loaded: &LoadedPackage,
    result: &AgentResult,
    issues: &mut Vec<ImportIssue>,
) {
    let manifest = &loaded.manifest;
    if result.package_id != manifest.package_id {
        issues.push(ImportIssue::new(
            ErrorCode::IdMismatch,
            Some("package_id".to_owned()),
            format!(
                "package_id `{}` 与包清单 `{}` 不一致",
                result.package_id, manifest.package_id
            ),
        ));
    }
    if result.session_id != manifest.session.id {
        issues.push(ImportIssue::new(
            ErrorCode::IdMismatch,
            Some("session_id".to_owned()),
            format!(
                "session_id {} 与包清单 {} 不一致",
                result.session_id, manifest.session.id
            ),
        ));
    }
    if result.source_version != manifest.source_version.id {
        issues.push(ImportIssue::new(
            ErrorCode::IdMismatch,
            Some("source_version".to_owned()),
            format!(
                "source_version {} 与包清单 {} 不一致",
                result.source_version, manifest.source_version.id
            ),
        ));
    }
    match manifest.kind {
        PackageKind::Modification => {
            let Some(target) = manifest.target_version.as_ref() else {
                return;
            };
            match result.new_version {
                Some(id) if id == target.id => {}
                Some(id) => issues.push(ImportIssue::new(
                    ErrorCode::IdMismatch,
                    Some("new_version".to_owned()),
                    format!("new_version {id} 不等于目标版本 {}", target.id),
                )),
                None => issues.push(ImportIssue::new(
                    ErrorCode::IdMismatch,
                    Some("new_version".to_owned()),
                    format!("缺少 new_version（必须等于目标版本 {}）", target.id),
                )),
            }
        }
        PackageKind::AssessmentRequest => {
            if result.new_version.is_some() {
                issues.push(ImportIssue::new(
                    ErrorCode::IdMismatch,
                    Some("new_version".to_owned()),
                    "评估请求包不包含目标版本，结果不得提供 new_version",
                ));
            }
        }
    }
}

fn validate_annotation_refs(
    loaded: &LoadedPackage,
    result: &AgentResult,
    issues: &mut Vec<ImportIssue>,
) {
    let ids: BTreeSet<AnnotationId> = loaded.annotations.iter().map(Annotation::id).collect();
    for (index, change) in result.changes.iter().enumerate() {
        if !ids.contains(&change.annotation_id) {
            issues.push(ImportIssue::new(
                ErrorCode::UnknownId,
                Some(format!("changes[{index}].annotation_id")),
                format!("批注 {} 不在包中", change.annotation_id),
            ));
        }
    }
    for (index, item) in result.unresolved_items.iter().enumerate() {
        if !ids.contains(&item.annotation_id) {
            issues.push(ImportIssue::new(
                ErrorCode::UnknownId,
                Some(format!("unresolved_items[{index}].annotation_id")),
                format!("未解决事项引用的批注 {} 不在包中", item.annotation_id),
            ));
        }
    }
}

fn validate_package_specific(
    loaded: &LoadedPackage,
    result: &AgentResult,
    issues: &mut Vec<ImportIssue>,
) {
    match loaded.manifest.kind {
        PackageKind::Modification => validate_modification_target(loaded, result, issues),
        PackageKind::AssessmentRequest => validate_assessment_request_result(result, issues),
    }
}

/// 校验导入的 `changes[]` 是否映射到已确认修改计划中的 `modify` 任务。
///
/// - 修改计划必须存在且由人工确认（`approved_by` 为 Human）；未确认计划仅在 Session 显式授权
///   自动执行且全部任务批注均已授权时才允许；
/// - 每条变更必须引用计划中的任务；`skip` / `clarify` 任务不允许报告代码修改或实现状态变更。
fn validate_plan_tasks(
    loaded: &LoadedPackage,
    result: &AgentResult,
    options: &ImportOptions,
    issues: &mut Vec<ImportIssue>,
) {
    if loaded.manifest.kind != PackageKind::Modification {
        return;
    }
    let Some(plan) = loaded.plan.as_ref() else {
        issues.push(ImportIssue::new(
            ErrorCode::PlanMismatch,
            Some(PLAN_FILE.to_owned()),
            "修改代码包缺少修改计划",
        ));
        return;
    };
    if let Some(actor) = plan.approved_by()
        && !actor.is_human()
    {
        issues.push(ImportIssue::new(
            ErrorCode::PlanMismatch,
            Some("plan.approved_by".to_owned()),
            "修改计划必须由人工确认（approved_by 必须为 Human）",
        ));
        return;
    }
    if !plan.is_approved() {
        let authorized = !plan.tasks().is_empty()
            && plan.tasks().iter().all(|task| {
                options
                    .authorization
                    .allows_auto_execution(task.annotation_id)
            });
        if !authorized {
            issues.push(ImportIssue::new(
                ErrorCode::PlanMismatch,
                Some(PLAN_FILE.to_owned()),
                "修改计划尚未经人工确认（approved_by 为空），禁止在确认前导入并执行修改",
            ));
        }
    }
    let tasks: BTreeMap<AnnotationId, &PlanTask> = plan
        .tasks()
        .iter()
        .map(|task| (task.annotation_id, task))
        .collect();
    for (index, change) in result.changes.iter().enumerate() {
        let path = format!("changes[{index}]");
        match tasks.get(&change.annotation_id) {
            None => issues.push(ImportIssue::new(
                ErrorCode::PlanMismatch,
                Some(format!("{path}.annotation_id")),
                format!(
                    "变更引用的批注 {} 不在修改计划任务中",
                    change.annotation_id
                ),
            )),
            Some(task) => match task.action {
                PlanAction::Modify => {}
                PlanAction::Skip { .. } | PlanAction::Clarify => issues.push(ImportIssue::new(
                    ErrorCode::PlanMismatch,
                    Some(path),
                    format!(
                        "修改计划任务动作为 {}，不允许提交 changes 或推进实现状态（仅 modify 任务允许）",
                        task.action.as_str()
                    ),
                )),
            },
        }
    }
}

fn validate_assessment_request_result(result: &AgentResult, issues: &mut Vec<ImportIssue>) {
    if !result.modified_files.is_empty() {
        issues.push(ImportIssue::new(
            ErrorCode::TargetViolation,
            Some("modified_files".to_owned()),
            "评估请求包不允许修改代码，modified_files 必须为空",
        ));
    }
    if !result.deleted_files.is_empty() {
        issues.push(ImportIssue::new(
            ErrorCode::TargetViolation,
            Some("deleted_files".to_owned()),
            "评估请求包不允许删除文件，deleted_files 必须为空",
        ));
    }
    if !result.changes.is_empty() {
        issues.push(ImportIssue::new(
            ErrorCode::TargetViolation,
            Some("changes".to_owned()),
            "评估请求包不允许提交代码修改，changes 必须为空",
        ));
    }
}

fn validate_modification_target(
    loaded: &LoadedPackage,
    result: &AgentResult,
    issues: &mut Vec<ImportIssue>,
) {
    let Some(target) = loaded.manifest.target_version.as_ref() else {
        return;
    };
    let target_dir = resolve_working_directory(&loaded.directory, &target.working_directory);
    if !target_dir.is_dir() {
        issues.push(ImportIssue::new(
            ErrorCode::TargetViolation,
            Some("manifest.target_version.working_directory".to_owned()),
            format!("目标工作目录不存在或不是目录: {}", target_dir.display()),
        ));
        return;
    }
    let deleted: BTreeSet<&str> = result.deleted_files.iter().map(String::as_str).collect();
    check_deleted_files(&target_dir, &result.deleted_files, issues);
    let canonical_root = std::fs::canonicalize(&target_dir).ok();
    for (index, path) in result.modified_files.iter().enumerate() {
        check_modified_file(
            &target_dir,
            canonical_root.as_deref(),
            path,
            &deleted,
            index,
            issues,
        );
    }
    check_change_files(result, &deleted, issues);
}

fn check_deleted_files(target_dir: &Path, deleted_files: &[String], issues: &mut Vec<ImportIssue>) {
    for (index, path) in deleted_files.iter().enumerate() {
        let joined = target_dir.join(path);
        if std::fs::symlink_metadata(&joined).is_ok() {
            issues.push(ImportIssue::new(
                ErrorCode::ModifiedFilesMismatch,
                Some(format!("deleted_files[{index}]")),
                format!("列在 deleted_files 中的文件仍存在于目标目录: {path}"),
            ));
        }
    }
}

fn check_modified_file(
    target_dir: &Path,
    canonical_root: Option<&Path>,
    path: &str,
    deleted: &BTreeSet<&str>,
    index: usize,
    issues: &mut Vec<ImportIssue>,
) {
    let field = format!("modified_files[{index}]");
    if deleted.contains(path) {
        let joined = target_dir.join(path);
        if std::fs::symlink_metadata(&joined).is_ok() {
            issues.push(ImportIssue::new(
                ErrorCode::ModifiedFilesMismatch,
                Some(field),
                format!("文件列在 deleted_files 中但仍存在于目标目录: {path}"),
            ));
        }
        return;
    }
    let joined = target_dir.join(path);
    let metadata = match std::fs::symlink_metadata(&joined) {
        Ok(metadata) => metadata,
        Err(_) => {
            issues.push(ImportIssue::new(
                ErrorCode::ModifiedFilesMismatch,
                Some(field),
                format!("modified_files 中的文件不存在于目标目录: {path}"),
            ));
            return;
        }
    };
    if !metadata.file_type().is_file() {
        issues.push(ImportIssue::new(
            ErrorCode::ModifiedFilesMismatch,
            Some(field),
            format!("modified_files 中的路径不是普通文件: {path}"),
        ));
        return;
    }
    if let (Some(root), Ok(canonical)) = (canonical_root, std::fs::canonicalize(&joined))
        && !canonical.starts_with(root)
    {
        issues.push(ImportIssue::new(
            ErrorCode::UnsafePath,
            Some(field),
            format!("modified_files 中的文件经符号链接逃逸出目标目录: {path}"),
        ));
    }
}

fn check_change_files(
    result: &AgentResult,
    deleted: &BTreeSet<&str>,
    issues: &mut Vec<ImportIssue>,
) {
    let mut allowed: BTreeSet<&str> = result.modified_files.iter().map(String::as_str).collect();
    allowed.extend(deleted.iter().copied());
    for (index, change) in result.changes.iter().enumerate() {
        for (file_index, file) in change.files.iter().enumerate() {
            if !allowed.contains(file.as_str()) {
                issues.push(ImportIssue::new(
                    ErrorCode::ModifiedFilesMismatch,
                    Some(format!("changes[{index}].files[{file_index}]")),
                    format!("changes.files 中的 `{file}` 未列入 modified_files 或 deleted_files"),
                ));
            }
        }
    }
}

fn validate_assessments(
    loaded: &LoadedPackage,
    result: &AgentResult,
    source: &dyn SourceProvider,
    options: &ImportOptions,
    issues: &mut Vec<ImportIssue>,
) -> (Vec<AssessmentUpdate>, Vec<String>) {
    let by_id: BTreeMap<AnnotationId, &Annotation> = loaded
        .annotations
        .iter()
        .map(|item| (item.id(), item))
        .collect();
    let test_source = TestAwareSource::new(source, &result.tests);
    let mut updates = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, document) in result.assessments.iter().enumerate() {
        let path = format!("assessments[{index}]");
        match validate_one_assessment(document, &by_id, &test_source, options, &mut seen) {
            Ok((update, mut item_warnings)) => {
                warnings.append(&mut item_warnings);
                updates.push(update);
            }
            Err(issue) => issues.push(with_path_prefix(issue, &path)),
        }
    }
    if loaded.manifest.kind == PackageKind::AssessmentRequest && result.assessments.is_empty() {
        warnings.push("评估请求结果不包含任何 assessments".to_owned());
    }
    (updates, warnings)
}

fn validate_one_assessment(
    document: &AssessmentDocument,
    by_id: &BTreeMap<AnnotationId, &Annotation>,
    source: &dyn SourceProvider,
    options: &ImportOptions,
    seen: &mut BTreeSet<AnnotationId>,
) -> Result<(AssessmentUpdate, Vec<String>), ImportIssue> {
    let annotation_id = AnnotationId::parse(&document.comment_id).map_err(|_| {
        ImportIssue::new(
            ErrorCode::UnknownId,
            Some("comment_id".to_owned()),
            format!(
                "评估 comment_id `{}` 必须是包内批注的 UUID ID",
                document.comment_id
            ),
        )
    })?;
    let Some(annotation) = by_id.get(&annotation_id) else {
        return Err(ImportIssue::new(
            ErrorCode::UnknownId,
            Some("comment_id".to_owned()),
            format!("评估引用的批注 {annotation_id} 不在包中"),
        ));
    };
    if !seen.insert(annotation_id) {
        return Err(ImportIssue::new(
            ErrorCode::DuplicateId,
            Some("comment_id".to_owned()),
            format!("批注 {annotation_id} 在 assessments 中出现多次"),
        ));
    }
    if !document.assessment.assessor.is_agent() {
        return Err(ImportIssue::new(
            ErrorCode::AssessmentInvalid,
            Some("assessor".to_owned()),
            "AI 评估的 assessor 必须为 Agent 来源",
        ));
    }
    let auto_execute_authorized = options.authorization.allows_auto_execution(annotation.id());
    let report =
        validate_document_with_authorization(document, annotation, source, auto_execute_authorized);
    if !report.is_valid() {
        let details = report
            .errors
            .iter()
            .map(|item| format!("{}: {}", item.code.as_str(), item.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(ImportIssue::new(
            ErrorCode::AssessmentInvalid,
            Some("assessment".to_owned()),
            format!("评估校验失败 [{details}]"),
        ));
    }
    let warnings: Vec<String> = report
        .warnings
        .iter()
        .map(|item| {
            format!(
                "批注 {annotation_id} 评估警告 [{}]: {}",
                item.code.as_str(),
                item.message
            )
        })
        .collect();
    let update = AssessmentUpdate {
        annotation_id,
        assessment_id: document.assessment_id.clone(),
        assessment: document.assessment.clone(),
        planned_changes: document.planned_changes.clone(),
        inferences: document.inferences.clone(),
        relations: document.relations.clone(),
        warnings: warnings.clone(),
    };
    Ok((update, warnings))
}

fn with_path_prefix(mut issue: ImportIssue, prefix: &str) -> ImportIssue {
    issue.path = Some(match issue.path {
        Some(path) => format!("{prefix}.{path}"),
        None => prefix.to_owned(),
    });
    issue
}

struct TestAwareSource<'a> {
    inner: &'a dyn SourceProvider,
    records: Vec<AiTestRecord>,
}

impl<'a> TestAwareSource<'a> {
    fn new(inner: &'a dyn SourceProvider, tests: &[TestRecord]) -> Self {
        let records = tests
            .iter()
            .filter(|record| record.executed)
            .filter_map(|record| {
                let command = record.command.clone()?;
                let exit_code = record.exit_code?;
                Some(AiTestRecord {
                    command,
                    exit_code,
                    output_summary: record.output_summary.clone().unwrap_or_default(),
                })
            })
            .collect();
        Self { inner, records }
    }
}

impl SourceProvider for TestAwareSource<'_> {
    fn line_count(&self, version_id: &VersionId, path: &str) -> Option<usize> {
        self.inner.line_count(version_id, path)
    }

    fn read_lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>> {
        self.inner.read_lines(version_id, path)
    }

    fn test_records(&self) -> &[AiTestRecord] {
        &self.records
    }
}

fn read_text(path: &Path) -> Result<String, BridgeError> {
    std::fs::read_to_string(path).map_err(|error| BridgeError::io(path, error))
}

fn resolve_working_directory(package_dir: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        package_dir.join(path)
    }
}

fn parse_manifest(text: &str) -> Result<ReviewPackageManifest, BridgeError> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(MANIFEST_FILE.to_owned()),
            format!("manifest.json 不是合法 JSON: {error}"),
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(MANIFEST_FILE.to_owned()),
            "manifest.json 顶层必须是 JSON 对象",
        )
    })?;
    match object.get("schema").and_then(Value::as_str) {
        None => {
            return Err(reject_one(
                ErrorCode::SchemaInvalid,
                Some("manifest.schema".to_owned()),
                "manifest 缺少必填字段 `schema`",
            ));
        }
        Some(found) if found != REVIEW_PACKAGE_SCHEMA => {
            return Err(reject_one(
                ErrorCode::SchemaUnsupported,
                Some("manifest.schema".to_owned()),
                format!("不支持的 Review Package schema `{found}`，期望 `{REVIEW_PACKAGE_SCHEMA}`"),
            ));
        }
        Some(_) => {}
    }
    let manifest: ReviewPackageManifest = serde_json::from_value(value).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(MANIFEST_FILE.to_owned()),
            format!("manifest.json 字段校验失败: {error}"),
        )
    })?;
    let issues = validate_manifest(&manifest);
    if !issues.is_empty() {
        return Err(BridgeError::Rejected(issues));
    }
    Ok(manifest)
}

fn validate_manifest(manifest: &ReviewPackageManifest) -> Vec<ImportIssue> {
    let mut issues = Vec::new();
    if !is_safe_package_id(&manifest.package_id) {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some("manifest.package_id".to_owned()),
            format!("package_id 不是安全 slug: {}", manifest.package_id),
        ));
    }
    let path = manifest.constraints.expected_result_path.as_str();
    if !rw_ai_review::is_safe_relative_path(path) || !path.starts_with("results/") {
        issues.push(ImportIssue::new(
            ErrorCode::UnsafePath,
            Some("manifest.constraints.expected_result_path".to_owned()),
            format!("expected_result_path 必须是 results/ 下的安全相对路径: {path}"),
        ));
    }
    if !manifest.constraints.forbid_original_modification
        || !manifest.constraints.forbid_resolved_or_approval
        || !manifest.constraints.forbid_fabricated_tests
    {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some("manifest.constraints".to_owned()),
            "协议约束 forbid_original_modification / forbid_resolved_or_approval / forbid_fabricated_tests 必须为 true",
        ));
    }
    match manifest.kind {
        PackageKind::Modification => validate_modification_manifest(manifest, &mut issues),
        PackageKind::AssessmentRequest => {
            if manifest.target_version.is_some() {
                issues.push(ImportIssue::new(
                    ErrorCode::SchemaInvalid,
                    Some("manifest.target_version".to_owned()),
                    "评估请求包不得包含 target_version",
                ));
            }
        }
    }
    issues
}

fn validate_modification_manifest(manifest: &ReviewPackageManifest, issues: &mut Vec<ImportIssue>) {
    if !manifest.constraints.only_target_version_modifiable {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some("manifest.constraints.only_target_version_modifiable".to_owned()),
            "修改代码包必须约束 only_target_version_modifiable = true",
        ));
    }
    let Some(target) = manifest.target_version.as_ref() else {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some("manifest.target_version".to_owned()),
            "修改代码包缺少 target_version",
        ));
        return;
    };
    if target.id == manifest.source_version.id {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some("manifest.target_version.id".to_owned()),
            "target_version 不得等于 source_version",
        ));
    }
    if target.working_directory.trim().is_empty() {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some("manifest.target_version.working_directory".to_owned()),
            "target_version.working_directory 不能为空",
        ));
    }
}

fn parse_annotations_document(
    text: &str,
    manifest: &ReviewPackageManifest,
) -> Result<Vec<Annotation>, BridgeError> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(ANNOTATIONS_FILE.to_owned()),
            format!("annotations.json 不是合法 JSON: {error}"),
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(ANNOTATIONS_FILE.to_owned()),
            "annotations.json 顶层必须是 JSON 对象",
        )
    })?;
    match object.get("schema").and_then(Value::as_str) {
        None => {
            return Err(reject_one(
                ErrorCode::SchemaInvalid,
                Some("annotations.schema".to_owned()),
                "annotations.json 缺少必填字段 `schema`",
            ));
        }
        Some(found) if found != ANNOTATIONS_SCHEMA => {
            return Err(reject_one(
                ErrorCode::SchemaUnsupported,
                Some("annotations.schema".to_owned()),
                format!("不支持的 annotations schema `{found}`，期望 `{ANNOTATIONS_SCHEMA}`"),
            ));
        }
        Some(_) => {}
    }
    let document: AnnotationsDocument = serde_json::from_value(value).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(ANNOTATIONS_FILE.to_owned()),
            format!("annotations.json 字段校验失败: {error}"),
        )
    })?;
    let mut issues = Vec::new();
    if document.package_id != manifest.package_id {
        issues.push(ImportIssue::new(
            ErrorCode::IdMismatch,
            Some("annotations.package_id".to_owned()),
            format!(
                "annotations.json package_id `{}` 与 manifest `{}` 不一致",
                document.package_id, manifest.package_id
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, annotation) in document.annotations.iter().enumerate() {
        if annotation.session_id() != manifest.session.id {
            issues.push(ImportIssue::new(
                ErrorCode::IdMismatch,
                Some(format!("annotations[{index}].session_id")),
                format!("批注 {} 不属于本会话", annotation.id()),
            ));
        }
        if !seen.insert(annotation.id()) {
            issues.push(ImportIssue::new(
                ErrorCode::DuplicateId,
                Some(format!("annotations[{index}].id")),
                format!("批注 ID {} 重复", annotation.id()),
            ));
        }
    }
    if !issues.is_empty() {
        return Err(BridgeError::Rejected(issues));
    }
    Ok(document.annotations)
}

fn load_plan(
    package_dir: &Path,
    manifest: &ReviewPackageManifest,
) -> Result<Option<ModificationPlan>, BridgeError> {
    let plan_path = package_dir.join(PLAN_FILE);
    let exists = plan_path.is_file();
    if !exists {
        return match manifest.kind {
            PackageKind::Modification => Err(reject_one(
                ErrorCode::PlanMismatch,
                Some(PLAN_FILE.to_owned()),
                "修改代码包缺少 plan.json",
            )),
            PackageKind::AssessmentRequest => Ok(None),
        };
    }
    if manifest.kind == PackageKind::AssessmentRequest {
        return Err(reject_one(
            ErrorCode::PlanMismatch,
            Some(PLAN_FILE.to_owned()),
            "评估请求包不得包含 plan.json",
        ));
    }
    let text = read_text(&plan_path)?;
    let plan: ModificationPlan = serde_json::from_str(&text).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(PLAN_FILE.to_owned()),
            format!("plan.json 解析失败: {error}"),
        )
    })?;
    let target_id = manifest.target_version.as_ref().map(|target| target.id);
    if plan.source_version() != manifest.source_version.id
        || Some(plan.target_version()) != target_id
    {
        return Err(reject_one(
            ErrorCode::PlanMismatch,
            Some(PLAN_FILE.to_owned()),
            "plan.json 的 source_version / target_version 与 manifest 不一致",
        ));
    }
    Ok(Some(plan))
}
