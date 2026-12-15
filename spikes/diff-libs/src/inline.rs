//! Inline (word / character / grapheme) diffing for paired lines, built on
//! `similar` 3.3.0 with the pure-Rust `unicode` feature enabled.
//!
//! All ranges returned are UTF-8 byte ranges into the original line strings,
//! sorted, non-overlapping and lying on char boundaries.

use similar::{DiffOp, TextDiff};

use crate::model::{InlineChange, InlineMode, InlineOptions};

/// Result of comparing two lines for inline emphasis.
#[derive(Debug, Clone, PartialEq)]
pub struct InlinePair {
    /// Ranges in the old line to emphasize.
    pub old_ranges: Vec<InlineChange>,
    /// Ranges in the new line to emphasize.
    pub new_ranges: Vec<InlineChange>,
    /// Similarity ratio in `0..=1` reported by `similar::TextDiff::ratio()`
    /// over the chosen tokenisation.
    pub similarity: f32,
    /// True when no inline highlight was emitted because the pair was below
    /// the similarity threshold (or inline diffing was disabled).
    pub suppressed: bool,
}

impl InlinePair {
    pub fn empty(similarity: f32, suppressed: bool) -> Self {
        InlinePair {
            old_ranges: Vec::new(),
            new_ranges: Vec::new(),
            similarity,
            suppressed,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.old_ranges.is_empty() && self.new_ranges.is_empty()
    }
}

/// Line-pair similarity in `0..=1`, using Unicode word tokens (UAX #29).
/// Used by the similarity-based side-by-side pairing heuristic.
pub fn text_similarity(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let diff = TextDiff::configure().diff_unicode_words(a, b);
    let ratio = diff.ratio();
    if ratio.is_finite() { ratio.clamp(0.0, 1.0) } else { 0.0 }
}

/// Computes inline emphasis ranges for a pair of lines.
pub fn highlight_inline(old: &str, new: &str, options: &InlineOptions) -> InlinePair {
    if !options.enabled {
        return InlinePair::empty(0.0, true);
    }
    if old == new {
        return InlinePair::empty(1.0, false);
    }

    // `TextDiff` is generic over `DiffableStr`; `&str` inputs use `T = str`.
    let diff = match options.mode {
        InlineMode::Word => TextDiff::configure().diff_unicode_words(old, new),
        InlineMode::Char => TextDiff::configure().diff_chars(old, new),
        InlineMode::Grapheme => TextDiff::configure().diff_graphemes(old, new),
    };

    let similarity = {
        let r = diff.ratio();
        if r.is_finite() { r.clamp(0.0, 1.0) } else { 0.0 }
    };
    if similarity < options.min_similarity {
        return InlinePair::empty(similarity, true);
    }

    let mut old_ranges: Vec<InlineChange> = Vec::new();
    let mut new_ranges: Vec<InlineChange> = Vec::new();
    let mut old_off = 0usize;
    let mut new_off = 0usize;

    for op in diff.ops() {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                old_off += token_range_bytes(&diff, *old_index..*old_index + *len, true);
                new_off += token_range_bytes(&diff, *new_index..*new_index + *len, false);
            }
            DiffOp::Delete { old_index, old_len, .. } => {
                let start = old_off;
                old_off += token_range_bytes(&diff, *old_index..*old_index + *old_len, true);
                push_range(&mut old_ranges, start, old_off, old);
            }
            DiffOp::Insert { new_index, new_len, .. } => {
                let start = new_off;
                new_off += token_range_bytes(&diff, *new_index..*new_index + *new_len, false);
                push_range(&mut new_ranges, start, new_off, new);
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let old_start = old_off;
                old_off += token_range_bytes(&diff, *old_index..*old_index + *old_len, true);
                push_range(&mut old_ranges, old_start, old_off, old);
                let new_start = new_off;
                new_off += token_range_bytes(&diff, *new_index..*new_index + *new_len, false);
                push_range(&mut new_ranges, new_start, new_off, new);
            }
        }
    }

    debug_assert_eq!(old_off, old.len(), "old byte offsets must cover the whole line");
    debug_assert_eq!(new_off, new.len(), "new byte offsets must cover the whole line");

    InlinePair {
        old_ranges,
        new_ranges,
        similarity,
        suppressed: false,
    }
}

fn token_range_bytes(diff: &TextDiff<'_, '_, str>, range: std::ops::Range<usize>, old: bool) -> usize {
    let mut total = 0usize;
    for index in range {
        let slice = if old {
            diff.old_slice(index)
        } else {
            diff.new_slice(index)
        };
        total += slice.map(str::len).unwrap_or(0);
    }
    total
}

fn push_range(ranges: &mut Vec<InlineChange>, start: usize, end: usize, text: &str) {
    if start >= end {
        return;
    }
    debug_assert!(text.is_char_boundary(start), "start {start} not on char boundary");
    debug_assert!(text.is_char_boundary(end), "end {end} not on char boundary");
    if let Some(last) = ranges.last_mut() {
        if last.end as usize == start {
            last.end = end as u32;
            return;
        }
    }
    ranges.push(InlineChange::new(start, end));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::InlineMode;

    fn opts(mode: InlineMode) -> InlineOptions {
        InlineOptions {
            enabled: true,
            mode,
            min_similarity: 0.0,
        }
    }

    fn slices<'a>(text: &'a str, ranges: &[InlineChange]) -> Vec<&'a str> {
        ranges.iter().map(|r| &text[r.range()]).collect()
    }

    fn assert_valid_ranges(text: &str, ranges: &[InlineChange]) {
        let mut prev_end = 0usize;
        for r in ranges {
            assert!(r.start < r.end, "empty/inverted range {r:?}");
            assert!((r.end as usize) <= text.len(), "range out of bounds {r:?}");
            assert!(text.is_char_boundary(r.start as usize), "start not char boundary {r:?}");
            assert!(text.is_char_boundary(r.end as usize), "end not char boundary {r:?}");
            assert!(r.start as usize >= prev_end, "ranges overlap or unsorted: {ranges:?}");
            prev_end = r.end as usize;
        }
    }

    #[test]
    fn word_level_ascii_insertion() {
        let old = "let value = compute_total(items);";
        let new = "let value = compute_total(items, limit);";
        let pair = highlight_inline(old, new, &opts(InlineMode::Word));
        assert!(!pair.suppressed);
        assert_valid_ranges(old, &pair.old_ranges);
        assert_valid_ranges(new, &pair.new_ranges);
        assert!(pair.old_ranges.is_empty(), "old: {:?}", pair.old_ranges);
        let added = slices(new, &pair.new_ranges).concat();
        assert!(added.contains("limit"), "new slices: {:?}", slices(new, &pair.new_ranges));
        assert!(!added.contains("compute"));
    }

    #[test]
    fn word_level_ascii_rename_highlights_identifier_only() {
        let old = "fn process_items(total: usize) -> usize";
        let new = "fn process_totals(total: usize) -> usize";
        let pair = highlight_inline(old, new, &opts(InlineMode::Word));
        assert_valid_ranges(old, &pair.old_ranges);
        assert_valid_ranges(new, &pair.new_ranges);
        let changed_old = slices(old, &pair.old_ranges).concat();
        let changed_new = slices(new, &pair.new_ranges).concat();
        assert!(old.contains(&changed_old) && !changed_old.is_empty());
        assert!(new.contains(&changed_new) && !changed_new.is_empty());
        assert!(changed_old.contains("items"), "changed old: {changed_old:?}");
        assert!(changed_new.contains("totals"), "changed new: {changed_new:?}");
    }

    #[test]
    fn word_level_cjk_highlights_single_ideograph() {
        let old = "这是旧的中文变量名";
        let new = "这是新的中文变量名";
        let pair = highlight_inline(old, new, &opts(InlineMode::Word));
        assert_valid_ranges(old, &pair.old_ranges);
        assert_valid_ranges(new, &pair.new_ranges);
        assert_eq!(slices(old, &pair.old_ranges).concat(), "旧");
        assert_eq!(slices(new, &pair.new_ranges).concat(), "新");
    }

    #[test]
    fn char_level_cjk_and_emoji_ranges_are_utf8_boundaries() {
        // Multi-byte CJK
        let old = "变量名字";
        let new = "变量名称";
        let pair = highlight_inline(old, new, &opts(InlineMode::Char));
        assert_valid_ranges(old, &pair.old_ranges);
        assert_valid_ranges(new, &pair.new_ranges);
        assert_eq!(slices(old, &pair.old_ranges).concat(), "字");
        assert_eq!(slices(new, &pair.new_ranges).concat(), "称");
        assert_eq!(pair.old_ranges[0].range(), 9..12);

        // 4-byte emoji
        let old = "status: 🚀 ready";
        let new = "status: 🛰 ready";
        let pair = highlight_inline(old, new, &opts(InlineMode::Char));
        assert_valid_ranges(old, &pair.old_ranges);
        assert_valid_ranges(new, &pair.new_ranges);
        assert_eq!(slices(old, &pair.old_ranges).concat(), "🚀");
        assert_eq!(slices(new, &pair.new_ranges).concat(), "🛰");

        // Skin-tone modifier emoji: char mode highlights only the modifier,
        // grapheme mode keeps the whole grapheme together.
        let old = "a👍🏽b";
        let new = "a👍🏻b";
        let char_pair = highlight_inline(old, new, &opts(InlineMode::Char));
        assert_valid_ranges(old, &char_pair.old_ranges);
        assert_valid_ranges(new, &char_pair.new_ranges);
        let ch_old = slices(old, &char_pair.old_ranges).concat();
        assert!(ch_old == "🏽" || ch_old == "👍🏽", "char changed: {ch_old:?}");

        let graph_pair = highlight_inline(old, new, &opts(InlineMode::Grapheme));
        assert_valid_ranges(old, &graph_pair.old_ranges);
        assert_valid_ranges(new, &graph_pair.new_ranges);
        assert_eq!(slices(old, &graph_pair.old_ranges).concat(), "👍🏽");
        assert_eq!(slices(new, &graph_pair.new_ranges).concat(), "👍🏻");
    }

    #[test]
    fn grapheme_mode_keeps_zwj_family_together() {
        let old = "hello 👨‍👩‍👧 world";
        let new = "hello 👨‍👩‍👦 world";
        let pair = highlight_inline(old, new, &opts(InlineMode::Grapheme));
        assert_valid_ranges(old, &pair.old_ranges);
        assert_valid_ranges(new, &pair.new_ranges);
        assert_eq!(slices(old, &pair.old_ranges).concat(), "👨‍👩‍👧");
        assert_eq!(slices(new, &pair.new_ranges).concat(), "👨‍👩‍👦");
    }

    #[test]
    fn threshold_suppresses_very_different_lines() {
        let old = "fn a() { return 1; }";
        let new = "completely unrelated sentence about lunch";
        let mut options = InlineOptions {
            enabled: true,
            mode: InlineMode::Word,
            min_similarity: 0.4,
        };
        let pair = highlight_inline(old, new, &options);
        assert!(pair.suppressed, "similarity={} ranges={:?}", pair.similarity, pair.new_ranges);
        assert!(pair.old_ranges.is_empty() && pair.new_ranges.is_empty());
        assert!(pair.similarity < 0.4, "similarity was {}", pair.similarity);

        // Same-shaped lines with a rename are above the threshold.
        let old2 = "let count = items.len();";
        let new2 = "let total = items.len();";
        let pair2 = highlight_inline(old2, new2, &options);
        assert!(!pair2.suppressed, "similarity={}", pair2.similarity);
        assert!(!pair2.old_ranges.is_empty() && !pair2.new_ranges.is_empty());

        // Lowering the threshold allows highlighting; disabling suppresses.
        options.min_similarity = 0.0;
        let pair3 = highlight_inline(old, new, &options);
        assert!(!pair3.suppressed && !pair3.is_empty());
        options.enabled = false;
        let pair4 = highlight_inline(old, new, &options);
        assert!(pair4.suppressed && pair4.is_empty());
    }

    #[test]
    fn text_similarity_handles_edges() {
        assert_eq!(text_similarity("abc", "abc"), 1.0);
        assert_eq!(text_similarity("", "abc"), 0.0);
        assert_eq!(text_similarity("", ""), 1.0);
        let close = text_similarity("let value = compute_total(items);", "let value = compute_total(items, limit);");
        let far = text_similarity("fn a() { return 1; }", "completely unrelated sentence");
        assert!(close > 0.6, "close={close}");
        assert!(far < 0.4, "far={far}");
    }

    #[test]
    fn identical_lines_produce_no_ranges() {
        let pair = highlight_inline("same", "same", &opts(InlineMode::Word));
        assert_eq!(pair.similarity, 1.0);
        assert!(!pair.suppressed);
        assert!(pair.is_empty());
    }
}
