//! AI 评估状态轴：AI 对批注的技术判断（spec §6、§10；docs/AI-REVIEW-POLICY.md §11.1）。
//!
//! 本轴与人工决策、实现状态、最终审批完全独立，任何一方的变化都不得隐式改写其他轴。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::error::DomainError;
use crate::time::Timestamp;

/// AI 评估的四种结论（spec §6.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssessmentVerdict {
    /// 合理接受。
    Accepted,
    /// 部分合理：问题存在，但给出更合理的替代方案。
    PartiallyAccepted,
    /// 技术驳回（不等于删除批注）。
    Rejected,
    /// 需要澄清：含义不清、缺少上下文。
    NeedClarification,
}

impl AssessmentVerdict {
    /// 稳定的小写标识（与协议 JSON 取值一致）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::PartiallyAccepted => "partially_accepted",
            Self::Rejected => "rejected",
            Self::NeedClarification => "need_clarification",
        }
    }
}

impl std::fmt::Display for AssessmentVerdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 证据类型：可直接观察的代码事实，或未验证的推断（docs/AI-REVIEW-POLICY.md §6.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// 可从代码、文档或实际执行记录直接观察到的事实。
    Fact,
    /// 推断/假设，必须显式标记，不得当作事实。
    Inference,
}

/// 一条代码证据（spec §6.3）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// 证据所在文件相对路径。
    pub file: String,
    /// 起始行号（1 起始）。
    pub start_line: u32,
    /// 结束行号（1 起始，包含）。
    pub end_line: u32,
    /// 该位置代码证明了什么。
    pub description: String,
    /// 事实或推断。
    pub kind: EvidenceKind,
}

/// 一次 AI 技术评估记录。
///
/// 同一条批注可以保留多次历史评估（按时间追加）；人工决策通过 `assessment_index` 引用其中一次。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiAssessment {
    /// 评估结论。
    pub verdict: AssessmentVerdict,
    /// AI 自评置信度，范围 `0.0..=1.0`。
    ///
    /// **仅为模型自我评估，不代表经过客观验证的概率，也不是证据。**
    pub confidence: f64,
    /// AI 理解的修改意图；不确定处应如实标注。
    pub intent: String,
    /// 技术判断理由摘要。
    pub reasoning_summary: String,
    /// 代码证据列表。
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    /// 潜在风险列表。
    #[serde(default)]
    pub risks: Vec<String>,
    /// 替代方案；没有时为 `None`。
    #[serde(default)]
    pub alternative: Option<String>,
    /// 需要人工澄清的问题列表（`NeedClarification` 时非空）。
    #[serde(default)]
    pub questions: Vec<String>,
    /// 是否需要人工决定；只有 Session 预授权自动执行且结论为接受时才可为 `false`。
    pub requires_human_decision: bool,
    /// 评估时间（UTC）。
    pub assessed_at: Timestamp,
    /// 评估来源（AI Agent）。
    pub assessor: Actor,
}

impl AiAssessment {
    /// 校验评估数据的基本不变量（置信度范围）。
    ///
    /// 证据存在性、四态必备输出等更细的规则由 `rw-ai-review` 校验器负责。
    pub fn validate(&self) -> Result<(), DomainError> {
        if !self.confidence.is_finite() || !(0.0..=1.0).contains(&self.confidence) {
            return Err(DomainError::InvalidConfidence {
                value: self.confidence,
            });
        }
        Ok(())
    }
}
