//! 仓库模式的后台任务：打开仓库、扫描状态与日志、读取提交变更 / 文件历史、
//! 按 [`DiffTarget`] 读取两侧内容并计算 Diff 与语法高亮。
//!
//! 这里只调用 `rw-git-backend` 的只读接口；所有函数都是同步阻塞的，必须在后台任务中执行。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rw_diff_engine::{DiffOptions, FileStatus};
use rw_git_backend::{CommitInfo, GitError, GitRepo, HeadInfo, StatusEntry, TreeChange};

use crate::diff_job::{JobError, PreparedDiff, SyntaxSlot, prepare_from_bytes};
use crate::repo_model::DiffTarget;

/// 历史标签页一次加载的提交数量。
pub(crate) const LOG_LIMIT: usize = 200;
/// 文件历史一次加载的提交数量。
pub(crate) const FILE_HISTORY_LIMIT: usize = 100;

/// 仓库打开 / 刷新后的快照数据。
pub(crate) struct RepoSnapshot {
    /// HEAD 信息。
    pub head: HeadInfo,
    /// 工作区状态条目（按路径排序）。
    pub status: Vec<StatusEntry>,
    /// 提交日志（最新在前）。
    pub log: Vec<CommitInfo>,
}

/// 成功打开的仓库及其初始快照。
pub(crate) struct OpenedRepo {
    /// 只读 Git 服务句柄。
    pub repo: GitRepo,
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

/// 把 `GitError` 映射为后台任务结果：取消保留为 [`JobError::Cancelled`]。
fn map_git(error: GitError) -> JobError {
    match error {
        GitError::Cancelled => JobError::Cancelled,
        other => JobError::Message(other.to_string()),
    }
}

/// 检查取消标志。
fn check_cancel(cancel: &AtomicBool) -> Result<(), JobError> {
    if cancel.load(Ordering::Relaxed) {
        Err(JobError::Cancelled)
    } else {
        Ok(())
    }
}

/// 发现（向上查找）并打开仓库，同时读取 HEAD、状态与日志。
pub(crate) fn open_repo(path: &Path, cancel: &AtomicBool) -> Result<OpenedRepo, JobError> {
    check_cancel(cancel)?;
    let repo = GitRepo::discover(path).map_err(map_git)?;
    let project_name = project_name_for(&repo, path);
    let snapshot = scan_repo(&repo, cancel)?;
    Ok(OpenedRepo {
        repo,
        project_name,
        snapshot,
    })
}

/// 项目显示名称：优先工作区根目录名，其次 git 目录名 / 传入目录名。
fn project_name_for(repo: &GitRepo, requested: &Path) -> String {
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
pub(crate) fn scan_repo(repo: &GitRepo, cancel: &AtomicBool) -> Result<RepoSnapshot, JobError> {
    check_cancel(cancel)?;
    let head = repo.head().map_err(map_git)?;
    let status = repo.status(cancel).map_err(map_git)?;
    check_cancel(cancel)?;
    let log = repo.log(None, LOG_LIMIT).map_err(map_git)?;
    Ok(RepoSnapshot { head, status, log })
}

/// 读取某个提交相对其父提交的文件变更列表。
pub(crate) fn load_commit_changes(
    repo: &GitRepo,
    commit: &str,
) -> Result<Vec<TreeChange>, JobError> {
    repo.commit_changes(commit).map_err(map_git)
}

/// 读取两个提交之间的文件变更列表（`a` 为旧、`b` 为新）。
pub(crate) fn load_compare_changes(
    repo: &GitRepo,
    a: &str,
    b: &str,
) -> Result<Vec<TreeChange>, JobError> {
    repo.compare_commits(a, b).map_err(map_git)
}

/// 读取某个文件的提交历史（第一父链，最新在前）。
pub(crate) fn load_file_history(repo: &GitRepo, path: &str) -> Result<Vec<CommitInfo>, JobError> {
    repo.file_history(path, FILE_HISTORY_LIMIT).map_err(map_git)
}

/// 把 `read_*` 的 `Option<Vec<u8>>` 结果转换为字节（缺失视为空文档）。
fn optional_bytes(result: Result<Option<Vec<u8>>, GitError>) -> Result<Vec<u8>, JobError> {
    match result {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Ok(Vec::new()),
        Err(error) => Err(map_git(error)),
    }
}

/// 读取工作区文件（git clean filter 后的内容）；缺失视为空。
fn worktree_bytes(repo: &GitRepo, path: &str) -> Result<Vec<u8>, JobError> {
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
fn read_target_bytes(repo: &GitRepo, target: &DiffTarget) -> Result<PairBytes, JobError> {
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

/// 按目标读取内容并在后台计算 Diff 与两侧语法高亮。
pub(crate) fn run_repo_diff(
    repo: &GitRepo,
    target: &DiffTarget,
    options: &DiffOptions,
    cancel: &AtomicBool,
    slot: &SyntaxSlot,
) -> Result<RepoPrepared, JobError> {
    check_cancel(cancel)?;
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
        slot,
    )?;
    Ok(RepoPrepared {
        prepared,
        left_title: target.left_title(),
        right_title: target.right_title(),
    })
}
