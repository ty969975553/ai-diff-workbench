//! Apply 相关的后台任务：生成计划与预检、执行事务写入、读取历史与撤销。
//!
//! 所有调用都经 `rw-service`（底层由 `rw-apply` 完成预检 / 事务 / 回滚），在后台线程执行；
//! 结果回到 UI 线程后按 generation 与会话纪元丢弃过期结果（DECISIONS D-011）。

use rw_service::{
    ApplyOutcome, ApplyPlanPreview, ApplyScope, ReviewApproval, ReviewService, SessionId,
    StoredApplyRecord, UndoOutcome, VersionId,
};

use crate::diff_job::JobError;
use crate::session_job::map_service_error;

/// 后台生成 Apply 计划与逐文件预检报告，同时读取最新审批状态供门禁展示。
pub(crate) fn plan_apply_job(
    service: &ReviewService,
    session_id: SessionId,
    version_id: VersionId,
    scope: ApplyScope,
) -> Result<(ApplyPlanPreview, ReviewApproval), JobError> {
    let preview = service
        .plan_apply(session_id, version_id, scope)
        .map_err(map_service_error)?;
    let approval = service
        .get_approval(session_id)
        .map_err(map_service_error)?;
    Ok((preview, approval))
}

/// 后台执行 Apply（服务层再次校验批准版本与批准人，事务写入由 `rw-apply` 完成）。
pub(crate) fn execute_apply_job(
    service: &ReviewService,
    preview: ApplyPlanPreview,
) -> Result<ApplyOutcome, JobError> {
    service
        .execute_apply_preview(&preview)
        .map_err(map_service_error)
}

/// 后台读取会话的 Apply 历史。
pub(crate) fn list_apply_history_job(
    service: &ReviewService,
    session_id: SessionId,
) -> Result<Vec<StoredApplyRecord>, JobError> {
    service
        .list_apply_history(session_id)
        .map_err(map_service_error)
}

/// 后台撤销一次已提交的 Apply。
pub(crate) fn undo_apply_job(
    service: &ReviewService,
    history_id: i64,
) -> Result<UndoOutcome, JobError> {
    service.undo_apply(history_id).map_err(map_service_error)
}
