//! 仓库发现、打开与 HEAD 查询。
//!
//! [`GitRepo`] 内部持有 `gix::ThreadSafeRepository`，因此可以安全地在多个后台线程间共享（`Send + Sync`），
//! 每次调用都在当前线程创建线程局部的 `gix::Repository` 进行只读访问。

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::error::GitError;
use crate::status::collect_status;
use crate::types::{HeadInfo, StatusEntry};
use crate::util::normalize_fs_path;

/// 用户 Git 仓库的只读句柄。
///
/// 所有方法都是同步的阻塞调用，供后台线程使用；长扫描（[`GitRepo::status`]）接受取消标志。
/// 本类型不提供任何写入用户仓库（index / refs / config / objects / worktree）的操作。
#[derive(Debug, Clone)]
pub struct GitRepo {
    /// 线程安全仓库句柄，每次操作转为线程局部 `Repository`。
    pub(crate) inner: gix::ThreadSafeRepository,
    /// 规范化后的 `.git` 目录路径（已去掉 Windows verbatim 前缀）。
    pub(crate) git_dir: PathBuf,
    /// 规范化后的工作区根目录；bare 仓库为 `None`。
    pub(crate) workdir: Option<PathBuf>,
}

impl GitRepo {
    /// 打开指定路径对应的仓库（工作区根目录或 `.git` 目录），不向上搜索。
    ///
    /// 路径先经 `canonicalize` 规范化再交给 gix；返回的 [`GitRepo::git_dir`] 与
    /// [`GitRepo::workdir`] 已去掉 Windows `\\?\` 前缀。
    pub fn open(path: impl AsRef<Path>) -> Result<Self, GitError> {
        let input = path.as_ref();
        let canonical = std::fs::canonicalize(input).map_err(|source| GitError::Io {
            path: input.to_path_buf(),
            source,
        })?;
        let inner =
            gix::ThreadSafeRepository::open(canonical).map_err(|source| GitError::Open {
                path: input.to_path_buf(),
                source,
            })?;
        Ok(Self::from_inner(inner))
    }

    /// 从指定目录（可以是工作区内的任意子目录）向上搜索并打开 Git 仓库。
    pub fn discover(path: impl AsRef<Path>) -> Result<Self, GitError> {
        let input = path.as_ref();
        let canonical = std::fs::canonicalize(input).map_err(|source| GitError::Io {
            path: input.to_path_buf(),
            source,
        })?;
        let inner = gix::ThreadSafeRepository::discover(canonical).map_err(|source| {
            GitError::Discover {
                path: input.to_path_buf(),
                source,
            }
        })?;
        Ok(Self::from_inner(inner))
    }

    /// 由 gix 仓库句柄构造只读句柄，并规范化路径字段。
    fn from_inner(inner: gix::ThreadSafeRepository) -> Self {
        let git_dir = normalize_fs_path(inner.git_dir());
        let workdir = inner.work_dir().map(normalize_fs_path);
        Self {
            inner,
            git_dir,
            workdir,
        }
    }

    /// 返回当前线程局部的 gix 仓库视图（共享底层存储，创建开销很低）。
    pub(crate) fn local(&self) -> gix::Repository {
        self.inner.to_thread_local()
    }

    /// 工作区根目录；bare 仓库返回 `None`。
    pub fn workdir(&self) -> Option<&Path> {
        self.workdir.as_deref()
    }

    /// `.git` 目录（或 bare 仓库目录）的规范化路径。
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// 读取当前 HEAD 状态：分支 / 提交 / 是否 detached / 是否 unborn。
    pub fn head(&self) -> Result<HeadInfo, GitError> {
        let repo = self.local();
        let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
        if head.is_unborn() {
            let branch = head.referent_name().map(|name| name.to_string());
            return Ok(HeadInfo {
                branch,
                commit: None,
                detached: false,
                unborn: true,
            });
        }
        let detached = head.is_detached();
        let branch = if detached {
            None
        } else {
            head.referent_name().map(|name| name.to_string())
        };
        let commit = repo
            .head_commit()
            .map_err(|e| GitError::git("读取 HEAD 提交", e))?
            .id()
            .detach()
            .to_string();
        Ok(HeadInfo {
            branch,
            commit: Some(commit),
            detached,
            unborn: false,
        })
    }

    /// 计算工作区状态（暂存 / 未暂存 / 未跟踪 / 冲突），结果按路径排序。
    ///
    /// 未跟踪文件逐个列出并遵守 `.gitignore`（被忽略文件不出现）。工作区重命名检测保持关闭，
    /// 以与 `git status --porcelain=v2 -z -uall` 默认行为一致。`cancel` 被置位时返回
    /// [`GitError::Cancelled`]：扫描开始前与逐项处理时检查；中途取消会丢弃 gix 迭代器，
    /// 从而触发 gix 自身的并行中断标志并停止后台扫描线程。结果始终按路径排序。
    /// 绝不写回 index 的 stat 缓存。
    pub fn status(&self, cancel: &AtomicBool) -> Result<Vec<StatusEntry>, GitError> {
        collect_status(&self.local(), cancel)
    }
}

/// 把调用方给出的修订版本（完整/缩写十六进制 ID、`HEAD~1`、分支名等）解析为提交对象。
pub(crate) fn resolve_commit<'repo>(
    repo: &'repo gix::Repository,
    revision: &str,
) -> Result<gix::Commit<'repo>, GitError> {
    let id = repo
        .rev_parse_single(revision)
        .map_err(|e| GitError::invalid_revision(revision, e))?;
    let object = id
        .object()
        .map_err(|e| GitError::invalid_revision(revision, e))?;
    object
        .peel_to_commit()
        .map_err(|e| GitError::invalid_revision(revision, e))
}

#[cfg(test)]
mod tests {
    use super::GitRepo;

    #[test]
    fn git_repo_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<GitRepo>();
    }
}
