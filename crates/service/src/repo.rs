//! 用户 Git 仓库只读浏览句柄（包装 `rw-git-backend::GitRepo`）。

use std::path::Path;
use std::sync::atomic::AtomicBool;

use rw_git_backend::GitRepo;

use crate::error::Result;

pub use rw_git_backend::{
    BlameLine, ChangeKind as GitChangeKind, CommitInfo, FileBlame, HeadInfo as GitHeadInfo,
    StatusEntry, TreeChange,
};

/// 用户仓库的只读浏览句柄：提供状态、历史、提交差异与内容读取，不写入用户仓库。
#[derive(Debug, Clone)]
pub struct RepoHandle {
    repo: GitRepo,
}

impl RepoHandle {
    /// 打开指定路径对应的 Git 仓库（工作区根目录或 `.git` 目录）。
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self {
            repo: GitRepo::open(path)?,
        })
    }

    /// 工作区根目录；bare 仓库返回 `None`。
    pub fn workdir(&self) -> Option<&Path> {
        self.repo.workdir()
    }

    /// `.git` 目录（或 bare 仓库目录）的规范化路径。
    pub fn git_dir(&self) -> &Path {
        self.repo.git_dir()
    }

    /// 读取当前 HEAD 状态（分支、提交、是否 detached / unborn）。
    pub fn head(&self) -> Result<GitHeadInfo> {
        Ok(self.repo.head()?)
    }

    /// 计算工作区状态；`cancel` 置位时返回取消错误。
    pub fn status(&self, cancel: &AtomicBool) -> Result<Vec<StatusEntry>> {
        Ok(self.repo.status(cancel)?)
    }

    /// 读取 HEAD 提交中指定路径的 blob 原始字节。
    pub fn read_head_file(&self, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.repo.read_head_file(path)?)
    }

    /// 读取 Index stage 0 中指定路径的 blob 原始字节。
    pub fn read_index_file(&self, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.repo.read_index_file(path)?)
    }

    /// 读取工作区指定路径的原始字节（不经任何过滤器）。
    pub fn read_worktree_file(&self, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.repo.read_worktree_file(path)?)
    }

    /// 读取工作区文件并应用 clean 过滤器，返回 git 存储形式字节。
    pub fn worktree_file_in_git_form(&self, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.repo.worktree_file_in_git_form(path)?)
    }

    /// 读取任意提交（修订版本语法）中指定路径的 blob 原始字节。
    pub fn read_file_at(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.repo.read_file_at(commit, path)?)
    }

    /// 列出 HEAD 提交树中的全部文件路径（不含目录与子模块），按路径排序（轻量：不读取 blob）。
    pub fn head_tree_paths(&self, cancel: &AtomicBool) -> Result<Vec<String>> {
        Ok(self.repo.head_tree_paths(cancel)?)
    }

    /// 计算文件的逐行 blame（工作区内容，含未提交改动；工作区文件缺失时回退 HEAD 版本）。
    pub fn blame_file(&self, path: &str, cancel: &AtomicBool) -> Result<FileBlame> {
        Ok(self.repo.blame_file(path, cancel)?)
    }

    /// 列出从 `start`（`None` 表示 HEAD）开始、按时间从新到旧的提交。
    pub fn log(&self, start: Option<&str>, limit: usize) -> Result<Vec<CommitInfo>> {
        Ok(self.repo.log(start, limit)?)
    }

    /// 列出修改过指定路径的提交（沿 HEAD 第一父链，新到旧）。
    pub fn file_history(&self, path: &str, limit: usize) -> Result<Vec<CommitInfo>> {
        Ok(self.repo.file_history(path, limit)?)
    }

    /// 列出某提交相对其第一父提交的树变更。
    pub fn commit_changes(&self, commit: &str) -> Result<Vec<TreeChange>> {
        Ok(self.repo.commit_changes(commit)?)
    }

    /// 读取单个提交的元数据（完整 ID、缩写、作者、时间、父提交与摘要）。
    pub fn commit_info(&self, commit: &str) -> Result<CommitInfo> {
        Ok(self.repo.commit_info(commit)?)
    }

    /// 比较两个提交的树差异（`a` 为旧、`b` 为新）。
    pub fn compare_commits(&self, a: &str, b: &str) -> Result<Vec<TreeChange>> {
        Ok(self.repo.compare_commits(a, b)?)
    }
}
