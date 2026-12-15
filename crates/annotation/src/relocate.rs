//! 代码锚点的重定位与 Stale 判定（spec §5.5）。
//!
//! 算法（绝不猜测，禁止把批注自动绑定到错误代码）：
//!
//! 1. 原位置精确校验：若原区间在当前文件内仍然存在且内容哈希一致 -> [`Relocation::Exact`]；
//! 2. 否则扫描当前文件所有与锚点**内容哈希**一致的连续行窗口（长度等于锚点行数）：
//!    - 恰有一个 -> [`Relocation::Moved`]；
//!    - 多个 -> 用**上下文哈希**（前后各至多 3 行、边界截断）消歧：
//!      - 恰好一个上下文一致 -> [`Relocation::Moved`]；
//!      - 仍不唯一（0 个或 2 个以上）-> [`Relocation::Ambiguous`]，列出候选，绝不选一个猜；
//!    - 一个都没有 -> [`Relocation::Stale`]；同时给出可选的模糊建议
//!      （同长度窗口按规范化文本 bigram Dice 相似度 >= [`FUZZY_SUGGESTION_THRESHOLD`] 取最高者），
//!      该建议**仅供人工确认**，不是自动绑定。
//!
//! 无内容匹配时不会自动修改锚点；是否接受重定位、是否标记 Stale 由调用方决定。

use std::fmt;

use rw_core::CodeAnchor;
use serde::{Deserialize, Serialize};

use crate::hash::{
    CONTEXT_RADIUS, SELECTED_TEXT_MAX_CHARS, content_hash_normalized, context_hash_normalized,
    normalize_line, text_similarity, truncate_chars,
};
use crate::lines::LineSource;

/// Stale 模糊建议的相似度阈值（0.6）：候选窗口与 `anchor.selected_text` 的
/// [`text_similarity`] 达到该值才给出建议。
pub const FUZZY_SUGGESTION_THRESHOLD: f64 = 0.6;

/// 1 起始、闭区间的行范围（`start_line <= end_line`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LineRange {
    /// 起始行号（1 起始）。
    pub start_line: u32,
    /// 结束行号（1 起始，包含）。
    pub end_line: u32,
}

impl LineRange {
    /// 构造行范围（不校验；调用方保证 `start_line >= 1 && start_line <= end_line`）。
    pub const fn new(start_line: u32, end_line: u32) -> Self {
        Self {
            start_line,
            end_line,
        }
    }

    /// 范围是否合法（1 起始且 `start_line <= end_line`）。
    pub const fn is_valid(&self) -> bool {
        self.start_line >= 1 && self.start_line <= self.end_line
    }

    /// 范围包含的行数（非法范围返回 0）。
    pub const fn line_count(&self) -> u32 {
        if self.is_valid() {
            self.end_line - self.start_line + 1
        } else {
            0
        }
    }

    /// 是否包含指定行号。
    pub const fn contains(&self, line: u32) -> bool {
        self.is_valid() && self.start_line <= line && line <= self.end_line
    }

    /// 两个合法范围是否重叠（共享至少一行，端点重合也算重叠）。
    pub const fn overlaps(&self, other: &Self) -> bool {
        self.is_valid()
            && other.is_valid()
            && self.start_line <= other.end_line
            && other.start_line <= self.end_line
    }
}

impl fmt::Display for LineRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.start_line == self.end_line {
            write!(f, "{}", self.start_line)
        } else {
            write!(f, "{}..={}", self.start_line, self.end_line)
        }
    }
}

/// Stale 时的模糊候选建议：**必须由人工确认**后才能重新锚定。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    /// 候选起始行号（1 起始）。
    pub start_line: u32,
    /// 候选结束行号（1 起始，包含）。
    pub end_line: u32,
    /// 与锚点 `selected_text` 的相似度（0.0..=1.0）。
    pub similarity: f64,
}

impl Suggestion {
    /// 候选范围。
    pub const fn range(&self) -> LineRange {
        LineRange::new(self.start_line, self.end_line)
    }
}

/// 无法定位锚点的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleReason {
    /// 目标文件为空，任何行锚点都无法定位。
    EmptyFile,
    /// 锚点自身行范围非法（`start_line == 0` 或 `start_line > end_line`）。
    InvalidAnchor,
    /// 新文件中不存在与锚点内容哈希一致的行窗口（代码被改写或删除）。
    ContentNotFound,
    /// `LineSource` 实现无法读取其声明的行（违反 trait 契约），或文件行数超出 `u32` 范围。
    SourceUnavailable,
}

impl StaleReason {
    /// 稳定的机器可读标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::EmptyFile => "empty_file",
            Self::InvalidAnchor => "invalid_anchor",
            Self::ContentNotFound => "content_not_found",
            Self::SourceUnavailable => "source_unavailable",
        }
    }

    /// 面向用户的中文说明。
    pub const fn message(&self) -> &'static str {
        match self {
            Self::EmptyFile => "目标文件为空，无法定位锚点",
            Self::InvalidAnchor => "锚点行范围非法，无法定位",
            Self::ContentNotFound => "新版本中找不到锚点内容（可能已被改写或删除）",
            Self::SourceUnavailable => "无法读取目标文件的行数据",
        }
    }
}

impl fmt::Display for StaleReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// 锚点在一个新行集合上的重定位结果。
///
/// 只有 `Exact` / `Moved` 给出了唯一确定的行范围；`Ambiguous` 列出多个候选由人工选择；
/// `Stale` 表示无法安全定位（可选携带需人工确认的模糊建议）。
/// JSON 使用 `tag = "kind"`，`kind` 为 `exact` / `moved` / `ambiguous` / `stale`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Relocation {
    /// 锚定内容仍在原行号位置（上下文可以已变化）。
    Exact {
        /// 起始行号（1 起始）。
        start: u32,
        /// 结束行号（1 起始，包含）。
        end: u32,
    },
    /// 锚定内容被唯一确定地移动到新的行号位置。
    Moved {
        /// 起始行号（1 起始）。
        start: u32,
        /// 结束行号（1 起始，包含）。
        end: u32,
    },
    /// 内容匹配到多个位置且上下文无法唯一消歧，需要人工选择候选。
    ///
    /// 若多个候选中有 2 个以上上下文哈希也一致，`candidates` 只列出这些上下文一致的候选；
    /// 若没有任何候选上下文一致，则列出全部内容匹配候选。
    Ambiguous {
        /// 候选范围（按起始行号升序）。
        candidates: Vec<LineRange>,
    },
    /// 无法定位；`suggestion` 是需人工确认的模糊候选。
    Stale {
        /// 无法定位的原因。
        reason: StaleReason,
        /// 可选的模糊候选建议（不是自动绑定）。
        suggestion: Option<Suggestion>,
    },
}

impl Relocation {
    /// 是否为 [`Relocation::Exact`]。
    pub const fn is_exact(&self) -> bool {
        matches!(self, Self::Exact { .. })
    }

    /// 是否为 [`Relocation::Moved`]。
    pub const fn is_moved(&self) -> bool {
        matches!(self, Self::Moved { .. })
    }

    /// 是否为 [`Relocation::Ambiguous`]。
    pub const fn is_ambiguous(&self) -> bool {
        matches!(self, Self::Ambiguous { .. })
    }

    /// 是否为 [`Relocation::Stale`]。
    pub const fn is_stale(&self) -> bool {
        matches!(self, Self::Stale { .. })
    }

    /// 是否有唯一确定的行范围（`Exact` 或 `Moved`）。
    pub const fn range(&self) -> Option<LineRange> {
        match self {
            Self::Exact { start, end } | Self::Moved { start, end } => {
                Some(LineRange::new(*start, *end))
            }
            Self::Ambiguous { .. } | Self::Stale { .. } => None,
        }
    }

    /// `Ambiguous` 的候选列表；其他结果为空切片。
    pub fn candidates(&self) -> &[LineRange] {
        match self {
            Self::Ambiguous { candidates } => candidates,
            _ => &[],
        }
    }

    /// `Stale` 时的模糊建议；其他结果为 `None`。
    pub const fn suggestion(&self) -> Option<&Suggestion> {
        match self {
            Self::Stale { suggestion, .. } => suggestion.as_ref(),
            _ => None,
        }
    }
}

/// 按规范化的行集合计算位于 `start_line..=end_line`（1 起始）的上下文哈希。
fn context_hash_at(normalized: &[&str], start_line: u32, end_line: u32) -> Option<String> {
    let start0 = usize::try_from(start_line.checked_sub(1)?).ok()?;
    let end0 = usize::try_from(end_line.checked_sub(1)?).ok()?;
    let count = normalized.len();
    if start0 > end0 || end0 >= count {
        return None;
    }
    let before_start = start0.saturating_sub(CONTEXT_RADIUS);
    let after_end = end0
        .saturating_add(CONTEXT_RADIUS)
        .saturating_add(1)
        .min(count);
    let before = &normalized[before_start..start0];
    let after = &normalized[(end0 + 1).min(count)..after_end];
    Some(context_hash_normalized(before, after))
}

/// 收集新文件所有规范化行；若来源无法读取声明的行则返回 `None`。
fn collect_normalized<S: LineSource + ?Sized>(lines: &S, count: usize) -> Option<Vec<&str>> {
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        out.push(normalize_line(lines.line(index)?));
    }
    Some(out)
}

/// 找出所有内容哈希一致的窗口起始行（1 起始，升序）。
fn content_matches(normalized: &[&str], span: usize, content_hash: &str) -> Vec<u32> {
    let count = normalized.len();
    if span == 0 || span > count {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for start0 in 0..=(count - span) {
        if content_hash_normalized(&normalized[start0..start0 + span]) == content_hash
            && let Ok(start) = u32::try_from(start0 + 1)
        {
            matches.push(start);
        }
    }
    matches
}

fn to_line_ranges(starts: &[u32], span: u32) -> Vec<LineRange> {
    starts
        .iter()
        .map(|&start| LineRange::new(start, start + span - 1))
        .collect()
}

/// 多个内容命中时用上下文哈希消歧；仍不唯一则返回全部相关候选。
fn disambiguate(
    anchor: &CodeAnchor,
    normalized: &[&str],
    span: u32,
    matches: Vec<u32>,
) -> Relocation {
    let context_matches: Vec<u32> = matches
        .iter()
        .copied()
        .filter(|&start| {
            let end = start + span - 1;
            context_hash_at(normalized, start, end).is_some_and(|hash| hash == anchor.context_hash)
        })
        .collect();
    match context_matches.as_slice() {
        [start] => Relocation::Moved {
            start: *start,
            end: *start + span - 1,
        },
        [] => Relocation::Ambiguous {
            candidates: to_line_ranges(&matches, span),
        },
        _ => Relocation::Ambiguous {
            candidates: to_line_ranges(&context_matches, span),
        },
    }
}

/// 无内容匹配时生成带可选模糊建议的 Stale 结果。
fn stale_with_suggestion(anchor: &CodeAnchor, normalized: &[&str], span: u32) -> Relocation {
    let count = normalized.len();
    let span_usize = span as usize;
    let mut best: Option<(u32, f64)> = None;
    if span_usize > 0 && span_usize <= count && !anchor.selected_text.is_empty() {
        for start0 in 0..=(count - span_usize) {
            let candidate_text = normalized[start0..start0 + span_usize].join("\n");
            let capped = truncate_chars(&candidate_text, SELECTED_TEXT_MAX_CHARS);
            let similarity = text_similarity(&anchor.selected_text, capped);
            if best.is_none_or(|(_, best_similarity)| similarity > best_similarity)
                && let Ok(start) = u32::try_from(start0 + 1)
            {
                best = Some((start, similarity));
            }
        }
    }
    let suggestion = match best {
        Some((start, similarity)) if similarity >= FUZZY_SUGGESTION_THRESHOLD => Some(Suggestion {
            start_line: start,
            end_line: start + span - 1,
            similarity,
        }),
        _ => None,
    };
    Relocation::Stale {
        reason: StaleReason::ContentNotFound,
        suggestion,
    }
}

/// 把锚点重定位到新的行集合上（纯函数，不修改 `anchor`）。
///
/// 算法见模块文档。多行锚点按完整连续区间匹配：只要区间内任一行变化，内容哈希即不匹配，
/// 转入 Stale（可带模糊建议），不会部分绑定。文件级 / 全局批注没有锚点，不应调用本函数。
pub fn relocate<S: LineSource + ?Sized>(anchor: &CodeAnchor, new_lines: &S) -> Relocation {
    if !anchor.is_range_valid() {
        return Relocation::Stale {
            reason: StaleReason::InvalidAnchor,
            suggestion: None,
        };
    }
    let count = new_lines.line_count();
    if count == 0 {
        return Relocation::Stale {
            reason: StaleReason::EmptyFile,
            suggestion: None,
        };
    }
    if u32::try_from(count).is_err() {
        return Relocation::Stale {
            reason: StaleReason::SourceUnavailable,
            suggestion: None,
        };
    }
    let Some(normalized) = collect_normalized(new_lines, count) else {
        return Relocation::Stale {
            reason: StaleReason::SourceUnavailable,
            suggestion: None,
        };
    };
    let span = anchor.end_line - anchor.start_line + 1;

    // 1. 原位置精确校验（只比较选中内容，上下文变化仍算 Exact）。
    if (anchor.end_line as usize) <= count {
        let start0 = anchor.start_line as usize - 1;
        let end0 = anchor.end_line as usize;
        if content_hash_normalized(&normalized[start0..end0]) == anchor.content_hash {
            return Relocation::Exact {
                start: anchor.start_line,
                end: anchor.end_line,
            };
        }
    }

    // 2. 全文件扫描内容哈希一致的窗口。
    let matches = content_matches(&normalized, span as usize, &anchor.content_hash);
    match matches.as_slice() {
        [] => stale_with_suggestion(anchor, &normalized, span),
        [start] => Relocation::Moved {
            start: *start,
            end: *start + span - 1,
        },
        _ => disambiguate(anchor, &normalized, span, matches),
    }
}
