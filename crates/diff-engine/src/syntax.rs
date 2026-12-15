//! 与 GPUI 无关的语法高亮（syntect 5.3.0 + 纯 Rust `fancy-regex`，配合 two-face 0.4.5，D-005）。
//!
//! [`SyntaxHighlighter`] 在启动时创建一次（加载语法集与主题集），之后可在后台线程
//! 共享只读使用：
//! - [`SyntaxHighlighter::syntax_for_path`] 按路径返回语法名称与 scope；
//! - [`SyntaxHighlighter::highlight_document`] 高亮整个 [`TextDocument`]，返回逐行
//!   span（字节范围 + 前景色 RGB + 粗体 / 斜体），可指定行数上限提前停止；
//! - [`LineHighlighter`] 携带增量解析状态（保留跨行块注释 / 字符串状态），可
//!   通过 [`LineHighlighter::into_checkpoint`] / [`SyntaxHighlighter::line_highlighter_from_checkpoint`]
//!   保存与恢复检查点。
//!
//! 大文件保护：行数超过 [`MAX_SYNTAX_LINE_LIMIT`] 的文档直接跳过（`skipped == true`）。
//! 默认主题 `base16-ocean.dark`，在 `#0d1117` 一类的深色背景上可读性良好；
//! 其默认前景色通过 [`SyntaxHighlighter::default_foreground`] 暴露。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, HighlightState, Style, Theme, ThemeSet};
use syntect::parsing::{ParseState, SyntaxReference, SyntaxSet};

use crate::text::TextDocument;

/// 默认主题名（syntect 内置深色主题）。
pub const DEFAULT_SYNTAX_THEME: &str = "base16-ocean.dark";

/// 语法高亮行数上限：文档总行数超过该值时跳过高亮（大文件保护）。
pub const MAX_SYNTAX_LINE_LIMIT: usize = 20_000;

/// RGB 颜色（各分量 0..=255），不含 alpha。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyntaxColor {
    /// 红色分量。
    pub r: u8,
    /// 绿色分量。
    pub g: u8,
    /// 蓝色分量。
    pub b: u8,
}

impl SyntaxColor {
    /// 由 RGB 分量构造颜色。
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        SyntaxColor { r, g, b }
    }

    /// 以 `(r, g, b)` 元组返回。
    pub const fn rgb(&self) -> (u8, u8, u8) {
        (self.r, self.g, self.b)
    }
}

/// 一行中的高亮片段。`start` / `end` 为行内容的 UTF-8 字节范围（不含终止符）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyntaxSpan {
    /// 起始字节偏移（包含）。
    pub start: u32,
    /// 结束字节偏移（不包含）。
    pub end: u32,
    /// 前景色 RGB。
    pub foreground: SyntaxColor,
    /// 是否粗体。
    pub bold: bool,
    /// 是否斜体。
    pub italic: bool,
}

impl SyntaxSpan {
    /// 以 `Range<usize>` 形式返回字节范围。
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// 针对某个路径选中的语法信息（供 UI 状态栏 / 徽标使用）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Syntax {
    /// 语法名称（如 `Rust`、`TypeScript`、`Plain Text`）。
    pub name: String,
    /// TextMate scope 字符串（如 `source.rust`）。
    pub scope: String,
}

/// 语法高亮错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyntaxError {
    /// 请求的主题不在内置主题集中。
    #[error("unknown syntax theme '{name}' (built-in themes: {available})")]
    UnknownTheme {
        /// 请求的主题名。
        name: String,
        /// 可用的内置主题名（按字典序，逗号分隔）。
        available: String,
    },
    /// syntect 在解析 / 高亮某行时返回错误。
    #[error("syntax highlighting failed: {message}")]
    Highlight {
        /// 底层错误信息。
        message: String,
    },
    /// 高亮被取消标志中止。
    #[error("syntax highlighting was cancelled")]
    Cancelled,
}

/// 一个文档的高亮结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightedDocument {
    /// 选中的语法。
    pub syntax: Syntax,
    /// 逐行 span；`spans[i]` 对应文档第 i 行，`spans.len()` 可能小于 `total_lines`。
    pub spans: Vec<Vec<SyntaxSpan>>,
    /// 文档总行数。
    pub total_lines: usize,
    /// 是否因超过 [`MAX_SYNTAX_LINE_LIMIT`] 而整体跳过高亮（此时 `spans` 为空）。
    pub skipped: bool,
    /// 是否因 `max_lines` 行数上限而提前停止（仍有未高亮的行）。
    pub truncated: bool,
}

/// 可保存 / 恢复的高亮状态检查点（不透明结构，内部保存 syntect 的解析与高亮状态）。
#[derive(Debug, Clone)]
pub struct HighlightCheckpoint {
    highlight_state: HighlightState,
    parse_state: ParseState,
}

/// 语法高亮器：启动时加载一次语法集与主题集，之后只读共享。
pub struct SyntaxHighlighter {
    syntax_set: SyntaxSet,
    theme: Theme,
    theme_name: String,
    default_foreground: SyntaxColor,
}

impl SyntaxHighlighter {
    /// 使用默认主题（[`DEFAULT_SYNTAX_THEME`]）加载语法集与主题集。
    ///
    /// 语法集来自 two-face 的 fancy 版本（覆盖 Rust / C / C++ / C# / Go / Python /
    /// JavaScript / TypeScript / TSX / JSON / TOML / YAML / Markdown / Dockerfile 等）。
    pub fn new() -> Result<Self, SyntaxError> {
        Self::with_theme(DEFAULT_SYNTAX_THEME)
    }

    /// 使用指定内置主题名加载语法集与主题集。
    ///
    /// 主题名见 [`ThemeSet::load_defaults`]（如 `base16-ocean.dark`、
    /// `base16-eighties.dark`、`InspiredGitHub`、`Solarized (dark)`）。
    pub fn with_theme(theme_name: &str) -> Result<Self, SyntaxError> {
        let syntax_set = two_face::syntax::extra_newlines();
        let theme_set = ThemeSet::load_defaults();
        let theme = match theme_set.themes.get(theme_name) {
            Some(theme) => theme.clone(),
            None => {
                let mut names: Vec<&str> = theme_set.themes.keys().map(String::as_str).collect();
                names.sort_unstable();
                return Err(SyntaxError::UnknownTheme {
                    name: theme_name.to_string(),
                    available: names.join(", "),
                });
            }
        };
        let default_foreground = theme
            .settings
            .foreground
            .map(|c| SyntaxColor::new(c.r, c.g, c.b))
            .unwrap_or(SyntaxColor::new(0xc0, 0xc5, 0xce));
        Ok(SyntaxHighlighter {
            syntax_set,
            theme,
            theme_name: theme_name.to_string(),
            default_foreground,
        })
    }

    /// 默认主题名（[`DEFAULT_SYNTAX_THEME`]）。
    pub fn default_theme_name() -> &'static str {
        DEFAULT_SYNTAX_THEME
    }

    /// 当前加载的主题名。
    pub fn theme_name(&self) -> &str {
        &self.theme_name
    }

    /// 主题的默认前景色（无语法匹配时的文字颜色），适合 `#0d1117` 深色背景。
    pub fn default_foreground(&self) -> SyntaxColor {
        self.default_foreground
    }

    /// 按文件路径选择语法（名称与 scope）。不读取文件系统。
    ///
    /// 扩展名映射优先使用显式表（特别是 `.h` 映射为 C，绝不映射为 Objective-C），
    /// 未知扩展名回退到 Plain Text。
    pub fn syntax_for_path(&self, path: &str) -> Syntax {
        let syntax = self.find_syntax_ref(path);
        Syntax {
            name: syntax.name.clone(),
            scope: syntax.scope.to_string(),
        }
    }

    /// 查找路径对应的 [`SyntaxReference`]（内部使用，不向调用方暴露 syntect 类型）。
    fn find_syntax_ref(&self, path: &str) -> &SyntaxReference {
        let p = Path::new(path);
        let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let extension = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        if let Some(names) = mapped_syntax_names(&extension, file_name) {
            for name in names {
                if let Some(syntax) = self.syntax_set.find_syntax_by_name(name) {
                    return syntax;
                }
            }
            // 显式映射的扩展名（尤其 `.h`）不退回通用扩展名查找，避免误用 Objective-C。
            return self.syntax_set.find_syntax_plain_text();
        }

        self.syntax_set
            .find_syntax_by_token(file_name)
            .or_else(|| self.syntax_set.find_syntax_by_extension(&extension))
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text())
    }

    /// 创建携带增量解析状态的逐行高亮器。
    pub fn line_highlighter(&self, path: &str) -> LineHighlighter<'_> {
        let syntax_ref = self.find_syntax_ref(path);
        let syntax = Syntax {
            name: syntax_ref.name.clone(),
            scope: syntax_ref.scope.to_string(),
        };
        LineHighlighter {
            highlighter: self,
            inner: HighlightLines::new(syntax_ref, &self.theme),
            syntax,
        }
    }

    /// 从检查点恢复逐行高亮器（用于视口懒高亮与缓存）。
    pub fn line_highlighter_from_checkpoint(
        &self,
        path: &str,
        checkpoint: HighlightCheckpoint,
    ) -> LineHighlighter<'_> {
        let syntax_ref = self.find_syntax_ref(path);
        let syntax = Syntax {
            name: syntax_ref.name.clone(),
            scope: syntax_ref.scope.to_string(),
        };
        LineHighlighter {
            highlighter: self,
            inner: HighlightLines::from_state(
                &self.theme,
                checkpoint.highlight_state,
                checkpoint.parse_state,
            ),
            syntax,
        }
    }

    /// 高亮整个文档，最多处理 `max_lines` 行（便于视口 / 时间预算控制）。
    ///
    /// - 文档行数超过 [`MAX_SYNTAX_LINE_LIMIT`] 时返回 `skipped == true` 且 `spans` 为空；
    /// - `max_lines` 小于文档行数时只高亮前 `max_lines` 行，`truncated == true`；
    /// - 逐行携带解析状态，跨行注释 / 字符串正确着色。
    pub fn highlight_document(
        &self,
        path: &str,
        doc: &TextDocument,
        max_lines: usize,
    ) -> Result<HighlightedDocument, SyntaxError> {
        self.highlight_document_inner(path, doc, max_lines, None)
    }

    /// 可取消版本的 [`SyntaxHighlighter::highlight_document`]。
    pub fn highlight_document_cancellable(
        &self,
        path: &str,
        doc: &TextDocument,
        max_lines: usize,
        cancel: &AtomicBool,
    ) -> Result<HighlightedDocument, SyntaxError> {
        self.highlight_document_inner(path, doc, max_lines, Some(cancel))
    }

    /// 内部实现：可选取消标志。
    fn highlight_document_inner(
        &self,
        path: &str,
        doc: &TextDocument,
        max_lines: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<HighlightedDocument, SyntaxError> {
        let syntax = self.syntax_for_path(path);
        let total_lines = doc.line_count();
        if total_lines > MAX_SYNTAX_LINE_LIMIT {
            return Ok(HighlightedDocument {
                syntax,
                spans: Vec::new(),
                total_lines,
                skipped: true,
                truncated: false,
            });
        }
        let limit = max_lines.min(total_lines);
        let mut session = self.line_highlighter(path);
        let mut spans = Vec::with_capacity(limit);
        for index in 0..limit {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(SyntaxError::Cancelled);
            }
            let Some(content) = doc.line(index) else {
                break;
            };
            spans.push(session.highlight_line(content)?);
        }
        Ok(HighlightedDocument {
            syntax,
            spans,
            total_lines,
            skipped: false,
            truncated: limit < total_lines,
        })
    }
}

/// 显式扩展名 / 文件名到语法名列表的映射。
///
/// 返回 `Some` 表示该路径走显式映射（列表中的候选名依次尝试，全不匹配则
/// 回退为 Plain Text）；返回 `None` 表示使用通用的 token / 扩展名查找。
fn mapped_syntax_names(extension: &str, file_name: &str) -> Option<&'static [&'static str]> {
    let file_lower = file_name.to_ascii_lowercase();
    if file_lower == "dockerfile" || file_lower.starts_with("dockerfile.") {
        return Some(&["Dockerfile"]);
    }
    match extension {
        "rs" => Some(&["Rust"]),
        "c" => Some(&["C"]),
        // .h 显式映射为 C，绝不回退到默认语法集里的 Objective-C。
        "h" => Some(&["C"]),
        "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "inl" => Some(&["C++"]),
        "cs" => Some(&["C#"]),
        "go" => Some(&["Go"]),
        "py" | "pyw" | "pyi" => Some(&["Python"]),
        "js" | "mjs" | "cjs" => Some(&["JavaScript"]),
        "jsx" => Some(&["JavaScript (Babel)", "JavaScript"]),
        "ts" | "mts" | "cts" => Some(&["TypeScript"]),
        "tsx" => Some(&["TypeScriptReact", "TypeScript"]),
        "json" | "jsonc" => Some(&["JSON"]),
        "toml" => Some(&["TOML"]),
        "yaml" | "yml" => Some(&["YAML"]),
        "md" | "markdown" | "mdx" => Some(&["Markdown"]),
        "ps1" | "psm1" | "psd1" => Some(&["PowerShell"]),
        "sh" | "bash" => Some(&["Bourne Again Shell (bash)", "Shell Script (bash)"]),
        "sql" => Some(&["SQL"]),
        "java" => Some(&["Java"]),
        "rb" => Some(&["Ruby"]),
        "xml" => Some(&["XML"]),
        "html" | "htm" => Some(&["HTML"]),
        "css" => Some(&["CSS"]),
        "txt" => Some(&["Plain Text"]),
        _ => None,
    }
}

/// 携带增量解析状态的逐行高亮器。
///
/// 生命周期绑定到 [`SyntaxHighlighter`]；每调用一次 [`LineHighlighter::highlight_line`]
/// 便推进解析状态，因此多行注释、字符串等跨行结构可以正确高亮。
pub struct LineHighlighter<'a> {
    highlighter: &'a SyntaxHighlighter,
    inner: HighlightLines<'a>,
    syntax: Syntax,
}

impl<'a> LineHighlighter<'a> {
    /// 当前使用的语法信息。
    pub fn syntax(&self) -> &Syntax {
        &self.syntax
    }

    /// 高亮一行内容（不含行终止符），返回覆盖整行字节范围的连续 span。
    ///
    /// 空行返回空 `Vec`，但仍推进解析状态。
    pub fn highlight_line(&mut self, content: &str) -> Result<Vec<SyntaxSpan>, SyntaxError> {
        let mut line = String::with_capacity(content.len() + 1);
        line.push_str(content);
        line.push('\n');
        let regions = self
            .inner
            .highlight_line(&line, &self.highlighter.syntax_set)
            .map_err(|e| SyntaxError::Highlight {
                message: e.to_string(),
            })?;
        Ok(spans_from_regions(regions, content.len()))
    }

    /// 保存当前解析与高亮状态，之后可用
    /// [`SyntaxHighlighter::line_highlighter_from_checkpoint`] 恢复继续高亮。
    pub fn into_checkpoint(self) -> HighlightCheckpoint {
        let (highlight_state, parse_state) = self.inner.state();
        HighlightCheckpoint {
            highlight_state,
            parse_state,
        }
    }
}

/// 把 syntect 的 `(Style, &str)` 片段转换为覆盖 `content_len` 字节的 [`SyntaxSpan`]。
///
/// 丢弃末尾 `'\n'` 对应的区域，合并相邻同风格片段；空行返回空列表。
fn spans_from_regions(regions: Vec<(Style, &str)>, content_len: usize) -> Vec<SyntaxSpan> {
    let mut spans: Vec<SyntaxSpan> = Vec::with_capacity(regions.len());
    let mut offset = 0usize;
    for (style, text) in regions {
        let start = offset;
        offset += text.len();
        let end = offset.min(content_len);
        if start >= content_len || end <= start {
            continue;
        }
        let foreground =
            SyntaxColor::new(style.foreground.r, style.foreground.g, style.foreground.b);
        let bold = style.font_style.contains(FontStyle::BOLD);
        let italic = style.font_style.contains(FontStyle::ITALIC);
        if let Some(last) = spans.last_mut()
            && usize::try_from(last.end) == Ok(start)
            && last.foreground == foreground
            && last.bold == bold
            && last.italic == italic
        {
            last.end = end as u32;
            continue;
        }
        spans.push(SyntaxSpan {
            start: start as u32,
            end: end as u32,
            foreground,
            bold,
            italic,
        });
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RUST: &[&str] = &[
        "// multi-line comment test",
        "fn main() {",
        "    let mut total: usize = 0;",
        "    /* block comment",
        "       still inside block comment",
        "    */",
        "    let msg = \"hello 世界 🚀\";",
        "    println!(\"{msg} {}\", total);",
        "}",
    ];

    fn assert_spans_valid(content: &str, spans: &[SyntaxSpan]) {
        let mut cursor = 0usize;
        for span in spans {
            assert!(span.start < span.end, "empty/inverted span {span:?}");
            assert!(
                (span.end as usize) <= content.len(),
                "span out of bounds {span:?}"
            );
            assert!(content.is_char_boundary(span.start as usize));
            assert!(content.is_char_boundary(span.end as usize));
            assert_eq!(
                span.start as usize, cursor,
                "spans must cover the line contiguously: {spans:?}"
            );
            cursor = span.end as usize;
        }
        assert_eq!(
            cursor,
            content.len(),
            "spans must cover the whole line: {spans:?}"
        );
    }

    #[test]
    fn language_coverage_matrix() {
        let hl = SyntaxHighlighter::new().unwrap();
        assert_eq!(hl.theme_name(), DEFAULT_SYNTAX_THEME);
        let cases = [
            ("src/lib.rs", "Rust"),
            ("main.c", "C"),
            ("main.h", "C"),
            ("main.cpp", "C++"),
            ("main.hpp", "C++"),
            ("Program.cs", "C#"),
            ("main.go", "Go"),
            ("main.py", "Python"),
            ("main.js", "JavaScript"),
            ("app.ts", "TypeScript"),
            ("App.tsx", "TypeScriptReact"),
            ("data.json", "JSON"),
            ("Cargo.toml", "TOML"),
            ("config.yaml", "YAML"),
            ("config.yml", "YAML"),
            ("README.md", "Markdown"),
            ("Dockerfile", "Dockerfile"),
        ];
        for (path, expected) in cases {
            let syntax = hl.syntax_for_path(path);
            assert_eq!(syntax.name, expected, "path={path}");
        }
        // .h 绝不能是 Objective-C。
        assert_ne!(hl.syntax_for_path("main.h").name, "Objective-C");
        assert_eq!(hl.syntax_for_path("unknown.zzz").name, "Plain Text");

        // PowerShell 是否可用取决于 two-face fancy 语法集；输出以便记录情况。
        let ps = hl.syntax_for_path("script.ps1");
        eprintln!("PowerShell syntax for .ps1: {}", ps.name);
        assert!(!ps.name.is_empty());
    }

    #[test]
    fn trailing_spans_cover_content_with_cjk_and_emoji() {
        let hl = SyntaxHighlighter::new().unwrap();
        let mut lines = hl.line_highlighter("main.rs");
        for line in SAMPLE_RUST {
            let spans = lines.highlight_line(line).unwrap();
            assert_spans_valid(line, &spans);
        }
        assert!(lines.highlight_line("").unwrap().is_empty());

        let mut ts = hl.line_highlighter("app.ts");
        let line = "const greeting: string = \"你好, 世界 👋\"; // comment";
        let spans = ts.highlight_line(line).unwrap();
        assert_spans_valid(line, &spans);
        assert!(
            spans.len() > 2,
            "expected multiple styled spans, got {spans:?}"
        );
        let distinct: std::collections::HashSet<_> = spans
            .iter()
            .map(|s| (s.foreground, s.bold, s.italic))
            .collect();
        assert!(distinct.len() > 1, "expected multiple colours");
    }

    #[test]
    fn parse_state_carries_across_lines_and_can_be_resumed() {
        let hl = SyntaxHighlighter::new().unwrap();
        let doc = TextDocument::from_text(&(SAMPLE_RUST.join("\n") + "\n"));
        let all = hl.highlight_document("main.rs", &doc, usize::MAX).unwrap();
        assert_eq!(all.spans.len(), SAMPLE_RUST.len());
        assert!(!all.skipped && !all.truncated);
        for (line, spans) in SAMPLE_RUST.iter().zip(&all.spans) {
            assert_spans_valid(line, spans);
        }
        // 块注释内的行与普通代码行颜色不同。
        assert_ne!(all.spans[4][0].foreground, all.spans[2][0].foreground);

        // 高亮到一半保存检查点，再恢复继续，结果与一次性高亮完全一致。
        let mut first = hl.line_highlighter("main.rs");
        let mut head = Vec::new();
        for line in &SAMPLE_RUST[..5] {
            head.push(first.highlight_line(line).unwrap());
        }
        let checkpoint = first.into_checkpoint();
        let mut resumed = hl.line_highlighter_from_checkpoint("main.rs", checkpoint);
        let mut tail = Vec::new();
        for line in &SAMPLE_RUST[5..] {
            tail.push(resumed.highlight_line(line).unwrap());
        }
        assert_eq!(&head[..], &all.spans[..5]);
        assert_eq!(&tail[..], &all.spans[5..]);
        assert_eq!(head[0].len(), all.spans[0].len());
    }

    #[test]
    fn line_limit_stops_early_and_truncates() {
        let hl = SyntaxHighlighter::new().unwrap();
        let doc = TextDocument::from_text(&(SAMPLE_RUST.join("\n") + "\n"));
        let partial = hl.highlight_document("main.rs", &doc, 3).unwrap();
        assert_eq!(partial.spans.len(), 3);
        assert_eq!(partial.total_lines, SAMPLE_RUST.len());
        assert!(partial.truncated);
        assert!(!partial.skipped);
        assert_eq!(partial.syntax.name, "Rust");

        let full = hl.highlight_document("main.rs", &doc, usize::MAX).unwrap();
        assert_eq!(partial.spans[..], full.spans[..3]);

        let cancel = AtomicBool::new(true);
        let err = hl
            .highlight_document_cancellable("main.rs", &doc, 3, &cancel)
            .unwrap_err();
        assert_eq!(err, SyntaxError::Cancelled);
    }

    #[test]
    fn large_document_above_limit_is_skipped() {
        let hl = SyntaxHighlighter::new().unwrap();
        let mut text = String::new();
        for _ in 0..=MAX_SYNTAX_LINE_LIMIT {
            text.push_str("let x = 1;\n");
        }
        let doc = TextDocument::from_text(&text);
        assert!(doc.line_count() > MAX_SYNTAX_LINE_LIMIT);
        let result = hl.highlight_document("big.rs", &doc, 10).unwrap();
        assert!(result.skipped);
        assert!(result.spans.is_empty());
        assert_eq!(result.total_lines, doc.line_count());
    }

    #[test]
    fn default_foreground_and_unknown_theme_errors() {
        let hl = SyntaxHighlighter::new().unwrap();
        let fg = hl.default_foreground();
        let sum = u32::from(fg.r) + u32::from(fg.g) + u32::from(fg.b);
        assert!(sum > 200, "默认前景色应足够亮: {fg:?}");
        assert_ne!(fg, SyntaxColor::new(0, 0, 0));

        let err = match SyntaxHighlighter::with_theme("does-not-exist") {
            Err(e) => e,
            Ok(_) => panic!("unknown theme must fail"),
        };
        let message = err.to_string();
        assert!(
            message.contains("unknown syntax theme"),
            "message={message}"
        );
        assert!(message.contains(DEFAULT_SYNTAX_THEME), "message={message}");
    }

    #[test]
    fn highlighter_is_usable_from_background_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SyntaxHighlighter>();
        assert_send_sync::<HighlightCheckpoint>();
        let hl = std::sync::Arc::new(SyntaxHighlighter::new().unwrap());
        let clone = std::sync::Arc::clone(&hl);
        let handle = std::thread::spawn(move || {
            let doc = TextDocument::from_text("fn main() { let x = 1; }\n");
            clone
                .highlight_document("main.rs", &doc, 10)
                .map(|r| r.spans.len())
        });
        let count = handle.join().unwrap().unwrap();
        assert_eq!(count, 1);
    }
}
