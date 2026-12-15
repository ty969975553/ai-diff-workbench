//! Agent Result 文档（`rw.agent-result/v1`）的线协议类型、严格解析与测试记录规范化。

use std::collections::BTreeSet;

use rw_ai_review::{AssessmentDocument, parse_assessment_document};
use rw_core::{AnnotationId, SessionId, Timestamp, VersionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical::{idempotency_key, result_hash_from_json};
use crate::error::{BridgeError, ErrorCode, ImportIssue, reject_one};
use crate::schema::{AGENT_RESULT_SCHEMA, RESULT_RELATIVE_PATH};

/// 顶层 / 批注变更中禁止 Agent 出现的状态字段（Agent 永远不能写入人工状态）。
const FORBIDDEN_STATE_KEYS: &[&str] = &[
    "human_decision",
    "human_decisions",
    "review_approval",
    "approval",
    "approved",
    "resolved",
    "implementation_status",
    "decisions",
    "resolutions",
];

/// `changes[].status` 中明确禁止的取值（Agent 不能 Resolve / Approve / Verify）。
const FORBIDDEN_CHANGE_STATUSES: &[&str] = &["resolved", "approved", "verified", "closed", "done"];

/// Agent 对单条批注的处理状态（`changes[].status`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    /// 已按任务修改代码。
    Modified,
    /// 按计划跳过，未修改代码。
    Skipped,
    /// 修改失败。
    Failed,
    /// 需要人工澄清，未修改代码。
    NeedsClarification,
}

impl ChangeStatus {
    /// 稳定的小写标识（与协议 JSON 取值一致）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Modified => "modified",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::NeedsClarification => "needs_clarification",
        }
    }
}

/// Agent 自述信息（只作记录，不参与任何状态判断）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentInfo {
    /// Agent 名称。
    pub name: String,
    /// 可选的运行实例标识。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

impl AgentInfo {
    /// 转换为领域 [`rw_core::Actor`]。
    pub fn to_actor(&self) -> rw_core::Actor {
        rw_core::Actor::agent(self.name.clone(), self.run_id.clone())
    }
}

/// 一条批注处理结果（`changes[]` 项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChange {
    /// 对应包内批注 ID。
    pub annotation_id: AnnotationId,
    /// 处理状态。
    pub status: ChangeStatus,
    /// 实际修改说明或未修改原因。
    pub description: String,
    /// 该批注涉及的已修改文件（安全相对路径）。
    #[serde(default)]
    pub files: Vec<String>,
}

/// 未解决事项（`unresolved_items[]` 项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnresolvedItem {
    /// 对应包内批注 ID。
    pub annotation_id: AnnotationId,
    /// 未解决原因。
    pub reason: String,
}

/// 测试记录状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestStatus {
    /// 已执行且退出码为 0。
    Passed,
    /// 已执行且退出码非 0。
    Failed,
    /// 缺少 `command` 或 `exit_code`，记为未执行并标记。
    NotExecuted,
}

impl TestStatus {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NotExecuted => "not_executed",
        }
    }
}

/// 规范化后的测试记录（导入计划的 `test_records`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRecord {
    /// 实际执行的命令（未执行时为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// 进程退出码（未执行时为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// 输出摘要。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_summary: Option<String>,
    /// 记录状态（`passed` / `failed` / `not_executed`）。
    pub status: TestStatus,
    /// 是否实际执行（`status != not_executed`）。
    pub executed: bool,
    /// 可选执行时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executed_at: Option<Timestamp>,
    /// 是否因缺少字段或信息不完整而被标记。
    #[serde(default)]
    pub flagged: bool,
}

/// 解析后的 Agent Result 文档。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentResult {
    /// 包 ID。
    pub package_id: String,
    /// 会话 ID。
    pub session_id: SessionId,
    /// 源版本 ID。
    pub source_version: VersionId,
    /// 新版本 ID（修改代码包必须等于目标版本 ID；评估请求包为 `None`）。
    pub new_version: Option<VersionId>,
    /// Agent 自述信息。
    pub agent: Option<AgentInfo>,
    /// 批注处理结果。
    pub changes: Vec<AgentChange>,
    /// 修改或删除的文件相对路径。
    pub modified_files: Vec<String>,
    /// 被删除的文件相对路径。
    pub deleted_files: Vec<String>,
    /// 规范化后的测试记录。
    pub tests: Vec<TestRecord>,
    /// 未解决事项。
    pub unresolved_items: Vec<UnresolvedItem>,
    /// 严格解析后的评估文档（`rw.assessment/0.1`；导入时还会结合包批注与代码来源校验）。
    pub assessments: Vec<AssessmentDocument>,
    /// 其他说明。
    pub notes: Option<String>,
    /// 解析阶段的提示（未执行测试、缺少测试记录等）。
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgentResult {
    schema: String,
    package_id: String,
    session_id: SessionId,
    source_version: VersionId,
    #[serde(default)]
    new_version: Option<VersionId>,
    #[serde(default)]
    agent: Option<AgentInfo>,
    #[serde(default)]
    changes: Vec<RawChange>,
    #[serde(default)]
    modified_files: Vec<String>,
    #[serde(default)]
    deleted_files: Vec<String>,
    #[serde(default)]
    tests: Vec<RawTestRecord>,
    #[serde(default)]
    unresolved_items: Vec<RawUnresolvedItem>,
    #[serde(default)]
    assessments: Vec<Value>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChange {
    annotation_id: AnnotationId,
    status: String,
    description: String,
    #[serde(default)]
    files: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUnresolvedItem {
    annotation_id: AnnotationId,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTestRecord {
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    output_summary: Option<String>,
    #[serde(default)]
    executed_at: Option<Timestamp>,
}

/// 严格解析 `rw.agent-result/v1` 文档（不检查包引用与目标目录，这部分在导入时完成）。
pub fn parse_agent_result(json: &str) -> Result<AgentResult, BridgeError> {
    let value: Value = serde_json::from_str(json).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(RESULT_RELATIVE_PATH.to_owned()),
            format!("Agent Result 不是合法 JSON: {error}"),
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(RESULT_RELATIVE_PATH.to_owned()),
            "Agent Result 顶层必须是 JSON 对象",
        )
    })?;
    let mut issues = Vec::new();
    collect_forbidden_keys(object, "result", &mut issues);
    if let Some(Value::Array(changes)) = object.get("changes") {
        for (index, item) in changes.iter().enumerate() {
            if let Some(change) = item.as_object() {
                collect_forbidden_keys(change, &format!("changes[{index}]"), &mut issues);
            }
        }
    }
    if !issues.is_empty() {
        return Err(BridgeError::Rejected(issues));
    }
    check_result_schema(object)?;
    let raw: RawAgentResult = serde_json::from_value(value).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some(RESULT_RELATIVE_PATH.to_owned()),
            format!("Agent Result 字段校验失败: {error}"),
        )
    })?;
    convert_raw(raw)
}

fn check_result_schema(object: &serde_json::Map<String, Value>) -> Result<(), BridgeError> {
    match object.get("schema").and_then(Value::as_str) {
        None => Err(reject_one(
            ErrorCode::SchemaInvalid,
            Some("schema".to_owned()),
            "缺少必填字段 `schema`（字符串）",
        )),
        Some(found) if found != AGENT_RESULT_SCHEMA => Err(reject_one(
            ErrorCode::SchemaUnsupported,
            Some("schema".to_owned()),
            format!("不支持的 Agent Result schema `{found}`，期望 `{AGENT_RESULT_SCHEMA}`"),
        )),
        Some(_) => Ok(()),
    }
}

fn collect_forbidden_keys(
    object: &serde_json::Map<String, Value>,
    prefix: &str,
    issues: &mut Vec<ImportIssue>,
) {
    for key in FORBIDDEN_STATE_KEYS {
        if object.contains_key(*key) {
            issues.push(ImportIssue::new(
                ErrorCode::ForbiddenStateChange,
                Some(format!("{prefix}.{key}")),
                format!("Agent 结果禁止携带人工状态字段 `{key}`"),
            ));
        }
    }
}

fn convert_raw(raw: RawAgentResult) -> Result<AgentResult, BridgeError> {
    if raw.schema != AGENT_RESULT_SCHEMA {
        return Err(reject_one(
            ErrorCode::SchemaUnsupported,
            Some("schema".to_owned()),
            format!(
                "不支持的 Agent Result schema `{}`，期望 `{AGENT_RESULT_SCHEMA}`",
                raw.schema
            ),
        ));
    }
    let mut issues = Vec::new();
    let changes = convert_changes(&raw.changes, &mut issues);
    let unresolved_items = convert_unresolved(&raw.unresolved_items, &mut issues);
    let mut paths_issues = Vec::new();
    validate_path_list(&raw.modified_files, "modified_files", &mut paths_issues);
    validate_path_list(&raw.deleted_files, "deleted_files", &mut paths_issues);
    issues.extend(paths_issues);
    let (tests, test_warnings, test_issues) = convert_tests(&raw.tests);
    issues.extend(test_issues);
    let assessments = parse_assessments(&raw.assessments, &mut issues);
    if !issues.is_empty() {
        return Err(BridgeError::Rejected(issues));
    }
    Ok(AgentResult {
        package_id: raw.package_id,
        session_id: raw.session_id,
        source_version: raw.source_version,
        new_version: raw.new_version,
        agent: raw.agent,
        changes,
        modified_files: raw.modified_files,
        deleted_files: raw.deleted_files,
        tests,
        unresolved_items,
        assessments,
        notes: raw.notes,
        warnings: test_warnings,
    })
}

fn convert_changes(raw: &[RawChange], issues: &mut Vec<ImportIssue>) -> Vec<AgentChange> {
    let mut seen = BTreeSet::new();
    let mut changes = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let path = format!("changes[{index}]");
        let status = match parse_change_status(&item.status, &path, issues) {
            Some(status) => status,
            None => continue,
        };
        if !seen.insert(item.annotation_id) {
            issues.push(ImportIssue::new(
                ErrorCode::DuplicateId,
                Some(format!("{path}.annotation_id")),
                format!("批注 {} 在 changes 中出现多次", item.annotation_id),
            ));
        }
        for (file_index, file) in item.files.iter().enumerate() {
            if !rw_ai_review::is_safe_relative_path(file) {
                issues.push(ImportIssue::new(
                    ErrorCode::UnsafePath,
                    Some(format!("{path}.files[{file_index}]")),
                    format!("变更文件路径不安全: {file}"),
                ));
            }
        }
        changes.push(AgentChange {
            annotation_id: item.annotation_id,
            status,
            description: item.description.clone(),
            files: item.files.clone(),
        });
    }
    changes
}

fn parse_change_status(
    text: &str,
    path: &str,
    issues: &mut Vec<ImportIssue>,
) -> Option<ChangeStatus> {
    let normalized = text.trim();
    match normalized {
        "modified" => Some(ChangeStatus::Modified),
        "skipped" => Some(ChangeStatus::Skipped),
        "failed" => Some(ChangeStatus::Failed),
        "needs_clarification" => Some(ChangeStatus::NeedsClarification),
        other if FORBIDDEN_CHANGE_STATUSES.contains(&other) => {
            issues.push(ImportIssue::new(
                ErrorCode::ForbiddenStateChange,
                Some(format!("{path}.status")),
                format!("Agent 不得把批注状态设置为 `{other}`（只有人工可以 Resolve / Approve）"),
            ));
            None
        }
        other => {
            issues.push(ImportIssue::new(
                ErrorCode::SchemaInvalid,
                Some(format!("{path}.status")),
                format!(
                    "非法的批注处理状态 `{other}`；只允许 modified / skipped / failed / needs_clarification"
                ),
            ));
            None
        }
    }
}

fn convert_unresolved(
    raw: &[RawUnresolvedItem],
    issues: &mut Vec<ImportIssue>,
) -> Vec<UnresolvedItem> {
    let mut seen = BTreeSet::new();
    for (index, item) in raw.iter().enumerate() {
        if !seen.insert(item.annotation_id) {
            issues.push(ImportIssue::new(
                ErrorCode::DuplicateId,
                Some(format!("unresolved_items[{index}].annotation_id")),
                format!("批注 {} 在 unresolved_items 中出现多次", item.annotation_id),
            ));
        }
    }
    raw.iter()
        .map(|item| UnresolvedItem {
            annotation_id: item.annotation_id,
            reason: item.reason.clone(),
        })
        .collect()
}

fn validate_path_list(paths: &[String], field: &str, issues: &mut Vec<ImportIssue>) {
    for (index, path) in paths.iter().enumerate() {
        if !rw_ai_review::is_safe_relative_path(path) {
            issues.push(ImportIssue::new(
                ErrorCode::UnsafePath,
                Some(format!("{field}[{index}]")),
                format!("路径不安全（必须为 / 分隔的安全相对路径）: {path}"),
            ));
        }
    }
}

fn convert_tests(raws: &[RawTestRecord]) -> (Vec<TestRecord>, Vec<String>, Vec<ImportIssue>) {
    let mut records = Vec::with_capacity(raws.len());
    let mut warnings = Vec::new();
    let mut issues = Vec::new();
    for (index, raw) in raws.iter().enumerate() {
        let record = convert_test(index, raw, &mut warnings, &mut issues);
        if let Some(record) = record {
            records.push(record);
        }
    }
    if raws.is_empty() {
        warnings.push("tests 为空：未报告任何实际执行的测试".to_owned());
    }
    (records, warnings, issues)
}

fn convert_test(
    index: usize,
    raw: &RawTestRecord,
    warnings: &mut Vec<String>,
    issues: &mut Vec<ImportIssue>,
) -> Option<TestRecord> {
    let command = clean_optional(raw.command.as_deref());
    let output_summary = clean_optional(raw.output_summary.as_deref());
    let status_text = raw
        .status
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(text) = status_text
        && !matches!(text, "passed" | "failed")
    {
        issues.push(ImportIssue::new(
            ErrorCode::SchemaInvalid,
            Some(format!("tests[{index}].status")),
            format!("非法的测试状态 `{text}`；只允许 passed / failed"),
        ));
        return None;
    }
    let has_command = command.is_some();
    let has_exit = raw.exit_code.is_some();
    if has_command && has_exit {
        return convert_executed_test(
            index,
            raw,
            &command,
            &output_summary,
            status_text,
            warnings,
            issues,
        );
    }
    let missing = missing_test_fields(has_command, has_exit);
    warnings.push(format!(
        "tests[{index}] 缺少 {}，已记为未执行（not_executed）并标记",
        missing.join(" + ")
    ));
    Some(TestRecord {
        command,
        exit_code: None,
        output_summary,
        status: TestStatus::NotExecuted,
        executed: false,
        executed_at: raw.executed_at,
        flagged: true,
    })
}

fn convert_executed_test(
    index: usize,
    raw: &RawTestRecord,
    command: &Option<String>,
    output_summary: &Option<String>,
    status_text: Option<&str>,
    warnings: &mut Vec<String>,
    issues: &mut Vec<ImportIssue>,
) -> Option<TestRecord> {
    let code = raw.exit_code?;
    let derived = if code == 0 {
        TestStatus::Passed
    } else {
        TestStatus::Failed
    };
    if let Some(text) = status_text
        && text != derived.as_str()
    {
        issues.push(ImportIssue::new(
            ErrorCode::TestInvalid,
            Some(format!("tests[{index}].status")),
            format!("测试 status=`{text}` 与 exit_code={code} 矛盾（exit_code 为 0 才是 passed）"),
        ));
        return None;
    }
    let mut flagged = false;
    if output_summary.is_none() {
        flagged = true;
        warnings.push(format!(
            "tests[{index}] 缺少 output_summary，已标记（请人工确认测试输出）"
        ));
    }
    Some(TestRecord {
        command: command.clone(),
        exit_code: Some(code),
        output_summary: output_summary.clone(),
        status: derived,
        executed: true,
        executed_at: raw.executed_at,
        flagged,
    })
}

fn missing_test_fields(has_command: bool, has_exit: bool) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !has_command {
        missing.push("command");
    }
    if !has_exit {
        missing.push("exit_code");
    }
    missing
}

fn clean_optional(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_assessments(raw: &[Value], issues: &mut Vec<ImportIssue>) -> Vec<AssessmentDocument> {
    let mut documents = Vec::with_capacity(raw.len());
    let mut seen = BTreeSet::new();
    for (index, value) in raw.iter().enumerate() {
        let path = format!("assessments[{index}]");
        let text = match serde_json::to_string(value) {
            Ok(text) => text,
            Err(error) => {
                issues.push(ImportIssue::new(
                    ErrorCode::AssessmentInvalid,
                    Some(path),
                    format!("评估文档无法序列化: {error}"),
                ));
                continue;
            }
        };
        match parse_assessment_document(&text) {
            Ok(document) => {
                if !seen.insert(document.comment_id.clone()) {
                    issues.push(ImportIssue::new(
                        ErrorCode::DuplicateId,
                        Some(format!("{path}.comment_id")),
                        format!(
                            "同一批注 `{}` 在 assessments 中出现多次",
                            document.comment_id
                        ),
                    ));
                }
                documents.push(document);
            }
            Err(error) => issues.push(ImportIssue::new(
                ErrorCode::AssessmentInvalid,
                Some(path),
                format!("评估文档严格解析失败: {error}"),
            )),
        }
    }
    documents
}

/// 暴露给其他模块的规范化哈希辅助：返回 `(result_hash, idempotency_key)`。
pub(crate) fn compute_result_hash(
    package_id: &str,
    result_json: &str,
) -> Result<(String, String), BridgeError> {
    let hash = result_hash_from_json(result_json)?;
    let key = idempotency_key(package_id, &hash);
    Ok((hash, key))
}
