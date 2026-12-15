//! ReviewSession：一次代码审查会话（spec §4.1）。
//!
//! 会话持有创建时冻结的 [`BaseSnapshot`]（Original，不可变）、版本 ID 列表与最终审批状态轴。
//! 字段私有，通过只读访问器、[`ReviewSession::approval_mut`] 与受控方法操作；
//! 持久层通过 serde JSON 往返恢复完整状态。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::approval::ReviewApproval;
use crate::authorization::SessionAuthorization;
use crate::error::DomainError;
use crate::ids::{AnnotationId, SessionId, VersionId};
use crate::snapshot::BaseSnapshot;
use crate::time::Timestamp;

/// 会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// 进行中。
    Active,
    /// 已结束/归档。
    Closed,
}

impl SessionStatus {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Closed => "closed",
        }
    }
}

/// 一次 Review Session。
///
/// `repo_root` 为用户仓库根的字符串路径；`base` 为不可变的 Original 基准快照；
/// `approval` 为独立的最终审批状态轴（只有人工可批准）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSession {
    id: SessionId,
    title: String,
    repo_root: String,
    created_at: Timestamp,
    base: BaseSnapshot,
    #[serde(default)]
    version_ids: Vec<VersionId>,
    #[serde(default)]
    approval: ReviewApproval,
    /// Session 级自动执行授权策略；默认所有批注都必须等待人工确认（spec §6.2 A、§8.2）。
    #[serde(default)]
    authorization: SessionAuthorization,
    status: SessionStatus,
}

impl ReviewSession {
    /// 创建新的活跃会话（生成新的 [`SessionId`]，尚无版本，审批为 `Draft`）。
    pub fn new(
        title: impl Into<String>,
        repo_root: impl Into<String>,
        base: BaseSnapshot,
        created_at: Timestamp,
    ) -> Self {
        Self {
            id: SessionId::new(),
            title: title.into(),
            repo_root: repo_root.into(),
            created_at,
            base,
            version_ids: Vec::new(),
            approval: ReviewApproval::new(),
            authorization: SessionAuthorization::default(),
            status: SessionStatus::Active,
        }
    }

    /// 会话唯一标识。
    pub const fn id(&self) -> SessionId {
        self.id
    }

    /// 会话标题。
    pub fn title(&self) -> &str {
        &self.title
    }

    /// 用户仓库根路径。
    pub fn repo_root(&self) -> &str {
        &self.repo_root
    }

    /// 创建时间（UTC）。
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// 创建会话时捕获的原始基准快照（Original，只读）。
    pub fn base(&self) -> &BaseSnapshot {
        &self.base
    }

    /// 会话包含的版本标识列表。
    pub fn version_ids(&self) -> &[VersionId] {
        &self.version_ids
    }

    /// 最终审批状态轴（只读）。
    pub fn approval(&self) -> &ReviewApproval {
        &self.approval
    }

    /// 最终审批状态轴（可变；转换仍受 [`ReviewApproval`] 的方法与角色守卫约束）。
    pub fn approval_mut(&mut self) -> &mut ReviewApproval {
        &mut self.approval
    }

    /// 会话状态。
    pub const fn status(&self) -> SessionStatus {
        self.status
    }

    /// Session 级自动执行授权策略（默认要求人工逐条确认）。
    pub fn authorization(&self) -> &SessionAuthorization {
        &self.authorization
    }

    /// 指定批注是否已被 Session 显式授权自动执行（默认 `false`）。
    pub fn allows_auto_execution(&self, annotation_id: AnnotationId) -> bool {
        self.authorization.allows_auto_execution(annotation_id)
    }

    /// 人工显式授权列出的批注可自动执行（仅人工可设置；覆盖之前的策略）。
    ///
    /// 授权列表会去重并排序；授权只影响 `accepted` 评估的 `requires_human_decision = false`
    /// 与计划推导，不会跳过人工的 Resolve / Approval。
    pub fn authorize_auto_execution(
        &mut self,
        actor: &Actor,
        annotation_ids: Vec<AnnotationId>,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_human("authorize automatic execution")?;
        let mut annotation_ids = annotation_ids;
        annotation_ids.sort();
        annotation_ids.dedup();
        self.authorization = SessionAuthorization::AutoExecuteAuthorized {
            annotation_ids,
            authorized_by: actor.clone(),
            authorized_at: at,
        };
        Ok(())
    }

    /// 人工取消自动执行授权，恢复“所有批注必须等待人工确认”的默认策略。
    pub fn require_human_confirmation(&mut self, actor: &Actor) -> Result<(), DomainError> {
        actor.require_human("reset automatic execution authorization")?;
        self.authorization = SessionAuthorization::HumanConfirmationRequired;
        Ok(())
    }

    /// 登记一个版本到会话（幂等）。
    pub fn register_version(&mut self, version_id: VersionId) {
        if !self.version_ids.contains(&version_id) {
            self.version_ids.push(version_id);
        }
    }

    /// 人工结束会话（`Active -> Closed`）；仅人工可关闭。
    pub fn close(&mut self, actor: &Actor) -> Result<(), DomainError> {
        actor.require_human("close the session")?;
        if self.status == SessionStatus::Closed {
            return Err(DomainError::InvalidTransition {
                entity: "review session",
                from: SessionStatus::Closed.as_str(),
                to: SessionStatus::Closed.as_str(),
            });
        }
        self.status = SessionStatus::Closed;
        Ok(())
    }

    /// 人工批准会话中的指定版本：`HumanReview -> Approved { version_id, by, at }`。
    ///
    /// 只有人工可以批准；版本必须属于本会话，否则返回 [`DomainError::UnknownVersion`]。
    /// 新版本必须重新走审批流程（参见 [`ReviewApproval::restart_for_new_version`]）。
    pub fn approve(
        &mut self,
        actor: &Actor,
        version_id: VersionId,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_human("approve the session review")?;
        if !self.version_ids.contains(&version_id) {
            return Err(DomainError::UnknownVersion(version_id));
        }
        self.approval.approve(actor, version_id, at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{BaseSnapshot, SnapshotLayers};

    fn sample_base_snapshot() -> BaseSnapshot {
        BaseSnapshot::new(
            Timestamp::from_unix_millis(500),
            None,
            SnapshotLayers {
                head: None,
                index: None,
                working_tree: "snapshot-working-tree".to_owned(),
            },
            vec!["untracked.txt".to_owned()],
            Vec::new(),
        )
    }

    #[test]
    fn session_approval_requires_human_and_specific_version() {
        let base = sample_base_snapshot();
        let mut session = ReviewSession::new(
            "Review demo",
            "E:/repo",
            base,
            Timestamp::from_unix_millis(1_000),
        );
        let alice = Actor::human("alice");
        let agent = Actor::agent("reviewer", None);
        let version_id = VersionId::new();
        session.register_version(version_id);
        session.register_version(version_id);
        assert_eq!(session.version_ids().len(), 1);

        // 未进入人工审查状态时不可批准。
        assert!(
            session
                .approve(&alice, version_id, Timestamp::from_unix_millis(2))
                .is_err()
        );
        session
            .approval_mut()
            .mark_ai_assessment_completed(&agent, Timestamp::from_unix_millis(2))
            .unwrap();
        session
            .approval_mut()
            .mark_implementation_completed(&agent, Timestamp::from_unix_millis(3))
            .unwrap();
        session
            .approval_mut()
            .mark_verification_completed(&agent, Timestamp::from_unix_millis(4))
            .unwrap();
        session
            .approval_mut()
            .start_human_review(&alice, Timestamp::from_unix_millis(5))
            .unwrap();

        // AI 不能批准。
        assert!(matches!(
            session.approve(&agent, version_id, Timestamp::from_unix_millis(6)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        // 批准必须绑定会话内的版本。
        assert!(matches!(
            session.approve(&alice, VersionId::new(), Timestamp::from_unix_millis(6)),
            Err(DomainError::UnknownVersion(_))
        ));
        session
            .approve(&alice, version_id, Timestamp::from_unix_millis(6))
            .unwrap();
        assert_eq!(session.approval().approved_version(), Some(version_id));
        assert_eq!(session.approval().approved_by(), Some(&alice));

        let json = serde_json::to_string(&session).unwrap();
        let back: ReviewSession = serde_json::from_str(&json).unwrap();
        assert_eq!(back, session);
        assert_eq!(back.base().original_ref(), "snapshot-working-tree");
    }

    #[test]
    fn rm_10_session_authorization_defaults_to_human_confirmation_and_is_human_controlled() {
        let base = sample_base_snapshot();
        let mut session = ReviewSession::new(
            "Review demo",
            "E:/repo",
            base,
            Timestamp::from_unix_millis(1_000),
        );
        let agent = Actor::agent("reviewer", None);
        let alice = Actor::human("alice");
        let annotation_id = AnnotationId::new();
        assert!(session.authorization().is_human_confirmation_required());
        assert!(!session.allows_auto_execution(annotation_id));

        assert!(matches!(
            session.authorize_auto_execution(
                &agent,
                vec![annotation_id],
                Timestamp::from_unix_millis(2)
            ),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        session
            .authorize_auto_execution(
                &alice,
                vec![annotation_id, annotation_id],
                Timestamp::from_unix_millis(2),
            )
            .unwrap();
        assert!(session.allows_auto_execution(annotation_id));
        assert!(!session.allows_auto_execution(AnnotationId::new()));
        assert_eq!(
            session.authorization().authorized_by(),
            Some(&Actor::human("alice"))
        );
        assert_eq!(
            session.authorization().authorized_annotations(),
            &[annotation_id]
        );

        let json = serde_json::to_string(&session).unwrap();
        let back: ReviewSession = serde_json::from_str(&json).unwrap();
        assert_eq!(back, session);

        assert!(session.require_human_confirmation(&agent).is_err());
        session.require_human_confirmation(&alice).unwrap();
        assert!(session.authorization().is_human_confirmation_required());
        assert!(!session.allows_auto_execution(annotation_id));
    }
}
