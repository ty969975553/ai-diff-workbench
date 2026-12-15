//! # rw-ai-review
//!
//! AI 技术评估（不绑定厂商）：评估文档解析与校验、证据检查、批注关系检测、评估上下文包、
//! 评估请求 Prompt 生成与固定评估案例集（spec §6、§7.3、§15 Phase 5、§16；实现与
//! `docs/AI-REVIEW-POLICY.md` v0.2 一致）。不依赖 GPUI，不做任何 IO。
//!
//! - [`wire`]：`rw.assessment/0.1` 评估文档的严格解析与序列化
//!   （[`parse_assessment`]、[`parse_assessment_document`]、[`serialize_assessment_document`]）；
//! - [`validation`]：校验器 [`validate`] / [`validate_document`]，检查四态必备输出、证据文件与
//!   行号真实性、路径安全、事实/推断标注、伪造测试声明、启发式风格驳回等；返回
//!   [`ValidationReport`]（`errors` / `warnings`）；代码来源经 [`SourceProvider`] 提供
//!   （测试与离线场景用 [`InMemorySource`]）；
//! - [`relations`]：[`detect_relations`] / [`detect_relations_for`] 给出重复、冲突、目标相同、
//!   依赖四类关系建议（带原因，绝不合并或删除批注）；
//! - [`context`]：[`build_review_context`] 收集锚点摘录、作用域启发式、Diff 摘要、同文件其他批注
//!   与关系建议，并渲染为 Markdown；
//! - [`prompt`]：[`build_assessment_prompt`] 生成评估请求 Markdown（压缩政策规则 + 上下文 +
//!   JSON Schema + 示例）；
//! - [`schema`]：[`ASSESSMENT_SCHEMA_JSON`] 与 [`ASSESSMENT_EXAMPLE_JSON`]；
//! - [`cases`]：固定评估案例集（七类，随仓库保存的 JSON fixture）。
//!
//! 推荐导入流程：`parse_assessment_document` → `validate_document` → 校验有效后把
//! `document.assessment` 交给 `Annotation::add_assessment`。AI 评估只是意见，不会修改
//! `human_decision`、实现状态或 Approval。

pub mod cases;
pub mod context;
pub mod error;
pub mod prompt;
pub mod relations;
pub mod schema;
pub mod validation;
pub mod wire;

pub use cases::{
    CaseAnnotation, CaseAssessment, CaseFixture, CaseKind, CaseLabel, CaseSource, ExpectedOutcome,
    FIXED_CASE_FIXTURES, load_fixed_cases, parse_case_fixture,
};
pub use context::{
    ContextAnnotation, ContextLine, ContextOptions, DEFAULT_CONTEXT_RADIUS, FileDiffSummary,
    ReviewContext, ScopeInfo, build_review_context, find_enclosing_scope, render_context_markdown,
    summarize_diff_text,
};
pub use error::AssessmentError;
pub use prompt::{ASSESSMENT_POLICY_RULES, build_assessment_prompt};
pub use relations::{
    AnnotationRelation, DUPLICATE_SIMILARITY_THRESHOLD, OPPOSING_DIRECTIVE_PAIRS, RelationKind,
    annotation_line_range, conflicting_directive_pairs, detect_relations, detect_relations_for,
};
pub use schema::{
    ASSESSMENT_EXAMPLE_JSON, ASSESSMENT_SCHEMA_JSON, ASSESSMENT_SCHEMA_VERSION,
    assessment_example_json, assessment_schema_json,
};
pub use validation::{
    InMemorySource, SourceProvider, TestRecord, ValidationCode, ValidationIssue, ValidationReport,
    contains_test_claim, is_safe_relative_path, parse_and_validate, text_contains_any, validate,
    validate_document, validate_document_with_authorization, validate_with_authorization,
};
pub use wire::{
    AssessmentDocument, DeclaredRelation, DeclaredRelationKind, Inference, parse_assessment,
    parse_assessment_document, serialize_assessment_document,
};
