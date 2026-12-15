//! 应用服务层统一错误类型：`thiserror` 定义，附带中文用户可读消息与上下文。

use rw_agent_bridge::BridgeError;
use rw_ai_review::AssessmentError;
use rw_annotation::AnnotationError;
use rw_apply::ApplyError;
use rw_core::DomainError;
use rw_git_backend::GitError;
use rw_persistence::PersistenceError;

/// 服务层操作结果别名。
pub type Result<T> = std::result::Result<T, ServiceError>;

/// `rw-service` 的错误类型。
///
/// 面向用户的文本为中文；底层 crate 错误保留为 `source`（或在展示中包含其详情）以便日志与排查。
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    /// 请求的实体不存在。
    #[error("未找到{entity}：{id}")]
    NotFound {
        /// 实体类型中文名（例如“会话”“版本”“批注”）。
        entity: &'static str,
        /// 实体标识字符串。
        id: String,
    },

    /// 调用参数或当前状态不允许该操作（中文说明）。
    #[error("操作无效：{0}")]
    InvalidInput(String),

    /// 长操作被调用方的取消标志中止。
    #[error("操作已取消")]
    Cancelled,

    /// Apply 或人工审批门禁未通过。
    #[error("未满足人工批准条件：{0}")]
    NotApproved(String),

    /// 文件系统读写失败，附带操作上下文。
    #[error("文件系统操作失败（{context}）：{source}")]
    Io {
        /// 操作上下文（中文描述）。
        context: String,
        /// 底层 IO 错误。
        #[source]
        source: std::io::Error,
    },

    /// 内部互斥锁被毒化。
    #[error("服务内部状态锁异常，请重试")]
    LockPoisoned,

    /// 领域状态机 / 权限守卫错误。
    #[error("领域状态错误：{0}")]
    Domain(#[from] DomainError),

    /// 用户仓库只读访问错误。
    #[error("Git 操作失败：{0}")]
    Git(GitError),

    /// SQLite / 私有快照库持久化错误。
    #[error("持久化失败：{0}")]
    Persistence(#[from] PersistenceError),

    /// 工作区写入（Apply / Undo / 预检）错误。
    #[error("应用变更失败：{0}")]
    Apply(#[from] ApplyError),

    /// 锚点创建或重定位错误。
    #[error("批注锚点错误：{0}")]
    Annotation(#[from] AnnotationError),

    /// 评估文档解析 / 校验错误。
    #[error("评估文档错误：{0}")]
    Assessment(#[from] AssessmentError),

    /// Agent 文件协议导出 / 导入错误。
    #[error("Agent 协议错误：{0}")]
    Bridge(#[from] BridgeError),
}

impl ServiceError {
    /// 构造“未找到实体”错误。
    pub fn not_found(entity: &'static str, id: impl Into<String>) -> Self {
        Self::NotFound {
            entity,
            id: id.into(),
        }
    }

    /// 构造无效操作参数错误。
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidInput(message.into())
    }

    /// 构造带上下文的文件系统错误。
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// 构造带路径上下文的文件系统错误。
    pub fn io_path(
        context: impl Into<String>,
        path: &std::path::Path,
        source: std::io::Error,
    ) -> Self {
        Self::Io {
            context: format!("{}（{}）", context.into(), path.display()),
            source,
        }
    }
}

impl From<GitError> for ServiceError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Cancelled => Self::Cancelled,
            other => Self::Git(other),
        }
    }
}
