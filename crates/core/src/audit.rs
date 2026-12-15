//! 审计事件：所有状态转换的可追溯记录。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::time::Timestamp;

/// 一条审计事件（spec §7.2、§20 第 9 条：所有修改都能追溯）。
///
/// `action` 使用稳定的英文 snake_case 动作名（如 `created`、`assessment_added`、
/// `decision_recorded`、`resolved`），`details` 为人类可读说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// 事件发生时间（UTC）。
    pub at: Timestamp,
    /// 触发事件的操作者。
    pub actor: Actor,
    /// 动作名（稳定英文标识）。
    pub action: String,
    /// 详细说明（可为空字符串）。
    pub details: String,
}

impl AuditEvent {
    /// 创建审计事件。
    pub fn new(
        at: Timestamp,
        actor: &Actor,
        action: impl Into<String>,
        details: impl Into<String>,
    ) -> Self {
        Self {
            at,
            actor: actor.clone(),
            action: action.into(),
            details: details.into(),
        }
    }
}
