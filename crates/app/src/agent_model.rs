//! Agent 文件协议（Review Package 导出 / Agent Result 导入）的 GPUI 无关视图模型（spec 8.2、9）。
//!
//! - 导出对话框状态（[`ExportDialogState`] / [`ExportPhase`]）与修改计划任务视图；
//! - 导入结果摘要（[`ImportSummary`]）：新版本轮次、实现状态更新、AI 评估、测试记录
//!   （含被标记的未执行测试）、警告、重复导入说明与错误对话框；
//! - 测试仅覆盖不依赖 GPUI / 服务层的映射与格式化逻辑。

use std::collections::BTreeMap;
use std::path::PathBuf;

use rw_service::{
    Actor, AgentImportOutcome, AgentTestRecord, AnnotationId, AssessmentVerdict, ChangeStatus,
    ImplementationStatus, ImportPlan, PackageKind, PlanAction, StoredPlan, VersionId,
};

/// 导出 Review 包的类型标签。
pub(crate) fn export_kind_label(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Modification => "修改任务",
        PackageKind::AssessmentRequest => "评估请求",
    }
}

/// 导出 Review 包类型的说明。
pub(crate) fn export_kind_description(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Modification => {
            "让外部 Agent 按批注与已确认的修改计划修改代码；会自动创建下一轮占位目标版本并以其物化目录作为可写目录。"
        }
        PackageKind::AssessmentRequest => {
            "只请求外部 Agent 对批注给出 rw.assessment/0.1 技术评估，不修改代码、不创建目标版本。"
        }
    }
}

/// 导出对话框的阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportPhase {
    /// 选择包类型与源版本。
    Config,
    /// 后台创建占位目标版本 / 生成修改计划。
    PreparingPlan,
    /// 展示修改计划，等待人工确认。
    ConfirmPlan,
    /// 后台确认计划并导出 Review Package。
    Exporting,
    /// 导出完成（展示包目录、Prompt、复制 / 打开目录按钮）。
    Done,
}

/// 修改计划中的一条任务视图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportPlanTaskView {
    /// 批注短标识。
    pub(crate) annotation: String,
    /// 动作标签（修改 / 跳过 / 澄清）。
    pub(crate) action_label: &'static str,
    /// 任务说明。
    pub(crate) description: String,
}

/// 修改计划确认视图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportPlanView {
    /// 源版本。
    pub(crate) source_version: VersionId,
    /// 源版本标签。
    pub(crate) source_label: String,
    /// 目标占位版本。
    pub(crate) target_version: VersionId,
    /// 目标占位版本标签。
    pub(crate) target_label: String,
    /// 已保存计划的数据库行号。
    pub(crate) plan_id: i64,
    /// 计划任务列表。
    pub(crate) tasks: Vec<ExportPlanTaskView>,
}

/// 导出完成信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportDone {
    /// 包标识。
    pub(crate) package_id: String,
    /// 包目录。
    pub(crate) directory: PathBuf,
    /// Copy Prompt 文本（与 prompt.md 相同）。
    pub(crate) prompt: String,
    /// Prompt 行数。
    pub(crate) prompt_line_count: usize,
    /// 包类型。
    pub(crate) kind: PackageKind,
    /// 源版本标签。
    pub(crate) source_label: String,
    /// 目标占位版本标签（修改任务包才有）。
    pub(crate) target_label: Option<String>,
}

/// 导出 Review 包对话框状态。
#[derive(Clone)]
pub(crate) struct ExportDialogState {
    /// 包类型。
    pub(crate) kind: PackageKind,
    /// 源版本。
    pub(crate) source_version: Option<VersionId>,
    /// 当前阶段。
    pub(crate) phase: ExportPhase,
    /// 修改计划确认视图。
    pub(crate) plan_view: Option<ExportPlanView>,
    /// 导出完成信息。
    pub(crate) done: Option<ExportDone>,
    /// 已自动创建的下一轮占位版本（修改任务包；重试时复用）。
    pub(crate) target_placeholder: Option<(VersionId, String)>,
    /// 最近一次错误说明。
    pub(crate) error: Option<String>,
    /// 是否已复制 Prompt 到剪贴板。
    pub(crate) copied: bool,
}

impl ExportDialogState {
    /// 打开导出对话框（默认修改任务包）。
    pub(crate) fn new(source_version: Option<VersionId>) -> Self {
        Self {
            kind: PackageKind::Modification,
            source_version,
            phase: ExportPhase::Config,
            plan_view: None,
            done: None,
            target_placeholder: None,
            error: None,
            copied: false,
        }
    }

    /// 当前阶段的主操作按钮文本（`None` 表示无主操作，例如后台处理中）。
    pub(crate) fn primary_label(&self) -> Option<&'static str> {
        match self.phase {
            ExportPhase::Config => Some(match self.kind {
                PackageKind::Modification => "下一步：生成修改计划",
                PackageKind::AssessmentRequest => "导出评估请求包",
            }),
            ExportPhase::ConfirmPlan => Some("确认修改计划并导出"),
            ExportPhase::PreparingPlan | ExportPhase::Exporting | ExportPhase::Done => None,
        }
    }

    /// 选择源版本：切换源版本会重置占位目标与计划（避免复用旧版本的占位版本）。
    pub(crate) fn select_source(&mut self, version_id: VersionId) {
        if self.source_version != Some(version_id) {
            self.source_version = Some(version_id);
            self.target_placeholder = None;
            self.plan_view = None;
            self.done = None;
            self.phase = ExportPhase::Config;
            self.error = None;
            self.copied = false;
        }
    }

    /// 切换包类型：重置临时阶段与错误，但保留已创建的占位目标（修改任务重试时复用）。
    pub(crate) fn select_kind(&mut self, kind: PackageKind) {
        self.kind = kind;
        self.plan_view = None;
        self.done = None;
        self.phase = ExportPhase::Config;
        self.error = None;
        self.copied = false;
    }
}

/// 配置阶段的说明文本（Modification 说明会自动创建下一轮占位版本）。
pub(crate) fn export_explanation_lines(
    kind: PackageKind,
    source_label: &str,
    placeholder_label: Option<&str>,
) -> Vec<String> {
    match kind {
        PackageKind::Modification => {
            let mut lines = Vec::new();
            match placeholder_label {
                Some(label) => lines.push(format!(
                    "已为源版本 {source_label} 创建占位目标版本「版本 {label}」，其物化目录将作为 Agent 可写目录。"
                )),
                None => lines.push(format!(
                    "确认下一步后会自动为源版本 {source_label} 创建下一轮占位目标版本（例如 A → A2），并以其物化目录作为 Agent 可写目录。"
                )),
            }
            lines.push(
                "导出前会先生成修改计划（plan.json）；必须由人工确认后才能导出 Review Package。"
                    .to_string(),
            );
            lines.push(
                "导出包包含 manifest.json、annotations.json、plan.json、context/ 与 prompt.md；外部 Agent 只修改目标版本目录并输出 results/agent-result.json。"
                    .to_string(),
            );
            lines
        }
        PackageKind::AssessmentRequest => vec![
            "评估请求包只包含批注上下文与 AI 评估 Prompt，不修改代码、不创建目标版本。".to_string(),
            "外部 Agent 返回的 rw.assessment/0.1 文档可通过「导入 AI 评估」或「导入 Agent 结果」导入。"
                .to_string(),
        ],
    }
}

/// 由已保存的修改计划构造确认视图。
pub(crate) fn build_plan_view(
    stored: &StoredPlan,
    source_version: VersionId,
    source_label: &str,
    target_version: VersionId,
    target_label: &str,
) -> ExportPlanView {
    let tasks = stored
        .plan
        .tasks()
        .iter()
        .map(|task| ExportPlanTaskView {
            annotation: annotation_short(task.annotation_id),
            action_label: plan_action_label(&task.action),
            description: task.description.clone(),
        })
        .collect();
    ExportPlanView {
        source_version,
        source_label: source_label.to_string(),
        target_version,
        target_label: target_label.to_string(),
        plan_id: stored.id,
        tasks,
    }
}

/// 计划动作的中文标签。
pub(crate) fn plan_action_label(action: &PlanAction) -> &'static str {
    match action {
        PlanAction::Modify => "修改",
        PlanAction::Skip { .. } => "跳过",
        PlanAction::Clarify => "澄清",
    }
}

/// 批注标识的 8 字符短前缀。
pub(crate) fn annotation_short(id: AnnotationId) -> String {
    let full = id.to_string();
    let short: String = full.chars().take(8).collect();
    if full.chars().count() > 8 {
        format!("{short}…")
    } else {
        short
    }
}

/// Prompt 行数。
pub(crate) fn prompt_line_count(prompt: &str) -> usize {
    prompt.lines().count().max(1)
}

/// 单条测试记录的展示视图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportTestRecordView {
    /// 状态标签（通过 / 失败 / 未执行（已标记）…）。
    pub(crate) status_label: String,
    /// 是否被标记（未执行、缺少字段或信息不完整）。
    pub(crate) flagged: bool,
    /// 执行命令（缺失时为占位说明）。
    pub(crate) command: String,
    /// 退出码、输出摘要与标记说明。
    pub(crate) detail: String,
}

/// Agent Result 导入摘要（界面展示与单元测试使用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportSummary {
    /// 是否为重复导入。
    pub(crate) duplicate: bool,
    /// 重复导入说明。
    pub(crate) duplicate_notice: Option<String>,
    /// 包标识。
    pub(crate) package_id: String,
    /// 结果哈希短前缀。
    pub(crate) result_hash_short: String,
    /// Agent 来源显示名。
    pub(crate) agent_label: Option<String>,
    /// 新版本轮次说明（`None` 表示未生成新版本）。
    pub(crate) version_round: Option<String>,
    /// 新版本涉及的修改 / 删除文件。
    pub(crate) changed_files: Vec<String>,
    /// 实现状态更新行。
    pub(crate) implementation_updates: Vec<String>,
    /// AI 评估行。
    pub(crate) assessments: Vec<String>,
    /// 测试记录。
    pub(crate) test_records: Vec<ImportTestRecordView>,
    /// 警告列表。
    pub(crate) warnings: Vec<String>,
    /// 未解决事项行。
    pub(crate) unresolved_items: Vec<String>,
}

/// 导入结果对话框（成功摘要或错误）。
#[derive(Clone)]
pub(crate) struct ImportResultDialog {
    /// 对话框标题。
    pub(crate) title: String,
    /// 错误说明（`Some` 时只显示错误）。
    pub(crate) error: Option<String>,
    /// 成功摘要。
    pub(crate) summary: Option<ImportSummary>,
}

impl ImportResultDialog {
    /// 由导入结果构造成功摘要对话框。
    pub(crate) fn success(
        outcome: &AgentImportOutcome,
        version_labels: &BTreeMap<VersionId, String>,
    ) -> Self {
        Self {
            title: "Agent Result 导入结果".to_string(),
            error: None,
            summary: Some(build_import_summary(outcome, version_labels)),
        }
    }

    /// 构造导入失败对话框。
    pub(crate) fn failure(path: &std::path::Path, message: &str) -> Self {
        Self {
            title: "导入 Agent 结果失败".to_string(),
            error: Some(format!("{}：{message}", path.display())),
            summary: None,
        }
    }
}

/// 构造 Agent Result 导入摘要。
pub(crate) fn build_import_summary(
    outcome: &AgentImportOutcome,
    version_labels: &BTreeMap<VersionId, String>,
) -> ImportSummary {
    let plan = outcome.plan.as_ref();
    let version_round = build_version_round(outcome, plan);
    let changed_files = build_changed_files(plan);
    let implementation_updates = plan
        .map(|plan| {
            plan.implementation_updates
                .iter()
                .map(format_implementation_update)
                .collect()
        })
        .unwrap_or_default();
    let assessments = build_assessment_lines(plan);
    let raw_tests: Vec<AgentTestRecord> = match plan {
        Some(plan) => plan.test_records.clone(),
        None => parse_stored_test_records(&outcome.record.test_records_json),
    };
    let test_records = raw_tests.iter().map(test_record_view).collect();
    let unresolved_items = build_unresolved_lines(plan);
    let agent_label = outcome
        .record
        .agent
        .as_ref()
        .map(actor_label)
        .or_else(|| plan.and_then(|plan| plan.agent.as_ref().map(agent_info_label)));
    let duplicate_notice = outcome.duplicate.then(|| {
        "重复导入：该 Agent Result 已经导入过，本次未重复应用任何修改（幂等保护）".to_string()
    });
    let _ = version_labels;
    ImportSummary {
        duplicate: outcome.duplicate,
        duplicate_notice,
        package_id: outcome.package_id.clone(),
        result_hash_short: outcome.result_hash.chars().take(12).collect::<String>(),
        agent_label,
        version_round,
        changed_files,
        implementation_updates,
        assessments,
        test_records,
        warnings: outcome.warnings.clone(),
        unresolved_items,
    }
}

/// 新版本轮次说明。
fn build_version_round(outcome: &AgentImportOutcome, plan: Option<&ImportPlan>) -> Option<String> {
    match (&outcome.version, plan) {
        (Some(version), _) => {
            let description = version.description().trim();
            if description.is_empty() {
                Some(format!("版本 {}", version.label()))
            } else {
                Some(format!("版本 {}：{description}", version.label()))
            }
        }
        (None, Some(plan)) => match &plan.new_version {
            Some(new_version) => Some(format!(
                "版本 {}：{}",
                new_version.target_label, new_version.description
            )),
            None => Some("评估请求包：不生成新版本轮次".to_string()),
        },
        (None, None) => outcome
            .duplicate
            .then(|| "重复导入：未创建新版本".to_string()),
    }
}

/// 新版本涉及的修改 / 删除文件行。
fn build_changed_files(plan: Option<&ImportPlan>) -> Vec<String> {
    plan.and_then(|plan| plan.new_version.as_ref())
        .map(|new_version| {
            let mut lines: Vec<String> = new_version
                .modified_files
                .iter()
                .map(|path| format!("修改 {path}"))
                .collect();
            lines.extend(
                new_version
                    .deleted_files
                    .iter()
                    .map(|path| format!("删除 {path}")),
            );
            lines
        })
        .unwrap_or_default()
}

/// AI 评估摘要行。
fn build_assessment_lines(plan: Option<&ImportPlan>) -> Vec<String> {
    plan.map(|plan| {
        plan.assessments
            .iter()
            .map(|update| {
                let warning_note = if update.warnings.is_empty() {
                    String::new()
                } else {
                    format!("（{} 条启发式警告）", update.warnings.len())
                };
                format!(
                    "批注 {} · {} · 置信度 {:.0}%{}",
                    annotation_short(update.annotation_id),
                    verdict_label(update.assessment.verdict),
                    update.assessment.confidence * 100.0,
                    warning_note
                )
            })
            .collect()
    })
    .unwrap_or_default()
}

/// 未解决事项行。
fn build_unresolved_lines(plan: Option<&ImportPlan>) -> Vec<String> {
    plan.map(|plan| {
        plan.unresolved_items
            .iter()
            .map(|item| {
                format!(
                    "批注 {}：{}",
                    annotation_short(item.annotation_id),
                    item.reason
                )
            })
            .collect()
    })
    .unwrap_or_default()
}

/// 从持久化记录 JSON 解析测试记录（重复导入时没有 `ImportPlan`）。
fn parse_stored_test_records(raw: &str) -> Vec<AgentTestRecord> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<AgentTestRecord>>(raw).unwrap_or_default()
}

/// 实现状态更新行。
fn format_implementation_update(update: &rw_service::ImplementationUpdate) -> String {
    let mut row = format!(
        "批注 {} · {} · 实现状态：{}",
        annotation_short(update.annotation_id),
        change_status_label(update.change_status),
        implementation_status_label(update.status.as_ref())
    );
    if !update.description.trim().is_empty() {
        row.push_str(&format!(" · {}", update.description.trim()));
    }
    if !update.files.is_empty() {
        row.push_str(&format!(" · 文件：{}", update.files.join("、")));
    }
    row
}

/// 测试记录的展示视图。
fn test_record_view(record: &AgentTestRecord) -> ImportTestRecordView {
    let status = record.status.as_str();
    let not_executed = status == "not_executed" || !record.executed;
    let flagged = record.flagged || not_executed;
    let base_label = match status {
        "passed" => "通过",
        "failed" => "失败",
        "not_executed" => "未执行",
        _ => "未知",
    };
    let status_label = if flagged {
        format!("{base_label}（已标记）")
    } else {
        base_label.to_string()
    };
    let command = record
        .command
        .clone()
        .filter(|command| !command.trim().is_empty())
        .unwrap_or_else(|| "（未提供命令）".to_string());
    let mut details: Vec<String> = Vec::new();
    if let Some(code) = record.exit_code {
        details.push(format!("退出码 {code}"));
    }
    if let Some(summary) = record.output_summary.as_deref()
        && !summary.trim().is_empty()
    {
        details.push(summary.trim().to_string());
    }
    if not_executed {
        details.push("未实际执行，已标记（不计为通过）".to_string());
    } else if record.flagged {
        details.push("已被标记（信息不完整）".to_string());
    }
    if details.is_empty() {
        details.push("无输出摘要".to_string());
    }
    ImportTestRecordView {
        status_label,
        flagged,
        command,
        detail: details.join("；"),
    }
}

/// Agent 处理状态标签。
pub(crate) fn change_status_label(status: ChangeStatus) -> &'static str {
    match status {
        ChangeStatus::Modified => "已修改",
        ChangeStatus::Skipped => "跳过",
        ChangeStatus::Failed => "失败",
        ChangeStatus::NeedsClarification => "需要澄清",
    }
}

/// 实现状态标签。
pub(crate) fn implementation_status_label(status: Option<&ImplementationStatus>) -> String {
    match status {
        None => "未变更".to_string(),
        Some(ImplementationStatus::NotStarted) => "未开始".to_string(),
        Some(ImplementationStatus::Planned) => "已计划".to_string(),
        Some(ImplementationStatus::InProgress) => "修改中".to_string(),
        Some(ImplementationStatus::Implemented { version_id }) => {
            format!("已实现（{}）", short_version(*version_id))
        }
        Some(ImplementationStatus::Verified { version_id }) => {
            format!("已验证（{}）", short_version(*version_id))
        }
        Some(ImplementationStatus::Failed { reason }) => format!("失败（{reason}）"),
        Some(ImplementationStatus::Skipped { reason }) => format!("跳过（{reason}）"),
    }
}

/// 版本标识的短显示。
fn short_version(id: VersionId) -> String {
    let full = id.to_string();
    let short: String = full.chars().take(8).collect();
    if full.chars().count() > 8 {
        format!("{short}…")
    } else {
        short
    }
}

/// 评估结论标签。
pub(crate) fn verdict_label(verdict: AssessmentVerdict) -> &'static str {
    match verdict {
        AssessmentVerdict::Accepted => "合理接受",
        AssessmentVerdict::PartiallyAccepted => "部分合理",
        AssessmentVerdict::Rejected => "技术驳回",
        AssessmentVerdict::NeedClarification => "需要澄清",
    }
}

/// 操作者显示名。
fn actor_label(actor: &Actor) -> String {
    match actor {
        Actor::Human { name } => name.clone(),
        Actor::Agent { name, run_id } => match run_id {
            Some(run_id) => format!("AI · {name} #{run_id}"),
            None => format!("AI · {name}"),
        },
        Actor::System => "系统".to_string(),
    }
}

/// Agent 自述信息的显示名。
fn agent_info_label(info: &rw_service::AgentInfo) -> String {
    match &info.run_id {
        Some(run_id) => format!("AI · {} #{run_id}", info.name),
        None => format!("AI · {}", info.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_service::{
        AgentImportRecord, ImportPlan, SessionId, Timestamp, Version, VersionParent, VersionSource,
    };

    fn sample_prompt() -> String {
        "第一行\n第二行\n第三行".to_string()
    }

    fn empty_plan(package_kind: PackageKind) -> ImportPlan {
        ImportPlan {
            package_id: "pkg-1".to_string(),
            package_kind,
            result_hash: "h".repeat(64),
            idempotency_key: format!("pkg-1:{}", "h".repeat(64)),
            session_id: SessionId::new(),
            source_version_id: VersionId::new(),
            agent: None,
            new_version: None,
            implementation_updates: Vec::new(),
            assessments: Vec::new(),
            replies: Vec::new(),
            test_records: Vec::new(),
            unresolved_items: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn sample_record(test_records_json: &str) -> AgentImportRecord {
        AgentImportRecord {
            package_id: "pkg-1".to_string(),
            result_hash: "h".repeat(64),
            session_id: Some(SessionId::new()),
            version_id: None,
            agent: Some(Actor::Agent {
                name: "demo-agent".to_string(),
                run_id: None,
            }),
            accepted: true,
            errors: Vec::new(),
            imported_at: Timestamp::from_unix_millis(1_700_000_000_000),
            test_records_json: test_records_json.to_string(),
        }
    }

    #[test]
    fn export_dialog_state_and_plan_view_reflect_changes() {
        let source = VersionId::new();
        let target = VersionId::new();
        let mut state = ExportDialogState::new(Some(source));
        assert_eq!(state.phase, ExportPhase::Config);
        assert_eq!(state.primary_label(), Some("下一步：生成修改计划"));
        state.select_kind(PackageKind::AssessmentRequest);
        assert_eq!(state.primary_label(), Some("导出评估请求包"));
        state.select_kind(PackageKind::Modification);
        state.target_placeholder = Some((target, "A2".to_string()));
        state.select_source(VersionId::new());
        assert!(state.target_placeholder.is_none());

        let lines = export_explanation_lines(PackageKind::Modification, "A", None);
        assert!(lines.iter().any(|line| line.contains("下一轮占位目标版本")));
        let lines = export_explanation_lines(PackageKind::Modification, "A", Some("A2"));
        assert!(lines.iter().any(|line| line.contains("版本 A2")));
        let lines = export_explanation_lines(PackageKind::AssessmentRequest, "A", None);
        assert!(lines.iter().any(|line| line.contains("不创建目标版本")));

        let mut plan = rw_service::ModificationPlan::builder(source, target);
        plan = plan.task(rw_service::PlanTask::skip(
            AnnotationId::new(),
            "人工接受了 AI 的技术驳回",
        ));
        let plan = plan.build().expect("plan");
        let stored = StoredPlan { id: 3, plan };
        let view = build_plan_view(&stored, source, "A", target, "A2");
        assert_eq!(view.plan_id, 3);
        assert_eq!(view.source_label, "A");
        assert_eq!(view.target_label, "A2");
        assert_eq!(view.tasks.len(), 1);
        assert_eq!(view.tasks[0].action_label, "跳过");
        assert_eq!(plan_action_label(&PlanAction::Modify), "修改");
        assert_eq!(plan_action_label(&PlanAction::Clarify), "澄清");
        assert_eq!(prompt_line_count(&sample_prompt()), 3);
    }

    #[test]
    fn import_summary_lists_round_updates_assessments_and_flagged_tests() {
        let version_id = VersionId::new();
        let mut plan = empty_plan(PackageKind::Modification);
        plan.new_version = Some(rw_service::NewVersionPlan {
            session_id: SessionId::new(),
            source_version_id: VersionId::new(),
            target_version_id: VersionId::new(),
            target_label: "A3".to_string(),
            package_id: "pkg-1".to_string(),
            working_directory: "versions/demo/A3".to_string(),
            modified_files: vec!["src/a.rs".to_string()],
            deleted_files: vec!["src/old.rs".to_string()],
            description: "补充折扣金额单元测试".to_string(),
            created_by: Actor::Agent {
                name: "demo-agent".to_string(),
                run_id: None,
            },
        });
        plan.implementation_updates
            .push(rw_service::ImplementationUpdate {
                annotation_id: AnnotationId::new(),
                change_status: ChangeStatus::Modified,
                status: Some(ImplementationStatus::Implemented {
                    version_id: VersionId::new(),
                }),
                actor: Actor::Agent {
                    name: "demo-agent".to_string(),
                    run_id: None,
                },
                description: "已补充单元测试".to_string(),
                files: vec!["src/pricing.rs".to_string()],
            });
        plan.test_records = serde_json::from_str::<Vec<AgentTestRecord>>(
            r#"[{"command":"cargo test","exit_code":0,"status":"passed","executed":true,"flagged":false},
                {"status":"not_executed","executed":false,"flagged":true}]"#,
        )
        .expect("test records");
        let version = Version::new(
            SessionId::new(),
            "A3",
            VersionParent::Version {
                version_id: VersionId::new(),
            },
            VersionSource::Human,
            "refs/heads/snapshots/version/test",
            "Agent 导入：补充折扣金额单元测试",
            Timestamp::from_unix_millis(0),
            &Actor::System,
        );
        let outcome = AgentImportOutcome {
            duplicate: false,
            package_id: "pkg-1".to_string(),
            result_hash: "abcdef0123456789".repeat(4),
            version: Some(version),
            plan: Some(plan),
            record: sample_record(""),
            warnings: vec!["测试未实际执行：已标记".to_string()],
        };
        let labels = BTreeMap::from([(version_id, "A3".to_string())]);
        let summary = build_import_summary(&outcome, &labels);
        assert!(!summary.duplicate);
        assert!(summary.duplicate_notice.is_none());
        assert_eq!(summary.agent_label.as_deref(), Some("AI · demo-agent"));
        assert!(
            summary
                .version_round
                .as_deref()
                .is_some_and(|text| text.contains("版本 A3"))
        );
        assert_eq!(
            summary.changed_files,
            vec!["修改 src/a.rs", "删除 src/old.rs"]
        );
        assert_eq!(summary.implementation_updates.len(), 1);
        assert!(summary.implementation_updates[0].contains("已修改"));
        assert!(summary.implementation_updates[0].contains("已实现"));
        assert_eq!(summary.test_records.len(), 2);
        assert!(!summary.test_records[0].flagged);
        assert_eq!(summary.test_records[0].status_label, "通过");
        assert_eq!(summary.test_records[0].command, "cargo test");
        assert!(summary.test_records[1].flagged);
        assert_eq!(summary.test_records[1].status_label, "未执行（已标记）");
        assert!(summary.test_records[1].detail.contains("未实际执行"));
        assert!(summary.unresolved_items.is_empty());
        assert_eq!(summary.warnings.len(), 1);
        assert_eq!(summary.result_hash_short, "abcdef012345");
    }

    #[test]
    fn duplicate_import_summary_reads_stored_test_records_and_notice() {
        let json = r#"[{"command":"cargo check","exit_code":1,"status":"failed","executed":true,"flagged":false},
            {"status":"not_executed","executed":false,"flagged":true}]"#;
        let outcome = AgentImportOutcome {
            duplicate: true,
            package_id: "pkg-dup".to_string(),
            result_hash: "0123456789abcdef".to_string(),
            version: None,
            plan: None,
            record: sample_record(json),
            warnings: vec!["重复导入：该 Agent Result 已经导入，本次未重复应用".to_string()],
        };
        let summary = build_import_summary(&outcome, &BTreeMap::new());
        assert!(summary.duplicate);
        assert!(
            summary
                .duplicate_notice
                .as_deref()
                .is_some_and(|text| text.contains("重复导入"))
        );
        assert_eq!(summary.test_records.len(), 2);
        assert_eq!(summary.test_records[0].status_label, "失败");
        assert!(summary.test_records[0].detail.contains("退出码 1"));
        assert!(summary.test_records[1].flagged);
        assert_eq!(summary.test_records[1].status_label, "未执行（已标记）");
        assert_eq!(
            summary.version_round.as_deref(),
            Some("重复导入：未创建新版本")
        );
        assert!(summary.implementation_updates.is_empty());

        let dialog = ImportResultDialog::success(&outcome, &BTreeMap::new());
        assert_eq!(dialog.title, "Agent Result 导入结果");
        assert!(dialog.error.is_none());
        let failure =
            ImportResultDialog::failure(std::path::Path::new("C:\\x\\result.json"), "不合法");
        assert!(
            failure
                .error
                .as_deref()
                .is_some_and(|text| text.contains("不合法"))
        );
    }
}
