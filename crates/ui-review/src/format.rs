//! 展示字符串与标签格式化（GPUI 无关）。
//!
//! 所有面向用户的中文显示字符串集中在此处，视图层只负责排版与着色。

use std::collections::BTreeMap;
use std::fmt::Display;

use rw_ai_review::RelationKind;
use rw_annotation::LineRange;
use rw_core::{
    Actor, AnnotationTarget, ApprovalState, AssessmentVerdict, DecisionKind, EvidenceKind,
    ImplementationStatus, Timestamp, VersionId,
};

/// 版本标签显示：`版本 A`；未登记标签时回退为短 UUID。
pub(crate) fn version_display_label(
    labels: &BTreeMap<VersionId, String>,
    version_id: VersionId,
) -> String {
    match labels.get(&version_id) {
        Some(label) => format!("版本 {label}"),
        None => format!("版本 {}", short_id(version_id)),
    }
}

/// 标识的 8 字符短前缀（超长时追加省略号）。
pub(crate) fn short_id(id: impl Display) -> String {
    let full = id.to_string();
    let count = full.chars().count();
    if count <= 8 {
        return full;
    }
    let short: String = full.chars().take(8).collect();
    format!("{short}…")
}

/// 行范围显示：单行 `120`，多行 `120-125`。
pub(crate) fn format_line_range(range: LineRange) -> String {
    if range.start_line == range.end_line {
        range.start_line.to_string()
    } else {
        format!("{}-{}", range.start_line, range.end_line)
    }
}

/// 批注目标类型的完整中文名称。
pub(crate) fn target_kind_label(target: &AnnotationTarget) -> &'static str {
    match target {
        AnnotationTarget::Line { .. } => "行级批注",
        AnnotationTarget::Range { .. } => "多行批注",
        AnnotationTarget::Selection { .. } => "选区批注",
        AnnotationTarget::File { .. } => "文件级批注",
        AnnotationTarget::Global => "全局批注",
    }
}

/// 批注目标的位置显示：`src/network.cpp:120-125`、`src/file.rs（文件级）`、`全局 Review 意见`。
///
/// 行位置统一使用 VS Code 终端可点击的 `path:line` / `path:start-end` 标记格式
/// （与 Diff 行「复制位置」、AI 证据位置保持一致）。
pub(crate) fn location_label(target: &AnnotationTarget) -> String {
    match target {
        AnnotationTarget::Line { anchor }
        | AnnotationTarget::Range { anchor }
        | AnnotationTarget::Selection { anchor } => {
            let range = LineRange::new(anchor.start_line, anchor.end_line);
            format!("{}:{}", anchor.file, format_line_range(range))
        }
        AnnotationTarget::File { file } => format!("{file}（文件级）"),
        AnnotationTarget::Global => "全局 Review 意见".to_string(),
    }
}

/// 由新建批注上下文生成的位置显示。
pub(crate) fn composer_context_label(file: Option<&str>, range: Option<LineRange>) -> String {
    match (file, range) {
        (Some(file), Some(range)) if range.is_valid() => {
            format!("{file}:{}", format_line_range(range))
        }
        (Some(file), _) => format!("{file}（文件级）"),
        (None, _) => "全局 Review 意见".to_string(),
    }
}

/// AI 证据位置显示：`src/network.cpp:120-125`（单行时 `src/network.cpp:120`）。
pub(crate) fn evidence_location_label(file: &str, range: LineRange) -> String {
    format!("{}:{}", file, format_line_range(range))
}

/// UTC 时间戳显示：`2026-12-15 10:00:00 UTC`。
pub(crate) fn format_time(timestamp: Timestamp) -> String {
    let raw = timestamp.to_rfc3339();
    match raw.split_once('T') {
        Some((date, rest)) => {
            let time = rest.trim_end_matches('Z');
            format!("{date} {time} UTC")
        }
        None => raw,
    }
}

/// 操作者显示名：人工为姓名，Agent 前缀 `AI · `，系统为 `系统`。
pub(crate) fn actor_label(actor: &Actor) -> String {
    match actor {
        Actor::Human { name } => name.clone(),
        Actor::Agent { name, run_id } => match run_id {
            Some(run_id) => format!("AI · {name} #{run_id}"),
            None => format!("AI · {name}"),
        },
        Actor::System => "系统".to_string(),
    }
}

/// AI 评估结论标签（未评估时为 `未评估`）。
pub(crate) fn verdict_label(verdict: Option<AssessmentVerdict>) -> &'static str {
    match verdict {
        None => "未评估",
        Some(AssessmentVerdict::Accepted) => "合理接受",
        Some(AssessmentVerdict::PartiallyAccepted) => "部分合理",
        Some(AssessmentVerdict::Rejected) => "技术驳回",
        Some(AssessmentVerdict::NeedClarification) => "需要澄清",
    }
}

/// 人工决策标签（尚未决策时为 `待决策`）。
pub(crate) fn decision_label(decision: Option<&DecisionKind>) -> &'static str {
    match decision {
        None => "待决策",
        Some(DecisionKind::AgreeWithAi) => "接受 AI 建议",
        Some(DecisionKind::Override { .. }) => "坚持原始批注",
        Some(DecisionKind::RequestReassessment { .. }) => "要求进一步解释",
        Some(DecisionKind::EditAnnotation) => "修改批注",
        Some(DecisionKind::Defer) => "暂不处理",
    }
}

/// 人工决策的详细摘要（用于决策区标题行）。
pub(crate) fn decision_summary(
    kind: &DecisionKind,
    assessment_verdict: Option<AssessmentVerdict>,
) -> String {
    match kind {
        DecisionKind::AgreeWithAi => match assessment_verdict {
            Some(AssessmentVerdict::Rejected) => "接受 AI 驳回（不修改）".to_string(),
            Some(AssessmentVerdict::NeedClarification) => "接受 AI 的澄清需求".to_string(),
            Some(AssessmentVerdict::PartiallyAccepted) => "接受 AI 部分合理建议".to_string(),
            Some(AssessmentVerdict::Accepted) | None => "接受 AI 建议".to_string(),
        },
        DecisionKind::Override { instruction, .. } => {
            format!("坚持原始批注：{}", instruction.trim())
        }
        DecisionKind::RequestReassessment { question } => {
            format!("要求进一步解释：{}", question.trim())
        }
        DecisionKind::EditAnnotation => "修改了原始批注".to_string(),
        DecisionKind::Defer => "暂不处理".to_string(),
    }
}

/// 实现状态短标签；关联版本时附带版本显示标签。
pub(crate) fn implementation_label(
    status: &ImplementationStatus,
    labels: &BTreeMap<VersionId, String>,
) -> String {
    match status {
        ImplementationStatus::NotStarted => "未开始".to_string(),
        ImplementationStatus::Planned => "已计划".to_string(),
        ImplementationStatus::InProgress => "进行中".to_string(),
        ImplementationStatus::Implemented { version_id } => {
            format!("已实现 · {}", version_display_label(labels, *version_id))
        }
        ImplementationStatus::Verified { version_id } => {
            format!("已验证 · {}", version_display_label(labels, *version_id))
        }
        ImplementationStatus::Failed { .. } => "失败".to_string(),
        ImplementationStatus::Skipped { .. } => "已跳过".to_string(),
    }
}

/// 实现状态说明（失败 / 跳过原因或关联版本）。
pub(crate) fn implementation_detail(
    status: &ImplementationStatus,
    labels: &BTreeMap<VersionId, String>,
) -> String {
    match status {
        ImplementationStatus::NotStarted => "尚未开始修改".to_string(),
        ImplementationStatus::Planned => "已列入修改计划".to_string(),
        ImplementationStatus::InProgress => "正在目标版本中修改".to_string(),
        ImplementationStatus::Implemented { version_id }
        | ImplementationStatus::Verified { version_id } => {
            format!("关联版本：{}", version_display_label(labels, *version_id))
        }
        ImplementationStatus::Failed { reason } => format!("失败原因：{reason}"),
        ImplementationStatus::Skipped { reason } => format!("跳过原因：{reason}"),
    }
}

/// 批注生命周期状态标签。
pub(crate) fn status_label(status: rw_core::AnnotationStatus) -> &'static str {
    use rw_core::AnnotationStatus;
    match status {
        AnnotationStatus::Created => "已创建（待评估）",
        AnnotationStatus::Assessing => "AI 评估中",
        AnnotationStatus::Assessed => "已评估（待人工决策）",
        AnnotationStatus::Decided => "已作人工决策",
        AnnotationStatus::Modifying => "修改中",
        AnnotationStatus::Verifying => "待验证",
        AnnotationStatus::Resolved => "已解决",
        AnnotationStatus::Reopened => "已重新打开",
    }
}

/// 证据类型标签。
pub(crate) fn evidence_kind_label(kind: EvidenceKind) -> &'static str {
    match kind {
        EvidenceKind::Fact => "事实",
        EvidenceKind::Inference => "推断",
    }
}

/// 批注关系类型标签。
pub(crate) fn relation_label(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Duplicate => "重复批注",
        RelationKind::Conflict => "相互冲突",
        RelationKind::SameTarget => "修改目标相同",
        RelationKind::Dependency => "依赖关系",
    }
}

/// 审批状态标签（`Approved` 附带版本标签）。
pub(crate) fn approval_state_label(
    state: &ApprovalState,
    labels: &BTreeMap<VersionId, String>,
) -> String {
    match state {
        ApprovalState::Draft => "草稿".to_string(),
        ApprovalState::AiAssessmentCompleted => "AI 评估已完成".to_string(),
        ApprovalState::ImplementationCompleted => "实现已完成".to_string(),
        ApprovalState::VerificationCompleted => "验证已完成".to_string(),
        ApprovalState::HumanReview => "人工审查中".to_string(),
        ApprovalState::RequestChanges => "已要求修改".to_string(),
        ApprovalState::Approved { version_id, .. } => {
            format!("已批准 {}", version_display_label(labels, *version_id))
        }
    }
}

/// 审计动作的中文标签；未知动作保留原始稳定标识。
pub(crate) fn audit_action_label(action: &str) -> String {
    let label = match action {
        "created" => "创建批注",
        "assessment_started" => "开始 AI 评估",
        "assessment_added" => "添加 AI 评估",
        "decision_recorded" => "记录人工决策",
        "annotation_edited" => "修改批注正文",
        "reply_added" => "添加回复",
        "stale_changed" => "更新失效标记",
        "implementation_updated" => "更新实现状态",
        "modification_recorded" => "记录修改",
        "resolved" => "人工确认解决",
        "reopened" => "重新打开批注",
        "ai_assessment_completed" => "AI 评估阶段完成",
        "implementation_completed" => "实现阶段完成",
        "verification_completed" => "验证阶段完成",
        "human_review_started" => "开始人工审查",
        "changes_requested" => "要求修改",
        "approval_revoked" => "撤销批准",
        "approved" => "人工批准版本",
        "approval_restarted" => "新版本重置审批",
        other => return other.to_string(),
    };
    label.to_string()
}

/// 置信度百分比（四舍五入到整数，限制在 0..=100）。
pub(crate) fn confidence_percent(confidence: f64) -> u32 {
    if !confidence.is_finite() {
        return 0;
    }
    (confidence.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// 截断到最多 `max_chars` 个字符（超出时追加省略号）。
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut result: String = text.chars().take(max_chars).collect();
    result.push('…');
    result
}

/// 单行预览：折叠换行与连续空白后截断。
pub(crate) fn preview_text(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max_chars)
}
