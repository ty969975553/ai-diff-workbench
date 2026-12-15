//! 评估请求 Prompt（Markdown）生成。
//!
//! 生成的 Prompt 面向外部 Agent（第一版不内置模型）：包含压缩后的评估政策规则、待评估批注、
//! [`ReviewContext`] 上下文（逐行摘录、作用域启发式、Diff 摘要、其他批注、关系建议），
//! 以及 `rw.assessment/0.1` 的 JSON Schema 与示例。输出必须是符合 schema 的 JSON 评估文档。

use std::fmt::Write as _;

use rw_core::Annotation;

use crate::context::{ReviewContext, render_context_markdown};
use crate::schema::{ASSESSMENT_EXAMPLE_JSON, ASSESSMENT_SCHEMA_JSON, ASSESSMENT_SCHEMA_VERSION};

/// 评估 Prompt 中压缩后的政策规则（与 `docs/AI-REVIEW-POLICY.md` v0.2 一致）。
pub const ASSESSMENT_POLICY_RULES: &[&str] = &[
    "人工批注不一定正确：不要无条件服从，也不要为了展示智能而故意反驳；先理解代码上下文与人工真正想解决的问题。",
    "区分技术错误、架构冲突与个人偏好；禁止仅因代码风格或个人偏好而驳回，也不得编造技术风险来掩饰偏好。",
    "证据必须可定位：file 必须是当前版本中真实存在的相对路径，start_line/end_line 为 1 起始且不超过文件行数；每条证据说明该位置代码证明了什么。",
    "事实与推断分开：直接观察到的代码事实放入 evidence（kind=fact）；未经证实的假设放入 inferences（verified=false），禁止把推断写成事实。",
    "证据不足、意图不清或存在多种解释时使用 need_clarification，并提出具体、可回答的问题；禁止猜测后强行 rejected。",
    "四态必备输出：accepted 必须给出 intent 与非空 planned_changes；partially_accepted 必须给出合理部分、不合理部分、non-empty alternative（说明与原始批注的区别）与 planned_changes；rejected 必须给出驳回原因、非空事实证据、risks、可验证依据，以及 alternative 或明确说明不存在替代方案；need_clarification 必须给出 clarification_questions 且不得给出 planned_changes。",
    "confidence 仅表示你对该判断的自我评估（0.0–1.0），不是客观概率、不是证据，也不得被描述为已验证或测试通过率。",
    "禁止伪造测试结果，禁止声称已运行未实际执行的测试或基准；没有附加测试记录时，不要声称测试/基准通过或给出实测数字，可改为提出可验证的测量方案。",
    "你只能输出一条 AI 评估意见：禁止设置或声称人工决策、Resolved、Approved，禁止合并或删除人工批注。",
    "如与其他批注相关（重复、冲突、目标相同、依赖/影响/使失效），在 relations 中给出结构化建议与说明；冲突时请求人工澄清或决策，不得静默选择其一。",
];

/// 生成针对一条批注的 AI 评估请求 Prompt（Markdown）。
///
/// `context` 通常由 [`crate::build_review_context`] 构建。Prompt 内容为纯文本，不执行任何 IO。
pub fn build_assessment_prompt(annotation: &Annotation, context: &ReviewContext) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# AI 技术评估请求（{ASSESSMENT_SCHEMA_VERSION}）");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "你是代码 Review 的技术评估者（不绑定特定厂商或模型）。请阅读下面的待评估批注与代码上下文，\
         依据评估规则给出独立的技术判断，并且只返回一个符合 `{ASSESSMENT_SCHEMA_VERSION}` schema 的 JSON 评估文档。"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "你的输出只是一条 AI 评估意见，不是裁决；最终决定权属于人工。"
    );
    let _ = writeln!(out);
    push_policy_section(&mut out);
    push_annotation_section(annotation, &mut out);
    push_existing_state(annotation, &mut out);
    let _ = writeln!(out, "## 上下文");
    let _ = writeln!(out);
    let context_markdown = render_context_markdown(context);
    let _ = write!(out, "{context_markdown}");
    if !context_markdown.ends_with('\n') {
        let _ = writeln!(out);
    }
    if context.file_diff.is_none() && context.file.is_some() {
        let _ = writeln!(
            out,
            "\n> 注：本次未提供该文件的 Diff 摘要；若评估需要了解 Original 与当前版本的差异，请在澄清问题中说明。"
        );
    }
    push_output_section(annotation, &mut out);
    out
}

fn push_policy_section(out: &mut String) {
    let _ = writeln!(out, "## 评估规则（必须遵守）");
    let _ = writeln!(out);
    for (index, rule) in ASSESSMENT_POLICY_RULES.iter().enumerate() {
        let _ = writeln!(out, "{}. {rule}", index + 1);
    }
    let _ = writeln!(out);
}

fn push_annotation_section(annotation: &Annotation, out: &mut String) {
    let _ = writeln!(out, "## 待评估批注");
    let _ = writeln!(out);
    let _ = writeln!(out, "- 批注 ID：`{}`", annotation.id());
    let _ = writeln!(out, "- 所属版本：`{}`", annotation.version_id());
    let _ = writeln!(out, "- 目标类型：{}", annotation.target().kind_name());
    match annotation.target().file() {
        Some(file) => {
            let _ = writeln!(out, "- 文件：`{file}`");
        }
        None => {
            let _ = writeln!(out, "- 文件：(全局批注)");
        }
    }
    match annotation.target().anchor() {
        Some(anchor) => {
            let _ = writeln!(
                out,
                "- 锚点行范围：{}–{}（1 起始，闭区间）",
                anchor.start_line, anchor.end_line
            );
            let _ = writeln!(out, "- 锚点选中文本：");
            let _ = writeln!(out, "```text");
            let _ = writeln!(out, "{}", anchor.selected_text);
            let _ = writeln!(out, "```");
        }
        None => {
            let _ = writeln!(out, "- 锚点行范围：(文件级 / 全局批注，无行锚点)");
        }
    }
    if annotation.is_stale() {
        let _ = writeln!(
            out,
            "- 锚点状态：**已失效（Stale）**——无法确认批注指向当前代码的位置；如无法在不猜测的情况下评估，请使用 need_clarification。"
        );
    }
    let _ = writeln!(out, "- 批注正文：");
    let _ = writeln!(out);
    let _ = writeln!(out, "> {}", annotation.body().trim().replace('\n', "\n> "));
    let _ = writeln!(out);
}

fn push_existing_state(annotation: &Annotation, out: &mut String) {
    if annotation.assessments().is_empty() && annotation.human_decision().is_none() {
        return;
    }
    let _ = writeln!(out, "## 已有评估与人工决策（背景，仅供理解）");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- 已有 AI 评估数量：{}",
        annotation.assessments().len()
    );
    if let Some(latest) = annotation.latest_assessment() {
        let _ = writeln!(
            out,
            "- 最近一次评估结论：{}（confidence {:.2}）",
            latest.verdict.as_str(),
            latest.confidence
        );
    }
    if let Some(decision) = annotation.human_decision() {
        let _ = writeln!(
            out,
            "- 人工决策：{}（由 {} 于 {} 作出）",
            decision.kind.as_str(),
            decision.decided_by,
            decision.decided_at
        );
        if let Some(note) = decision.note.as_deref() {
            let _ = writeln!(out, "- 人工说明：{note}");
        }
        match &decision.kind {
            rw_core::DecisionKind::Override { instruction, .. } => {
                let _ = writeln!(out, "- 人工最终确认指令（必须尊重）：{instruction}");
            }
            rw_core::DecisionKind::RequestReassessment { question } => {
                let _ = writeln!(out, "- 人工要求重新评估的问题：{question}");
            }
            _ => {}
        }
    }
    let _ = writeln!(out);
}

fn push_output_section(annotation: &Annotation, out: &mut String) {
    let _ = writeln!(out, "## 输出要求");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "1. 只输出一个 UTF-8 JSON 对象（可放在 ```json 代码块中）；未知字段、缺失必填字段、非法枚举值都会被严格拒绝。"
    );
    let _ = writeln!(
        out,
        "2. 必须匹配 `schema`: `{ASSESSMENT_SCHEMA_VERSION}`（见下方 JSON Schema）。"
    );
    let _ = writeln!(
        out,
        "3. `comment_id` 使用 `{}`；`assessment_id` 使用唯一标识字符串。",
        annotation.id()
    );
    let _ = writeln!(
        out,
        "4. `assessment` 取 `accepted` / `partially_accepted` / `rejected` / `need_clarification` 之一，并满足对应必备输出。"
    );
    let _ = writeln!(
        out,
        "5. 不要输出或尝试修改 `human_decision`、`resolved`、`approved` 等人工状态字段。"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "### JSON Schema（{ASSESSMENT_SCHEMA_VERSION}）");
    let _ = writeln!(out);
    let _ = writeln!(out, "```json");
    let _ = writeln!(out, "{}", ASSESSMENT_SCHEMA_JSON.trim_end());
    let _ = writeln!(out, "```");
    let _ = writeln!(out);
    let _ = writeln!(out, "### 示例（仅示意 JSON 格式，不代表对本批注的结论）");
    let _ = writeln!(out);
    let _ = writeln!(out, "```json");
    let _ = writeln!(out, "{}", ASSESSMENT_EXAMPLE_JSON.trim_end());
    let _ = writeln!(out, "```");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{ContextOptions, build_review_context};
    use crate::validation::{InMemorySource, SourceProvider, validate_document};
    use crate::wire::parse_assessment_document;
    use rw_annotation::create_anchor;
    use rw_core::{Actor, AnchorSide, AnnotationTarget, SessionId, Timestamp, VersionId};

    fn sample_lines() -> Vec<String> {
        let mut lines: Vec<String> = (1..=140).map(|n| format!("// line {n}")).collect();
        lines[119] = "pub async fn load_dashboard(ctx: &Ctx) -> Result<Dashboard> {".to_owned();
        lines[124] = "    let data = fetch(ctx).await?;".to_owned();
        lines[127] = "    let first = parse(&data)?;".to_owned();
        lines[135] = "    let second = parse(&data)?;".to_owned();
        lines
    }

    #[test]
    fn example_parses_and_validates_against_sample_source() {
        let lines = sample_lines();
        let version = VersionId::new();
        let anchor = create_anchor(
            &lines,
            AnchorSide::Version,
            120,
            125,
            version,
            "src/network.rs",
            "sha256:example",
        );
        let annotation = Annotation::new(
            SessionId::new(),
            version,
            AnnotationTarget::Range { anchor },
            "这里应该使用同步调用，简化结果处理。",
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation");
        let source = InMemorySource::new(version).with_file("src/network.rs", lines.clone());
        let document = parse_assessment_document(ASSESSMENT_EXAMPLE_JSON).expect("example parses");
        let report = validate_document(&document, &annotation, &source);
        assert!(report.is_valid(), "{:?}", report.errors);
        assert!(report.is_clean(), "{:?}", report.warnings);
        assert_eq!(source.line_count(&version, "src/network.rs"), Some(140));
    }

    #[test]
    fn prompt_contains_rules_annotation_context_schema_and_example() {
        let lines = sample_lines();
        let version = VersionId::new();
        let anchor = create_anchor(
            &lines,
            AnchorSide::Version,
            120,
            125,
            version,
            "src/network.rs",
            "sha256:example",
        );
        let annotation = Annotation::new(
            SessionId::new(),
            version,
            AnnotationTarget::Range { anchor },
            "这里应该使用同步调用。",
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation");
        let source = InMemorySource::new(version).with_file("src/network.rs", lines);
        let context = build_review_context(
            &annotation,
            std::slice::from_ref(&annotation),
            &source,
            &ContextOptions::new().with_file_diff("@@ -120,2 +120,2 @@\n-old();\n+new();"),
        );
        let prompt = build_assessment_prompt(&annotation, &context);
        assert!(prompt.contains("# AI 技术评估请求（rw.assessment/0.1）"));
        assert!(prompt.contains("## 评估规则（必须遵守）"));
        assert!(prompt.contains("批注 ID"));
        assert!(prompt.contains("这里应该使用同步调用。"));
        assert!(prompt.contains("load_dashboard"));
        assert!(prompt.contains("包围作用域"));
        assert!(prompt.contains("文件 Diff 摘要"));
        assert!(prompt.contains("## 输出要求"));
        assert!(prompt.contains("```json"));
        assert!(prompt.contains("\"schema\""));
        assert!(prompt.contains("rw.assessment/0.1"));
        assert!(prompt.contains("partial"), "example is included");
        assert_eq!(
            ASSESSMENT_POLICY_RULES
                .iter()
                .filter(|rule| prompt.contains(**rule))
                .count(),
            ASSESSMENT_POLICY_RULES.len()
        );
    }
}
