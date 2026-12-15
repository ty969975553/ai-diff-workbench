//! 操作者身份：人工、AI Agent 或系统。

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::DomainError;

/// 操作者身份。
///
/// JSON 表示使用内部标签 `kind`：`{"kind":"human","name":"..."}`、
/// `{"kind":"agent","name":"...","run_id":"..."}`、`{"kind":"system"}`。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    /// 人工操作者。
    Human {
        /// 人类用户显示名。
        name: String,
    },
    /// AI Agent（外部评估/修改来源）。
    Agent {
        /// Agent 名称。
        name: String,
        /// 可选的 Agent 运行实例标识。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
    /// 系统/自动化流程本身（不是 AI 评审判断）。
    System,
}

impl Actor {
    /// 创建人工操作者。
    pub fn human(name: impl Into<String>) -> Self {
        Self::Human { name: name.into() }
    }

    /// 创建 AI Agent 操作者。
    pub fn agent(name: impl Into<String>, run_id: Option<String>) -> Self {
        Self::Agent {
            name: name.into(),
            run_id,
        }
    }

    /// 创建系统操作者。
    pub const fn system() -> Self {
        Self::System
    }

    /// 是否为人工。
    pub const fn is_human(&self) -> bool {
        matches!(self, Self::Human { .. })
    }

    /// 是否为 AI Agent。
    pub const fn is_agent(&self) -> bool {
        matches!(self, Self::Agent { .. })
    }

    /// 是否为系统。
    pub const fn is_system(&self) -> bool {
        matches!(self, Self::System)
    }

    /// 返回名称（人工或 Agent）；系统无名称。
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Human { name } | Self::Agent { name, .. } => Some(name),
            Self::System => None,
        }
    }

    /// 要求当前角色是人工，否则返回 [`DomainError::ActorNotAllowed`]。
    pub(crate) fn require_human(&self, action: &'static str) -> Result<(), DomainError> {
        if self.is_human() {
            Ok(())
        } else {
            Err(DomainError::ActorNotAllowed {
                actor: self.clone(),
                action,
            })
        }
    }

    /// 要求当前角色是 AI Agent，否则返回 [`DomainError::ActorNotAllowed`]。
    pub(crate) fn require_agent(&self, action: &'static str) -> Result<(), DomainError> {
        if self.is_agent() {
            Ok(())
        } else {
            Err(DomainError::ActorNotAllowed {
                actor: self.clone(),
                action,
            })
        }
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Human { name } => write!(f, "human:{name}"),
            Self::Agent { name, run_id: None } => write!(f, "agent:{name}"),
            Self::Agent {
                name,
                run_id: Some(run_id),
            } => write!(f, "agent:{name}#{run_id}"),
            Self::System => f.write_str("system"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_json_and_roles() {
        let human = Actor::human("alice");
        assert!(human.is_human());
        assert!(!human.is_agent());
        let json = serde_json::to_string(&human).unwrap();
        assert_eq!(json, r#"{"kind":"human","name":"alice"}"#);
        let back: Actor = serde_json::from_str(&json).unwrap();
        assert_eq!(back, human);

        let agent = Actor::agent("reviewer", Some("run-7".to_owned()));
        let json = serde_json::to_string(&agent).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"agent","name":"reviewer","run_id":"run-7"}"#
        );
        assert_eq!(serde_json::from_str::<Actor>(&json).unwrap(), agent);
        assert_eq!(
            Actor::system(),
            serde_json::from_str::<Actor>(r#"{"kind":"system"}"#).unwrap()
        );
    }
}
