//! Session 级自动执行授权策略（spec §6.2 A、§8.2；docs/AI-REVIEW-POLICY.md §5.1）。
//!
//! 默认策略是**所有已接受批注都必须等待人工确认后执行**。只有当 Session 明确记录了人工授权
//! （列出允许自动执行的批注 ID）时，AI 评估才可以把 `requires_human_decision` 设为 `false`，
//! 修改计划也才可以依据该授权推进；未授权的 `false` 一律被领域模型拒绝，避免批注被静默跳过。

use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::ids::AnnotationId;
use crate::time::Timestamp;

/// Session 级自动执行授权策略。
///
/// 默认值为 [`SessionAuthorization::HumanConfirmationRequired`]，即人工逐条确认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "policy", rename_all = "snake_case")]
pub enum SessionAuthorization {
    /// 默认策略：所有批注都必须等待人工决策后执行，`requires_human_decision` 必须为 `true`。
    #[default]
    HumanConfirmationRequired,
    /// 显式授权自动执行列出的批注（仅限 `accepted` 评估；其余结论仍必须由人工决策）。
    AutoExecuteAuthorized {
        /// 被授权自动执行的批注标识列表（去重、排序）。
        #[serde(default)]
        annotation_ids: Vec<AnnotationId>,
        /// 作出该授权的人工操作者（必须为 [`crate::Actor::Human`]）。
        authorized_by: crate::actor::Actor,
        /// 授权时间（UTC）。
        authorized_at: Timestamp,
    },
}

impl SessionAuthorization {
    /// 是否仍要求该批注等待人工确认（默认 `true`）。
    pub fn requires_human_confirmation(&self, annotation_id: AnnotationId) -> bool {
        !self.allows_auto_execution(annotation_id)
    }

    /// 该批注是否已被 Session 显式授权自动执行。
    ///
    /// 只有 `AutoExecuteAuthorized` 且授权人为人工、且批注 ID 在授权列表中时才返回 `true`。
    pub fn allows_auto_execution(&self, annotation_id: AnnotationId) -> bool {
        match self {
            Self::HumanConfirmationRequired => false,
            Self::AutoExecuteAuthorized {
                annotation_ids,
                authorized_by,
                ..
            } => authorized_by.is_human() && annotation_ids.contains(&annotation_id),
        }
    }

    /// 是否处于默认的“必须人工确认”策略。
    pub fn is_human_confirmation_required(&self) -> bool {
        matches!(self, Self::HumanConfirmationRequired)
    }

    /// 作出自动执行授权的人工操作者（未授权时为 `None`）。
    pub fn authorized_by(&self) -> Option<&crate::actor::Actor> {
        match self {
            Self::HumanConfirmationRequired => None,
            Self::AutoExecuteAuthorized { authorized_by, .. } => Some(authorized_by),
        }
    }

    /// 被授权自动执行的批注 ID 列表（默认策略下为空）。
    pub fn authorized_annotations(&self) -> &[AnnotationId] {
        match self {
            Self::HumanConfirmationRequired => &[],
            Self::AutoExecuteAuthorized { annotation_ids, .. } => annotation_ids,
        }
    }

    /// 校验不变量：自动执行授权必须由人工作出。
    pub fn validate(&self) -> Result<(), DomainError> {
        match self {
            Self::HumanConfirmationRequired => Ok(()),
            Self::AutoExecuteAuthorized { authorized_by, .. } => {
                if authorized_by.is_human() {
                    Ok(())
                } else {
                    Err(DomainError::ActorNotAllowed {
                        actor: authorized_by.clone(),
                        action: "authorize automatic execution",
                    })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::Actor;

    #[test]
    fn default_policy_requires_human_confirmation() {
        let policy = SessionAuthorization::default();
        assert!(policy.is_human_confirmation_required());
        assert!(policy.requires_human_confirmation(AnnotationId::new()));
        assert!(!policy.allows_auto_execution(AnnotationId::new()));
        assert!(policy.authorized_by().is_none());
    }

    #[test]
    fn auto_execution_only_applies_to_listed_annotations_and_human_authorizer() {
        let allowed = AnnotationId::new();
        let other = AnnotationId::new();
        let human = Actor::human("alice");
        let policy = SessionAuthorization::AutoExecuteAuthorized {
            annotation_ids: vec![allowed],
            authorized_by: human.clone(),
            authorized_at: Timestamp::from_unix_millis(10),
        };
        assert!(policy.validate().is_ok());
        assert!(policy.allows_auto_execution(allowed));
        assert!(!policy.allows_auto_execution(other));
        assert!(!policy.requires_human_confirmation(allowed));
        assert!(policy.requires_human_confirmation(other));
        assert_eq!(policy.authorized_by(), Some(&human));
        assert_eq!(policy.authorized_annotations(), &[allowed]);

        let forged = SessionAuthorization::AutoExecuteAuthorized {
            annotation_ids: vec![allowed],
            authorized_by: Actor::agent("agent", None),
            authorized_at: Timestamp::from_unix_millis(10),
        };
        assert!(forged.validate().is_err());
        assert!(!forged.allows_auto_execution(allowed));
        let json = serde_json::to_string(&policy).unwrap();
        let back: SessionAuthorization = serde_json::from_str(&json).unwrap();
        assert_eq!(back, policy);
    }
}
