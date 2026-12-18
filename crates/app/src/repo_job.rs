//! 仓库模式的后台任务：打开仓库、扫描状态与日志、读取提交变更 / 文件历史、
//! 按 [`DiffTarget`] 读取两侧内容并计算 Diff。
//!
//! 所有 Git 访问都经由 `rw-service::RepoHandle`（只读，D-022）；所有函数都是同步阻塞的，
//! 必须在后台任务中执行。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rw_diff_engine::{DiffOptions, FileStatus, LoadError, MAX_FILE_BYTES, TextDocument};
use rw_service::{
    CommitInfo, FileBlame, GitHeadInfo, RepoHandle, ReviewService, StatusEntry, TreeChange,
};

use crate::diff_job::{JobError, PreparedDiff, prepare_from_bytes};
use crate::repo_model::DiffTarget;
use crate::session_job::map_service_error;

/// 历史标签页一次加载的提交数量。
pub(crate) const LOG_LIMIT: usize = 200;
/// 文件历史一次加载的提交数量。
pub(crate) const FILE_HISTORY_LIMIT: usize = 100;

/// 仓库打开 / 刷新后的快照数据。
pub(crate) struct RepoSnapshot {
    /// HEAD 信息。
    pub head: GitHeadInfo,
    /// 工作区状态条目（按路径排序）。
    pub status: Vec<StatusEntry>,
    /// 提交日志（最新在前）。
    pub log: Vec<CommitInfo>,
    /// HEAD 树中的全部文件路径（排序，Files 标签页文件树用）。
    pub head_paths: Vec<String>,
}

/// 成功打开的仓库及其初始快照。
pub(crate) struct OpenedRepo {
    /// 只读仓库句柄。
    pub repo: RepoHandle,
    /// 项目显示名称（优先工作区目录名）。
    pub project_name: String,
    /// 初始快照。
    pub snapshot: RepoSnapshot,
}

/// 后台读取并准备好的一份仓库文件 Diff。
pub(crate) struct RepoPrepared {
    /// 准备好的 Diff 与文档 / 语法高亮。
    pub prepared: PreparedDiff,
    /// 左侧标题。
    pub left_title: String,
    /// 右侧标题。
    pub right_title: String,
}

/// 检查取消标志。
fn check_cancel(cancel: &AtomicBool) -> Result<(), JobError> {
    if cancel.load(Ordering::Relaxed) {
        Err(JobError::Cancelled)
    } else {
        Ok(())
    }
}

/// 判断目录本身是否为 Git 仓库（含 `.git` 目录/文件，或 bare 仓库布局）。
fn is_repo_dir(path: &Path) -> bool {
    path.join(".git").exists() || (path.join("HEAD").is_file() && path.join("objects").is_dir())
}

/// 从给定路径向上查找 Git 仓库根目录（找不到时返回原路径，交给 `RepoHandle::open` 报错）。
pub(crate) fn discover_repo_root(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        if canonical.is_dir() {
            for ancestor in canonical.ancestors() {
                if is_repo_dir(ancestor) {
                    return ancestor.to_path_buf();
                }
            }
        }
        return canonical;
    }
    if path.is_dir() {
        for ancestor in path.ancestors() {
            if is_repo_dir(ancestor) {
                return ancestor.to_path_buf();
            }
        }
    }
    path.to_path_buf()
}

/// 发现（向上查找）并打开仓库，同时读取 HEAD、状态与日志。
pub(crate) fn open_repo(
    service: &ReviewService,
    path: &Path,
    cancel: &AtomicBool,
) -> Result<OpenedRepo, JobError> {
    check_cancel(cancel)?;
    let root = discover_repo_root(path);
    let repo = service.open_repo(&root).map_err(map_service_error)?;
    let project_name = project_name_for(&repo, path);
    let snapshot = scan_repo(&repo, cancel)?;
    Ok(OpenedRepo {
        repo,
        project_name,
        snapshot,
    })
}

/// 项目显示名称：优先工作区根目录名，其次 git 目录名 / 传入目录名。
pub(crate) fn project_name_for(repo: &RepoHandle, requested: &Path) -> String {
    let from_workdir = repo
        .workdir()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let from_git_dir = repo
        .git_dir()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    from_workdir
        .or(from_git_dir)
        .or_else(|| {
            requested
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| requested.display().to_string())
}

/// 重新读取 HEAD、状态与日志。
pub(crate) fn scan_repo(repo: &RepoHandle, cancel: &AtomicBool) -> Result<RepoSnapshot, JobError> {
    check_cancel(cancel)?;
    let started = std::time::Instant::now();
    let head_started = std::time::Instant::now();
    let head = repo.head().map_err(map_service_error)?;
    let head_ms = head_started.elapsed().as_millis();
    // 工作区状态扫描最慢；提交日志与 HEAD 文件路径在独立线程并行读取（只读访问，互不干扰）。
    // gix 启用 `parallel` 特性后，状态扫描内部按 CPU 核心并行检查跟踪文件。
    let (status_result, log_result, paths_result, status_ms, log_ms, paths_ms) =
        std::thread::scope(|scope| {
            let log_handle = {
                let repo = repo.clone();
                scope.spawn(move || {
                    let started = std::time::Instant::now();
                    (repo.log(None, LOG_LIMIT), started.elapsed().as_millis())
                })
            };
            let paths_handle = {
                let repo = repo.clone();
                scope.spawn(move || {
                    let started = std::time::Instant::now();
                    (repo.head_tree_paths(cancel), started.elapsed().as_millis())
                })
            };
            let status_started = std::time::Instant::now();
            let status = repo.status(cancel);
            let status_ms = status_started.elapsed().as_millis();
            let (log, log_ms) = log_handle.join().unwrap_or((
                Err(rw_service::ServiceError::InvalidInput(
                    "读取提交日志线程异常".into(),
                )),
                0,
            ));
            let (paths, paths_ms) = paths_handle.join().unwrap_or((
                Err(rw_service::ServiceError::InvalidInput(
                    "读取仓库文件列表线程异常".into(),
                )),
                0,
            ));
            (status, log, paths, status_ms, log_ms, paths_ms)
        });
    let status = status_result.map_err(map_service_error)?;
    let status_count = status.len();
    check_cancel(cancel)?;
    let log = log_result.map_err(map_service_error)?;
    let head_paths = paths_result.map_err(map_service_error)?;
    tracing::info!(
        target: "workbench",
        "repo scan finished: total_ms={} head_ms={head_ms} status_ms={status_ms} status_entries={status_count} log_ms={log_ms} log_count={} paths_ms={paths_ms} paths_count={}",
        started.elapsed().as_millis(),
        log.len(),
        head_paths.len()
    );
    Ok(RepoSnapshot {
        head,
        status,
        log,
        head_paths,
    })
}

/// Files 标签页：读取到的文件内容。
pub(crate) struct RepoFileContent {
    /// 解码后的文本文档。
    pub document: TextDocument,
    /// 工作区文件不存在（已删除），内容来自 HEAD。
    pub from_head: bool,
}

/// 读取文件用于阅读视图：优先工作区内容（原始字节），工作区缺失（已删除）时回退 HEAD 版本。
pub(crate) fn read_repo_file(
    repo: &RepoHandle,
    path: &str,
    cancel: &AtomicBool,
) -> Result<RepoFileContent, JobError> {
    check_cancel(cancel)?;
    if let Some(workdir) = repo.workdir() {
        let file = workdir.join(path);
        let meta = std::fs::metadata(&file).ok();
        if meta.as_ref().is_some_and(std::fs::Metadata::is_dir) {
            return Err(JobError::Message(format!(
                "`{path}` 是目录 / 子模块条目，无法以文本方式阅读"
            )));
        }
        // 先看文件大小再整体读取，避免误点超大未跟踪文件时先把整份内容读进内存。
        if let Some(meta) = meta
            && meta.is_file()
            && meta.len() > MAX_FILE_BYTES
        {
            return Err(JobError::Message(format!(
                "文件过大（{} 字节，超过上限 {MAX_FILE_BYTES} 字节）",
                meta.len()
            )));
        }
    }
    let (bytes, from_head) = match repo.read_worktree_file(path).map_err(map_service_error)? {
        Some(bytes) => (bytes, false),
        None => match repo.read_head_file(path).map_err(map_service_error)? {
            Some(bytes) => (bytes, true),
            None => {
                return Err(JobError::Message(format!(
                    "无法读取文件：{path}（工作区与 HEAD 均不存在）"
                )));
            }
        },
    };
    check_cancel(cancel)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(JobError::Message(format!(
            "文件过大（{} 字节，超过上限 {MAX_FILE_BYTES} 字节）",
            bytes.len()
        )));
    }
    match TextDocument::from_bytes(&bytes) {
        Ok(document) => Ok(RepoFileContent {
            document,
            from_head,
        }),
        Err(LoadError::Binary { .. }) => Err(JobError::Message(format!(
            "二进制文件：{path}（不显示文本内容）"
        ))),
        Err(error) => Err(JobError::Message(format!("解码失败：{error}"))),
    }
}

/// 读取文件的逐行 blame（工作区内容，含未提交改动；工作区文件缺失时回退 HEAD 版本）。
pub(crate) fn load_blame(
    repo: &RepoHandle,
    path: &str,
    cancel: &AtomicBool,
) -> Result<FileBlame, JobError> {
    check_cancel(cancel)?;
    repo.blame_file(path, cancel).map_err(map_service_error)
}

/// 读取某个提交的元数据（用于 Blame 右键菜单打开提交历史 / 变更）。
pub(crate) fn load_commit_info(repo: &RepoHandle, commit: &str) -> Result<CommitInfo, JobError> {
    repo.commit_info(commit).map_err(map_service_error)
}

/// 读取某个提交相对其父提交的文件变更列表。
pub(crate) fn load_commit_changes(
    repo: &RepoHandle,
    commit: &str,
) -> Result<Vec<TreeChange>, JobError> {
    repo.commit_changes(commit).map_err(map_service_error)
}

/// 读取两个提交之间的文件变更列表（`a` 为旧、`b` 为新）。
pub(crate) fn load_compare_changes(
    repo: &RepoHandle,
    a: &str,
    b: &str,
) -> Result<Vec<TreeChange>, JobError> {
    repo.compare_commits(a, b).map_err(map_service_error)
}

/// 读取某个文件的提交历史（第一父链，最新在前）。
pub(crate) fn load_file_history(
    repo: &RepoHandle,
    path: &str,
) -> Result<Vec<CommitInfo>, JobError> {
    repo.file_history(path, FILE_HISTORY_LIMIT)
        .map_err(map_service_error)
}

/// 把只读内容读取的 `Option<Vec<u8>>` 结果转换为字节（缺失视为空文档）。
fn optional_bytes(result: rw_service::Result<Option<Vec<u8>>>) -> Result<Vec<u8>, JobError> {
    match result {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Ok(Vec::new()),
        Err(error) => Err(map_service_error(error)),
    }
}

/// 读取工作区文件（git clean filter 后的内容）；缺失视为空。
fn worktree_bytes(repo: &RepoHandle, path: &str) -> Result<Vec<u8>, JobError> {
    optional_bytes(repo.worktree_file_in_git_form(path))
}

/// 某一侧内容读取结果。
struct PairBytes {
    left: Vec<u8>,
    right: Vec<u8>,
    left_highlight_path: String,
    right_highlight_path: String,
    old_path: Option<String>,
    status: FileStatus,
}

/// 根据目标读取两侧字节。
fn read_target_bytes(repo: &RepoHandle, target: &DiffTarget) -> Result<PairBytes, JobError> {
    let pair = match target {
        DiffTarget::HeadWorktree {
            path,
            old_path,
            status,
        } => {
            let old = old_path.as_deref().unwrap_or(path);
            PairBytes {
                left: optional_bytes(repo.read_head_file(old))?,
                right: worktree_bytes(repo, path)?,
                left_highlight_path: old.to_string(),
                right_highlight_path: path.clone(),
                old_path: old_path.clone(),
                status: *status,
            }
        }
        DiffTarget::HeadIndex {
            path,
            old_path,
            status,
        } => {
            let old = old_path.as_deref().unwrap_or(path);
            PairBytes {
                left: optional_bytes(repo.read_head_file(old))?,
                right: optional_bytes(repo.read_index_file(path))?,
                left_highlight_path: old.to_string(),
                right_highlight_path: path.clone(),
                old_path: old_path.clone(),
                status: *status,
            }
        }
        DiffTarget::IndexWorktree { path, status } => PairBytes {
            left: optional_bytes(repo.read_index_file(path))?,
            right: worktree_bytes(repo, path)?,
            left_highlight_path: path.clone(),
            right_highlight_path: path.clone(),
            old_path: None,
            status: *status,
        },
        DiffTarget::Untracked { path } => PairBytes {
            left: Vec::new(),
            right: worktree_bytes(repo, path)?,
            left_highlight_path: String::new(),
            right_highlight_path: path.clone(),
            old_path: None,
            status: FileStatus::Added,
        },
        DiffTarget::CommitFile {
            parent,
            commit,
            path,
            old_path,
            status,
            ..
        } => {
            let old = old_path.as_deref().unwrap_or(path);
            let left = match parent {
                Some(parent_id) => optional_bytes(repo.read_file_at(parent_id, old))?,
                None => Vec::new(),
            };
            PairBytes {
                left,
                right: optional_bytes(repo.read_file_at(commit, path))?,
                left_highlight_path: old.to_string(),
                right_highlight_path: path.clone(),
                old_path: old_path.clone(),
                status: *status,
            }
        }
        DiffTarget::CompareFile {
            a,
            b,
            path,
            old_path,
            status,
            ..
        } => {
            let old = old_path.as_deref().unwrap_or(path);
            PairBytes {
                left: optional_bytes(repo.read_file_at(a, old))?,
                right: optional_bytes(repo.read_file_at(b, path))?,
                left_highlight_path: old.to_string(),
                right_highlight_path: path.clone(),
                old_path: old_path.clone(),
                status: *status,
            }
        }
        DiffTarget::Conflict { path } => {
            return Err(JobError::Message(format!(
                "文件 {path} 处于合并冲突状态：本轮暂不支持冲突文件的行级 Diff（集成轮接入）"
            )));
        }
    };
    Ok(pair)
}

/// 按目标读取内容并在后台计算 Diff（语法高亮由视口懒加载按需计算）。
pub(crate) fn run_repo_diff(
    repo: &RepoHandle,
    target: &DiffTarget,
    options: &DiffOptions,
    cancel: &AtomicBool,
) -> Result<RepoPrepared, JobError> {
    check_cancel(cancel)?;
    if let Some(workdir) = repo.workdir() {
        let full = workdir.join(target.path());
        if full.is_dir() {
            return Err(JobError::Message(format!(
                "`{}` 是目录 / 子模块条目，暂不支持在此查看差异",
                target.path()
            )));
        }
    }
    let bytes = read_target_bytes(repo, target)?;
    check_cancel(cancel)?;
    let prepared = prepare_from_bytes(
        target.path(),
        bytes.old_path.as_deref(),
        bytes.status,
        &bytes.left,
        &bytes.right,
        &bytes.left_highlight_path,
        &bytes.right_highlight_path,
        options,
        cancel,
    )?;
    Ok(RepoPrepared {
        prepared,
        left_title: target.left_title(),
        right_title: target.right_title(),
    })
}
