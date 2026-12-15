//! 领域错误类型。
//!
//! 所有状态机转换、标识解析与数据校验均返回 [`DomainError`]，不使用隐式 panic。

use crate::actor::Actor;
use crate::ids::VersionId;

/// `rw-core` 的统一错误类型。
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DomainError {
    /// 标识字符串不是合法的 UUID。
    #[error("invalid {kind} id: {value}")]
    InvalidId {
        /// 标识类型名（如 `session`、`version`）。
        kind: &'static str,
        /// 无法解析的原始字符串。
        value: String,
    },

    /// 时间戳不是合法的 RFC 3339 字符串。
    #[error("invalid RFC 3339 timestamp: {0}")]
    InvalidTimestamp(String),

    /// 版本标签格式非法（应为 A、B、AA 或 A2 这类形式）。
    #[error("invalid version label: {0}")]
    InvalidVersionLabel(String),

    /// 当前操作者角色无权执行该动作（例如 AI 尝试批准、解决或 Override）。
    #[error("actor {actor} is not allowed to {action}")]
    ActorNotAllowed {
        /// 发起操作的角色。
        actor: Actor,
        /// 被拒绝的动作描述。
        action: &'static str,
    },

    /// 实体当前状态不允许该转换。
    #[error("invalid transition for {entity}: {from} -> {to}")]
    InvalidTransition {
        /// 实体名称（如 `annotation`、`review approval`）。
        entity: &'static str,
        /// 转换前状态。
        from: &'static str,
        /// 转换后状态。
        to: &'static str,
    },

    /// 已应用的版本不允许删除（spec §4.3）。
    #[error("applied version {0} cannot be deleted")]
    AppliedVersionCannotBeDeleted(VersionId),

    /// 引用了不存在的评估下标。
    #[error("invalid assessment index {index} (available: {available})")]
    InvalidAssessmentIndex {
        /// 请求的下标。
        index: usize,
        /// 当前评估记录数量。
        available: usize,
    },

    /// 人工决策或修改计划需要已有的 AI 评估。
    #[error("no AI assessment is available")]
    MissingAssessment,

    /// 评估置信度不在 `0.0..=1.0` 范围内或不是有限数。
    #[error("confidence must be a finite number within 0.0..=1.0, got {value}")]
    InvalidConfidence {
        /// 非法的置信度值。
        value: f64,
    },

    /// 修改计划内容非法（源与目标相同、重复批准等）。
    #[error("invalid modification plan: {0}")]
    InvalidPlan(String),

    /// 人工决策内容非法（例如 Override 指令为空、未确认评估列出的风险、重新评估问题为空）
    /// 或 AI 评估违反 Session 授权策略（例如未经授权却设置 `requires_human_decision = false`）。
    #[error("invalid decision or authorization: {0}")]
    InvalidDecision(String),

    /// 引用的版本不在当前会话中。
    #[error("version {0} does not belong to this session")]
    UnknownVersion(VersionId),
}
