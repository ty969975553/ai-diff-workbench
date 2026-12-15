//! Review Approval 状态轴：最终代码是否通过（spec §10；docs/AI-REVIEW-POLICY.md §11.4）。
//!
//! 审批流程：`Draft -> AiAssessmentCompleted -> ImplementationCompleted -> VerificationCompleted
//! -> HumanReview -> RequestChanges | Approved { version_id, by, at }`。
//! 只有人工可以发起人工审查、要求修改、撤销批准与最终批准；审批绑定到具体 Version，
//! 新版本创建后必须重新开始审批，旧版本的批准不会自动延续。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::audit::AuditEvent;
use crate::error::DomainError;
use crate::ids::VersionId;
use crate::time::Timestamp;

/// Review Approval 的状态（spec §10）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ApprovalState {
    /// 草稿：尚未完成 AI 评估。
    Draft,
    /// AI 评估已完成。
    AiAssessmentCompleted,
    /// 修改已实现。
    ImplementationCompleted,
    /// 验证已完成。
    VerificationCompleted,
    /// 人工审查中（只有人工可发起）。
    HumanReview,
    /// 人工要求修改（可重新发起人工审查）。
    RequestChanges,
    /// 人工已批准指定版本（只有人工可批准）。
    Approved {
        /// 被批准的版本。
        version_id: VersionId,
        /// 批准人（必须为 [`Actor::Human`]）。
        by: Actor,
        /// 批准时间（UTC）。
        at: Timestamp,
    },
}

impl ApprovalState {
    /// 稳定的状态标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::AiAssessmentCompleted => "ai_assessment_completed",
            Self::ImplementationCompleted => "implementation_completed",
            Self::VerificationCompleted => "verification_completed",
            Self::HumanReview => "human_review",
            Self::RequestChanges => "request_changes",
            Self::Approved { .. } => "approved",
        }
    }
}

/// 会话/版本的最终审批状态机。
///
/// 所有转换都追加 [`AuditEvent`]；最终 `Approved` 必须由人工针对具体版本执行。
/// 审批通过不等于已 Apply：落地仍需单独执行（spec §11、§20 第 10 条）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewApproval {
    state: ApprovalState,
    #[serde(default)]
    audit: Vec<AuditEvent>,
}

impl ReviewApproval {
    /// 创建初始为 [`ApprovalState::Draft`] 的审批状态。
    pub fn new() -> Self {
        Self {
            state: ApprovalState::Draft,
            audit: Vec::new(),
        }
    }

    /// 当前审批状态。
    pub fn state(&self) -> &ApprovalState {
        &self.state
    }

    /// 审批状态转换的审计历史。
    pub fn audit(&self) -> &[AuditEvent] {
        &self.audit
    }

    /// 是否已批准。
    pub fn is_approved(&self) -> bool {
        matches!(self.state, ApprovalState::Approved { .. })
    }

    /// 已批准的版本（仅 `Approved` 状态有值）。
    pub fn approved_version(&self) -> Option<VersionId> {
        match &self.state {
            ApprovalState::Approved { version_id, .. } => Some(*version_id),
            _ => None,
        }
    }

    /// 批准人（仅 `Approved` 状态有值）。
    pub fn approved_by(&self) -> Option<&Actor> {
        match &self.state {
            ApprovalState::Approved { by, .. } => Some(by),
            _ => None,
        }
    }

    /// 标记 AI 评估阶段完成：`Draft -> AiAssessmentCompleted`。
    pub fn mark_ai_assessment_completed(
        &mut self,
        actor: &Actor,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        let next = ApprovalState::AiAssessmentCompleted;
        self.require_state(matches!(self.state, ApprovalState::Draft), next.as_str())?;
        self.set_state(next, actor, at, "ai_assessment_completed");
        Ok(())
    }

    /// 标记实现阶段完成：`AiAssessmentCompleted -> ImplementationCompleted`。
    pub fn mark_implementation_completed(
        &mut self,
        actor: &Actor,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        let next = ApprovalState::ImplementationCompleted;
        self.require_state(
            matches!(self.state, ApprovalState::AiAssessmentCompleted),
            next.as_str(),
        )?;
        self.set_state(next, actor, at, "implementation_completed");
        Ok(())
    }

    /// 标记验证阶段完成：`ImplementationCompleted -> VerificationCompleted`。
    pub fn mark_verification_completed(
        &mut self,
        actor: &Actor,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        let next = ApprovalState::VerificationCompleted;
        self.require_state(
            matches!(self.state, ApprovalState::ImplementationCompleted),
            next.as_str(),
        )?;
        self.set_state(next, actor, at, "verification_completed");
        Ok(())
    }

    /// 人工发起审查：`VerificationCompleted | RequestChanges -> HumanReview`（仅人工）。
    pub fn start_human_review(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_human("start human review")?;
        let next = ApprovalState::HumanReview;
        let allowed = matches!(
            self.state,
            ApprovalState::VerificationCompleted | ApprovalState::RequestChanges
        );
        self.require_state(allowed, next.as_str())?;
        self.set_state(next, actor, at, "human_review_started");
        Ok(())
    }

    /// 人工要求修改：`HumanReview -> RequestChanges`（仅人工）。
    pub fn request_changes(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_human("request changes")?;
        let next = ApprovalState::RequestChanges;
        self.require_state(
            matches!(self.state, ApprovalState::HumanReview),
            next.as_str(),
        )?;
        self.set_state(next, actor, at, "changes_requested");
        Ok(())
    }

    /// 人工撤销已给出的批准：`Approved -> RequestChanges`（仅人工，Apply 之前有效）。
    pub fn revoke_approval(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_human("revoke approval")?;
        let next = ApprovalState::RequestChanges;
        self.require_state(
            matches!(self.state, ApprovalState::Approved { .. }),
            next.as_str(),
        )?;
        self.set_state(next, actor, at, "approval_revoked");
        Ok(())
    }

    /// 人工批准指定版本：`HumanReview -> Approved { version_id, by, at }`。
    ///
    /// 只有人工可以批准（AI/Agent/System 均返回 [`DomainError::ActorNotAllowed`]）。
    /// 会话级 [`crate::ReviewSession::approve`] 还会校验版本属于该会话。
    pub fn approve(
        &mut self,
        actor: &Actor,
        version_id: VersionId,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_human("approve the review")?;
        let next = ApprovalState::Approved {
            version_id,
            by: actor.clone(),
            at,
        };
        self.require_state(
            matches!(self.state, ApprovalState::HumanReview),
            next.as_str(),
        )?;
        let from = self.state.as_str();
        self.state = next;
        self.audit.push(AuditEvent::new(
            at,
            actor,
            "approved",
            format!("{from} -> approved (version {version_id})"),
        ));
        Ok(())
    }

    /// 新版本创建后重置为 `Draft`：旧版本的批准不自动延续（docs/AI-REVIEW-POLICY.md §11.4）。
    pub fn restart_for_new_version(&mut self, actor: &Actor, at: Timestamp) {
        self.set_state(ApprovalState::Draft, actor, at, "approval_restarted");
    }

    fn require_state(&self, allowed: bool, to: &'static str) -> Result<(), DomainError> {
        if allowed {
            Ok(())
        } else {
            Err(DomainError::InvalidTransition {
                entity: "review approval",
                from: self.state.as_str(),
                to,
            })
        }
    }

    fn set_state(&mut self, next: ApprovalState, actor: &Actor, at: Timestamp, action: &str) {
        let details = format!("{} -> {}", self.state.as_str(), next.as_str());
        self.audit.push(AuditEvent::new(at, actor, action, details));
        self.state = next;
    }
}

impl Default for ReviewApproval {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(millis: i64) -> Timestamp {
        Timestamp::from_unix_millis(millis)
    }

    fn advance_to_human_review(approval: &mut ReviewApproval) {
        let alice = Actor::human("alice");
        let agent = Actor::agent("reviewer", None);
        approval
            .mark_ai_assessment_completed(&agent, ts(1))
            .unwrap();
        approval
            .mark_implementation_completed(&agent, ts(2))
            .unwrap();
        approval.mark_verification_completed(&agent, ts(3)).unwrap();
        approval.start_human_review(&alice, ts(4)).unwrap();
    }

    #[test]
    fn approval_flow_guards_and_request_changes_loop() {
        let alice = Actor::human("alice");
        let agent = Actor::agent("reviewer", None);
        let mut approval = ReviewApproval::new();
        assert!(!approval.is_approved());
        // 未进入 HumanReview 不能批准。
        assert!(approval.approve(&alice, VersionId::new(), ts(1)).is_err());
        advance_to_human_review(&mut approval);
        assert_eq!(approval.state(), &ApprovalState::HumanReview);

        // 只有人工可以要求修改。
        assert!(matches!(
            approval.request_changes(&agent, ts(5)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        approval.request_changes(&alice, ts(5)).unwrap();
        assert_eq!(approval.state(), &ApprovalState::RequestChanges);
        // 修改后由人工重新发起审查。
        approval.start_human_review(&alice, ts(6)).unwrap();
        let version_id = VersionId::new();
        assert!(matches!(
            approval.approve(&agent, version_id, ts(7)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        approval.approve(&alice, version_id, ts(7)).unwrap();
        assert_eq!(approval.approved_version(), Some(version_id));
        assert_eq!(approval.approved_by(), Some(&alice));
        assert!(matches!(
            approval.state(),
            ApprovalState::Approved { version_id: approved, .. } if *approved == version_id
        ));

        // 批准可在 Apply 之前被人工撤销。
        approval.revoke_approval(&alice, ts(8)).unwrap();
        assert_eq!(approval.state(), &ApprovalState::RequestChanges);

        let json = serde_json::to_string(&approval).unwrap();
        let back: ReviewApproval = serde_json::from_str(&json).unwrap();
        assert_eq!(back, approval);
        assert_eq!(back.audit().len(), 8);
    }

    #[test]
    fn new_version_restarts_approval() {
        let alice = Actor::human("alice");
        let mut approval = ReviewApproval::new();
        advance_to_human_review(&mut approval);
        approval.approve(&alice, VersionId::new(), ts(5)).unwrap();
        assert!(approval.is_approved());
        approval.restart_for_new_version(&alice, ts(6));
        assert_eq!(approval.state(), &ApprovalState::Draft);
        assert!(!approval.is_approved());
    }
}
