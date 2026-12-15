//! 空白字符（显示空白）与字节范围映射。
//!
//! 当「显示空白」开启时，把行内的空格替换为中点 `·`、制表符替换为箭头 `→`，
//! 同时提供**源字节偏移 → 显示字节偏移**的精确映射，使行内高亮、查找命中、
//! 语法高亮在显示文本上仍能落在正确的字符边界上（spec §3.2 第 17 项）。

use std::ops::Range;

/// 空格的替换字形（U+00B7，UTF-8 长度 2）。
pub const SPACE_GLYPH: &str = "·";
/// 制表符的替换字形（U+2192，UTF-8 长度 3）。
pub const TAB_GLYPH: &str = "→";

/// 一行内容在「显示空白」开关下的显示文本与字节映射。
///
/// - 关闭时 `text` 与源文本相同，`map_range` 为恒等映射；
/// - 开启时空格与制表符被替换为 [`SPACE_GLYPH`] / [`TAB_GLYPH`]，`glyph_ranges`
///   给出这些替代字形在显示文本中的字节范围（用于渲染为更淡的前景色）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhitespaceDisplay {
    text: String,
    source_len: usize,
    /// 源字符边界到显示字符边界的映射（按源偏移升序）；关闭显示空白时为空。
    boundaries: Vec<(usize, usize)>,
    glyph_ranges: Vec<Range<usize>>,
}

impl WhitespaceDisplay {
    /// 由源行内容构造显示映射；`show_whitespace` 为 `false` 时保持原文不变。
    pub fn new(source: &str, show_whitespace: bool) -> Self {
        if !show_whitespace || !source.bytes().any(|b| b == b' ' || b == b'\t') {
            return Self {
                text: source.to_string(),
                source_len: source.len(),
                boundaries: Vec::new(),
                glyph_ranges: Vec::new(),
            };
        }
        let mut text = String::with_capacity(source.len() + 16);
        let mut boundaries = Vec::with_capacity(source.len() + 1);
        let mut glyph_ranges = Vec::new();
        boundaries.push((0, 0));
        for (src_idx, ch) in source.char_indices() {
            let display_start = text.len();
            match ch {
                ' ' => {
                    text.push('·');
                    glyph_ranges.push(display_start..text.len());
                }
                '\t' => {
                    text.push('→');
                    glyph_ranges.push(display_start..text.len());
                }
                _ => text.push(ch),
            }
            boundaries.push((src_idx + ch.len_utf8(), text.len()));
        }
        Self {
            text,
            source_len: source.len(),
            boundaries,
            glyph_ranges,
        }
    }

    /// 显示文本。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 替代字形在显示文本中的字节范围（关闭显示空白或本行无空白时为空）。
    pub fn glyph_ranges(&self) -> &[Range<usize>] {
        &self.glyph_ranges
    }

    /// 把源文本中的一个字节偏移映射为显示文本中的字节偏移。
    ///
    /// 源偏移不在字符边界或越界时，退化到不晚于它的最近字符边界（越界取末尾）。
    pub fn map_offset(&self, source_offset: usize) -> usize {
        let clamped = source_offset.min(self.source_len);
        if self.boundaries.is_empty() {
            return clamped;
        }
        match self
            .boundaries
            .binary_search_by_key(&clamped, |&(src, _)| src)
        {
            Ok(index) => self.boundaries[index].1,
            Err(0) => 0,
            Err(index) => self.boundaries[index - 1].1,
        }
    }

    /// 把源文本中的字节范围映射为显示文本中的字节范围。
    ///
    /// 输入范围应为字符边界（行内高亮、查找命中、语法 span 均满足此约定）。
    pub fn map_range(&self, start: usize, end: usize) -> Range<usize> {
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.map_offset(lo)..self.map_offset(hi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_whitespace_display_is_identity() {
        let display = WhitespaceDisplay::new("a b\tc", false);
        assert_eq!(display.text(), "a b\tc");
        assert!(display.glyph_ranges().is_empty());
        assert_eq!(display.map_range(1, 4), 1..4);
        assert_eq!(display.map_range(0, 5), 0..5);
        assert_eq!(display.map_offset(99), 5);
    }

    #[test]
    fn shown_whitespace_maps_byte_ranges_consistently() {
        // source bytes: a=0, space=1, b=2, tab=3, c=4, end=5
        let display = WhitespaceDisplay::new("a b\tc", true);
        assert_eq!(display.text(), "a·b→c");
        assert_eq!(display.glyph_ranges(), &[1..3, 4..7]);
        // 源范围 [1,4) = 空格 + b + 制表符 -> 显示范围 [1,7)
        assert_eq!(display.map_range(1, 4), 1..7);
        // 仅空格 -> 中点（2 字节）
        assert_eq!(display.map_range(1, 2), 1..3);
        // 仅制表符 -> 箭头（3 字节）
        assert_eq!(display.map_range(3, 4), 4..7);
        // 末尾
        assert_eq!(display.map_range(4, 5), 7..8);
        assert_eq!(display.map_offset(5), 8);
    }

    #[test]
    fn cjk_and_emoji_bytes_are_preserved() {
        let source = "中🙂 x\t中文";
        let display = WhitespaceDisplay::new(source, true);
        assert_eq!(display.text(), "中🙂·x→中文");
        let space = source.find(' ').expect("space present");
        let arrow = source.find('\t').expect("tab present");
        // 空格源字节 -> 显示中点 2 字节（中 3 字节 + 🙂 4 字节之后）
        assert_eq!(display.map_range(space, space + 1), 7..9);
        // 制表符 -> 箭头 3 字节
        assert_eq!(display.map_range(arrow, arrow + 1), 10..13);
        // 整个后缀范围端点落在字符边界上
        let mapped = display.map_range(space, source.len());
        assert_eq!(mapped.start, 7);
        assert_eq!(mapped.end, display.text().len());
        assert!(display.text().is_char_boundary(mapped.start));
        assert!(display.text().is_char_boundary(mapped.end));
    }

    #[test]
    fn line_without_whitespace_keeps_glyphs_empty() {
        let display = WhitespaceDisplay::new("fn_main(){}", true);
        assert_eq!(display.text(), "fn_main(){}");
        assert!(display.glyph_ranges().is_empty());
        assert_eq!(display.map_range(0, 3), 0..3);
    }
}
