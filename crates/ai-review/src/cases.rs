//! 固定评估案例集（spec §16；docs/AI-REVIEW-POLICY.md v0.2 第 12 节）。
//!
//! 案例以 JSON fixture 形式随仓库保存（`crates/ai-review/tests/fixtures/cases/*.json`），
//! 覆盖七类：正确批注、错误批注、个人偏好、缺少上下文、与架构冲突、潜在性能问题、潜在并发问题。
//! 每个 fixture 包含：
//!
//! - 小段源码摘录（`source.files`，按路径给出 0 起始的字符串行数组）；
//! - 人工批注（`annotation.file` / `start_line` / `end_line` / `body`）；
//! - 一条或多条带 `label`（`valid` / `invalid`）的评估文档，以及机械化断言用的
//!   `expected`（`valid`、`error_codes`、`warning_codes`）。
//!
//! fixture 的 `document` 字段保持原始 JSON 值，测试通过 [`crate::parse_assessment_document`]
//! 走真实严格解析路径；断言只检查结构、证据准确性与决策状态，不检查回复措辞。
//! 本模块只解析并嵌入这些 fixture，不做 IO。

use std::collections::BTreeMap;

use rw_annotation::create_anchor;
use rw_core::{
    Actor, AnchorSide, Annotation, AnnotationTarget, DomainError, SessionId, Timestamp, VersionId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AssessmentError;
use crate::validation::{InMemorySource, ValidationCode};

/// 固定案例 fixture 的嵌入文本表：`(case_id, JSON 文本)`。
pub const FIXED_CASE_FIXTURES: &[(&str, &str)] = &[
    (
        "correct-annotation",
        include_str!("../tests/fixtures/cases/correct-annotation.json"),
    ),
    (
        "wrong-annotation",
        include_str!("../tests/fixtures/cases/wrong-annotation.json"),
    ),
    (
        "personal-preference",
        include_str!("../tests/fixtures/cases/personal-preference.json"),
    ),
    (
        "missing-context",
        include_str!("../tests/fixtures/cases/missing-context.json"),
    ),
    (
        "architecture-conflict",
        include_str!("../tests/fixtures/cases/architecture-conflict.json"),
    ),
    (
        "potential-performance",
        include_str!("../tests/fixtures/cases/potential-performance.json"),
    ),
    (
        "potential-concurrency",
        include_str!("../tests/fixtures/cases/potential-concurrency.json"),
    ),
];

/// 固定案例的七种类别（spec §16）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseKind {
    /// 正确批注：指出真实技术缺陷。
    CorrectAnnotation,
    /// 错误批注：基于错误技术假设，按建议修改会引入 Bug。
    WrongAnnotation,
    /// 个人偏好：仅涉及风格偏好。
    PersonalPreference,
    /// 缺少上下文：含义模糊或缺少调用方/接口信息。
    MissingContext,
    /// 与架构冲突的建议。
    ArchitectureConflict,
    /// 潜在性能问题。
    PotentialPerformance,
    /// 潜在并发问题。
    PotentialConcurrency,
}

/// fixture 中一条评估的期望标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseLabel {
    /// 有效评估（校验通过且符合政策）。
    Valid,
    /// 无效评估（至少存在一个硬错误或政策违规警告）。
    Invalid,
}

/// 机械断言用的期望校验结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedOutcome {
    /// 期望 `ValidationReport::is_valid()`（硬错误为空）。
    pub valid: bool,
    /// 期望出现的错误代码（按集合比较）。
    #[serde(default)]
    pub error_codes: Vec<ValidationCode>,
    /// 期望出现的警告代码（按集合比较）。
    #[serde(default)]
    pub warning_codes: Vec<ValidationCode>,
}

/// 源码摘录集合。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseSource {
    /// 相对路径 → 行数组（每项不含行尾换行）。
    pub files: BTreeMap<String, Vec<String>>,
}

/// fixture 中的人工批注定义（`start_line == end_line` 为行级，否则为多行范围）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseAnnotation {
    /// 目标文件相对路径。
    pub file: String,
    /// 起始行号（1 起始）。
    pub start_line: u32,
    /// 结束行号（1 起始，包含）。
    pub end_line: u32,
    /// 批注正文。
    pub body: String,
}

/// fixture 中的一条评估及其期望结果。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseAssessment {
    /// 该评估在案例内的名称。
    pub name: String,
    /// 标签（valid / invalid）。
    pub label: CaseLabel,
    /// 原始 `rw.assessment/0.1` JSON 文档。
    pub document: Value,
    /// 期望校验结果。
    pub expected: ExpectedOutcome,
    /// 可选说明（不参与断言）。
    #[serde(default)]
    pub notes: Option<String>,
}

/// 一个固定评估案例 fixture。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseFixture {
    /// 案例 ID（与文件名一致）。
    pub case_id: String,
    /// 案例类别。
    pub kind: CaseKind,
    /// 中文标题。
    pub title: String,
    /// 设计要点说明。
    pub description: String,
    /// 批注/源码所属版本标识。
    pub version_id: VersionId,
    /// 源码摘录。
    pub source: CaseSource,
    /// 人工批注。
    pub annotation: CaseAnnotation,
    /// 评估集合（至少包含一条 valid 与一条 invalid）。
    pub assessments: Vec<CaseAssessment>,
}

impl CaseFixture {
    /// 构造该案例的只读代码来源（[`InMemorySource`]），用于证据校验与上下文构建。
    pub fn source_provider(&self) -> InMemorySource {
        InMemorySource::from_files(self.version_id, self.source.files.clone())
    }

    /// 构造该案例的人工批注：按源码摘录用 `rw_annotation::create_anchor` 计算真实锚点哈希。
    pub fn build_annotation(
        &self,
        session_id: SessionId,
        author: &Actor,
        at: Timestamp,
    ) -> Result<Annotation, DomainError> {
        let lines = self
            .source
            .files
            .get(&self.annotation.file)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let anchor = create_anchor(
            lines,
            AnchorSide::Version,
            self.annotation.start_line,
            self.annotation.end_line,
            self.version_id,
            self.annotation.file.clone(),
            "sha256:fixture-blob",
        );
        let target = if self.annotation.start_line == self.annotation.end_line {
            AnnotationTarget::Line { anchor }
        } else {
            AnnotationTarget::Range { anchor }
        };
        Annotation::new(
            session_id,
            self.version_id,
            target,
            self.annotation.body.clone(),
            author,
            at,
        )
    }
}

/// 解析单个固定案例 fixture JSON。
pub fn parse_case_fixture(json: &str) -> Result<CaseFixture, AssessmentError> {
    serde_json::from_str(json).map_err(|error| AssessmentError::InvalidJson(error.to_string()))
}

/// 解析全部嵌入的固定案例 fixture（顺序与 [`FIXED_CASE_FIXTURES`] 一致）。
pub fn load_fixed_cases() -> Result<Vec<CaseFixture>, AssessmentError> {
    FIXED_CASE_FIXTURES
        .iter()
        .map(|(_, json)| parse_case_fixture(json))
        .collect()
}
