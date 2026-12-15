//! Prompt 与 Markdown 导出共享的文本渲染辅助函数。

use std::fmt::Write as _;

use rw_core::{
    AiAssessment, Annotation, AnnotationTarget, DecisionKind, HumanDecision, ImplementationStatus,
};

use crate::manifest::PackageConstraints;

/// 渲染编译器风格的位置头部：`path:line at ref #id`。
pub(crate) fn location_header(annotation: &Annotation, base_ref: &str) -> String {
    let id = annotation.id();
    match annotation.target() {
        AnnotationTarget::Line { anchor }
        | AnnotationTarget::Range { anchor }
        | AnnotationTarget::Selection { anchor } => {
            if anchor.start_line == anchor.end_line {
                format!("{}:{} at {base_ref} #{id}", anchor.file, anchor.start_line)
            } else {
                format!(
                    "{}:{}-{} at {base_ref} #{id}",
                    anchor.file, anchor.start_line, anchor.end_line
                )
            }
        }
        AnnotationTarget::File { file } => format!("{file} at {base_ref} #{id}"),
        AnnotationTarget::Global => format!("(global) at {base_ref} #{id}"),
    }
}

/// 返回批注目标位置的人类可读说明。
pub(crate) fn target_description(annotation: &Annotation) -> String {
    match annotation.target() {
        AnnotationTarget::Line { anchor } => {
            format!("行级批注：`{}`:{}", anchor.file, anchor.start_line)
        }
        AnnotationTarget::Range { anchor } => {
            format!(
                "多行批注：`{}`:{}–{}",
                anchor.file, anchor.start_line, anchor.end_line
            )
        }
        AnnotationTarget::Selection { anchor } => {
            format!(
                "选区批注：`{}`:{}–{}",
                anchor.file, anchor.start_line, anchor.end_line
            )
        }
        AnnotationTarget::File { file } => format!("文件级批注：`{file}`"),
        AnnotationTarget::Global => "全局 Review 意见".to_owned(),
    }
}

/// 渲染锚点选中文本与哈希（无锚点时说明）。
pub(crate) fn push_anchor_block(out: &mut String, annotation: &Annotation) {
    match annotation.target().anchor() {
        Some(anchor) => {
            let _ = writeln!(
                out,
                "- 锚点：`{}` 第 {}–{} 行（原始行 {}），side={}",
                anchor.file,
                anchor.start_line,
                anchor.end_line,
                anchor.original_line,
                match anchor.side {
                    rw_core::AnchorSide::Original => "original",
                    rw_core::AnchorSide::Version => "version",
                }
            );
            let _ = writeln!(out, "- 选中文本：");
            let _ = writeln!(out, "```text");
            let _ = writeln!(out, "{}", anchor.selected_text);
            let _ = writeln!(out, "```");
            if annotation.is_stale() {
                let _ = writeln!(
                    out,
                    "- 锚点状态：**Stale（已失效）**——无法确认当前指向的代码，禁止猜测位置。"
                );
            }
        }
        None => {
            let _ = writeln!(out, "- 锚点：(无代码行锚点)");
        }
    }
}

/// 向输出追加一条 AI 评估。
pub(crate) fn push_assessment(out: &mut String, index: Option<usize>, assessment: &AiAssessment) {
    let label = match index {
        Some(index) => format!("评估 #{index}"),
        None => "AI 技术评估".to_owned(),
    };
    let _ = writeln!(
        out,
        "#### {label}：`{}`（置信度 {:.2}）",
        assessment.verdict.as_str(),
        assessment.confidence
    );
    let _ = writeln!(out, "- 意图：{}", assessment.intent.trim());
    let _ = writeln!(out, "- 理由：{}", assessment.reasoning_summary.trim());
    let _ = writeln!(
        out,
        "- 需要人工决策：{}",
        if assessment.requires_human_decision {
            "是"
        } else {
            "否"
        }
    );
    if !assessment.evidence.is_empty() {
        let _ = writeln!(out, "- 证据：");
        for item in &assessment.evidence {
            let _ = writeln!(
                out,
                "  - `{}`:{}–{}（{}）：{}",
                item.file,
                item.start_line,
                item.end_line,
                match item.kind {
                    rw_core::EvidenceKind::Fact => "fact",
                    rw_core::EvidenceKind::Inference => "inference",
                },
                item.description.trim()
            );
        }
    }
    if !assessment.risks.is_empty() {
        let _ = writeln!(out, "- 风险：{}", assessment.risks.join("；"));
    }
    if let Some(alternative) = &assessment.alternative {
        let _ = writeln!(out, "- 替代方案：{}", alternative.trim());
    }
    if !assessment.questions.is_empty() {
        let _ = writeln!(out, "- 澄清问题：{}", assessment.questions.join("；"));
    }
    let _ = writeln!(
        out,
        "- 评估时间：{}；评估者：{}",
        assessment.assessed_at, assessment.assessor
    );
}

/// 向输出追加人工决策块。
pub(crate) fn push_decision(out: &mut String, decision: &HumanDecision) {
    let _ = writeln!(
        out,
        "- 决策类型：`{}`；决策人：{}；时间：{}",
        decision.kind.as_str(),
        decision.decided_by,
        decision.decided_at
    );
    if let Some(index) = decision.assessment_index {
        let _ = writeln!(out, "- 引用评估下标：{index}");
    }
    if let Some(note) = &decision.note
        && !note.trim().is_empty()
    {
        let _ = writeln!(out, "- 人工说明：{}", note.trim());
    }
    match &decision.kind {
        DecisionKind::AgreeWithAi => {
            let _ = writeln!(out, "- 人工接受 AI 的技术判断。");
        }
        DecisionKind::Override {
            instruction,
            risks_acknowledged,
        } => {
            let _ = writeln!(
                out,
                "- 人工 Override 最终指令（必须按此执行）：{}",
                instruction.trim()
            );
            if risks_acknowledged.is_empty() {
                let _ = writeln!(out, "- 已确认风险：(无)");
            } else {
                let _ = writeln!(out, "- 已确认风险：{}", risks_acknowledged.join("；"));
            }
        }
        DecisionKind::RequestReassessment { question } => {
            let _ = writeln!(out, "- 要求重新评估的问题：{}", question.trim());
        }
        DecisionKind::EditAnnotation => {
            let _ = writeln!(out, "- 人工修改了批注，需要重新评估。");
        }
        DecisionKind::Defer => {
            let _ = writeln!(out, "- 人工暂不处理（不执行修改）。");
        }
    }
}

/// 渲染批改实现状态的简短说明。
pub(crate) fn implementation_text(status: &ImplementationStatus) -> String {
    match status {
        ImplementationStatus::NotStarted => "not_started".to_owned(),
        ImplementationStatus::Planned => "planned".to_owned(),
        ImplementationStatus::InProgress => "in_progress".to_owned(),
        ImplementationStatus::Implemented { version_id } => {
            format!("implemented（版本 {version_id}）")
        }
        ImplementationStatus::Verified { version_id } => {
            format!("verified（版本 {version_id}）")
        }
        ImplementationStatus::Failed { reason } => format!("failed（{reason}）"),
        ImplementationStatus::Skipped { reason } => format!("skipped（{reason}）"),
    }
}

/// 追加约束摘要列表。
pub(crate) fn push_constraints(out: &mut String, constraints: &PackageConstraints) {
    let _ = writeln!(
        out,
        "- 只修改指定目标版本/工作目录：{}",
        if constraints.only_target_version_modifiable {
            "是"
        } else {
            "否（仅评估，不修改代码）"
        }
    );
    let _ = writeln!(
        out,
        "- 禁止修改 Original / BaseSnapshot：{}",
        yes_no(constraints.forbid_original_modification)
    );
    let _ = writeln!(
        out,
        "- 禁止设置 Resolved / Approved / 人工决策：{}",
        yes_no(constraints.forbid_resolved_or_approval)
    );
    let _ = writeln!(
        out,
        "- 禁止伪造测试结果：{}",
        yes_no(constraints.forbid_fabricated_tests)
    );
    let _ = writeln!(
        out,
        "- 保留现有代码风格：{}",
        yes_no(constraints.preserve_code_style)
    );
    let _ = writeln!(
        out,
        "- 保留编码 / BOM / 换行符：{}",
        yes_no(constraints.preserve_encoding_eol)
    );
    let _ = writeln!(
        out,
        "- 禁止无关代码修改：{}",
        yes_no(constraints.forbid_unrelated_changes)
    );
    if let Some(directory) = &constraints.writable_directory {
        let _ = writeln!(out, "- 唯一可写目录：`{directory}`");
    }
    let _ = writeln!(
        out,
        "- 结构化结果路径：`{}`",
        constraints.expected_result_path
    );
    for note in &constraints.notes {
        let _ = writeln!(out, "- 说明：{note}");
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "是" } else { "否" }
}
