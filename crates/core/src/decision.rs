//! 人工决策状态轴：人工是否接受 AI 的判断（spec §5.3、§7；docs/AI-REVIEW-POLICY.md §11.2）。
//!
//! 只有人工可以产生或改变本轴；AI/Agent 无法写入。Override 必须保留原始 AI 评估并记录
//! 人工指令与已知悉的风险（spec §7.2）。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::time::Timestamp;

/// 人工决策的动作类型（spec §5.3、§7.1）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DecisionKind {
    /// 接受 AI 建议或接受 AI 驳回（不修改）。
    AgreeWithAi,
    /// 坚持人工原始意图；保留原始 AI 评估并记录人工指令与已确认风险。
    Override {
        /// 人工最终确认的指令（不得被 AI 偷偷改写）。
        instruction: String,
        /// 人工已知悉/确认的风险列表。
        #[serde(default)]
        risks_acknowledged: Vec<String>,
    },
    /// 要求 AI 进一步解释或重新评估。
    RequestReassessment {
        /// 人工提出的问题/理由。
        question: String,
    },
    /// 人工修改原始批注（形成需重新评估的新修订）。
    EditAnnotation,
    /// 保留意见但暂不执行。
    Defer,
}

impl DecisionKind {
    /// 稳定的小写动作标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::AgreeWithAi => "agree_with_ai",
            Self::Override { .. } => "override",
            Self::RequestReassessment { .. } => "request_reassessment",
            Self::EditAnnotation => "edit_annotation",
            Self::Defer => "defer",
        }
    }
}

/// 一次人工决策记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanDecision {
    /// 决策类型与附加内容。
    pub kind: DecisionKind,
    /// 决策人（必须为 [`Actor::Human`]）。
    pub decided_by: Actor,
    /// 决策时间（UTC）。
    pub decided_at: Timestamp,
    /// 可选的补充说明。
    #[serde(default)]
    pub note: Option<String>,
    /// 决策所针对的 AI 评估在批注评估历史中的下标（0 起始）。
    #[serde(default)]
    pub assessment_index: Option<usize>,
}
