//! 评估校验器：证据校验、四态必备输出校验、事实/推断与伪造测试声明检查。
//!
//! 校验器独立于产生评估的来源实现，只依赖调用方提供的 [`SourceProvider`] 与批注本体：
//!
//! - **硬错误**（[`ValidationReport::errors`]）：置信度越界、证据文件/行不存在或路径不安全、
//!   证据描述为空、四态必备字段缺失（如 Rejected 缺少证据/风险/替代方案说明）、
//!   `need_clarification` 缺少问题或给出计划修改、无测试记录却声称已执行测试等；
//! - **警告**（[`ValidationReport::warnings`]）：基于文档化启发式策略的提示（仅提及风格的驳回、
//!   部分接受的合理/不合理部分或替代方案差异表述不清、证据标记为推断、批注锚点已 Stale 等）。
//!
//! 只能机械检查的部分在此实现；语义是否真正成立（例如理由是否技术上正确）无法机械判定，
//! 见 `docs/AI-REVIEW-POLICY.md` v0.2 第 12 节。启发式关键词表集中定义在本模块顶部并在该文档中说明。

use std::collections::BTreeMap;

use rw_core::{
    AiAssessment, Annotation, AnnotationId, AssessmentVerdict, DomainError, Evidence, EvidenceKind,
    VersionId,
};
use serde::{Deserialize, Serialize};

use crate::error::AssessmentError;
use crate::wire::{AssessmentDocument, parse_assessment_document};

/// 已执行的测试/检查记录（用于判断“声称执行测试”是否有记录支撑）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRecord {
    /// 实际执行的命令。
    pub command: String,
    /// 进程退出码。
    pub exit_code: i32,
    /// 输出摘要。
    pub output_summary: String,
}

impl TestRecord {
    /// 记录是否代表实际执行且通过的测试（退出码为 0）。
    ///
    /// 失败记录（非 0 退出码）不能用来支撑任何“测试通过 / 已运行测试”声明。
    pub const fn is_passing(&self) -> bool {
        self.exit_code == 0
    }

    /// 记录命令是否看起来像测试/基准命令（用于判断与测试声明的相关性）。
    pub fn is_test_command(&self) -> bool {
        command_looks_like_test(&self.command)
    }
}

/// 只读代码来源：为证据校验与上下文构建提供指定版本的文本行。
///
/// 路径参数是已通过 [`is_safe_relative_path`] 检查的相对路径（`/` 分隔）。
pub trait SourceProvider {
    /// 指定版本中文件的行数；版本或文件不存在时返回 `None`。
    fn line_count(&self, version_id: &VersionId, path: &str) -> Option<usize>;

    /// 读取指定版本中文件的全部行（0 起始下标，不含行尾换行）；不存在时返回 `None`。
    fn read_lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>>;

    /// 附加到本次评估的测试记录；默认没有记录（因此任何“已执行测试”的声明都会被拒绝）。
    fn test_records(&self) -> &[TestRecord] {
        &[]
    }
}

/// 内存实现的 [`SourceProvider`]，供测试、固定案例集与离线校验使用。
#[derive(Debug, Clone, Default)]
pub struct InMemorySource {
    version_id: Option<VersionId>,
    files: BTreeMap<String, Vec<String>>,
    test_records: Vec<TestRecord>,
}

impl InMemorySource {
    /// 为指定版本创建空来源。
    pub fn new(version_id: VersionId) -> Self {
        Self {
            version_id: Some(version_id),
            files: BTreeMap::new(),
            test_records: Vec::new(),
        }
    }

    /// 从 `(路径, 行列表)` 集合创建来源。
    pub fn from_files(
        version_id: VersionId,
        files: impl IntoIterator<Item = (String, Vec<String>)>,
    ) -> Self {
        Self {
            version_id: Some(version_id),
            files: files.into_iter().collect(),
            test_records: Vec::new(),
        }
    }

    /// 添加或覆盖一个文件的行列表（链式）。
    pub fn with_file(mut self, path: impl Into<String>, lines: Vec<String>) -> Self {
        self.files.insert(path.into(), lines);
        self
    }

    /// 按整段文本添加文件（使用 [`rw_annotation::split_lines`] 切分，链式）。
    pub fn with_text(mut self, path: impl Into<String>, text: &str) -> Self {
        let lines = rw_annotation::split_lines(text)
            .into_iter()
            .map(str::to_owned)
            .collect();
        self.files.insert(path.into(), lines);
        self
    }

    /// 添加测试记录（链式）；只有实际执行、通过且与声明相关的记录才能支撑测试声明。
    pub fn with_test_records(mut self, records: Vec<TestRecord>) -> Self {
        self.test_records = records;
        self
    }
}

impl SourceProvider for InMemorySource {
    fn line_count(&self, version_id: &VersionId, path: &str) -> Option<usize> {
        if self.version_id.as_ref() != Some(version_id) {
            return None;
        }
        self.files.get(path).map(Vec::len)
    }

    fn read_lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>> {
        if self.version_id.as_ref() != Some(version_id) {
            return None;
        }
        self.files.get(path).cloned()
    }

    fn test_records(&self) -> &[TestRecord] {
        &self.test_records
    }
}

/// 校验问题的稳定代码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationCode {
    /// 置信度不是有限数或不在 `0.0..=1.0`。
    ConfidenceOutOfRange,
    /// `intent` 为空。
    EmptyIntent,
    /// `reasoning_summary` 为空。
    EmptyReasoning,
    /// 非澄清结论缺少证据。
    MissingEvidence,
    /// 证据描述为空。
    EmptyEvidenceDescription,
    /// 证据路径未通过路径安全规则。
    UnsafeEvidencePath,
    /// 证据文件在被评估版本中不存在。
    UnknownEvidenceFile,
    /// 证据行范围非法（`start_line == 0` 或 `start_line > end_line`）。
    InvalidEvidenceRange,
    /// 证据行号超过文件总行数。
    EvidenceLineOutOfRange,
    /// 非澄清结论没有任何标记为事实（`fact`）的证据。
    EvidenceNotFact,
    /// 证据条目本身标记为推断（应放入 `inferences` 或补充事实证据）。
    InferenceInEvidence,
    /// 驳回结论没有列出任何风险。
    MissingRisks,
    /// 部分接受缺少替代方案。
    MissingAlternative,
    /// 驳回未给出替代方案，且理由中没有明确说明“没有替代方案”。
    MissingAlternativeStatement,
    /// 需要澄清但没有提出任何问题。
    MissingQuestions,
    /// 澄清问题为空白。
    EmptyQuestion,
    /// 澄清问题过于笼统（如仅写“信息不足”）。
    VagueQuestion,
    /// 接受 / 部分接受缺少计划修改内容。
    MissingPlannedChanges,
    /// 计划修改条目为空。
    EmptyPlannedChange,
    /// 需要澄清却给出了计划修改内容。
    PlannedChangeOnClarification,
    /// 仅接受结论允许 `requires_human_decision = false`。
    HumanDecisionRequired,
    /// 批注已形成人工确认指令（AgreeWithAi / Override）或处于不能重新评估的状态，禁止追加评估。
    AssessmentNotAllowed,
    /// 声称已执行测试/基准，但没有附加测试记录（禁止伪造测试结果）。
    UnverifiedTestClaim,
    /// 驳回理由只涉及代码风格/个人偏好（启发式，政策上无效）。
    StyleOnlyRejection,
    /// 部分接受的理由没有同时体现“合理部分”与“不合理部分”（启发式警告）。
    PartialReasoningUnclear,
    /// 替代方案或理由未说明与原批注的区别（启发式警告）。
    AlternativeDifferenceUnclear,
    /// 非澄清结论填写了澄清问题（警告）。
    QuestionsOnNonClarification,
    /// 批注锚点已失效，评估仍给出非澄清结论（启发式警告）。
    StaleAnnotation,
    /// 评估 ID 为空。
    EmptyAssessmentId,
    /// `comment_id` 为空。
    EmptyCommentId,
    /// `comment_id` 是合法 UUID 但不是被校验批注的 ID。
    CommentIdMismatch,
    /// 推断陈述为空。
    EmptyInferenceStatement,
    /// 关系声明的另一条批注 ID 为空。
    EmptyDeclaredRelationTarget,
    /// 关系声明指向自己。
    SelfRelation,
    /// 关系说明为空。
    EmptyRelationExplanation,
}

impl ValidationCode {
    /// 稳定的 snake_case 标识（与固定案例集 fixture 的期望代码一致）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ConfidenceOutOfRange => "confidence_out_of_range",
            Self::EmptyIntent => "empty_intent",
            Self::EmptyReasoning => "empty_reasoning",
            Self::MissingEvidence => "missing_evidence",
            Self::EmptyEvidenceDescription => "empty_evidence_description",
            Self::UnsafeEvidencePath => "unsafe_evidence_path",
            Self::UnknownEvidenceFile => "unknown_evidence_file",
            Self::InvalidEvidenceRange => "invalid_evidence_range",
            Self::EvidenceLineOutOfRange => "evidence_line_out_of_range",
            Self::EvidenceNotFact => "evidence_not_fact",
            Self::InferenceInEvidence => "inference_in_evidence",
            Self::MissingRisks => "missing_risks",
            Self::MissingAlternative => "missing_alternative",
            Self::MissingAlternativeStatement => "missing_alternative_statement",
            Self::MissingQuestions => "missing_questions",
            Self::EmptyQuestion => "empty_question",
            Self::VagueQuestion => "vague_question",
            Self::MissingPlannedChanges => "missing_planned_changes",
            Self::EmptyPlannedChange => "empty_planned_change",
            Self::PlannedChangeOnClarification => "planned_change_on_clarification",
            Self::HumanDecisionRequired => "human_decision_required",
            Self::AssessmentNotAllowed => "assessment_not_allowed",
            Self::UnverifiedTestClaim => "unverified_test_claim",
            Self::StyleOnlyRejection => "style_only_rejection",
            Self::PartialReasoningUnclear => "partial_reasoning_unclear",
            Self::AlternativeDifferenceUnclear => "alternative_difference_unclear",
            Self::QuestionsOnNonClarification => "questions_on_non_clarification",
            Self::StaleAnnotation => "stale_annotation",
            Self::EmptyAssessmentId => "empty_assessment_id",
            Self::EmptyCommentId => "empty_comment_id",
            Self::CommentIdMismatch => "comment_id_mismatch",
            Self::EmptyInferenceStatement => "empty_inference_statement",
            Self::EmptyDeclaredRelationTarget => "empty_declared_relation_target",
            Self::SelfRelation => "self_relation",
            Self::EmptyRelationExplanation => "empty_relation_explanation",
        }
    }
}

/// 一条校验问题（错误或警告）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    /// 稳定的问题代码。
    pub code: ValidationCode,
    /// 面向人工的中文说明。
    pub message: String,
    /// 相关字段（如 `evidence[0]`、`alternative`），便于 UI 定位。
    #[serde(default)]
    pub field: Option<String>,
}

/// 评估校验报告：区分硬错误（评估无效）与策略警告。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationReport {
    /// 使评估无效的硬错误。
    pub errors: Vec<ValidationIssue>,
    /// 不使评估无效、但提示违反政策倾向的警告。
    pub warnings: Vec<ValidationIssue>,
}

impl ValidationReport {
    /// 创建空报告。
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否没有任何硬错误（警告不视为无效）。
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// 是否既无错误也无警告。
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty() && self.warnings.is_empty()
    }

    /// 所有错误代码（按出现顺序）。
    pub fn error_codes(&self) -> Vec<&'static str> {
        self.errors
            .iter()
            .map(|issue| issue.code.as_str())
            .collect()
    }

    /// 所有警告代码（按出现顺序）。
    pub fn warning_codes(&self) -> Vec<&'static str> {
        self.warnings
            .iter()
            .map(|issue| issue.code.as_str())
            .collect()
    }

    fn push_error(
        &mut self,
        code: ValidationCode,
        message: impl Into<String>,
        field: Option<&str>,
    ) {
        self.errors.push(ValidationIssue {
            code,
            message: message.into(),
            field: field.map(str::to_owned),
        });
    }

    fn push_warning(
        &mut self,
        code: ValidationCode,
        message: impl Into<String>,
        field: Option<&str>,
    ) {
        self.warnings.push(ValidationIssue {
            code,
            message: message.into(),
            field: field.map(str::to_owned),
        });
    }
}

// ---------------------------------------------------------------------------
// 文档化的启发式关键词表与阈值（见 docs/AI-REVIEW-POLICY.md v0.2 第 12 节）
// ---------------------------------------------------------------------------

/// 仅涉及风格/个人偏好的关键词（用于“仅以风格驳回”的启发式警告）。
pub const STYLE_ONLY_KEYWORDS: &[&str] = &[
    "风格",
    "命名",
    "缩进",
    "格式",
    "排版",
    "可读性",
    "美观",
    "个人偏好",
    "偏好",
    "习惯",
    "优雅",
    "style",
    "naming",
    "indent",
    "formatting",
    "readability",
    "preference",
    "aesthetic",
];

/// 代表技术依据的关键词：同时出现时不触发“仅风格驳回”警告。
pub const TECHNICAL_KEYWORDS: &[&str] = &[
    "错误",
    "缺陷",
    "bug",
    "崩溃",
    "panic",
    "数据竞争",
    "竞态",
    "race",
    "死锁",
    "deadlock",
    "阻塞",
    "锁",
    "lock",
    "安全",
    "unsafe",
    "架构",
    "architecture",
    "依赖",
    "dependency",
    "性能",
    "performance",
    "泄漏",
    "leak",
    "异常",
    "溢出",
    "overflow",
    "越界",
    "未定义",
    "契约",
    "contract",
    "接口",
    "类型",
    "兼容",
    "破坏",
    "功能",
    "测试",
    "test",
    "编译",
    "compile",
    "逻辑",
    "条件",
    "空指针",
    "null",
    "复杂度",
    "分配",
];

/// 部分接受理由中“合理部分”的标记（“不合理”会先被剔除以免误判）。
pub const PARTIAL_REASONABLE_MARKERS: &[&str] = &[
    "合理",
    "确实",
    "存在",
    "属实",
    "成立",
    "正确",
    "reasonable",
    "valid",
    "indeed",
    "confirmed",
];

/// 部分接受理由中“不合理部分 / 但书”的标记。
pub const PARTIAL_UNREASONABLE_MARKERS: &[&str] = &[
    "不合理",
    "不建议",
    "不应",
    "不宜",
    "不恰当",
    "不可取",
    "然而",
    "但",
    "不过",
    "问题在于",
    "unreasonable",
    "not recommended",
    "however",
    "but ",
    "instead",
];

/// 表示替代方案与原批注存在区别的标记。
pub const DIFFERENCE_MARKERS: &[&str] = &[
    "区别",
    "不同",
    "而不是",
    "而非",
    "替代",
    "改为",
    "保留",
    "但",
    "不过",
    "instead",
    "rather than",
    "difference",
    "differs",
    "however",
    "but ",
];

/// 驳回理由中明确回答“没有替代方案”的标记。
pub const NO_ALTERNATIVE_MARKERS: &[&str] = &[
    "无替代",
    "没有替代",
    "不存在替代",
    "无可行替代",
    "没有更合适",
    "没有其他替代",
    "无需替代",
    "不必替代",
    "no alternative",
    "no better alternative",
    "no viable alternative",
    "without alternative",
];

/// 锚点失效时允许继续给出非澄清结论的“无法验证”标记。
pub const UNABLE_TO_VERIFY_MARKERS: &[&str] = &[
    "无法验证",
    "无法确认",
    "锚点失效",
    "stale",
    "unable to verify",
    "cannot verify",
];

/// 笼统的澄清问题（禁止只写这类问题）。
pub const VAGUE_QUESTION_PHRASES: &[&str] = &[
    "不清楚",
    "信息不足",
    "需要更多信息",
    "请补充信息",
    "补充信息",
    "请说明",
    "more info",
    "unclear",
    "need more information",
    "please clarify",
];

/// 否定前缀（用于识别“未运行测试”这类如实陈述）。
const NEGATION_MARKERS: &[&str] = &["未", "没", "无", "不", "非", "not", "no ", "without"];

/// 表示已执行动作的中文动词（后面紧跟测试/基准等名词时构成测试声明）。
const TEST_CLAIM_VERBS: &[&str] = &[
    "已运行",
    "已执行",
    "已经运行",
    "已经执行",
    "运行了",
    "执行了",
];

/// 断言测试/基准结果的中英文短语。
const TEST_CLAIM_PHRASES: &[&str] = &[
    "测试通过",
    "测试已通过",
    "验证通过",
    "实测",
    "tests passed",
    "test passed",
    "benchmark shows",
    "benchmark showed",
    "benchmark confirmed",
    "verified by running",
    "ran cargo test",
    "ran the tests",
    "i ran the tests",
    "measured a speedup",
];

/// 测试声明中表示测试/基准的名词。
const TEST_CLAIM_NOUNS: &[&str] = &["测试", "基准", "验证", "test", "bench", "benchmark"];

// ---------------------------------------------------------------------------
// 公共校验入口
// ---------------------------------------------------------------------------

/// 校验核心 [`AiAssessment`]：置信度、意图/理由、证据、四态必备字段（核心字段范围内）、
/// 伪造测试声明与 Stale 批注提示。
///
/// `planned_changes`、`inferences`、`relations`、`comment_id` 不在 [`AiAssessment`] 中，
/// 如需一并校验请使用 [`validate_document`]。
pub fn validate(
    assessment: &AiAssessment,
    annotation: &Annotation,
    source: &dyn SourceProvider,
) -> ValidationReport {
    validate_with_authorization(assessment, annotation, source, false)
}

/// 按 Session 授权策略校验核心 [`AiAssessment`]。
///
/// `auto_execute_authorized` 表示 Session 是否已显式授权对该批注自动执行；默认（`false`）要求
/// `requires_human_decision = true`。只有 `accepted` 且显式授权时才允许 `false`（spec §6.2 A）。
pub fn validate_with_authorization(
    assessment: &AiAssessment,
    annotation: &Annotation,
    source: &dyn SourceProvider,
    auto_execute_authorized: bool,
) -> ValidationReport {
    validate_inner(
        assessment,
        annotation,
        source,
        None,
        auto_execute_authorized,
    )
}

/// 校验完整评估文档（核心评估 + `planned_changes` / `inferences` / `relations` /
/// `comment_id` / `assessment_id`）。
///
/// 推荐导入流程：`parse_assessment_document` → `validate_document` → 有效时把
/// `document.assessment` 交给 `Annotation::add_assessment`。
/// 默认按“必须人工确认”的授权策略校验（`requires_human_decision = false` 会被拒绝）。
pub fn validate_document(
    document: &AssessmentDocument,
    annotation: &Annotation,
    source: &dyn SourceProvider,
) -> ValidationReport {
    validate_document_with_authorization(document, annotation, source, false)
}

/// 按 Session 授权策略校验完整评估文档（`auto_execute_authorized` 语义同
/// [`validate_with_authorization`]）。
pub fn validate_document_with_authorization(
    document: &AssessmentDocument,
    annotation: &Annotation,
    source: &dyn SourceProvider,
    auto_execute_authorized: bool,
) -> ValidationReport {
    validate_inner(
        &document.assessment,
        annotation,
        source,
        Some(document),
        auto_execute_authorized,
    )
}

/// 严格解析评估文档并立即执行完整校验（`parse_assessment_document` + `validate_document`）。
///
/// 返回解析后的文档与 [`ValidationReport`]；调用方应只在 `report.is_valid()` 时导入
/// `document.assessment`。
pub fn parse_and_validate(
    json: &str,
    annotation: &Annotation,
    source: &dyn SourceProvider,
) -> Result<(AssessmentDocument, ValidationReport), AssessmentError> {
    let document = parse_assessment_document(json)?;
    let report = validate_document(&document, annotation, source);
    Ok((document, report))
}

fn validate_inner(
    assessment: &AiAssessment,
    annotation: &Annotation,
    source: &dyn SourceProvider,
    document: Option<&AssessmentDocument>,
    auto_execute_authorized: bool,
) -> ValidationReport {
    let mut report = ValidationReport::new();
    check_annotation_state(annotation, &mut report);
    check_basics(assessment, auto_execute_authorized, &mut report);
    check_evidence(assessment, annotation.version_id(), source, &mut report);
    check_verdict_fields(assessment, document, &mut report);
    if let Some(document) = document {
        check_document_fields(document, annotation, &mut report);
    }
    check_test_claims(assessment, source, &mut report);
    check_staleness(assessment, annotation, &mut report);
    report
}

fn check_annotation_state(annotation: &Annotation, report: &mut ValidationReport) {
    if !annotation.can_accept_new_assessment() {
        report.push_error(
            ValidationCode::AssessmentNotAllowed,
            "批注已有人工确认决策或处于不可重新评估的状态，禁止追加 AI 评估；需人工先请求重新评估或修改批注",
            None,
        );
    }
}

fn check_basics(
    assessment: &AiAssessment,
    auto_execute_authorized: bool,
    report: &mut ValidationReport,
) {
    if let Err(DomainError::InvalidConfidence { .. }) = assessment.validate() {
        report.push_error(
            ValidationCode::ConfidenceOutOfRange,
            format!(
                "confidence 必须是 0.0–1.0 的有限数，当前为 {}",
                assessment.confidence
            ),
            Some("confidence"),
        );
    }
    if assessment.intent.trim().is_empty() {
        report.push_error(
            ValidationCode::EmptyIntent,
            "intent 不能为空：必须说明 AI 对人工修改意图的理解",
            Some("intent"),
        );
    }
    if assessment.reasoning_summary.trim().is_empty() {
        report.push_error(
            ValidationCode::EmptyReasoning,
            "reasoning_summary 不能为空：必须给出技术判断理由",
            Some("reasoning_summary"),
        );
    }
    if !assessment.requires_human_decision {
        if assessment.verdict != AssessmentVerdict::Accepted {
            report.push_error(
                ValidationCode::HumanDecisionRequired,
                "只有 accepted 结论允许 requires_human_decision = false",
                Some("requires_human_decision"),
            );
        } else if !auto_execute_authorized {
            report.push_error(
                ValidationCode::HumanDecisionRequired,
                "requires_human_decision = false 需要 Session 显式授权自动执行该批注；默认必须等待人工确认",
                Some("requires_human_decision"),
            );
        }
    }
}

fn check_evidence(
    assessment: &AiAssessment,
    version_id: VersionId,
    source: &dyn SourceProvider,
    report: &mut ValidationReport,
) {
    for (index, item) in assessment.evidence.iter().enumerate() {
        let field = format!("evidence[{index}]");
        check_evidence_item(item, version_id, source, &field, report);
    }
}

fn check_evidence_item(
    item: &Evidence,
    version_id: VersionId,
    source: &dyn SourceProvider,
    field: &str,
    report: &mut ValidationReport,
) {
    if item.description.trim().is_empty() {
        report.push_error(
            ValidationCode::EmptyEvidenceDescription,
            "证据 description 不能为空，必须说明该位置代码证明了什么",
            Some(field),
        );
    }
    if item.kind == EvidenceKind::Inference {
        report.push_warning(
            ValidationCode::InferenceInEvidence,
            "证据标记为 inference：推断应放入 inferences，或在正文中说明其为假设",
            Some(field),
        );
    }
    if !is_safe_relative_path(&item.file) {
        report.push_error(
            ValidationCode::UnsafeEvidencePath,
            format!("证据路径不安全（必须为 / 分隔的相对路径）: {}", item.file),
            Some(field),
        );
        return;
    }
    let Some(line_count) = source.line_count(&version_id, &item.file) else {
        report.push_error(
            ValidationCode::UnknownEvidenceFile,
            format!("证据文件在被评估版本中不存在: {}", item.file),
            Some(field),
        );
        return;
    };
    if item.start_line < 1 || item.start_line > item.end_line {
        report.push_error(
            ValidationCode::InvalidEvidenceRange,
            format!(
                "证据行范围非法: {}-{}（要求 1 <= start_line <= end_line）",
                item.start_line, item.end_line
            ),
            Some(field),
        );
        return;
    }
    if item.end_line as usize > line_count {
        report.push_error(
            ValidationCode::EvidenceLineOutOfRange,
            format!(
                "证据行范围 {}-{} 超出文件 {} 的总行数 {line_count}",
                item.start_line, item.end_line, item.file
            ),
            Some(field),
        );
    }
}

fn check_verdict_fields(
    assessment: &AiAssessment,
    document: Option<&AssessmentDocument>,
    report: &mut ValidationReport,
) {
    match assessment.verdict {
        AssessmentVerdict::Accepted => {
            check_code_evidence(assessment, report);
            check_planned_changes(document, report);
            warn_questions_on_non_clarification(assessment, report);
        }
        AssessmentVerdict::PartiallyAccepted => {
            check_code_evidence(assessment, report);
            check_partial_alternative(assessment, report);
            check_planned_changes(document, report);
            check_partial_reasoning(assessment, report);
            warn_questions_on_non_clarification(assessment, report);
        }
        AssessmentVerdict::Rejected => check_rejected_fields(assessment, report),
        AssessmentVerdict::NeedClarification => {
            check_clarification_fields(assessment, document, report);
        }
    }
}

fn has_fact_evidence(assessment: &AiAssessment) -> bool {
    assessment
        .evidence
        .iter()
        .any(|item| item.kind == EvidenceKind::Fact)
}

fn check_code_evidence(assessment: &AiAssessment, report: &mut ValidationReport) {
    if assessment.evidence.is_empty() {
        report.push_error(
            ValidationCode::MissingEvidence,
            "该结论至少需要一条指向真实文件与行的代码证据",
            Some("evidence"),
        );
    } else if !has_fact_evidence(assessment) {
        report.push_error(
            ValidationCode::EvidenceNotFact,
            "至少需要一条标记为 fact 的事实证据，不能只列出推断",
            Some("evidence"),
        );
    }
}

fn check_planned_changes(document: Option<&AssessmentDocument>, report: &mut ValidationReport) {
    let Some(document) = document else {
        return;
    };
    if document.planned_changes.is_empty() {
        report.push_error(
            ValidationCode::MissingPlannedChanges,
            "accepted / partially_accepted 必须给出非空的 planned_changes",
            Some("planned_changes"),
        );
        return;
    }
    for (index, item) in document.planned_changes.iter().enumerate() {
        if item.trim().is_empty() {
            report.push_error(
                ValidationCode::EmptyPlannedChange,
                "planned_changes 条目不能为空",
                Some(&format!("planned_changes[{index}]")),
            );
        }
    }
}

fn non_empty_text(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

fn check_partial_alternative(assessment: &AiAssessment, report: &mut ValidationReport) {
    if !non_empty_text(assessment.alternative.as_deref()) {
        report.push_error(
            ValidationCode::MissingAlternative,
            "partially_accepted 必须给出非空的 alternative",
            Some("alternative"),
        );
    }
}

fn check_partial_reasoning(assessment: &AiAssessment, report: &mut ValidationReport) {
    let reasoning = assessment.reasoning_summary.as_str();
    let positive_source = reasoning
        .to_lowercase()
        .replace("不合理", "")
        .replace("unreasonable", "")
        .replace("not reasonable", "");
    let has_reasonable = text_contains_any(&positive_source, PARTIAL_REASONABLE_MARKERS);
    let has_unreasonable = text_contains_any(reasoning, PARTIAL_UNREASONABLE_MARKERS);
    if !has_reasonable || !has_unreasonable {
        report.push_warning(
            ValidationCode::PartialReasoningUnclear,
            "部分接受的理由应分别说明合理部分与不合理部分（启发式检查）",
            Some("reasoning_summary"),
        );
    }
    let combined = format!(
        "{}\n{}",
        reasoning,
        assessment.alternative.as_deref().unwrap_or("")
    );
    if !text_contains_any(&combined, DIFFERENCE_MARKERS) {
        report.push_warning(
            ValidationCode::AlternativeDifferenceUnclear,
            "替代方案应说明与原始批注要求的区别（启发式检查）",
            Some("alternative"),
        );
    }
}

fn check_rejected_fields(assessment: &AiAssessment, report: &mut ValidationReport) {
    check_code_evidence(assessment, report);
    if !assessment.risks.iter().any(|risk| !risk.trim().is_empty()) {
        report.push_error(
            ValidationCode::MissingRisks,
            "rejected 必须列出潜在风险（不得为空数组）",
            Some("risks"),
        );
    }
    if !non_empty_text(assessment.alternative.as_deref())
        && !text_contains_any(&assessment.reasoning_summary, NO_ALTERNATIVE_MARKERS)
    {
        report.push_error(
            ValidationCode::MissingAlternativeStatement,
            "rejected 必须给出替代方案，或在 reasoning_summary 中明确说明不存在替代方案",
            Some("alternative"),
        );
    }
    if is_style_only_rejection(assessment) {
        report.push_warning(
            ValidationCode::StyleOnlyRejection,
            "驳回理由只提及代码风格/个人偏好：禁止仅因风格偏好驳回（启发式警告）",
            Some("reasoning_summary"),
        );
    }
    warn_questions_on_non_clarification(assessment, report);
}

fn check_clarification_fields(
    assessment: &AiAssessment,
    document: Option<&AssessmentDocument>,
    report: &mut ValidationReport,
) {
    if assessment.questions.is_empty() {
        report.push_error(
            ValidationCode::MissingQuestions,
            "need_clarification 必须给出至少一个具体的澄清问题",
            Some("clarification_questions"),
        );
    }
    for (index, question) in assessment.questions.iter().enumerate() {
        let field = format!("clarification_questions[{index}]");
        if question.trim().is_empty() {
            report.push_error(
                ValidationCode::EmptyQuestion,
                "澄清问题不能为空",
                Some(&field),
            );
        } else if is_vague_question(question) {
            report.push_error(
                ValidationCode::VagueQuestion,
                "澄清问题过于笼统，必须具体、可回答",
                Some(&field),
            );
        }
    }
    if let Some(document) = document
        && !document.planned_changes.is_empty()
    {
        report.push_error(
            ValidationCode::PlannedChangeOnClarification,
            "need_clarification 不得给出 planned_changes（澄清前禁止执行修改）",
            Some("planned_changes"),
        );
    }
}

fn warn_questions_on_non_clarification(assessment: &AiAssessment, report: &mut ValidationReport) {
    if !assessment.questions.is_empty() {
        report.push_warning(
            ValidationCode::QuestionsOnNonClarification,
            "非 need_clarification 结论通常不应填写 clarification_questions",
            Some("clarification_questions"),
        );
    }
}

fn check_document_fields(
    document: &AssessmentDocument,
    annotation: &Annotation,
    report: &mut ValidationReport,
) {
    if document.assessment_id.trim().is_empty() {
        report.push_error(
            ValidationCode::EmptyAssessmentId,
            "assessment_id 不能为空",
            Some("assessment_id"),
        );
    }
    if document.comment_id.trim().is_empty() {
        report.push_error(
            ValidationCode::EmptyCommentId,
            "comment_id 不能为空",
            Some("comment_id"),
        );
    } else if let Ok(id) = AnnotationId::parse(&document.comment_id)
        && id != annotation.id()
    {
        report.push_error(
            ValidationCode::CommentIdMismatch,
            "comment_id 解析为 UUID 但不是被校验的批注 ID",
            Some("comment_id"),
        );
    }
    for (index, inference) in document.inferences.iter().enumerate() {
        if inference.statement.trim().is_empty() {
            report.push_error(
                ValidationCode::EmptyInferenceStatement,
                "inferences[].statement 不能为空",
                Some(&format!("inferences[{index}].statement")),
            );
        }
    }
    for (index, relation) in document.relations.iter().enumerate() {
        if relation.other_comment_id.trim().is_empty() {
            report.push_error(
                ValidationCode::EmptyDeclaredRelationTarget,
                "relations[].other_comment_id 不能为空",
                Some(&format!("relations[{index}].other_comment_id")),
            );
        } else if relation.other_comment_id == document.comment_id {
            report.push_error(
                ValidationCode::SelfRelation,
                "relations[] 不能指向批注自身",
                Some(&format!("relations[{index}].other_comment_id")),
            );
        }
        if relation.explanation.trim().is_empty() {
            report.push_error(
                ValidationCode::EmptyRelationExplanation,
                "relations[].explanation 不能为空",
                Some(&format!("relations[{index}].explanation")),
            );
        }
    }
}

fn check_test_claims(
    assessment: &AiAssessment,
    source: &dyn SourceProvider,
    report: &mut ValidationReport,
) {
    let records = source.test_records();
    let mut texts: Vec<(&str, &str)> = vec![
        ("reasoning_summary", assessment.reasoning_summary.as_str()),
        ("intent", assessment.intent.as_str()),
    ];
    if let Some(alternative) = assessment.alternative.as_deref() {
        texts.push(("alternative", alternative));
    }
    for (index, risk) in assessment.risks.iter().enumerate() {
        if contains_test_claim(risk) && !claim_supported_by_records(risk, records) {
            report.push_error(
                ValidationCode::UnverifiedTestClaim,
                "声称已执行测试/基准并通过，但没有与之匹配的已执行且通过的测试记录（禁止伪造测试结果）",
                Some(&format!("risks[{index}]")),
            );
            return;
        }
    }
    for (index, item) in assessment.evidence.iter().enumerate() {
        if contains_test_claim(&item.description)
            && !claim_supported_by_records(&item.description, records)
        {
            report.push_error(
                ValidationCode::UnverifiedTestClaim,
                "声称已执行测试/基准并通过，但没有与之匹配的已执行且通过的测试记录（禁止伪造测试结果）",
                Some(&format!("evidence[{index}].description")),
            );
            return;
        }
    }
    for (field, text) in texts {
        if contains_test_claim(text) && !claim_supported_by_records(text, records) {
            report.push_error(
                ValidationCode::UnverifiedTestClaim,
                "声称已执行测试/基准并通过，但没有与之匹配的已执行且通过的测试记录（禁止伪造测试结果）",
                Some(field),
            );
            return;
        }
    }
}

/// 已知命令名（用于识别声明中明确指定的命令/工具）。
const KNOWN_TEST_COMMAND_CLI_HINTS: &[&str] = &[
    "cargo test",
    "cargo nextest",
    "cargo bench",
    "cargo clippy",
    "cargo check",
    "cargo build",
    "pytest",
    "go test",
    "npm test",
    "pnpm test",
    "yarn test",
    "dotnet test",
    "ctest",
    "jest",
    "vitest",
    "mocha",
    "rspec",
];

/// 测试/基准命令关键字（用于识别记录命令是否与测试声明相关）。
const TEST_COMMAND_KEYWORDS: &[&str] = &["test", "spec", "bench", "jest", "mocha", "junit"];

/// 基准/性能测量声明关键词。
const BENCHMARK_CLAIM_MARKERS: &[&str] =
    &["基准", "benchmark", "bench", "实测", "measured a speedup"];

fn command_looks_like_test(command: &str) -> bool {
    let lower = command.to_lowercase();
    TEST_COMMAND_KEYWORDS
        .iter()
        .any(|keyword| lower.contains(keyword))
}

fn command_looks_like_benchmark(command: &str) -> bool {
    let lower = command.to_lowercase();
    ["bench", "基准", "criterion"]
        .iter()
        .any(|keyword| lower.contains(keyword))
}

fn claim_requires_benchmark(claim_text: &str) -> bool {
    let lower = claim_text.to_lowercase();
    if !BENCHMARK_CLAIM_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return false;
    }
    let mut stripped = lower;
    for marker in [
        "基准测试",
        "基准",
        "benchmark",
        "bench",
        "实测",
        "measured a speedup",
    ] {
        stripped = stripped.replace(marker, " ");
    }
    !contains_test_claim(&stripped)
}

fn claimed_commands(claim_text: &str) -> Vec<&'static str> {
    let lower = claim_text.to_lowercase();
    KNOWN_TEST_COMMAND_CLI_HINTS
        .iter()
        .copied()
        .filter(|command| lower.contains(command))
        .collect()
}

/// 是否存在**实际执行、通过且与声明相关**的测试记录支撑该声明。
///
/// - 失败记录（`exit_code != 0`）永远不能支撑“测试通过/已运行测试”；
/// - 声明中明确提到命令（如 `cargo test`）时，记录命令必须包含该命令；
/// - 未明确命令时，记录命令必须看起来是测试/基准命令（而不是无关的普通构建/脚本）。
fn claim_supported_by_records(claim_text: &str, records: &[TestRecord]) -> bool {
    let claimed = claimed_commands(claim_text);
    let benchmark_only = claimed.is_empty() && claim_requires_benchmark(claim_text);
    records
        .iter()
        .filter(|record| record.is_passing())
        .any(|record| {
            let command = record.command.to_lowercase();
            if claimed.is_empty() {
                if benchmark_only {
                    command_looks_like_benchmark(&command)
                } else {
                    record.is_test_command()
                }
            } else {
                claimed.iter().any(|hint| command.contains(hint))
            }
        })
}

fn check_staleness(
    assessment: &AiAssessment,
    annotation: &Annotation,
    report: &mut ValidationReport,
) {
    if annotation.is_stale()
        && assessment.verdict != AssessmentVerdict::NeedClarification
        && !text_contains_any(&assessment.reasoning_summary, UNABLE_TO_VERIFY_MARKERS)
    {
        report.push_warning(
            ValidationCode::StaleAnnotation,
            "批注锚点已失效（Stale），但评估未请求澄清也未说明无法验证的位置",
            Some("reasoning_summary"),
        );
    }
}

// ---------------------------------------------------------------------------
// 路径安全、启发式文本检查（公开供其他 crate 与固定案例集复用）
// ---------------------------------------------------------------------------

/// 检查相对路径是否符合协议路径安全规则（`docs/AGENT-PROTOCOL.md` §7.3）：
/// 非空、无控制字符、`/` 分隔、相对路径、无 `.` / `..` / 空段、无 `:`（ADS/盘符）、
/// 无 `< > " | ? *`、路径段不以点或空格结尾、不是 Windows 保留设备名。
pub fn is_safe_relative_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    if path.chars().any(|ch| ch.is_control()) {
        return false;
    }
    if path
        .chars()
        .any(|ch| matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    path.split('/').all(is_safe_segment)
}

fn is_safe_segment(segment: &str) -> bool {
    if segment.is_empty() || segment == "." || segment == ".." {
        return false;
    }
    if segment.ends_with(' ') || segment.ends_with('.') {
        return false;
    }
    let base = segment.split('.').next().unwrap_or("");
    let upper = base.trim_end_matches([' ', '.']).to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    if let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        && rest.len() == 1
        && rest.starts_with(|c: char| ('1'..='9').contains(&c))
    {
        return false;
    }
    true
}

/// 文本（不区分英文大小写）是否包含任一标记。
pub fn text_contains_any(text: &str, markers: &[&str]) -> bool {
    let lower = text.to_lowercase();
    markers
        .iter()
        .any(|marker| lower.contains(&marker.to_lowercase()))
}

fn is_style_only_rejection(assessment: &AiAssessment) -> bool {
    if assessment.verdict != AssessmentVerdict::Rejected {
        return false;
    }
    let mut combined = assessment.reasoning_summary.clone();
    for item in &assessment.evidence {
        combined.push('\n');
        combined.push_str(&item.description);
    }
    text_contains_any(&combined, STYLE_ONLY_KEYWORDS)
        && !text_contains_any(&combined, TECHNICAL_KEYWORDS)
}

fn normalized_question(question: &str) -> String {
    question
        .trim()
        .trim_matches(|ch: char| ch.is_whitespace() || "?!？。.,，;；".contains(ch))
        .to_lowercase()
}

fn is_vague_question(question: &str) -> bool {
    let normalized = normalized_question(question);
    if normalized.chars().count() < 4 {
        return true;
    }
    VAGUE_QUESTION_PHRASES
        .iter()
        .any(|phrase| normalized == *phrase)
}

fn lookbehind_is_negated(text: &str, byte_index: usize) -> bool {
    let prefix = &text[..byte_index];
    let window: String = prefix
        .chars()
        .rev()
        .take(10)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let lower = window.to_lowercase();
    NEGATION_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn char_window_end(text: &str, start: usize, chars: usize) -> usize {
    text[start..]
        .char_indices()
        .nth(chars)
        .map_or(text.len(), |(offset, _)| start + offset)
}

/// 文本是否声称已经执行/通过了测试或基准（忽略“未运行测试”这类被否定的表述）。
pub fn contains_test_claim(text: &str) -> bool {
    let lower = text.to_lowercase();
    for phrase in TEST_CLAIM_PHRASES {
        let mut search_from = 0;
        while let Some(found) = lower[search_from..].find(phrase) {
            let start = search_from + found;
            if !lookbehind_is_negated(&lower, start) {
                return true;
            }
            search_from = start + phrase.len();
        }
    }
    for verb in TEST_CLAIM_VERBS {
        let mut search_from = 0;
        while let Some(found) = lower[search_from..].find(verb) {
            let start = search_from + found;
            if !lookbehind_is_negated(&lower, start) {
                let tail_end = char_window_end(&lower, start + verb.len(), 30);
                let tail = &lower[start + verb.len()..tail_end];
                if TEST_CLAIM_NOUNS.iter().any(|noun| tail.contains(noun)) {
                    return true;
                }
            }
            search_from = start + verb.len();
        }
    }
    if let Some(start) = lower.find("ran ")
        && !lookbehind_is_negated(&lower, start)
    {
        let tail_end = char_window_end(&lower, start + 4, 30);
        let tail = &lower[start + 4..tail_end];
        if tail.contains("test") || tail.contains("bench") {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_annotation::create_anchor;
    use rw_core::{Actor, AnchorSide, AnnotationTarget, SessionId, Timestamp};

    struct Fixture {
        annotation: Annotation,
        source: InMemorySource,
        agent: Actor,
        now: Timestamp,
    }

    fn fixture() -> Fixture {
        let version_id = VersionId::new();
        let lines = vec![
            "fn main() {".to_owned(),
            "    let guard = cache.lock().unwrap();".to_owned(),
            "    println!(\"{guard}\");".to_owned(),
            "}".to_owned(),
        ];
        let source = InMemorySource::new(version_id).with_file("src/main.rs", lines.clone());
        let human = Actor::human("reviewer");
        let anchor = create_anchor(
            &lines,
            AnchorSide::Version,
            2,
            2,
            version_id,
            "src/main.rs",
            "sha256:fixture",
        );
        let annotation = Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::Line { anchor },
            "删除这个锁，避免性能开销。",
            &human,
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation");
        Fixture {
            annotation,
            source,
            agent: Actor::agent("case-provider", Some("run-1".to_owned())),
            now: Timestamp::from_unix_millis(2_000),
        }
    }

    fn evidence(file: &str, start: u32, end: u32, kind: EvidenceKind) -> Evidence {
        Evidence {
            file: file.to_owned(),
            start_line: start,
            end_line: end,
            description: "锁保护共享状态".to_owned(),
            kind,
        }
    }

    fn base_assessment(verdict: AssessmentVerdict) -> AiAssessment {
        AiAssessment {
            verdict,
            confidence: 0.9,
            intent: "通过删除锁减少性能开销".to_owned(),
            reasoning_summary: "共享状态由多个线程访问，锁保护一致性；删除锁可能导致数据竞争。"
                .to_owned(),
            evidence: vec![evidence("src/main.rs", 2, 2, EvidenceKind::Fact)],
            risks: vec!["删除锁可能导致数据竞争".to_owned()],
            alternative: Some("先使用性能分析确认锁竞争".to_owned()),
            questions: Vec::new(),
            requires_human_decision: true,
            assessed_at: Timestamp::from_unix_millis(3_000),
            assessor: Actor::agent("case-provider", None),
        }
    }

    #[test]
    fn safe_path_rules() {
        assert!(is_safe_relative_path("src/main.rs"));
        assert!(is_safe_relative_path("docs/a-b/c.md"));
        assert!(!is_safe_relative_path(""));
        assert!(!is_safe_relative_path("/abs/path"));
        assert!(!is_safe_relative_path("C:/abs/path"));
        assert!(!is_safe_relative_path("src\\main.rs"));
        assert!(!is_safe_relative_path("../escape.rs"));
        assert!(!is_safe_relative_path("src//main.rs"));
        assert!(!is_safe_relative_path("src/main.rs/"));
        assert!(!is_safe_relative_path("src/./main.rs"));
        assert!(!is_safe_relative_path("src/main.rs:stream"));
        assert!(!is_safe_relative_path("src/CON.txt"));
        assert!(!is_safe_relative_path("src/com1"));
        assert!(!is_safe_relative_path("src/foo."));
        assert!(!is_safe_relative_path("src/a?b.rs"));
    }

    #[test]
    fn valid_rejection_passes_cleanly() {
        let fx = fixture();
        let assessment = base_assessment(AssessmentVerdict::Rejected);
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.is_valid(), "{:?}", report.errors);
        assert!(report.is_clean(), "{:?}", report.warnings);
        let mut annotation = fx.annotation.clone();
        annotation
            .add_assessment(&fx.agent, assessment, fx.now)
            .expect("valid assessment can be imported");
        assert!(annotation.human_decision().is_none());
        assert!(!annotation.is_resolved());
    }

    #[test]
    fn checks_confidence_and_basic_fields() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.confidence = f64::NAN;
        assessment.intent = "  ".to_owned();
        assessment.reasoning_summary = String::new();
        assessment.requires_human_decision = false;
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"confidence_out_of_range"));
        assert!(report.error_codes().contains(&"empty_intent"));
        assert!(report.error_codes().contains(&"empty_reasoning"));
        assert!(report.error_codes().contains(&"human_decision_required"));
    }

    #[test]
    fn checks_evidence_location_and_kind() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.evidence = vec![
            evidence("src/missing.rs", 1, 1, EvidenceKind::Fact),
            evidence("../escape.rs", 1, 1, EvidenceKind::Fact),
            evidence("src/main.rs", 0, 2, EvidenceKind::Fact),
            evidence("src/main.rs", 3, 9, EvidenceKind::Fact),
            Evidence {
                file: "src/main.rs".to_owned(),
                start_line: 1,
                end_line: 1,
                description: "  ".to_owned(),
                kind: EvidenceKind::Inference,
            },
        ];
        let report = validate(&assessment, &fx.annotation, &fx.source);
        let errors = report.error_codes();
        assert!(errors.contains(&"unknown_evidence_file"));
        assert!(errors.contains(&"unsafe_evidence_path"));
        assert!(errors.contains(&"invalid_evidence_range"));
        assert!(errors.contains(&"evidence_line_out_of_range"));
        assert!(errors.contains(&"empty_evidence_description"));
        assert!(report.warning_codes().contains(&"inference_in_evidence"));
    }

    #[test]
    fn evidence_marked_inference_is_not_fact() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.evidence = vec![evidence("src/main.rs", 2, 2, EvidenceKind::Inference)];
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"evidence_not_fact"));
        assert!(report.warning_codes().contains(&"inference_in_evidence"));
    }

    #[test]
    fn rejected_requires_risks_alternative_or_statement() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.risks.clear();
        assessment.alternative = None;
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"missing_risks"));
        assert!(
            report
                .error_codes()
                .contains(&"missing_alternative_statement")
        );
        assessment
            .reasoning_summary
            .push_str("；不存在替代方案，保持现有实现。");
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(
            !report
                .error_codes()
                .contains(&"missing_alternative_statement")
        );
    }

    #[test]
    fn style_only_rejection_is_warned() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.reasoning_summary = "命名风格不符合个人偏好，不够美观。".to_owned();
        assessment.evidence = vec![Evidence {
            file: "src/main.rs".to_owned(),
            start_line: 2,
            end_line: 2,
            description: "变量命名风格不佳".to_owned(),
            kind: EvidenceKind::Fact,
        }];
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.is_valid());
        assert!(report.warning_codes().contains(&"style_only_rejection"));
        assessment.reasoning_summary =
            "该锁保护共享状态，删除会导致数据竞争（见第 2 行）。".to_owned();
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(!report.warning_codes().contains(&"style_only_rejection"));
    }

    #[test]
    fn partial_accept_heuristics() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::PartiallyAccepted);
        assessment.reasoning_summary = "换一种做法即可。".to_owned();
        assessment.alternative = Some("加一个缓存层".to_owned());
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.is_valid(), "{:?}", report.errors);
        assert!(
            report
                .warning_codes()
                .contains(&"partial_reasoning_unclear")
        );
        assert!(
            report
                .warning_codes()
                .contains(&"alternative_difference_unclear")
        );
        assessment.reasoning_summary =
            "合理部分：确实存在重复开销；不合理部分：不建议直接删除锁。".to_owned();
        assessment.alternative = Some("保留锁并改为分片锁，而不是直接删除".to_owned());
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(
            !report
                .warning_codes()
                .contains(&"partial_reasoning_unclear")
        );
        assert!(
            !report
                .warning_codes()
                .contains(&"alternative_difference_unclear")
        );
        assessment.alternative = None;
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"missing_alternative"));
    }

    #[test]
    fn clarification_requires_concrete_questions() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::NeedClarification);
        assessment.questions.clear();
        assessment.evidence.clear();
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"missing_questions"));
        assessment.questions = vec![
            "不清楚".to_owned(),
            "那条线程会并发调用 cache.insert？".to_owned(),
        ];
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert_eq!(report.error_codes(), vec!["vague_question"]);
    }

    #[test]
    fn detects_unverified_test_claims() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.reasoning_summary = "已运行基准测试，确认锁竞争是瓶颈，测试通过。".to_owned();
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"unverified_test_claim"));
        let with_records = fx.source.clone().with_test_records(vec![TestRecord {
            command: "cargo test -p cache".to_owned(),
            exit_code: 0,
            output_summary: "12 passed".to_owned(),
        }]);
        let report = validate(&assessment, &fx.annotation, &with_records);
        assert!(!report.error_codes().contains(&"unverified_test_claim"));
        assert!(!contains_test_claim("未运行测试，仅通过代码阅读判断。"));
        assert!(contains_test_claim("Ran cargo test and tests passed."));
        assert!(!contains_test_claim("未执行测试，不声称测试通过。"));
    }

    #[test]
    fn rm_03_failed_or_unrelated_test_records_do_not_satisfy_claims() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Rejected);
        assessment.reasoning_summary =
            "已运行测试，测试通过，所以删除锁是安全的，不存在替代方案。".to_owned();

        let failed = fx.source.clone().with_test_records(vec![TestRecord {
            command: "cargo test".to_owned(),
            exit_code: 1,
            output_summary: "test result: FAILED. 0 passed; 1 failed".to_owned(),
        }]);
        let report = validate(&assessment, &fx.annotation, &failed);
        assert!(
            report.error_codes().contains(&"unverified_test_claim"),
            "failed record must not satisfy claim: {:?}",
            report.error_codes()
        );

        let unrelated = fx.source.clone().with_test_records(vec![TestRecord {
            command: "cargo build".to_owned(),
            exit_code: 0,
            output_summary: "finished".to_owned(),
        }]);
        let report = validate(&assessment, &fx.annotation, &unrelated);
        assert!(
            report.error_codes().contains(&"unverified_test_claim"),
            "unrelated passing record must not satisfy claim: {:?}",
            report.error_codes()
        );

        let relevant = fx.source.clone().with_test_records(vec![TestRecord {
            command: "cargo test -p cache".to_owned(),
            exit_code: 0,
            output_summary: "12 passed".to_owned(),
        }]);
        let report = validate(&assessment, &fx.annotation, &relevant);
        assert!(
            !report.error_codes().contains(&"unverified_test_claim"),
            "matching passing record should satisfy claim: {:?}",
            report.error_codes()
        );

        // 显式声明命令时必须匹配到该命令对应的通过记录。
        assessment.reasoning_summary =
            "Ran cargo test and tests passed; no alternative exists.".to_owned();
        let mismatched = fx.source.clone().with_test_records(vec![TestRecord {
            command: "pytest -q".to_owned(),
            exit_code: 0,
            output_summary: "5 passed".to_owned(),
        }]);
        let report = validate(&assessment, &fx.annotation, &mismatched);
        assert!(report.error_codes().contains(&"unverified_test_claim"));

        // 纯基准声明不能由无关的测试记录支撑。
        assessment.reasoning_summary = "已运行基准测试，性能提升明显。".to_owned();
        let report = validate(&assessment, &fx.annotation, &relevant);
        assert!(report.error_codes().contains(&"unverified_test_claim"));
        let bench_records = fx.source.clone().with_test_records(vec![TestRecord {
            command: "cargo bench".to_owned(),
            exit_code: 0,
            output_summary: "bench result: ok".to_owned(),
        }]);
        let report = validate(&assessment, &fx.annotation, &bench_records);
        assert!(!report.error_codes().contains(&"unverified_test_claim"));
    }

    #[test]
    fn rm_10_accepted_false_requires_explicit_session_authorization() {
        let fx = fixture();
        let mut assessment = base_assessment(AssessmentVerdict::Accepted);
        assessment.requires_human_decision = false;
        let report = validate(&assessment, &fx.annotation, &fx.source);
        assert!(
            report.error_codes().contains(&"human_decision_required"),
            "default policy must require human confirmation: {:?}",
            report.error_codes()
        );
        let report = validate_with_authorization(&assessment, &fx.annotation, &fx.source, true);
        assert!(
            !report.error_codes().contains(&"human_decision_required"),
            "explicit authorization allows requires_human_decision=false: {:?}",
            report.error_codes()
        );
        assert!(report.is_valid(), "{:?}", report.errors);
    }

    #[test]
    fn rm_04_validation_rejects_assessment_after_confirmed_human_decision() {
        let fx = fixture();
        let mut annotation = fx.annotation.clone();
        annotation
            .add_assessment(
                &fx.agent,
                base_assessment(AssessmentVerdict::Rejected),
                fx.now,
            )
            .unwrap();
        annotation
            .decide(
                &Actor::human("alice"),
                rw_core::DecisionKind::AgreeWithAi,
                None,
                fx.now,
            )
            .unwrap();
        let assessment = base_assessment(AssessmentVerdict::Accepted);
        let report = validate(&assessment, &annotation, &fx.source);
        assert!(
            report.error_codes().contains(&"assessment_not_allowed"),
            "decided annotation must reject new assessment: {:?}",
            report.error_codes()
        );
    }

    #[test]
    fn stale_annotation_warns_unless_clarified() {
        let fx = fixture();
        let mut annotation = fx.annotation.clone();
        annotation.set_stale(true, &Actor::agent("relocator", None), fx.now);
        let assessment = base_assessment(AssessmentVerdict::Rejected);
        let report = validate(&assessment, &annotation, &fx.source);
        assert!(report.warning_codes().contains(&"stale_annotation"));
        let mut clarify = base_assessment(AssessmentVerdict::NeedClarification);
        clarify.questions = vec!["锚点失效后应指向哪段代码？".to_owned()];
        clarify.evidence.clear();
        let report = validate(&clarify, &annotation, &fx.source);
        assert!(!report.warning_codes().contains(&"stale_annotation"));
    }

    #[test]
    fn document_checks_planned_changes_and_ids() {
        let fx = fixture();
        let mut document = AssessmentDocument {
            schema: crate::schema::ASSESSMENT_SCHEMA_VERSION.to_owned(),
            assessment_id: String::new(),
            comment_id: fx.annotation.id().to_string(),
            assessment: base_assessment(AssessmentVerdict::Accepted),
            planned_changes: Vec::new(),
            inferences: Vec::new(),
            relations: Vec::new(),
        };
        let report = validate_document(&document, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"empty_assessment_id"));
        assert!(report.error_codes().contains(&"missing_planned_changes"));
        document.assessment_id = "a-1".to_owned();
        document.planned_changes = vec!["   ".to_owned()];
        let report = validate_document(&document, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"empty_planned_change"));
        document.comment_id = AnnotationId::new().to_string();
        let report = validate_document(&document, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"comment_id_mismatch"));
        document.assessment.verdict = AssessmentVerdict::NeedClarification;
        document.assessment.questions = vec!["这个锁保护哪些调用方？".to_owned()];
        let report = validate_document(&document, &fx.annotation, &fx.source);
        assert!(
            report
                .error_codes()
                .contains(&"planned_change_on_clarification")
        );
    }

    #[test]
    fn document_checks_inferences_and_relations() {
        let fx = fixture();
        let document = AssessmentDocument {
            schema: crate::schema::ASSESSMENT_SCHEMA_VERSION.to_owned(),
            assessment_id: "a-1".to_owned(),
            comment_id: "comment-001".to_owned(),
            assessment: base_assessment(AssessmentVerdict::Rejected),
            planned_changes: Vec::new(),
            inferences: vec![crate::wire::Inference {
                statement: "  ".to_owned(),
                basis: "缺少数据".to_owned(),
                verified: false,
            }],
            relations: vec![crate::wire::DeclaredRelation {
                other_comment_id: "comment-001".to_owned(),
                relation: crate::wire::DeclaredRelationKind::Conflict,
                explanation: String::new(),
            }],
        };
        let report = validate_document(&document, &fx.annotation, &fx.source);
        assert!(report.error_codes().contains(&"empty_inference_statement"));
        assert!(report.error_codes().contains(&"self_relation"));
        assert!(report.error_codes().contains(&"empty_relation_explanation"));
    }
}
