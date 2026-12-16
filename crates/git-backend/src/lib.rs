//! # rw-git-backend
//!
//! Git 安全服务层（基于 gix 0.91）：对用户仓库**严格只读**——仓库发现/打开、HEAD 状态、工作区状态、
//! 内容读取（HEAD / Index / 工作区 / 任意提交，含 clean 过滤器）、文件历史、提交差异与比较
//! （spec §4.2、§11、§12、§15 Phase 2，决策 D-007）。
//!
//! ## 只读保证
//!
//! - 不写 index（不调用 `Outcome::write_changes`）、refs、config、objects 与工作区；
//! - 不提供任何 Commit / Push / Reset / Checkout 或 worktree 变更接口；
//! - clean 过滤器只做内存转换，不把 blob 写入对象库；
//! - 测试通过 `.git` 指纹（文件列表 + 内容 + mtime）在调用全部 API 前后相等来验证。
//!
//! ## 用法要点
//!
//! - [`GitRepo`] 是 `Send + Sync` 的同步 API，供后台线程调用；[`GitRepo::status`] 接受取消标志。
//! - 路径参数为仓库相对路径（`/` 分隔），经 [`GitError::InvalidPath`] 校验拒绝绝对路径与 `..`。
//! - 提交参数接受十六进制 ID、分支名与 `HEAD~n` 等修订版本语法；错误为 [`GitError::InvalidRevision`]。

#![forbid(unsafe_code)]

mod blame;
mod content;
mod error;
mod history;
mod repo;
mod snapshot;
mod status;
mod types;
mod util;

pub use error::GitError;
pub use repo::GitRepo;
pub use types::{
    BlameLine, ChangeKind, CommitInfo, FileBlame, HeadInfo, StatusEntry, TreeChange, TreeFile,
    WorktreeFile, WorktreeListing,
};
