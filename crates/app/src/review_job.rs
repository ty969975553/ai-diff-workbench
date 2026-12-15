//! Review 面板相关的后台任务（全部通过 `rw-service`，同步阻塞，须在后台线程执行）。
//!
//! 覆盖批注快照读取、批注创建 / 编辑 / 删除 / 回复、人工决策、AI 评估导入、审批状态转换
//! 与版本轮次切换时的批注重定位。所有结果回到 UI 线程后由 `review_actions` 按会话纪元
//! 与 generation 校验，过期结果直接丢弃（DECISIONS D-011）。

use std::fs;
use std::path::Path;

use rw_service::{
    AddAnnotationRequest, Annotation, AnnotationId, DecisionKind, RelocationOutcome,
    ReviewApproval, ReviewService, SessionId, ValidationReport, VersionId,
};

use crate::diff_job::JobError;
use crate::review_model::{ReviewSnapshot, ServiceApprovalAction};
use crate::session_job::map_service_error;

/// 单个评估 JSON 文件的大小上限（8 MiB），避免误选超大文件阻塞后台线程。
const MAX_ASSESSMENT_BYTES: u64 = 8 * 1024 * 1024;

/// 后台读取会话的批注、批注关系与审批状态快照。
pub(crate) fn load_review_snapshot_job(
    service: &ReviewService,
    session_id: SessionId,
) -> Result<ReviewSnapshot, JobError> {
    let annotations = service
        .list_annotations(session_id, None)
        .map_err(map_service_error)?;
    let relations = service.relations(session_id).map_err(map_service_error)?;
    let approval = service
        .get_approval(session_id)
        .map_err(map_service_error)?;
    Ok(ReviewSnapshot {
        annotations,
        relations,
        approval,
    })
}

/// 后台创建人工批注（锚点由服务层在对应快照上计算）。
pub(crate) fn add_annotation_job(
    service: &ReviewService,
    session_id: SessionId,
    request: AddAnnotationRequest,
) -> Result<Annotation, JobError> {
    service
        .add_annotation(session_id, request)
        .map_err(map_service_error)
}

/// 后台修改批注正文。
pub(crate) fn edit_annotation_job(
    service: &ReviewService,
    annotation_id: AnnotationId,
    new_body: String,
) -> Result<Annotation, JobError> {
    service
        .edit_annotation(annotation_id, new_body)
        .map_err(map_service_error)
}

/// 后台删除批注。
pub(crate) fn delete_annotation_job(
    service: &ReviewService,
    annotation_id: AnnotationId,
) -> Result<(), JobError> {
    service
        .delete_annotation(annotation_id)
        .map_err(map_service_error)
}

/// 后台以人工身份回复批注。
pub(crate) fn reply_job(
    service: &ReviewService,
    annotation_id: AnnotationId,
    body: String,
) -> Result<Annotation, JobError> {
    service
        .reply(annotation_id, body)
        .map_err(map_service_error)
}

/// 后台记录人工决策。
pub(crate) fn record_decision_job(
    service: &ReviewService,
    annotation_id: AnnotationId,
    decision: DecisionKind,
) -> Result<Annotation, JobError> {
    service
        .record_decision(annotation_id, decision, None)
        .map_err(map_service_error)
}

/// 后台执行人工审批状态转换。
pub(crate) fn update_approval_job(
    service: &ReviewService,
    session_id: SessionId,
    action: ServiceApprovalAction,
) -> Result<ReviewApproval, JobError> {
    service
        .update_approval(session_id, action)
        .map_err(map_service_error)
}

/// 后台读取评估 JSON 文件并导入到指定批注。
///
/// 文件读取 / 解析失败或服务层拒绝都作为错误返回；校验未通过（存在硬错误）时
/// `rw-service` 仍返回 `ValidationReport` 且不保存评估，由调用方展示报告。
pub(crate) fn import_assessment_job(
    service: &ReviewService,
    session_id: SessionId,
    annotation_id: AnnotationId,
    path: &Path,
) -> Result<ValidationReport, JobError> {
    let metadata = fs::metadata(path).map_err(|error| {
        JobError::Message(format!(
            "读取评估文件元数据失败（{}）：{error}",
            path.display()
        ))
    })?;
    if metadata.len() > MAX_ASSESSMENT_BYTES {
        return Err(JobError::Message(format!(
            "评估文件过大（{} 字节，上限 {} MiB）：{}",
            metadata.len(),
            MAX_ASSESSMENT_BYTES / (1024 * 1024),
            path.display()
        )));
    }
    let json = fs::read_to_string(path).map_err(|error| {
        JobError::Message(format!("读取评估文件失败（{}）：{error}", path.display()))
    })?;
    service
        .import_assessment(session_id, annotation_id, &json)
        .map_err(map_service_error)
}

/// 后台把来源版本的锚定批注重定位到目标版本。
pub(crate) fn relocate_annotations_job(
    service: &ReviewService,
    session_id: SessionId,
    from_version: VersionId,
    to_version: VersionId,
) -> Result<Vec<RelocationOutcome>, JobError> {
    service
        .relocate_annotations(session_id, from_version, to_version)
        .map_err(map_service_error)
}
