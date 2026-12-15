//! 会话 Review 摘要的 Markdown 导出（`review.md`，spec §9 Markdown 导出）。

use std::collections::BTreeMap;
use std::fmt::Write as _;

use rw_core::{
    Annotation, AssessmentVerdict, ModificationPlan, ReviewSession, Version, VersionParent,
    VersionSource,
};

use crate::error::BridgeError;
use crate::manifest::PackageConstraints;
use crate::render_util::{
    implementation_text, location_header, push_anchor_block, push_assessment, push_constraints,
    push_decision, target_description,
};

/// 生成 Markdown 摘要的输入。
#[derive(Debug, Clone, Copy)]
pub struct ReviewSummaryInput<'a> {
    /// 所属会话。
    pub session: &'a ReviewSession,
    /// 源版本。
    pub source_version: &'a Version,
    /// 目标版本（可选）。
    pub target_version: Option<&'a Version>,
    /// 会话批注。
    pub annotations: &'a [Annotation],
    /// 修改计划（可选）。
    pub plan: Option<&'a ModificationPlan>,
    /// 包约束（可选；包内 `review.md` 会提供）。
    pub constraints: Option<&'a PackageConstraints>,
}

/// 渲染人类可读的 Markdown Review 摘要。
pub fn render_review_markdown(input: &ReviewSummaryInput<'_>) -> String {
    let mut out = String::new();
    let session = input.session;
    let _ = writeln!(out, "# Review Session 摘要：{}", session.title());
    let _ = writeln!(out);
    push_summary_section(&mut out, input);
    push_versions_section(&mut out, input);
    push_annotations_section(&mut out, input);
    push_decisions_section(&mut out, input);
    push_plan_section(&mut out, input);
    push_constraints_section(&mut out, input);
    push_open_items_section(&mut out, input);
    out
}

/// 把 Markdown Review 摘要写入文件（UTF-8 无 BOM）。
pub fn export_review_markdown(
    input: &ReviewSummaryInput<'_>,
    path: &std::path::Path,
) -> Result<(), BridgeError> {
    let markdown = render_review_markdown(input);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| BridgeError::io(parent, error))?;
    }
    std::fs::write(path, markdown.as_bytes()).map_err(|error| BridgeError::io(path, error))
}

fn push_summary_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let session = input.session;
    let _ = writeln!(out, "## 1. 概要");
    let _ = writeln!(out);
    let _ = writeln!(out, "- Session ID：`{}`", session.id());
    let _ = writeln!(out, "- 标题：{}", session.title());
    let _ = writeln!(out, "- 仓库根：`{}`", session.repo_root());
    let _ = writeln!(out, "- 创建时间：{}", session.created_at());
    let _ = writeln!(out, "- 会话状态：{}", session.status().as_str());
    let base = session.base();
    let _ = writeln!(out, "- Base Snapshot ID：`{}`", base.id());
    let _ = writeln!(out, "- Original 快照引用：`{}`", base.original_ref());
    if let Some(head) = base.head() {
        let _ = writeln!(
            out,
            "- HEAD：`{}`（分支：{}）",
            head.commit,
            head.branch.as_deref().unwrap_or("(分离 HEAD)")
        );
    } else {
        let _ = writeln!(out, "- HEAD：(无提交)");
    }
    let _ = writeln!(out, "- Base 捕获时间：{}", base.captured_at());
    let _ = writeln!(out, "- 批注数量：{}", input.annotations.len());
    if let Some(plan) = input.plan {
        let _ = writeln!(out, "- 修改任务数量：{}", plan.tasks().len());
    }
    let _ = writeln!(out);
}

fn push_versions_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let _ = writeln!(out, "## 2. 版本信息");
    let _ = writeln!(out);
    push_version_line(out, "Source Version", input.source_version);
    if let Some(target) = input.target_version {
        push_version_line(out, "Target Version", target);
    }
    let _ = writeln!(out);
}

fn push_version_line(out: &mut String, label: &str, version: &Version) {
    let parent = match version.parent() {
        VersionParent::Base => "Base".to_owned(),
        VersionParent::Version { version_id } => format!("Version {version_id}"),
    };
    let source = match version.source() {
        VersionSource::Human => "human".to_owned(),
        VersionSource::AgentResult { package_id } => format!("agent_result({package_id})"),
        VersionSource::Copy { from } => format!("copy({from})"),
    };
    let _ = writeln!(
        out,
        "- {label}：`{}`（标签 `{}`）；快照 `{}`；父级 {}；来源 {}；状态 {}；创建者 {}；创建时间 {}",
        version.id(),
        version.label(),
        version.snapshot_ref(),
        parent,
        source,
        version.status().as_str(),
        version.created_by(),
        version.created_at()
    );
    if !version.description().trim().is_empty() {
        let _ = writeln!(out, "  - 说明：{}", version.description().trim());
    }
    for record in version.change_records() {
        let _ = writeln!(
            out,
            "  - 修改记录：{} {} — {}（文件：{}）",
            record.at,
            record.actor,
            record.summary,
            if record.files.is_empty() {
                "(未列出)".to_owned()
            } else {
                record.files.join(", ")
            }
        );
    }
}

fn push_annotations_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let _ = writeln!(out, "## 3. 批注与 AI 技术评估");
    let _ = writeln!(out);
    if input.annotations.is_empty() {
        let _ = writeln!(out, "本次会话没有批注。");
        let _ = writeln!(out);
        return;
    }
    let base_ref = short_base_ref(input.session);
    let mut groups: BTreeMap<String, Vec<&Annotation>> = BTreeMap::new();
    for annotation in input.annotations {
        let key = annotation.target().file().unwrap_or("(global)").to_owned();
        groups.entry(key).or_default().push(annotation);
    }
    for (file, items) in &groups {
        let _ = writeln!(out, "### 文件：`{file}`");
        let _ = writeln!(out);
        for annotation in items {
            push_annotation_detail(out, annotation, &base_ref);
        }
    }
}

fn push_annotation_detail(out: &mut String, annotation: &Annotation, base_ref: &str) {
    let _ = writeln!(
        out,
        "#### {} — 状态 `{}`{}",
        location_header(annotation, base_ref),
        annotation.status().as_str(),
        if annotation.is_stale() {
            "（Stale）"
        } else {
            ""
        }
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "- 目标：{}", target_description(annotation));
    let _ = writeln!(
        out,
        "- 作者：{}；创建时间：{}；最近编辑：{}",
        annotation.author(),
        annotation.created_at(),
        annotation
            .edited_at()
            .map(|time| time.to_string())
            .unwrap_or_else(|| "(未编辑)".to_owned())
    );
    let _ = writeln!(out, "- 批注正文：");
    let _ = writeln!(out);
    let body = annotation.body().trim().replace('\n', "\n> ");
    let _ = writeln!(out, "> {body}");
    let _ = writeln!(out);
    push_anchor_block(out, annotation);
    let _ = writeln!(
        out,
        "- 实现状态：{}",
        implementation_text(annotation.implementation_status())
    );
    if annotation.assessments().is_empty() {
        let _ = writeln!(out, "- AI 评估：尚无");
    } else {
        for (index, assessment) in annotation.assessments().iter().enumerate() {
            push_assessment(out, Some(index), assessment);
        }
    }
    if annotation.replies().is_empty() {
        let _ = writeln!(out, "- 回复：无");
    } else {
        let _ = writeln!(out, "- 回复（{} 条）：", annotation.replies().len());
        for reply in annotation.replies() {
            let _ = writeln!(
                out,
                "  - {}（{}）：{}",
                reply.author,
                reply.created_at,
                reply.body.trim().replace('\n', " ")
            );
        }
    }
    let _ = writeln!(out);
}

fn push_decisions_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let _ = writeln!(out, "## 4. 人工决策与 Override 审计");
    let _ = writeln!(out);
    let decided: Vec<&Annotation> = input
        .annotations
        .iter()
        .filter(|annotation| annotation.human_decision().is_some())
        .collect();
    if decided.is_empty() {
        let _ = writeln!(out, "尚无人工决策。");
        let _ = writeln!(out);
        return;
    }
    for annotation in decided {
        let Some(decision) = annotation.human_decision() else {
            continue;
        };
        let _ = writeln!(out, "### 批注 `{}`", annotation.id());
        let _ = writeln!(out);
        push_decision(out, decision);
        if let Some(assessment) = annotation.decision_assessment() {
            let _ = writeln!(
                out,
                "- 被引用 AI 评估：`{}`（置信度 {:.2}）— {}",
                assessment.verdict.as_str(),
                assessment.confidence,
                assessment.reasoning_summary.trim()
            );
        }
        let _ = writeln!(out);
    }
}

fn push_plan_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let _ = writeln!(out, "## 5. 修改计划");
    let _ = writeln!(out);
    let Some(plan) = input.plan else {
        let _ = writeln!(out, "无修改计划（评估请求或尚未生成计划）。");
        let _ = writeln!(out);
        return;
    };
    let _ = writeln!(
        out,
        "- 源版本：`{}`；目标版本：`{}`",
        plan.source_version(),
        plan.target_version()
    );
    match plan.approved_by() {
        Some(actor) => {
            let _ = writeln!(out, "- 计划状态：已由 {actor} 确认");
        }
        None => {
            let _ = writeln!(out, "- 计划状态：**尚未经人工确认**");
        }
    }
    let _ = writeln!(out);
    if plan.tasks().is_empty() {
        let _ = writeln!(out, "计划没有任务。");
        let _ = writeln!(out);
        return;
    }
    let _ = writeln!(out, "| 批注 ID | 动作 | 说明 |");
    let _ = writeln!(out, "|---|---|---|");
    for task in plan.tasks() {
        let description = task
            .description
            .trim()
            .replace('|', "\\|")
            .replace('\n', " ");
        let _ = writeln!(
            out,
            "| `{}` | `{}` | {} |",
            task.annotation_id,
            task.action.as_str(),
            description
        );
    }
    let _ = writeln!(out);
}

fn push_constraints_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let Some(constraints) = input.constraints else {
        return;
    };
    let _ = writeln!(out, "## 6. 协议约束");
    let _ = writeln!(out);
    push_constraints(out, constraints);
    let _ = writeln!(out);
}

fn push_open_items_section(out: &mut String, input: &ReviewSummaryInput<'_>) {
    let _ = writeln!(out, "## 7. 待澄清 / 未解决事项");
    let _ = writeln!(out);
    let mut found = false;
    for annotation in input.annotations {
        let needs_clarification = annotation
            .latest_assessment()
            .is_some_and(|assessment| assessment.verdict == AssessmentVerdict::NeedClarification);
        let reopened = annotation.status() == rw_core::AnnotationStatus::Reopened;
        let failed = matches!(
            annotation.implementation_status(),
            rw_core::ImplementationStatus::Failed { .. }
        );
        if annotation.is_resolved() || !(needs_clarification || reopened || failed) {
            continue;
        }
        found = true;
        let reason = if needs_clarification {
            "AI 评估为 need_clarification"
        } else if reopened {
            "批注已重新打开"
        } else {
            "实现状态为 failed"
        };
        let _ = writeln!(out, "- 批注 `{}`：{reason}", annotation.id());
    }
    if !found {
        let _ = writeln!(out, "没有待澄清或未解决事项。");
    }
    let _ = writeln!(out);
}

fn short_base_ref(session: &ReviewSession) -> String {
    match session.base().head() {
        Some(head) if !head.commit.is_empty() => head.commit.chars().take(8).collect(),
        _ => format!("base:{}", session.base().original_ref()),
    }
}
