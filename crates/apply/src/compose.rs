//! Hunk 级 Apply 的文本合成：把选中的行范围替换应用到基准文档，并保留编码 / BOM / 换行符。
//!
//! [`compose_partial`] 只做纯文本合成（不做 IO）：调用方负责读取 / 写入文件与预检，
//! 再把结果字节作为 [`FileChange::new_content`](crate::FileChange::new_content) 提交给
//! [`execute`](crate::execute)。

use rw_diff_engine::text::{TextDocument, encode_text};
use serde::{Deserialize, Serialize};

use crate::error::ApplyError;

/// 对基准文档的一处行范围替换（行号为 0 基）。
///
/// `old_start..old_start + old_len` 为被替换的基准行范围；`new_lines` 为替换后的新行
/// 内容（不含行终止符）。`old_len == 0` 表示在 `old_start` 行之前插入，`old_start ==
/// base.line_count()` 表示追加到文件末尾。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineEdit {
    /// 替换起始行（0 基）。
    pub old_start: usize,
    /// 被替换的基准行数；0 表示纯插入。
    pub old_len: usize,
    /// 替换后的新行内容；空列表表示删除该范围。
    pub new_lines: Vec<String>,
}

impl LineEdit {
    /// 构造一处行范围替换。
    pub fn new(old_start: usize, old_len: usize, new_lines: Vec<String>) -> Self {
        LineEdit {
            old_start,
            old_len,
            new_lines,
        }
    }
}

/// 把若干行范围替换应用到基准文档，返回按基准编码 / BOM 重新编码后的字节。
///
/// 语义：
/// - `edits` 必须已按 `old_start` 升序排列且互不重叠（`old_start >= 上一处结束行`），
///   否则返回 [`ApplyError::InvalidEdit`]；范围越界同样拒绝。
/// - 未修改的行逐字节保留原内容与原始行终止符（包括混合 EOL）。
/// - 新增行使用基准文档的**主导换行符**（[`EolInfo::dominant`]；无换行时默认 `\n`）。
/// - 末尾换行约定：基准文件以换行符结尾（或为空文件）时结果以换行结尾；基准文件
///   没有末尾换行时结果也不含末尾换行。插入到原最后一行之后时会先给原最后一行补上
///   主导换行符。
/// - 新行内容不得包含 `\r` 或 `\n`。
/// - 重新编码使用基准的编码与 BOM 设置（UTF-8 / UTF-8 BOM / UTF-16 / GBK / GB18030
///   等无损往返）；无法用目标编码表示时返回 [`ApplyError::Encode`]。
/// - 空 `edits` 直接返回基准文档的原始字节。
///
/// [`EolInfo::dominant`]: rw_diff_engine::text::EolInfo::dominant
pub fn compose_partial(base: &TextDocument, edits: &[LineEdit]) -> Result<Vec<u8>, ApplyError> {
    if edits.is_empty() {
        return base.encode().map_err(|e| ApplyError::Encode(e.to_string()));
    }
    validate_edits(base.line_count(), edits)?;
    let dominant = base.eol().dominant();
    let mut entries = build_entries(base, edits, dominant);
    normalize_eols(&mut entries, dominant, keeps_trailing_newline(base));
    let mut text = String::new();
    for (content, eol) in &entries {
        text.push_str(content);
        text.push_str(eol);
    }
    encode_text(&text, base.encoding(), base.has_bom())
        .map_err(|e| ApplyError::Encode(e.to_string()))
}

/// 校验编辑列表：升序、不重叠、不越界、新行不含行终止符。
fn validate_edits(line_count: usize, edits: &[LineEdit]) -> Result<(), ApplyError> {
    let mut previous_end = 0usize;
    for edit in edits {
        let end = edit
            .old_start
            .checked_add(edit.old_len)
            .ok_or_else(|| ApplyError::InvalidEdit("line range overflow".to_owned()))?;
        if end > line_count {
            return Err(ApplyError::InvalidEdit(format!(
                "edit range {}..{} exceeds document line count {}",
                edit.old_start, end, line_count
            )));
        }
        if edit.old_start < previous_end {
            return Err(ApplyError::InvalidEdit(format!(
                "edits must be sorted and non-overlapping: {} starts before previous end {}",
                edit.old_start, previous_end
            )));
        }
        for (index, line) in edit.new_lines.iter().enumerate() {
            if line.contains(['\r', '\n']) {
                return Err(ApplyError::InvalidEdit(format!(
                    "new line {index} must not contain a line terminator"
                )));
            }
        }
        previous_end = end;
    }
    Ok(())
}

/// 按编辑列表生成输出行（内容, 终止符）；新增行暂时使用主导换行符。
fn build_entries(base: &TextDocument, edits: &[LineEdit], dominant: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut cursor = 0usize;
    for edit in edits {
        while cursor < edit.old_start {
            entries.push(base_line(base, cursor));
            cursor += 1;
        }
        for line in &edit.new_lines {
            entries.push((line.clone(), dominant.to_owned()));
        }
        cursor += edit.old_len;
    }
    while cursor < base.line_count() {
        entries.push(base_line(base, cursor));
        cursor += 1;
    }
    entries
}

/// 读取基准第 `index` 行的（内容, 原始终止符）。
fn base_line(base: &TextDocument, index: usize) -> (String, String) {
    let content = base.line(index).unwrap_or_default().to_owned();
    let eol = base.line_eol(index).unwrap_or_default().to_owned();
    (content, eol)
}

/// 结果是否应保留末尾换行：基准非空时跟随基准；空文件视为带末尾换行。
fn keeps_trailing_newline(base: &TextDocument) -> bool {
    if base.line_count() == 0 {
        return true;
    }
    let text = base.text();
    text.ends_with('\n') || text.ends_with('\r')
}

/// 规范化所有行的终止符：非末行不能为空（补主导换行），末行按 `trailing` 决定。
fn normalize_eols(entries: &mut [(String, String)], dominant: &str, trailing: bool) {
    let last_index = entries.len().saturating_sub(1);
    for (_, eol) in entries.iter_mut().take(last_index) {
        if eol.is_empty() {
            *eol = dominant.to_owned();
        }
    }
    if let Some((_, last_eol)) = entries.last_mut() {
        if trailing {
            if last_eol.is_empty() {
                *last_eol = dominant.to_owned();
            }
        } else {
            last_eol.clear();
        }
    }
}
