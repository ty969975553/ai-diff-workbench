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
///
/// `trailing_newline` 用于表达版本文件对「结果末尾是否带换行」的意图（例如仅修改末尾
/// 换行的 Hunk，或空基准文件新增无末尾换行的内容）：`None` 跟随基准文档的末尾换行
/// 状态；`Some(true)` / `Some(false)` 显式要求/去除结果末尾的换行符。该字段仅在本次
/// 编辑产生的行恰好成为结果最后一行时生效。旧序列化数据缺少该字段时按 `None` 处理。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineEdit {
    /// 替换起始行（0 基）。
    pub old_start: usize,
    /// 被替换的基准行数；0 表示纯插入。
    pub old_len: usize,
    /// 替换后的新行内容；空列表表示删除该范围。
    pub new_lines: Vec<String>,
    /// 结果末尾换行意图；`None` 跟随基准文档（默认）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailing_newline: Option<bool>,
}

impl LineEdit {
    /// 构造一处行范围替换（末尾换行跟随基准文档）。
    pub fn new(old_start: usize, old_len: usize, new_lines: Vec<String>) -> Self {
        LineEdit {
            old_start,
            old_len,
            new_lines,
            trailing_newline: None,
        }
    }

    /// 显式指定：当本次编辑产生的行成为结果末尾时，是否以主导换行符结尾。
    ///
    /// 用于 Hunk Apply 复现版本文件的末尾换行状态（例如基准 `"a"` 无换行而版本
    /// `"a\n"`；或空基准新增 `"x"` 无换行）。
    pub fn with_trailing_newline(mut self, trailing: bool) -> Self {
        self.trailing_newline = Some(trailing);
        self
    }
}

/// 输出中的一行：内容、终止符以及来源（基准行还是新增行）。
struct Entry {
    content: String,
    eol: String,
    inserted: bool,
    trailing_newline: Option<bool>,
}

/// 把若干行范围替换应用到基准文档，返回按基准编码 / BOM 重新编码后的字节。
///
/// 语义：
/// - `edits` 必须已按 `old_start` 升序排列且互不重叠（`old_start >= 上一处结束行`），
///   否则返回 [`ApplyError::InvalidEdit`]；范围越界同样拒绝。
/// - 未修改的行逐字节保留原内容与原始行终止符（包括混合 EOL、CRLF / LF / CR 与
///   原行的有无终止符）；唯一例外是基准最后一行原本没有终止符，却在其后追加了
///   新行时必须补上主导终止符以分隔两行。
/// - 新增行使用基准文档的**主导换行符**（[`EolInfo::dominant`]；无换行时默认 `\n`）。
/// - 结果末行：
///   - 若末行是未被替换的基准行，保持它原本的终止符（不因基准末尾换行状态被清除
///     或改写；例如基准 `"a\r\nb"` 删除 `b` 得到 `"a\r\n"`）。
///   - 若末行来自新增行，则按该编辑的 [`LineEdit::trailing_newline`] 决定；为 `None`
///     时跟随基准文档的末尾换行状态（空基准视为无末尾换行，因此空文件插入
///     `["x"]` 得到 `"x"` 而非 `"x\n"`）。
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
    finalize_eols(&mut entries, dominant, base.eol().trailing_newline);
    let mut text = String::new();
    for entry in &entries {
        text.push_str(&entry.content);
        text.push_str(&entry.eol);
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

/// 按编辑列表生成输出行；未修改行保留原始终止符，新增行暂用主导换行符。
fn build_entries(base: &TextDocument, edits: &[LineEdit], dominant: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut cursor = 0usize;
    for edit in edits {
        while cursor < edit.old_start {
            entries.push(base_entry(base, cursor));
            cursor += 1;
        }
        for line in &edit.new_lines {
            entries.push(Entry {
                content: line.clone(),
                eol: dominant.to_owned(),
                inserted: true,
                trailing_newline: edit.trailing_newline,
            });
        }
        cursor += edit.old_len;
    }
    while cursor < base.line_count() {
        entries.push(base_entry(base, cursor));
        cursor += 1;
    }
    entries
}

/// 读取基准第 `index` 行对应的输出行（内容与原始终止符原样保留）。
fn base_entry(base: &TextDocument, index: usize) -> Entry {
    Entry {
        content: base.line(index).unwrap_or_default().to_owned(),
        eol: base.line_eol(index).unwrap_or_default().to_owned(),
        inserted: false,
        trailing_newline: None,
    }
}

/// 收尾各行的终止符：
/// - 非末行不得为空（只有基准原先的末行被追加/保留在其后时才会补主导换行符）；
/// - 末行若来自新增行，按显式意图或基准末尾换行状态决定；
/// - 末行若来自基准，保持其原始终止符不变。
fn finalize_eols(entries: &mut [Entry], dominant: &str, base_trailing_newline: bool) {
    let Some((last, rest)) = entries.split_last_mut() else {
        return;
    };
    for entry in rest {
        if entry.eol.is_empty() {
            entry.eol = dominant.to_owned();
        }
    }
    if last.inserted {
        let wants_newline = last.trailing_newline.unwrap_or(base_trailing_newline);
        if wants_newline {
            if last.eol.is_empty() {
                last.eol = dominant.to_owned();
            }
        } else {
            last.eol.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(start: usize, len: usize, lines: &[&str]) -> LineEdit {
        LineEdit::new(
            start,
            len,
            lines.iter().map(|line| (*line).to_owned()).collect(),
        )
    }

    #[test]
    fn rs_1_delete_last_line_keeps_untouched_eol() {
        let cases: &[(&str, &[u8])] = &[
            ("a\r\nb", b"a\r\n"),
            ("a\nb", b"a\n"),
            ("a\rb", b"a\r"),
            ("line1\r\nline2", b"line1\r\n"),
            ("a\r\nb\r\nc", b"a\r\nb\r\n"),
        ];
        for (base, expected) in cases {
            let doc = TextDocument::from_text(base);
            let out =
                compose_partial(&doc, &[edit(doc.line_count() - 1, 1, &[])]).expect("compose");
            assert_eq!(out, *expected, "base {base:?}");
        }
    }

    #[test]
    fn rc_05_empty_base_insert_respects_trailing_newline_intent() {
        let base = TextDocument::from_text("");
        let out = compose_partial(&base, &[edit(0, 0, &["hello"])]).expect("compose");
        assert_eq!(out, b"hello");
        let out = compose_partial(&base, &[edit(0, 0, &["hello"]).with_trailing_newline(true)])
            .expect("compose");
        assert_eq!(out, b"hello\n");
    }

    #[test]
    fn rs_1_trailing_newline_only_edits_are_reproducible() {
        let base = TextDocument::from_text("line1");
        let out = compose_partial(&base, &[edit(0, 1, &["line1"]).with_trailing_newline(true)])
            .expect("add newline");
        assert_eq!(out, b"line1\n");
        let base = TextDocument::from_text("line1\n");
        let out = compose_partial(
            &base,
            &[edit(0, 1, &["line1"]).with_trailing_newline(false)],
        )
        .expect("remove newline");
        assert_eq!(out, b"line1");
        let base = TextDocument::from_text("a\r\nb\r\n");
        let out = compose_partial(&base, &[edit(1, 1, &["b"]).with_trailing_newline(false)])
            .expect("strip crlf");
        assert_eq!(out, b"a\r\nb");
    }

    #[test]
    fn rs_1_mixed_eol_untouched_lines_are_byte_preserved() {
        let base = TextDocument::from_text("a\r\nb\nc\rd");
        let out = compose_partial(&base, &[edit(1, 1, &["B"])]).expect("compose");
        assert_eq!(out, b"a\r\nB\r\nc\rd");
        let out = compose_partial(&base, &[edit(3, 1, &[])]).expect("delete last");
        assert_eq!(out, b"a\r\nb\nc\r");
        let out = compose_partial(&base, &[edit(0, 1, &[])]).expect("delete first");
        assert_eq!(out, b"b\nc\rd");
    }
}
