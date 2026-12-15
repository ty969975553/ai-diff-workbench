//! 内置示例资源与演示文档生成器。
//!
//! - 示例对：`assets/samples/original.rs`（Original）与 `modified.rs`（Version A），
//!   通过 `include_bytes!` 嵌入，并像真实文件一样经过
//!   [`TextDocument::from_bytes`] 的完整解码流水线；
//! - 演示文档：`--demo-lines <N>` 在后台生成两份 N 行的 Rust 风格文本，含中文 / emoji 行，
//!   并每 1000 行包含一条约 3000 字符的超长行（用于验证虚拟化与长行横向滚动）。

use std::fmt::Write as _;

#[cfg(test)]
use rw_diff_engine::{LoadError, TextDocument};

/// 内置示例 Original 文件的原始字节。
pub const SAMPLE_ORIGINAL: &[u8] = include_bytes!("../assets/samples/original.rs");
/// 内置示例 Version A（modified）文件的原始字节。
pub const SAMPLE_MODIFIED: &[u8] = include_bytes!("../assets/samples/modified.rs");

/// 内置示例文件种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    /// Original（左侧示例）。
    Original,
    /// Version A / modified（右侧示例）。
    Modified,
}

impl SampleKind {
    /// 示例显示名（与磁盘文件名一致）。
    pub fn display_name(self) -> &'static str {
        match self {
            SampleKind::Original => "original.rs",
            SampleKind::Modified => "modified.rs",
        }
    }

    /// 示例原始字节。
    pub fn bytes(self) -> &'static [u8] {
        match self {
            SampleKind::Original => SAMPLE_ORIGINAL,
            SampleKind::Modified => SAMPLE_MODIFIED,
        }
    }
}

/// 演示文档的左右变体。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoVariant {
    /// 左侧原始版本（`demo-original.txt`）。
    Original,
    /// 右侧修改版本（`demo-modified.txt`）。
    Modified,
}

impl DemoVariant {
    /// 演示文档显示名。
    pub fn display_name(self) -> &'static str {
        match self {
            DemoVariant::Original => "demo-original.txt",
            DemoVariant::Modified => "demo-modified.txt",
        }
    }
}

/// 超长行的行号间隔：每 1000 行出现一次。
pub const DEMO_LONG_LINE_INTERVAL: usize = 1000;
/// 超长行前缀长度（字符）：由 10 个字符重复 100 次得到 1000 字符。
const LONG_PREFIX_REPEAT: usize = 100;
/// 超长行后缀长度（字符）：由 10 个字符重复 190 次得到 1900 字符。
const LONG_SUFFIX_REPEAT: usize = 190;

/// 生成一份 `lines` 行的演示文档文本（每行以 `\n` 结尾）。
///
/// 文本为合法 UTF-8，包含中文注释与 emoji 行；两侧变体在若干行上略有差异；
/// 每 1000 行（行号 1000、2000、…）是一条约 3000 字符的超长行。
pub fn generate_demo_text(lines: usize, variant: DemoVariant) -> String {
    let mut out = String::with_capacity(lines.saturating_mul(72));
    for index in 0..lines {
        let line_no = index + 1;
        if line_no % DEMO_LONG_LINE_INTERVAL == 0 {
            out.push_str(&demo_long_line(line_no, variant));
        } else {
            push_demo_line(&mut out, line_no, variant);
        }
        out.push('\n');
    }
    out
}

/// 构造一条约 3000 字符的超长行（不含换行符）。
fn demo_long_line(line_no: usize, variant: DemoVariant) -> String {
    let (prefix, token, suffix) = match variant {
        DemoVariant::Original => (
            "abcdefghij",
            format!("TOKEN_LONG_LINE_{line_no}"),
            "0123456789",
        ),
        DemoVariant::Modified => (
            "klmnopqrst",
            format!("TOKEN_RIGHT_LINE_{line_no}"),
            "9876543210",
        ),
    };
    let mut line = String::with_capacity(3100);
    line.push_str("let long_line_");
    line.push_str(&line_no.to_string());
    line.push_str(" = \"");
    for _ in 0..LONG_PREFIX_REPEAT {
        line.push_str(prefix);
    }
    line.push_str(&token);
    for _ in 0..LONG_SUFFIX_REPEAT {
        line.push_str(suffix);
    }
    line.push_str("\"; // 约 3000 字符的超长行 ✅");
    line
}

/// 追加一条普通演示行（不含换行符）。
fn push_demo_line(out: &mut String, line_no: usize, variant: DemoVariant) {
    match line_no % 11 {
        0 => {
            let _ = write!(out, "// 第 {line_no} 行：中文注释与 emoji 演示 ✅ 🚀");
        }
        1 => {
            let _ = write!(out, "// line {line_no} 中文注释：AI 代码审查工作台");
        }
        2 => match variant {
            DemoVariant::Original => {
                let _ = write!(out, "// 原始版本注释：第 {line_no} 行");
            }
            DemoVariant::Modified => {
                let _ = write!(out, "// 修改版本注释：第 {line_no} 行 ✨");
            }
        },
        3 => {
            let _ = write!(
                out,
                "    let item_{line_no} = items[{line_no} % items.len()]; // 中文行 {line_no} ✅"
            );
        }
        4 => {
            let _ = write!(out, "    // emoji 行 {line_no}: 🚀 ✅ 🎯");
        }
        5 => match variant {
            DemoVariant::Original => {
                let _ = write!(out, "    let value_{line_no} = compute({line_no});");
            }
            DemoVariant::Modified => {
                let _ = write!(out, "    let value_{line_no} = compute_async({line_no});");
            }
        },
        6 => {
            let _ = write!(out, "    if value > {line_no} {{ return Ok(value); }}");
        }
        7 => {
            let _ = write!(out, "    // 处理第 {line_no} 个任务");
        }
        8 => match variant {
            DemoVariant::Original => {
                let _ = write!(out, "    log::info!(\"处理任务 {line_no}\");");
            }
            DemoVariant::Modified => {
                let _ = write!(out, "    tracing::info!(\"处理任务 {line_no} ✅\");");
            }
        },
        9 => {
            let _ = write!(out, "    let msg = \"你好，世界！{line_no}\";");
        }
        _ => {
            let _ = write!(out, "    // 普通代码行 line {line_no}");
        }
    }
}

/// 生成演示文档并经过与真实文件相同的解码流水线。
#[cfg(test)]
pub fn generate_demo_document(
    lines: usize,
    variant: DemoVariant,
) -> Result<TextDocument, LoadError> {
    let text = generate_demo_text(lines, variant);
    TextDocument::from_bytes(text.as_bytes())
}

/// 解码内置示例文件（经过完整文本流水线）。
#[cfg(test)]
pub fn load_sample_document(kind: SampleKind) -> Result<TextDocument, LoadError> {
    TextDocument::from_bytes(kind.bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_diff_engine::{EolStyle, TextEncoding};

    #[test]
    fn sample_assets_decode_through_text_pipeline() {
        let original = load_sample_document(SampleKind::Original).unwrap();
        assert_eq!(original.encoding(), &TextEncoding::Utf8);
        assert!(!original.has_bom());
        assert!(!original.fallback_used());
        assert_eq!(original.eol().style, EolStyle::Lf);
        assert_eq!(original.line_count(), 4995);
        assert!(original.line(1).unwrap().contains("中文注释"));

        let modified = load_sample_document(SampleKind::Modified).unwrap();
        assert_eq!(modified.line_count(), 5101);
        assert!(modified.line(1).unwrap().contains("中文注释"));
        assert_eq!(SampleKind::Original.display_name(), "original.rs");
        assert_eq!(SampleKind::Modified.display_name(), "modified.rs");
    }

    #[test]
    fn demo_document_has_requested_line_count_and_metadata() {
        for variant in [DemoVariant::Original, DemoVariant::Modified] {
            let doc = generate_demo_document(2500, variant).unwrap();
            assert_eq!(doc.line_count(), 2500);
            assert_eq!(doc.encoding(), &TextEncoding::Utf8);
            assert!(!doc.has_bom());
            assert!(!doc.fallback_used());
            assert_eq!(doc.eol().style, EolStyle::Lf);
            assert!(doc.eol().trailing_newline);
            for index in 0..doc.line_count() {
                assert!(!doc.line(index).unwrap().is_empty());
            }
        }
    }

    #[test]
    fn demo_long_lines_appear_every_1000_lines() {
        let text = generate_demo_text(3000, DemoVariant::Original);
        let doc = TextDocument::from_bytes(text.as_bytes()).unwrap();
        for line_number in [1000usize, 2000, 3000] {
            let line = doc.line(line_number - 1).unwrap();
            let chars = line.chars().count();
            assert!(
                (2800..=3300).contains(&chars),
                "line {line_number} has {chars} chars"
            );
            assert!(line.contains(&format!("TOKEN_LONG_LINE_{line_number}")));
        }
        // 相邻普通行保持较短。
        for line_number in [1usize, 999, 1001, 1999, 2999] {
            let line = doc.line(line_number - 1).unwrap();
            assert!(line.chars().count() < 200, "line {line_number} too long");
        }
        // 两个变体的超长行内容不同。
        let left = demo_long_line(1000, DemoVariant::Original);
        let right = demo_long_line(1000, DemoVariant::Modified);
        assert_ne!(left, right);
        assert!(right.contains("TOKEN_RIGHT_LINE_1000"));
    }

    #[test]
    fn demo_contains_chinese_emoji_and_variant_differences() {
        let left = generate_demo_text(30, DemoVariant::Original);
        let right = generate_demo_text(30, DemoVariant::Modified);
        assert!(left.contains("中文注释"));
        assert!(left.contains("🚀"));
        assert!(left.contains("✅"));
        assert_ne!(left, right);
        let left_doc = TextDocument::from_bytes(left.as_bytes()).unwrap();
        let right_doc = TextDocument::from_bytes(right.as_bytes()).unwrap();
        let differs = (0..left_doc.line_count()).any(|ix| left_doc.line(ix) != right_doc.line(ix));
        assert!(differs);
    }

    #[test]
    fn demo_one_line_document() {
        let doc = generate_demo_document(1, DemoVariant::Original).unwrap();
        assert_eq!(doc.line_count(), 1);
        assert!(doc.line(0).unwrap().contains("中文注释"));
    }

    #[test]
    fn demo_100k_lines_fast_and_correct() {
        let start = std::time::Instant::now();
        let doc = generate_demo_document(100_000, DemoVariant::Modified).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(doc.line_count(), 100_000);
        // 100,000 行中应有 100 条超长行；最后一条在第 100000 行。
        assert!(
            doc.line(99_999)
                .unwrap()
                .contains("TOKEN_RIGHT_LINE_100000")
        );
        assert!(doc.max_line_chars() >= 2800);
        assert!(
            elapsed.as_secs() < 10,
            "generation took too long: {elapsed:?}"
        );
    }
}
