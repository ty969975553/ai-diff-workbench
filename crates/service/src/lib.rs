//! # rw-service
//!
//! 与 GPUI 无关的应用服务层（docs/DECISIONS.md D-022）：编排 Git 只读访问、私有快照库、
//! SQLite、批注锚点、AI 评估校验、Agent 文件协议、审批与 Apply。GPUI 应用只通过本层访问
//! Git、SQLite 与用户工作区（spec 12「UI 不直接操作 Git / SQLite」）。
//!
//! ## 数据目录布局
//!
//! `ReviewService::open(app_data_root, human)` 在根目录下维护：
//!
//! - `workbench.db`：`rw-persistence::Store`（SQLite WAL）；
//! - `store/snapshots.git`：`rw-persistence::SnapshotStore`（独立私有 bare 仓库）；
//! - `versions/<session>/<label>/`：版本物化目录（供外部 Agent 编辑）；
//! - `packages/<package-id>/`：导出的 Review Package；
//! - `apply/<record-id>/`：Apply journal 与备份；
//! - `logs/`：由应用层拥有（本层不写入）。
//!
//! 启动时会恢复未完成的 Apply journal（`rw-apply::recover_incomplete`），结果见
//! [`ReviewService::startup_recovery`]。
//!
//! ## 线程与取消
//!
//! 所有 API 都是同步阻塞的；[`ReviewService`] 是 `Send + Sync` 且克隆开销很小（内部 `Arc`），
//! 应用应在后台线程调用。长操作（如创建会话）接受 `&AtomicBool` 取消标志与可选进度回调。
//!
//! ## 安全约束
//!
//! 用户仓库只读（会话 / 版本 / 对比均不写入用户 `.git` 或工作区）；写用户工作区只能经
//! [`ReviewService::execute_apply`]（`rw-apply`）且必须由人工审批指定版本；绝不自动 Commit /
//! Push / Reset / Checkout；Agent 永远不能 Resolve 批注或 Approve 版本。

#![forbid(unsafe_code)]

mod agent;
mod annotation;
mod apply;
mod approval;
mod assessment;
mod compare;
mod error;
mod repo;
mod service;
mod session;
mod snapshot_source;
mod version;

pub use agent::{AgentImportOutcome, ExportedReviewPackage};
pub use annotation::{
    AddAnnotationRequest, AnnotationFilter, AnnotationTargetKind, RelocationOutcome,
};
pub use apply::{ApplyOutcome, ApplyPlanPreview, ApplyScope, UndoOutcome};
pub use approval::ApprovalAction;
pub use compare::{ChangedKind, ChangedPath, FilePair, Side};
pub use error::{Result, ServiceError};
pub use repo::{BlameLine, FileBlame, GitChangeKind, GitHeadInfo, RepoHandle};
pub use service::{
    HumanIdentity, ProgressCallback, ProgressEvent, RecoveredJournal, RecoveryAction,
    ReviewService, StartupRecoveryReport,
};

// --- 常用领域与协议类型转导出，便于集成层通过 `rw_service` 统一导入。 ---
pub use rw_agent_bridge::{
    AgentInfo, AssessmentUpdate, ChangeStatus, ImplementationUpdate, ImportPlan, NewVersionPlan,
    PackageKind, ReplyUpdate, ReviewPackageManifest, TestRecord as AgentTestRecord,
};
pub use rw_ai_review::{
    AnnotationRelation, AssessmentDocument, RelationKind, ValidationCode, ValidationIssue,
    ValidationReport,
};
pub use rw_annotation::{LineRange, Relocation, StaleReason, Suggestion};
pub use rw_apply::{
    ApplyPlan, ApplyRecord, ExpectedState, FileChange, FilePreflight, FileVerdict, JournalState,
    PreflightReport, RecoveryOutcome, UndoReport,
};
pub use rw_core::{
    Actor, AiAssessment, AnchorSide, Annotation, AnnotationId, AnnotationStatus, AnnotationTarget,
    ApprovalState, AssessmentVerdict, AuditEvent, BaseSnapshot, ChangeRecord, CodeAnchor,
    DecisionKind, DomainError, EolStyle, Evidence, EvidenceKind, FileMetadata,
    HeadInfo as SnapshotHeadInfo, HumanDecision, ImplementationStatus, ModificationPlan,
    ModificationRecord, PlanAction, PlanTask, Reply, ReviewApproval, ReviewSession, SessionId,
    SessionStatus, Timestamp, Version, VersionId, VersionParent, VersionSource, VersionStatus,
};
pub use rw_git_backend::{CommitInfo, StatusEntry, TreeChange};
pub use rw_persistence::{
    AgentImportRecord, ApplyHistoryRecord, ApplyMode, StoredApplyRecord, StoredPlan,
};

#[cfg(test)]
mod tests {
    use super::ReviewService;

    fn assert_send_sync_clone<T: Send + Sync + Clone>() {}

    #[test]
    fn service_handle_is_send_sync_and_cheaply_cloneable() {
        assert_send_sync_clone::<ReviewService>();
    }
}
