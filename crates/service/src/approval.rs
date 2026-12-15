//! 最终 Review 与 Approval 状态转换（spec 10）：所有转换都以人工身份执行。

use rw_core::{ReviewApproval, SessionId, Timestamp, VersionId};

use crate::error::{Result, ServiceError};
use crate::service::ReviewService;

/// 一次人工审批状态转换动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalAction {
    /// `Draft -> AiAssessmentCompleted`。
    MarkAiAssessmentCompleted,
    /// `AiAssessmentCompleted -> ImplementationCompleted`。
    MarkImplementationCompleted,
    /// `ImplementationCompleted -> VerificationCompleted`。
    MarkVerificationCompleted,
    /// `VerificationCompleted | RequestChanges -> HumanReview`。
    StartHumanReview,
    /// `HumanReview -> RequestChanges`。
    RequestChanges,
    /// `Approved -> RequestChanges`（Apply 之前撤销批准）。
    RevokeApproval,
    /// `HumanReview -> Approved { version_id }`（批准指定版本）。
    Approve {
        /// 被批准的版本。
        version_id: VersionId,
    },
}

impl ReviewService {
    /// 以当前人工身份执行一次审批状态转换并持久化。
    ///
    /// AI 结果导入永远不会自动调用本方法；只有人工动作可以推进、要求修改或批准。
    pub fn update_approval(
        &self,
        session_id: SessionId,
        action: ApprovalAction,
    ) -> Result<ReviewApproval> {
        let mut session = self.load_session(session_id)?;
        let actor = self.human_actor();
        let now = Timestamp::now();
        match action {
            ApprovalAction::Approve { version_id } => {
                let version = self.load_version(session_id, version_id)?;
                if version.status() == rw_core::VersionStatus::Deleted {
                    return Err(ServiceError::invalid("不能批准已删除版本"));
                }
                session.approve(&actor, version_id, now)?;
            }
            ApprovalAction::MarkAiAssessmentCompleted => {
                session
                    .approval_mut()
                    .mark_ai_assessment_completed(&actor, now)?;
            }
            ApprovalAction::MarkImplementationCompleted => {
                session
                    .approval_mut()
                    .mark_implementation_completed(&actor, now)?;
            }
            ApprovalAction::MarkVerificationCompleted => {
                session
                    .approval_mut()
                    .mark_verification_completed(&actor, now)?;
            }
            ApprovalAction::StartHumanReview => {
                session.approval_mut().start_human_review(&actor, now)?;
            }
            ApprovalAction::RequestChanges => {
                session.approval_mut().request_changes(&actor, now)?;
            }
            ApprovalAction::RevokeApproval => {
                session.approval_mut().revoke_approval(&actor, now)?;
            }
        }
        self.inner.store.update_session(&session)?;
        Ok(session.approval().clone())
    }

    /// 读取会话当前的审批状态轴。
    pub fn get_approval(&self, session_id: SessionId) -> Result<ReviewApproval> {
        Ok(self.load_session(session_id)?.approval().clone())
    }
}
