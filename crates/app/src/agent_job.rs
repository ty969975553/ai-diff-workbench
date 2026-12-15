//! Agent 文件协议相关的后台任务（导出 Review 包 / 导入 Agent Result），
//! 全部通过 `rw-service` 在后台线程执行；结果回到 UI 线程后按 generation 与会话纪元校验。

use std::path::Path;

use rw_service::{
    AgentImportOutcome, ExportedReviewPackage, PackageKind, ReviewService, SessionId, StoredPlan,
    Version, VersionId, VersionParent,
};

use crate::diff_job::JobError;
use crate::session_job::map_service_error;

/// 为修改任务包创建下一轮占位目标版本（`create_version(parent = Version(source))`）。
pub(crate) fn create_export_placeholder_job(
    service: &ReviewService,
    session_id: SessionId,
    source_version: VersionId,
    source_label: &str,
) -> Result<Version, JobError> {
    let description = format!("导出 Review 包「修改任务」的占位目标版本（源版本 {source_label}）");
    service
        .create_version(
            session_id,
            VersionParent::Version {
                version_id: source_version,
            },
            description,
        )
        .map_err(map_service_error)
}

/// 根据源 / 目标版本批注的人工决策推导并保存修改计划（未确认）。
pub(crate) fn build_export_plan_job(
    service: &ReviewService,
    session_id: SessionId,
    source_version: VersionId,
    target_version: VersionId,
) -> Result<StoredPlan, JobError> {
    service
        .build_plan(session_id, source_version, target_version)
        .map_err(map_service_error)
}

/// 人工确认修改计划后导出修改任务 Review Package。
pub(crate) fn confirm_and_export_job(
    service: &ReviewService,
    session_id: SessionId,
    plan_id: i64,
    source_version: VersionId,
    target_version: VersionId,
) -> Result<ExportedReviewPackage, JobError> {
    service.confirm_plan(plan_id).map_err(map_service_error)?;
    service
        .export_package(
            session_id,
            source_version,
            Some(target_version),
            PackageKind::Modification,
        )
        .map_err(map_service_error)
}

/// 导出评估请求 Review Package（`target_version` 必须为 `None`）。
pub(crate) fn export_assessment_package_job(
    service: &ReviewService,
    session_id: SessionId,
    source_version: VersionId,
) -> Result<ExportedReviewPackage, JobError> {
    service
        .export_package(
            session_id,
            source_version,
            None,
            PackageKind::AssessmentRequest,
        )
        .map_err(map_service_error)
}

/// 导入 Agent Result 文件（服务层完成校验、幂等、版本回写与批注更新）。
pub(crate) fn import_agent_result_job(
    service: &ReviewService,
    session_id: SessionId,
    path: &Path,
) -> Result<AgentImportOutcome, JobError> {
    service
        .import_agent_result(session_id, path)
        .map_err(map_service_error)
}
