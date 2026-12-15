//! # rw-core
//!
//! “AI Code Review Workbench” 的领域模型与状态机（不依赖 GPUI、不做任何 IO）：
//!
//! - [`ReviewSession`]、[`BaseSnapshot`]、[`Version`]、[`Annotation`]（spec §4、§5）；
//! - 四条互相独立的状态轴（spec §5.3、§10）：
//!   1. AI 评估 [`AiAssessment`]（结论、置信度、证据、风险、替代方案、澄清问题）；
//!   2. 人工决策 [`HumanDecision`]（同意 / Override / 要求重评 / 修改批注 / 暂不处理）；
//!   3. 实现状态 [`ImplementationStatus`]；
//!   4. 最终审批 [`ReviewApproval`]（批准绑定到具体版本，只有人工可批准）；
//! - 修改前计划 [`ModificationPlan`]（spec §8.2）与默认任务推导；
//! - 类型化标识 [`SessionId`]、[`BaseSnapshotId`]、[`VersionId`]、[`AnnotationId`]，
//!   UTC 毫秒时间戳 [`Timestamp`]（RFC 3339 往返），操作者 [`Actor`]。
//!
//! 权限不变量（spec §8.3、§10、§20；docs/AI-REVIEW-POLICY.md §3、§11）：
//! 只有人工可以作出/改变人工决策、Override、修改批注正文、解决（Resolve）、重新打开（Reopen）、
//! 批准（Approve）、删除/应用版本以及确认修改计划；AI Agent 可以添加评估、回复和实现状态更新，
//! 但永远不能 Resolve 或 Approve。AI 驳回不会删除批注；Override 保留原始评估并记录人工指令与已知风险。
//!
//! 所有需要持久化或交换的类型都实现 `serde`（JSON）；持久层通过 serde 往返恢复完整状态，
//! 状态转换应经各类型的方法执行，以维持不变量并写入审计事件 [`AuditEvent`]。

pub mod actor;
pub mod anchor;
pub mod annotation;
pub mod approval;
pub mod assessment;
pub mod audit;
pub mod authorization;
pub mod decision;
pub mod error;
pub mod ids;
pub mod implementation;
pub mod plan;
pub mod session;
pub mod snapshot;
pub mod time;
pub mod version;

pub use actor::Actor;
pub use anchor::{AnchorSide, CodeAnchor};
pub use annotation::{
    Annotation, AnnotationRevision, AnnotationStatus, AnnotationTarget, ModificationRecord, Reply,
};
pub use approval::{ApprovalState, ReviewApproval};
pub use assessment::{AiAssessment, AssessmentVerdict, Evidence, EvidenceKind};
pub use audit::AuditEvent;
pub use authorization::SessionAuthorization;
pub use decision::{DecisionKind, HumanDecision};
pub use error::DomainError;
pub use ids::{AnnotationId, BaseSnapshotId, SessionId, VersionId};
pub use implementation::ImplementationStatus;
pub use plan::{
    ModificationPlan, ModificationPlanBuilder, PlanAction, PlanTask, derive_default_task,
};
pub use session::{ReviewSession, SessionStatus};
pub use snapshot::{BaseSnapshot, EolStyle, FileMetadata, HeadInfo, SnapshotLayers};
pub use time::Timestamp;
pub use version::{
    ChangeRecord, Version, VersionLabeler, VersionParent, VersionSource, VersionStatus,
};
