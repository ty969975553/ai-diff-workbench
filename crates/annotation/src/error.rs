//! `rw-annotation` 的错误类型。

use thiserror::Error;

/// 锚点创建与校验过程中的错误。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AnnotationError {
    /// 行范围非法：`start_line` 为 0、`end_line < start_line`、超出文件行数，或文件为空。
    #[error("invalid line range {start_line}..={end_line} for a file with {line_count} line(s)")]
    InvalidRange {
        /// 请求的起始行号（1 起始）。
        start_line: u32,
        /// 请求的结束行号（1 起始，包含）。
        end_line: u32,
        /// 文件实际行数。
        line_count: usize,
    },
}
