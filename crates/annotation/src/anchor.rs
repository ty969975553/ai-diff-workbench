//! 代码锚点的创建（spec §5.4、§5.5）。
//!
//! 锚点保存：所属文件与 Diff Side、所属版本、原始行号、选中内容哈希（规范化后）、
//! 前后文哈希（前后各至多 3 行）、文件 Blob Hash 以及截断后的选中文本。
//! 哈希与规范化规则见 [`crate::hash`]。

use rw_core::{AnchorSide, CodeAnchor, VersionId};

use crate::error::AnnotationError;
use crate::hash::{
    content_hash, content_hash_normalized, context_hash, context_hash_normalized, range_bounds,
    selected_text_for_range,
};
use crate::lines::LineSource;

/// 行号夹紧结果：非空文件夹紧到 `1..=line_count` 且 `start <= end`；空文件为 `(1, 1)`。
fn clamp_range(line_count: usize, start_line: u32, end_line: u32) -> (u32, u32) {
    if line_count == 0 {
        return (1, 1);
    }
    let max_line = u32::try_from(line_count).unwrap_or(u32::MAX);
    let start = start_line.clamp(1, max_line);
    let end = end_line.clamp(start, max_line);
    (start, end)
}

fn invalid_range(start_line: u32, end_line: u32, line_count: usize) -> AnnotationError {
    AnnotationError::InvalidRange {
        start_line,
        end_line,
        line_count,
    }
}

/// 创建代码锚点。
///
/// 行号会被**夹紧**而不是报错：`start_line` 夹紧到 `1..=line_count`，`end_line` 夹紧到
/// `start_line..=line_count`（例如 `start_line > end_line` 时变成单行）；空文件按空选区生成
/// `start_line = end_line = original_line = 1` 的锚点（选中文本为空，哈希为空内容的哈希）。
/// 需要严格校验时使用 [`try_create_anchor`]。
///
/// 字段语义：
/// - `original_line = start_line`；
/// - `content_hash` = 选中行规范化（移除行尾空白与 EOL）后以 `\n` 连接再取 SHA-256 十六进制小写；
/// - `context_hash` = 选中区间前后各至多 [`crate::CONTEXT_RADIUS`]（3）行（文件边界处截断）的上下文哈希；
/// - `selected_text` = 规范化选中行以 `\n` 连接，至多 [`crate::SELECTED_TEXT_MAX_CHARS`]（2000）字符；
/// - `blob_hash` 由调用方提供（文件 Blob 的哈希，不在此处计算）。
///
/// `lines` 可以是 `&[&str]`、`Vec<String>`、数组等任何实现了 [`LineSource`] 的来源。
pub fn create_anchor<S: LineSource + ?Sized>(
    lines: &S,
    side: AnchorSide,
    start_line: u32,
    end_line: u32,
    version_id: VersionId,
    file: impl Into<String>,
    blob_hash: impl Into<String>,
) -> CodeAnchor {
    let line_count = lines.line_count();
    let (start, end) = clamp_range(line_count, start_line, end_line);
    let content = content_hash(lines, start, end).unwrap_or_else(|| content_hash_normalized(&[]));
    let context =
        context_hash(lines, start, end).unwrap_or_else(|| context_hash_normalized(&[], &[]));
    let selected_text = selected_text_for_range(lines, start, end).unwrap_or_default();
    CodeAnchor {
        file: file.into(),
        side,
        start_line: start,
        end_line: end,
        original_line: start,
        selected_text,
        content_hash: content,
        context_hash: context,
        blob_hash: blob_hash.into(),
        version_id,
    }
}

/// 严格创建代码锚点：行范围必须为 1 起始的合法闭区间且完全落在文件内。
///
/// 非法范围（含空文件）返回 [`AnnotationError::InvalidRange`]，不做夹紧。
/// 其余字段语义与 [`create_anchor`] 完全相同。
pub fn try_create_anchor<S: LineSource + ?Sized>(
    lines: &S,
    side: AnchorSide,
    start_line: u32,
    end_line: u32,
    version_id: VersionId,
    file: impl Into<String>,
    blob_hash: impl Into<String>,
) -> Result<CodeAnchor, AnnotationError> {
    let line_count = lines.line_count();
    if range_bounds(lines, start_line, end_line).is_none() {
        return Err(invalid_range(start_line, end_line, line_count));
    }
    let content = content_hash(lines, start_line, end_line)
        .ok_or_else(|| invalid_range(start_line, end_line, line_count))?;
    let context = context_hash(lines, start_line, end_line)
        .ok_or_else(|| invalid_range(start_line, end_line, line_count))?;
    let selected_text = selected_text_for_range(lines, start_line, end_line)
        .ok_or_else(|| invalid_range(start_line, end_line, line_count))?;
    Ok(CodeAnchor {
        file: file.into(),
        side,
        start_line,
        end_line,
        original_line: start_line,
        selected_text,
        content_hash: content,
        context_hash: context,
        blob_hash: blob_hash.into(),
        version_id,
    })
}
