//! `rw.assessment/0.1` 评估文档的严格解析与序列化。
//!
//! 字段名与 `docs/AGENT-PROTOCOL.md` 第 5 节（Assessment 文档）保持一致，例如 `assessment`
//! （结论）、`clarification_questions`、`planned_changes`、`inferences`、`relations`。
//! 解析采用**严格模式**：未知字段、缺失必填字段、类型错误、非法枚举值都会被拒绝
//! （[`AssessmentError::InvalidJson`]）；`schema` 不是 [`ASSESSMENT_SCHEMA_VERSION`] 时返回
//! [`AssessmentError::UnsupportedSchema`]。
//!
//! 与 `docs/AGENT-PROTOCOL.md` v0.1 草案的两处扩展（已在 `docs/AI-REVIEW-POLICY.md` v0.2 记录）：
//! - `evidence[].kind` 可省略，省略时视为 `fact`；取 `inference` 时校验器会给出警告并要求至少
//!   保留一条事实证据；
//! - 可选字段 `assessed_at`（RFC 3339）与 `assessor`（核心 [`Actor`] 或来源声明
//!   `{"kind":"external_agent","name":"..."}` / `{"kind":"fixed_case_provider",...}`）。缺省时
//!   分别填充为 [`Timestamp::EPOCH`] 与 `Actor::agent("external-agent", None)`；实际审计时间与
//!   操作者以导入方（`rw-agent-bridge` / `Annotation::add_assessment`）传入的值为准。
//!
//! `planned_changes`、`inferences`、`relations`、`assessment_id`、`comment_id` 不存放在核心
//! [`AiAssessment`] 中，而是保留在 [`AssessmentDocument`] 里供 [`crate::validate_document`] 与
//! 导入方使用；[`parse_assessment`] 返回其中的核心评估部分。

use rw_core::{Actor, AiAssessment, AssessmentVerdict, Evidence, EvidenceKind, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AssessmentError;
use crate::schema::ASSESSMENT_SCHEMA_VERSION;

/// 顶层必填字段（`schema` 单独检查；可选扩展字段不在此列）。
const REQUIRED_KEYS: &[&str] = &[
    "schema",
    "assessment_id",
    "comment_id",
    "assessment",
    "confidence",
    "intent",
    "reasoning_summary",
    "evidence",
    "risks",
    "alternative",
    "requires_human_decision",
];

/// 协议中的关系类型（`relations[].relation`，6 种取值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclaredRelationKind {
    /// 重复批注。
    Duplicate,
    /// 相互冲突。
    Conflict,
    /// 修改目标相同。
    SameTarget,
    /// 一条批注依赖另一条批注。
    DependsOn,
    /// 一条批注影响另一条批注。
    Affects,
    /// 一条批注使另一条批注失效。
    Invalidates,
}

impl DeclaredRelationKind {
    /// 稳定的 snake_case 标识（与协议 JSON 取值一致）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::Conflict => "conflict",
            Self::SameTarget => "same_target",
            Self::DependsOn => "depends_on",
            Self::Affects => "affects",
            Self::Invalidates => "invalidates",
        }
    }
}

/// AI 在评估中声明的推断（`inferences[]`）：未验证的假设必须显式列出并标注。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inference {
    /// 推断陈述（不得以事实语气放入 `evidence`）。
    pub statement: String,
    /// 推断依据（为何做出该假设）。
    pub basis: String,
    /// 是否已通过当前上下文中可核对的事实验证；默认 `false`。
    #[serde(default)]
    pub verified: bool,
}

/// AI 在评估中声明的一条批注关系（`relations[]`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredRelation {
    /// 另一条批注的标识。
    pub other_comment_id: String,
    /// 关系类型。
    pub relation: DeclaredRelationKind,
    /// 关系说明与依据。
    pub explanation: String,
}

/// 解析后的完整评估文档（核心 [`AiAssessment`] + 协议扩展字段）。
#[derive(Debug, Clone, PartialEq)]
pub struct AssessmentDocument {
    /// 文档 `schema`（解析时已校验为 [`ASSESSMENT_SCHEMA_VERSION`]）。
    pub schema: String,
    /// 评估唯一标识（同一批注的多次评估不得重复）。
    pub assessment_id: String,
    /// 被评估批注的标识（协议包内 ID；若为 UUID 则必须等于批注 ID）。
    pub comment_id: String,
    /// 核心评估记录（结论、置信度、意图、理由、证据、风险、替代方案、澄清问题、来源等）。
    pub assessment: AiAssessment,
    /// `accepted` / `partially_accepted` 时的计划修改内容；`need_clarification` 时必须为空。
    pub planned_changes: Vec<String>,
    /// 显式列出的推断（未验证假设）。
    pub inferences: Vec<Inference>,
    /// AI 声明的批注间关系建议。
    pub relations: Vec<DeclaredRelation>,
}

/// 解析核心 [`AiAssessment`]（严格解析协议文档后取出核心部分）。
///
/// 若调用方还需要校验 `planned_changes` / `inferences` / `relations` / `comment_id`，请使用
/// [`parse_assessment_document`] + [`crate::validate_document`]。
pub fn parse_assessment(json: &str) -> Result<AiAssessment, AssessmentError> {
    Ok(parse_assessment_document(json)?.assessment)
}

/// 严格解析 `rw.assessment/0.1` 评估文档。
pub fn parse_assessment_document(json: &str) -> Result<AssessmentDocument, AssessmentError> {
    let value: Value = serde_json::from_str(json)
        .map_err(|error| AssessmentError::invalid_json(error.to_string()))?;
    let object = value.as_object().ok_or_else(|| {
        AssessmentError::invalid_json("assessment document must be a JSON object")
    })?;
    for key in REQUIRED_KEYS {
        if !object.contains_key(*key) {
            return Err(AssessmentError::invalid_json(format!(
                "missing required field `{key}`"
            )));
        }
    }
    let schema = object
        .get("schema")
        .and_then(Value::as_str)
        .ok_or_else(|| AssessmentError::invalid_json("`schema` must be a string"))?;
    if schema != ASSESSMENT_SCHEMA_VERSION {
        return Err(AssessmentError::unsupported_schema(schema));
    }
    let raw: RawAssessmentDocument = serde_json::from_value(value)
        .map_err(|error| AssessmentError::invalid_json(error.to_string()))?;
    raw.into_document()
}

/// 把评估文档序列化为 `rw.assessment/0.1` JSON 文本（美化格式，字段与协议一致）。
pub fn serialize_assessment_document(
    document: &AssessmentDocument,
) -> Result<String, AssessmentError> {
    let raw = RawAssessmentDocument::from_document(document);
    serde_json::to_string_pretty(&raw)
        .map_err(|error| AssessmentError::invalid_json(error.to_string()))
}

fn default_fact() -> EvidenceKind {
    EvidenceKind::Fact
}

/// 序列化后的来源声明形式（`assessor` 可为协议来源声明）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum WireAssessor {
    Actor(Actor),
    Declared(DeclaredAssessor),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredAssessor {
    kind: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvidence {
    file: String,
    start_line: u32,
    end_line: u32,
    description: String,
    #[serde(default = "default_fact")]
    kind: EvidenceKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAssessmentDocument {
    schema: String,
    assessment_id: String,
    comment_id: String,
    assessment: AssessmentVerdict,
    confidence: f64,
    intent: String,
    reasoning_summary: String,
    evidence: Vec<RawEvidence>,
    risks: Vec<String>,
    alternative: Option<String>,
    requires_human_decision: bool,
    #[serde(default)]
    planned_changes: Vec<String>,
    #[serde(default)]
    clarification_questions: Vec<String>,
    #[serde(default)]
    inferences: Vec<Inference>,
    #[serde(default)]
    relations: Vec<DeclaredRelation>,
    #[serde(default)]
    assessor: Option<WireAssessor>,
    #[serde(default)]
    assessed_at: Option<Timestamp>,
}

impl RawAssessmentDocument {
    fn into_document(self) -> Result<AssessmentDocument, AssessmentError> {
        let assessor = resolve_assessor(self.assessor)?;
        let assessed_at = self.assessed_at.unwrap_or(Timestamp::EPOCH);
        let evidence = self
            .evidence
            .into_iter()
            .map(|item| Evidence {
                file: item.file,
                start_line: item.start_line,
                end_line: item.end_line,
                description: item.description,
                kind: item.kind,
            })
            .collect();
        let assessment = AiAssessment {
            verdict: self.assessment,
            confidence: self.confidence,
            intent: self.intent,
            reasoning_summary: self.reasoning_summary,
            evidence,
            risks: self.risks,
            alternative: self.alternative,
            questions: self.clarification_questions,
            requires_human_decision: self.requires_human_decision,
            assessed_at,
            assessor,
        };
        Ok(AssessmentDocument {
            schema: self.schema,
            assessment_id: self.assessment_id,
            comment_id: self.comment_id,
            assessment,
            planned_changes: self.planned_changes,
            inferences: self.inferences,
            relations: self.relations,
        })
    }

    fn from_document(document: &AssessmentDocument) -> Self {
        let assessment = &document.assessment;
        let evidence = assessment
            .evidence
            .iter()
            .map(|item| RawEvidence {
                file: item.file.clone(),
                start_line: item.start_line,
                end_line: item.end_line,
                description: item.description.clone(),
                kind: item.kind,
            })
            .collect();
        Self {
            schema: document.schema.clone(),
            assessment_id: document.assessment_id.clone(),
            comment_id: document.comment_id.clone(),
            assessment: assessment.verdict,
            confidence: assessment.confidence,
            intent: assessment.intent.clone(),
            reasoning_summary: assessment.reasoning_summary.clone(),
            evidence,
            risks: assessment.risks.clone(),
            alternative: assessment.alternative.clone(),
            requires_human_decision: assessment.requires_human_decision,
            planned_changes: document.planned_changes.clone(),
            clarification_questions: assessment.questions.clone(),
            inferences: document.inferences.clone(),
            relations: document.relations.clone(),
            assessor: Some(WireAssessor::Actor(assessment.assessor.clone())),
            assessed_at: Some(assessment.assessed_at),
        }
    }
}

fn resolve_assessor(assessor: Option<WireAssessor>) -> Result<Actor, AssessmentError> {
    match assessor {
        None => Ok(Actor::agent("external-agent", None)),
        Some(WireAssessor::Actor(actor)) => Ok(actor),
        Some(WireAssessor::Declared(declared)) => match declared.kind.as_str() {
            "external_agent" => Ok(Actor::agent(
                declared.name.unwrap_or_else(|| "external-agent".to_owned()),
                None,
            )),
            "fixed_case_provider" => Ok(Actor::agent(
                declared
                    .name
                    .unwrap_or_else(|| "fixed-case-provider".to_owned()),
                None,
            )),
            other => Err(AssessmentError::invalid_json(format!(
                "unsupported assessor kind `{other}`"
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "schema": "rw.assessment/0.1",
        "assessment_id": "a-1",
        "comment_id": "c-1",
        "assessment": "rejected",
        "confidence": 0.9,
        "intent": "删除锁",
        "reasoning_summary": "共享状态需要锁保护；不存在替代方案，保持现状。",
        "evidence": [{"file": "src/cache.rs", "start_line": 1, "end_line": 1, "description": "锁保护共享状态"}],
        "risks": ["数据竞争"],
        "alternative": null,
        "requires_human_decision": true
    }"#;

    #[test]
    fn parses_minimal_document_with_defaults() {
        let document = parse_assessment_document(SAMPLE).expect("sample must parse");
        assert_eq!(document.assessment.verdict, AssessmentVerdict::Rejected);
        assert_eq!(document.assessment.evidence[0].kind, EvidenceKind::Fact);
        assert_eq!(document.assessment.assessed_at, Timestamp::EPOCH);
        assert!(document.assessment.assessor.is_agent());
        assert!(document.planned_changes.is_empty());
    }

    #[test]
    fn rejects_unknown_and_missing_fields() {
        let unknown = SAMPLE.replace(
            "\"confidence\": 0.9,",
            "\"confidence\": 0.9, \"human_decision\": \"agree\",",
        );
        assert!(matches!(
            parse_assessment_document(&unknown),
            Err(AssessmentError::InvalidJson(_))
        ));
        let missing = SAMPLE.replace("\"risks\": [\"数据竞争\"],", "");
        assert!(matches!(
            parse_assessment_document(&missing),
            Err(AssessmentError::InvalidJson(_))
        ));
        let missing_alternative = SAMPLE.replace("\"alternative\": null,", "");
        assert!(matches!(
            parse_assessment_document(&missing_alternative),
            Err(AssessmentError::InvalidJson(_))
        ));
    }

    #[test]
    fn rejects_unsupported_schema() {
        let unsupported = SAMPLE.replace("rw.assessment/0.1", "rw.assessment/9.9");
        assert_eq!(
            parse_assessment_document(&unsupported),
            Err(AssessmentError::UnsupportedSchema {
                found: "rw.assessment/9.9".to_owned(),
                expected: "rw.assessment/0.1",
            })
        );
    }

    #[test]
    fn accepts_protocol_assessor_and_round_trips() {
        let with_assessor = SAMPLE.replace(
            "\"requires_human_decision\": true",
            "\"requires_human_decision\": true, \"assessor\": {\"kind\": \"fixed_case_provider\", \"name\": \"case-runner\"}, \"assessed_at\": \"2026-12-15T10:00:00Z\"",
        );
        let document = parse_assessment_document(&with_assessor).expect("assessor must parse");
        assert_eq!(
            document.assessment.assessor,
            Actor::agent("case-runner", None)
        );
        assert_eq!(
            document.assessment.assessed_at,
            Timestamp::parse_rfc3339("2026-12-15T10:00:00Z").expect("timestamp")
        );
        let json = serialize_assessment_document(&document).expect("serialize");
        let reparsed = parse_assessment_document(&json).expect("round trip");
        assert_eq!(reparsed, document);
    }
}
