//! `rw-apply` 的统一错误类型。

use crate::preflight::PreflightReport;

/// `rw-apply` 所有公开操作返回的错误。
///
/// 预检冲突通过 [`ApplyError::PreflightFailed`] 携带完整的 [`PreflightReport`]，
/// 调用方可以据此在 UI 中逐文件展示原因，而不是只拿到一段文本。
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// 预检未通过；未对工作区做任何修改。
    #[error("preflight failed: {report}")]
    PreflightFailed {
        /// 逐文件预检报告。
        report: PreflightReport,
    },
    /// 路径非法（绝对路径、越界、保留设备名、ADS、尾随点 / 空格等）。
    #[error("invalid path {path}: {reason}")]
    InvalidPath {
        /// 计划中的原始相对路径。
        path: String,
        /// 非法原因。
        reason: String,
    },
    /// 文件系统 IO 错误。
    #[error("io error during {context}: {source}")]
    Io {
        /// 发生错误的步骤描述。
        context: String,
        /// 底层 IO 错误。
        #[source]
        source: std::io::Error,
    },
    /// 磁盘上的文件与期望状态不符（外部修改或缺失）。
    ///
    /// `expected` / `actual` 为小写 SHA-256 十六进制字符串；`None` 表示文件不存在。
    #[error("target modified externally: {rel_path}")]
    ExternalModification {
        /// 工作区相对路径。
        rel_path: String,
        /// 期望内容的 SHA-256，或 `None` 表示期望文件不存在。
        expected: Option<String>,
        /// 实际内容的 SHA-256，或 `None` 表示实际不存在。
        actual: Option<String>,
    },
    /// Undo 被整体拒绝：存在 Apply 之后被修改（或缺失 / 出现）的文件。
    #[error("undo refused; files changed since apply: {}", .files.join(", "))]
    UndoConflict {
        /// 与 Apply 记录不一致的文件路径列表。
        files: Vec<String>,
    },
    /// 回滚或恢复失败；消息中包含每个未能恢复的文件及原因。
    #[error("rollback failed: {0}")]
    RollbackFailed(String),
    /// 恢复单个文件失败（备份缺失、哈希不符或 IO 错误）。
    #[error("restore failed: {0}")]
    RestoreFailed(String),
    /// Journal 缺失、损坏或状态不允许当前操作。
    #[error("journal error: {0}")]
    Journal(String),
    /// 文本重新编码失败（目标编码无法表示新内容）。
    #[error("encode failed: {0}")]
    Encode(String),
    /// `compose_partial` 的行编辑参数非法。
    #[error("invalid line edit: {0}")]
    InvalidEdit(String),
    /// 当前状态不允许该操作（例如 journal 目录已包含记录、重复 Undo）。
    #[error("invalid state: {0}")]
    InvalidState(String),
}

impl ApplyError {
    /// 构造带步骤描述的 [`ApplyError::Io`]。
    pub(crate) fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        ApplyError::Io {
            context: context.into(),
            source,
        }
    }
}
