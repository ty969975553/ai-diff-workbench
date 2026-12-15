//! 会话 / 版本 / 对比的后台任务（全部通过 `rw-service`，同步阻塞，须在后台线程执行）。
//!
//! 每个入口只做一次服务层调用（或一组只读查询），把 [`ServiceError`] 映射为界面统一的
//! [`JobError`]；所有结果回到 UI 线程后还要经过 generation 校验才会生效（DECISIONS D-011）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rw_diff_engine::{DiffOptions, FileStatus};
use rw_service::{
    ChangedKind, ChangedPath, GitHeadInfo, HumanIdentity, ProgressCallback, RepoHandle,
    ReviewService, ReviewSession, ServiceError, SessionId, Side, StartupRecoveryReport, Version,
    VersionId, VersionParent,
};

use crate::demo_seed::{self, DemoSeedReport};
use crate::diff_job::{JobError, PreparedDiff, SyntaxSlot, prepare_from_bytes};

/// 服务层错误到后台任务结果的映射（取消保持为 [`JobError::Cancelled`]）。
pub(crate) fn map_service_error(error: ServiceError) -> JobError {
    match error {
        ServiceError::Cancelled => JobError::Cancelled,
        other => JobError::Message(other.to_string()),
    }
}

/// 启动阶段的后台结果：已打开的应用服务、恢复报告与（可选的）演示数据。
pub(crate) struct StartupLoaded {
    /// 应用服务句柄。
    pub service: ReviewService,
    /// 实际使用的应用数据目录。
    pub data_dir: PathBuf,
    /// 人工身份名称。
    pub human_name: String,
    /// 启动时 Apply journal 的恢复报告。
    pub recovery: StartupRecoveryReport,
    /// `--demo-review` 的生成结果（失败时保留错误说明，服务仍可用）。
    pub demo: Option<Result<DemoSeedReport, String>>,
}

/// 打开应用服务；若给出 `demo_dir` 则继续生成演示数据（两者都在后台线程执行）。
pub(crate) fn open_service(
    data_dir: &Path,
    human_name: &str,
    demo_dir: Option<&Path>,
    progress: &dyn Fn(&str),
) -> Result<StartupLoaded, String> {
    let service = ReviewService::open(data_dir, HumanIdentity::new(human_name))
        .map_err(|error| format!("打开应用数据失败（{}）：{error}", data_dir.display()))?;
    let recovery = service.startup_recovery().clone();
    let demo = demo_dir.map(|dir| {
        demo_seed::seed_demo_review(&service, dir, progress)
            .map_err(|error| format!("生成演示数据失败：{error:#}"))
    });
    Ok(StartupLoaded {
        service,
        data_dir: data_dir.to_path_buf(),
        human_name: human_name.to_string(),
        recovery,
        demo,
    })
}

/// 打开或进入某个会话所需的数据束。
pub(crate) struct SessionBundle {
    /// 会话。
    pub session: ReviewSession,
    /// 会话内未删除的版本（服务顺序）。
    pub versions: Vec<Version>,
    /// 同一仓库的会话列表（供会话选择器）。
    pub sessions: Vec<ReviewSession>,
    /// 用户仓库只读句柄。
    pub repo: RepoHandle,
    /// 仓库 HEAD 信息。
    pub head: GitHeadInfo,
    /// 项目显示名。
    pub project_name: String,
}

/// 后台加载会话、版本、仓库句柄与同仓库会话列表。
pub(crate) fn open_session_bundle(
    service: &ReviewService,
    session_id: SessionId,
) -> Result<SessionBundle, JobError> {
    let session = service.get_session(session_id).map_err(map_service_error)?;
    let versions = service
        .list_versions(session_id)
        .map_err(map_service_error)?;
    let repo = service
        .open_repo(session.repo_root())
        .map_err(map_service_error)?;
    let head = repo.head().map_err(map_service_error)?;
    let repo_root = session_repo_root(&repo, &session);
    let sessions = service
        .list_sessions(Some(&repo_root))
        .map_err(map_service_error)?;
    let project_name = crate::repo_job::project_name_for(&repo, &repo_root);
    Ok(SessionBundle {
        session,
        versions,
        sessions,
        repo,
        head,
        project_name,
    })
}

/// 会话所属仓库根目录：优先仓库句柄的工作区，其次会话记录。
pub(crate) fn session_repo_root(repo: &RepoHandle, session: &ReviewSession) -> PathBuf {
    repo.workdir()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(session.repo_root()))
}

/// 会话刷新结果（版本、会话状态、HEAD 与同仓库会话列表）。
pub(crate) struct SessionRefresh {
    /// 最新会话状态。
    pub session: ReviewSession,
    /// 最新版本列表。
    pub versions: Vec<Version>,
    /// 最新 HEAD 信息。
    pub head: GitHeadInfo,
    /// 同仓库会话列表。
    pub sessions: Vec<ReviewSession>,
}

/// 后台刷新会话：重新读取会话、版本、HEAD 与同仓库会话列表。
pub(crate) fn refresh_session_job(
    service: &ReviewService,
    session_id: SessionId,
) -> Result<SessionRefresh, JobError> {
    let session = service.get_session(session_id).map_err(map_service_error)?;
    let versions = service
        .list_versions(session_id)
        .map_err(map_service_error)?;
    let repo = service
        .open_repo(session.repo_root())
        .map_err(map_service_error)?;
    let head = repo.head().map_err(map_service_error)?;
    let repo_root = session_repo_root(&repo, &session);
    let sessions = service
        .list_sessions(Some(&repo_root))
        .map_err(map_service_error)?;
    Ok(SessionRefresh {
        session,
        versions,
        head,
        sessions,
    })
}

/// 后台列出会话内版本。
pub(crate) fn load_versions(
    service: &ReviewService,
    session_id: SessionId,
) -> Result<Vec<Version>, JobError> {
    service.list_versions(session_id).map_err(map_service_error)
}

/// 后台列出某仓库的会话（`repo_root` 为工作区根目录）。
pub(crate) fn list_sessions_for(
    service: &ReviewService,
    repo_root: &Path,
) -> Result<Vec<ReviewSession>, JobError> {
    service
        .list_sessions(Some(repo_root))
        .map_err(map_service_error)
}

/// 后台创建会话（可取消、带进度回调）。
pub(crate) fn create_session_job(
    service: &ReviewService,
    repo_root: &Path,
    title: &str,
    cancel: &AtomicBool,
    progress: Option<ProgressCallback<'_>>,
) -> Result<ReviewSession, JobError> {
    service
        .create_session(repo_root, title, cancel, progress)
        .map_err(map_service_error)
}

/// 后台创建版本（`parent` 为 Base 或选中版本）。
pub(crate) fn create_version_job(
    service: &ReviewService,
    session_id: SessionId,
    parent: VersionParent,
    description: &str,
) -> Result<Version, JobError> {
    service
        .create_version(session_id, parent, description)
        .map_err(map_service_error)
}

/// 后台复制版本。
pub(crate) fn copy_version_job(
    service: &ReviewService,
    session_id: SessionId,
    source: VersionId,
    description: Option<String>,
) -> Result<Version, JobError> {
    service
        .copy_version(session_id, source, description.as_deref())
        .map_err(map_service_error)
}

/// 后台删除未应用版本。
pub(crate) fn delete_version_job(
    service: &ReviewService,
    session_id: SessionId,
    version_id: VersionId,
) -> Result<Version, JobError> {
    service
        .delete_version(session_id, version_id)
        .map_err(map_service_error)
}

/// 后台修改版本说明。
pub(crate) fn describe_version_job(
    service: &ReviewService,
    session_id: SessionId,
    version_id: VersionId,
    description: &str,
) -> Result<Version, JobError> {
    service
        .describe(session_id, version_id, description)
        .map_err(map_service_error)
}

/// 后台回收版本物化目录的修改并生成下一轮版本。
pub(crate) fn ingest_round_job(
    service: &ReviewService,
    session_id: SessionId,
    version_id: VersionId,
) -> Result<Version, JobError> {
    service
        .ingest_version_round(session_id, version_id)
        .map_err(map_service_error)
}

/// 后台人工关闭会话。
pub(crate) fn close_session_job(
    service: &ReviewService,
    session_id: SessionId,
) -> Result<ReviewSession, JobError> {
    service.close_session(session_id).map_err(map_service_error)
}

/// 后台查询版本物化目录路径。
pub(crate) fn version_directory_job(
    service: &ReviewService,
    session_id: SessionId,
    version_id: VersionId,
) -> Result<PathBuf, JobError> {
    service
        .version_directory(session_id, version_id)
        .map_err(map_service_error)
}

/// 后台列出两组对比侧之间的变更文件。
pub(crate) fn load_changed_job(
    service: &ReviewService,
    session_id: SessionId,
    left: Side,
    right: Side,
) -> Result<Vec<ChangedPath>, JobError> {
    service
        .compare(session_id, left, right)
        .map_err(map_service_error)
}

/// 会话文件对比的准备结果（含是否启用 `ignore_eol` 的提示）。
pub(crate) struct SessionPairPrepared {
    /// 准备好的 Diff 与两侧文档 / 语法高亮。
    pub prepared: PreparedDiff,
    /// 实际使用的 Diff 选项（`eol_note` 存在时 `ignore_eol = true`）。
    pub options: DiffOptions,
    /// 服务层给出的换行符形式提示。
    pub eol_note: Option<String>,
}

/// 后台通过 `load_pair` 读取会话文件对并计算 Diff。
///
/// 当 `eol_note` 存在时自动启用 `ignore_eol`，避免 Git 存储形式与工作区形式之间的纯换行差异。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_session_pair(
    service: &ReviewService,
    session_id: SessionId,
    left: Side,
    right: Side,
    path: &str,
    kind: ChangedKind,
    base_options: &DiffOptions,
    cancel: &AtomicBool,
    slot: &SyntaxSlot,
) -> Result<SessionPairPrepared, JobError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    let pair = service
        .load_pair(session_id, left, right, path)
        .map_err(map_service_error)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    let mut options = base_options.clone();
    options.ignore_eol = pair.eol_note.is_some();
    let left_bytes = pair.left.as_deref().unwrap_or(&[]);
    let right_bytes = pair.right.as_deref().unwrap_or(&[]);
    let status = status_for_kind(kind);
    let prepared = prepare_from_bytes(
        path,
        None,
        status,
        left_bytes,
        right_bytes,
        path,
        path,
        &options,
        cancel,
        slot,
    )?;
    Ok(SessionPairPrepared {
        prepared,
        options,
        eol_note: pair.eol_note,
    })
}

/// 变更类型到 Diff 文件状态。
fn status_for_kind(kind: ChangedKind) -> FileStatus {
    match kind {
        ChangedKind::Added => FileStatus::Added,
        ChangedKind::Deleted => FileStatus::Deleted,
        ChangedKind::Modified => FileStatus::Modified,
    }
}
