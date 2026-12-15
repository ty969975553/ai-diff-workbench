//! 行规范化、SHA-256 哈希与文本相似度工具。
//!
//! # 规范化规则
//!
//! 每行只移除**行尾空白**（含行尾 `\r`/`\n`、空格、制表符等 Unicode 空白），
//! 保留行首缩进。因此 CRLF 与 LF 输入产生完全相同的哈希与 `selected_text`。
//!
//! # 哈希格式
//!
//! - `content_hash`：选中行的规范化文本以单个 `\n` 连接（无尾随换行）后的
//!   SHA-256，十六进制小写（64 字符）。空选区为 `SHA-256("")`。
//! - `context_hash`：选中区间**之外**的上下文行（前、后各至多 [`CONTEXT_RADIUS`] 行，
//!   到达文件边界时自然截断，不补空行）规范化后按下列帧格式拼接，再取 SHA-256 十六进制小写：
//!
//!   ```text
//!   before:<before_count>\n<before_lines joined by \n>after:<after_count>\n<after_lines joined by \n>
//!   ```
//!
//!   注意 `before` 行块末尾与字面量 `after:` 直接相邻（行内容不含 `\n`，计数无歧义）。

use std::collections::HashMap;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::lines::LineSource;

/// 上下文哈希使用的半径 K：锚定区间之前和之后各取至多 K 行（spec §5.5 前后文）。
pub const CONTEXT_RADIUS: usize = 3;

/// `CodeAnchor::selected_text` 保存的最大字符数（Unicode 标量值数量），超长时在字符边界截断。
pub const SELECTED_TEXT_MAX_CHARS: usize = 2000;

/// 规范化单行：移除行尾空白与行尾换行，保留行首缩进。
pub fn normalize_line(line: &str) -> &str {
    line.trim_end()
}

/// 计算字节串的 SHA-256，返回 64 字符的十六进制小写字符串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// 截断到至多 `max_chars` 个字符（Unicode 标量值），保证落在字符边界。
pub fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

/// 对已规范化的行计算内容哈希（规则见模块文档）。
pub(crate) fn content_hash_normalized(normalized: &[&str]) -> String {
    sha256_hex(normalized.join("\n").as_bytes())
}

/// 对已规范化的上下文行计算上下文哈希（规则见模块文档）。
pub(crate) fn context_hash_normalized(before: &[&str], after: &[&str]) -> String {
    let mut framed = String::new();
    framed.push_str("before:");
    framed.push_str(&before.len().to_string());
    framed.push('\n');
    framed.push_str(&before.join("\n"));
    framed.push_str("after:");
    framed.push_str(&after.len().to_string());
    framed.push('\n');
    framed.push_str(&after.join("\n"));
    sha256_hex(framed.as_bytes())
}

/// 校验 1 起始闭区间并转换为 0 起始闭区间下标。
pub(crate) fn range_bounds<S: LineSource + ?Sized>(
    lines: &S,
    start_line: u32,
    end_line: u32,
) -> Option<(usize, usize)> {
    let start_line = start_line.checked_sub(1)?;
    let end_line = end_line.checked_sub(1)?;
    if end_line < start_line {
        return None;
    }
    let start = usize::try_from(start_line).ok()?;
    let end = usize::try_from(end_line).ok()?;
    if end >= lines.line_count() {
        return None;
    }
    Some((start, end))
}

/// 取指定 1 起始闭区间的规范化行文本；范围非法时返回 `None`。
pub(crate) fn normalized_range<S: LineSource + ?Sized>(
    lines: &S,
    start_line: u32,
    end_line: u32,
) -> Option<Vec<&str>> {
    let (start, end) = range_bounds(lines, start_line, end_line)?;
    let mut out = Vec::with_capacity(end - start + 1);
    for index in start..=end {
        out.push(normalize_line(lines.line(index)?));
    }
    Some(out)
}

/// 计算指定行区间的内容哈希；范围非法（含空文件）时返回 `None`。
pub fn content_hash<S: LineSource + ?Sized>(
    lines: &S,
    start_line: u32,
    end_line: u32,
) -> Option<String> {
    let normalized = normalized_range(lines, start_line, end_line)?;
    Some(content_hash_normalized(&normalized))
}

/// 计算指定行区间的上下文哈希（前后各至多 [`CONTEXT_RADIUS`] 行，边界截断）；
/// 范围非法时返回 `None`。
pub fn context_hash<S: LineSource + ?Sized>(
    lines: &S,
    start_line: u32,
    end_line: u32,
) -> Option<String> {
    let (start, end) = range_bounds(lines, start_line, end_line)?;
    let count = lines.line_count();
    let before_start = start.saturating_sub(CONTEXT_RADIUS);
    let after_end = end
        .saturating_add(CONTEXT_RADIUS)
        .saturating_add(1)
        .min(count);
    let mut before = Vec::with_capacity(start - before_start);
    for index in before_start..start {
        before.push(normalize_line(lines.line(index)?));
    }
    let mut after = Vec::with_capacity(after_end.saturating_sub(end + 1));
    for index in (end + 1)..after_end {
        after.push(normalize_line(lines.line(index)?));
    }
    Some(context_hash_normalized(&before, &after))
}

/// 生成锚点的 `selected_text`：规范化行以 `\n` 连接，超长时截断到 [`SELECTED_TEXT_MAX_CHARS`] 个字符。
pub(crate) fn selected_text_for_range<S: LineSource + ?Sized>(
    lines: &S,
    start_line: u32,
    end_line: u32,
) -> Option<String> {
    let normalized = normalized_range(lines, start_line, end_line)?;
    let joined = normalized.join("\n");
    Some(truncate_chars(&joined, SELECTED_TEXT_MAX_CHARS).to_owned())
}

/// 把文本中的连续空白折叠为单个空格并去除首尾空白（用于相似度比较）。
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// 字符二元组（bigram）多重集合；单字符文本使用 `(ch, None)`。
fn bigram_counts(text: &str) -> HashMap<(char, Option<char>), u32> {
    let chars: Vec<char> = text.chars().collect();
    let mut counts: HashMap<(char, Option<char>), u32> = HashMap::new();
    match chars.as_slice() {
        [] => {}
        [single] => {
            counts.insert((*single, None), 1);
        }
        _ => {
            for pair in chars.windows(2) {
                *counts.entry((pair[0], Some(pair[1]))).or_insert(0) += 1;
            }
        }
    }
    counts
}

/// 文本相似度（0.0..=1.0）：折叠空白后按字符 bigram 多重集合的 Sørensen–Dice 系数计算。
///
/// 对中英文与标识符改写都稳定；任一为空时返回 0.0。仅用于 Stale 的模糊建议，
/// 绝不用于自动绑定（见 [`crate::relocate`]）。
pub fn text_similarity(a: &str, b: &str) -> f64 {
    let left_text = collapse_whitespace(a);
    let right_text = collapse_whitespace(b);
    if left_text.is_empty() || right_text.is_empty() {
        return 0.0;
    }
    let left = bigram_counts(&left_text);
    let right = bigram_counts(&right_text);
    let total_left: u32 = left.values().sum();
    let total_right: u32 = right.values().sum();
    let overlap: u32 = left
        .iter()
        .map(|(gram, left_count)| {
            let right_count = right.get(gram).copied().unwrap_or(0);
            (*left_count).min(right_count)
        })
        .sum();
    let denominator = f64::from(total_left) + f64::from(total_right);
    if denominator == 0.0 {
        0.0
    } else {
        (2.0 * f64::from(overlap)) / denominator
    }
}
