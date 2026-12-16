//! Git 后端错误类型。

use std::path::PathBuf;

/// `rw-git-backend` 的统一错误类型，所有错误都携带路径、提交或操作上下文。
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// 无法打开指定路径的 Git 仓库。
    #[error("无法打开 Git 仓库 `{path}`: {source}")]
    Open {
        /// 调用方传入的路径。
        path: PathBuf,
        /// 底层 gix 错误。
        #[source]
        source: gix::Error,
    },
    /// 无法从指定路径向上发现 Git 仓库。
    #[error("无法发现 Git 仓库 `{path}`: {source}")]
    Discover {
        /// 调用方传入的起始路径。
        path: PathBuf,
        /// 底层 gix 错误。
        #[source]
        source: gix::Error,
    },
    /// 访问文件系统失败（读取工作区文件、规范化路径等）。
    #[error("文件系统操作失败 `{path}`: {source}")]
    Io {
        /// 出错的文件或目录路径。
        path: PathBuf,
        /// 底层 IO 错误。
        #[source]
        source: std::io::Error,
    },
    /// 其他 Git 操作失败，携带操作上下文（例如 “读取 HEAD”、`路径 f.txt`）。
    #[error("Git 操作失败（{context}）: {source}")]
    Git {
        /// 操作上下文描述。
        context: String,
        /// 底层错误。
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
    /// 提交 / 修订版本无法解析为仓库中的提交对象。
    #[error("无法解析提交 `{revision}`: {message}")]
    InvalidRevision {
        /// 调用方传入的修订版本字符串。
        revision: String,
        /// 失败原因。
        message: String,
    },
    /// 仓库相对路径非法（为空、绝对路径、包含 `..` / `.` / 重复分隔符或 `:`）。
    #[error("非法仓库相对路径 `{path}`: {reason}")]
    InvalidPath {
        /// 调用方传入的原始路径。
        path: String,
        /// 失败原因。
        reason: String,
    },
    /// 仓库没有工作区（bare 仓库），无法执行需要工作区的操作。
    #[error("仓库 `{path}` 没有工作区（bare 仓库）")]
    NoWorktree {
        /// 仓库的 `.git` 目录路径。
        path: PathBuf,
    },
    /// 长扫描被取消标志中止。
    #[error("Git 操作已取消")]
    Cancelled,
    /// 执行 `git blame` 失败（git 不可用、文件未被跟踪或命令返回非零）。
    #[error("git blame `{path}` 失败：{message}")]
    Blame {
        /// 被 blame 的仓库相对路径。
        path: String,
        /// git 的错误输出或失败原因说明。
        message: String,
    },
}

impl GitError {
    /// 用操作上下文包装任意底层错误。
    pub(crate) fn git<E>(context: impl Into<String>, error: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        Self::Git {
            context: context.into(),
            source: Box::new(error),
        }
    }

    /// 构造无效修订版本错误。
    pub(crate) fn invalid_revision(revision: &str, message: impl ToString) -> Self {
        Self::InvalidRevision {
            revision: revision.to_owned(),
            message: message.to_string(),
        }
    }
}
