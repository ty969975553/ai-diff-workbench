//! Syntax highlighting built on `syntect` 5.3.0 with the pure-Rust
//! `fancy-regex` engine (no onig / C dependency).
//!
//! Two syntax sets are supported:
//! - `SyntaxSetKind::Default`: syntect's bundled default set
//!   (`SyntaxSet::load_defaults_newlines()`).
//! - `SyntaxSetKind::TwoFace`: `two_face::syntax::extra_newlines()`, bat's
//!   extended set (adds TOML, TypeScript, TSX, Dockerfile, and many more).
//!
//! Custom `.sublime-syntax` files can be added at runtime (YAML string or
//! folder) because the `yaml-load` feature is enabled.

use std::path::Path;

use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, HighlightState, Style, Theme, ThemeSet};
use syntect::parsing::{ParseState, SyntaxDefinition, SyntaxReference, SyntaxSet};

/// Which bundled syntax set to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxSetKind {
    Default,
    TwoFace,
}

/// Packed font style flags.
pub const FONT_BOLD: u8 = 1;
pub const FONT_ITALIC: u8 = 2;
pub const FONT_UNDERLINE: u8 = 4;

/// GUI-facing style for a highlighted span (no syntect types leak out).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyntaxStyle {
    /// Foreground colour packed as `0xRRGGBBAA`.
    pub foreground: u32,
    /// Bit flags: [`FONT_BOLD`] | [`FONT_ITALIC`] | [`FONT_UNDERLINE`].
    pub font_style: u8,
}

impl From<Style> for SyntaxStyle {
    fn from(style: Style) -> Self {
        let c = style.foreground;
        let mut flags = 0u8;
        if style.font_style.contains(FontStyle::BOLD) {
            flags |= FONT_BOLD;
        }
        if style.font_style.contains(FontStyle::ITALIC) {
            flags |= FONT_ITALIC;
        }
        if style.font_style.contains(FontStyle::UNDERLINE) {
            flags |= FONT_UNDERLINE;
        }
        SyntaxStyle {
            foreground: ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | (c.a as u32),
            font_style: flags,
        }
    }
}

/// One styled span in a line. Offsets are UTF-8 byte ranges into the line
/// content (terminators are not included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: u32,
    pub end: u32,
    pub style: SyntaxStyle,
}

impl HighlightSpan {
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// Syntax-set + theme pair. Load once and share across background highlight
/// tasks.
pub struct SyntaxEngine {
    // `SyntaxSet` is not Clone, so it lives in an Option to allow rebuilding
    // in place when custom syntaxes are added.
    syntax_set: Option<SyntaxSet>,
    theme: Theme,
    theme_name: String,
    kind: SyntaxSetKind,
}

impl SyntaxEngine {
    /// Loads the chosen syntax set and one of syntect's default themes
    /// (e.g. `"base16-ocean.dark"`, `"InspiredGitHub"`, `"Solarized (dark)"`).
    pub fn new(kind: SyntaxSetKind, theme_name: &str) -> Result<Self, String> {
        let syntax_set = match kind {
            SyntaxSetKind::Default => SyntaxSet::load_defaults_newlines(),
            SyntaxSetKind::TwoFace => two_face::syntax::extra_newlines(),
        };
        let theme_set = ThemeSet::load_defaults();
        let theme = theme_set.themes.get(theme_name).cloned().ok_or_else(|| {
            let mut names: Vec<&str> = theme_set.themes.keys().map(String::as_str).collect();
            names.sort_unstable();
            format!("unknown theme '{theme_name}'; built-in themes: {}", names.join(", "))
        })?;
        Ok(SyntaxEngine {
            syntax_set: Some(syntax_set),
            theme,
            theme_name: theme_name.to_string(),
            kind,
        })
    }

    pub fn kind(&self) -> SyntaxSetKind {
        self.kind
    }

    pub fn theme_name(&self) -> &str {
        &self.theme_name
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn syntax_set(&self) -> &SyntaxSet {
        self.syntax_set.as_ref().expect("syntax set is always present")
    }

    /// Finds the syntax for a path by file name / extension, falling back to
    /// plain text. Does not touch the filesystem.
    pub fn find_syntax_for_path(&self, path: &str) -> &SyntaxReference {
        let set = self.syntax_set();
        let p = Path::new(path);
        let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let extension = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        set.find_syntax_by_extension(file_name)
            .or_else(|| set.find_syntax_by_extension(extension))
            .or_else(|| set.find_syntax_by_token(file_name))
            .unwrap_or_else(|| set.find_syntax_plain_text())
    }

    /// Name of the syntax selected for `path` (useful for UI badges/tests).
    pub fn syntax_name_for_path(&self, path: &str) -> String {
        self.find_syntax_for_path(path).name.clone()
    }

    /// Creates an incremental line highlighter carrying ParseState across lines.
    pub fn highlighter_for_path(&self, path: &str) -> LineHighlighter<'_> {
        let syntax = self.find_syntax_for_path(path);
        LineHighlighter::new(self.syntax_set(), syntax, self.theme())
    }

    /// Convenience: highlight all lines of a file, carrying parse state.
    pub fn highlight_lines<'a, I>(&self, path: &str, lines: I) -> Result<Vec<Vec<HighlightSpan>>, String>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut hl = self.highlighter_for_path(path);
        let mut out = Vec::new();
        for line in lines {
            out.push(hl.highlight_line(line)?);
        }
        Ok(out)
    }

    /// Adds a single `.sublime-syntax` YAML definition to the in-memory set.
    /// Returns the syntax name. All syntaxes use newline-terminated lines.
    pub fn add_syntax_yaml(&mut self, yaml: &str) -> Result<String, String> {
        let definition = SyntaxDefinition::load_from_str(yaml, true, None)
            .map_err(|e| format!("failed to parse .sublime-syntax YAML: {e}"))?;
        let name = definition.name.clone();
        let set = self.syntax_set.take().expect("syntax set is always present");
        let mut builder = set.into_builder();
        builder.add(definition);
        self.syntax_set = Some(builder.build());
        Ok(name)
    }

    /// Loads all `.sublime-syntax` files in `folder` into the in-memory set.
    pub fn add_syntaxes_from_folder(&mut self, folder: &Path) -> Result<(), String> {
        let set = self.syntax_set.take().expect("syntax set is always present");
        let mut builder = set.into_builder();
        let result = builder.add_from_folder(folder, true);
        self.syntax_set = Some(builder.build());
        result.map_err(|e| format!("failed to load syntax folder: {e}"))
    }
}

/// Incremental per-line highlighter. `parse_state` and `highlight_state`
/// are carried from line to line, so multi-line comments / strings work.
pub struct LineHighlighter<'a> {
    syntax_set: &'a SyntaxSet,
    theme: &'a Theme,
    inner: HighlightLines<'a>,
}

impl<'a> LineHighlighter<'a> {
    pub fn new(syntax_set: &'a SyntaxSet, syntax: &SyntaxReference, theme: &'a Theme) -> Self {
        LineHighlighter {
            syntax_set,
            theme,
            inner: HighlightLines::new(syntax, theme),
        }
    }

    /// Resumes from a cached `(HighlightState, ParseState)` pair obtained from
    /// [`LineHighlighter::into_state`]. This is how incremental highlighting
    /// / caching for huge files should work.
    pub fn from_state(
        syntax_set: &'a SyntaxSet,
        theme: &'a Theme,
        highlight_state: HighlightState,
        parse_state: ParseState,
    ) -> Self {
        LineHighlighter {
            syntax_set,
            theme,
            inner: HighlightLines::from_state(theme, highlight_state, parse_state),
        }
    }

    pub fn theme(&self) -> &'a Theme {
        self.theme
    }

    /// Saves the current states so highlighting can resume later.
    pub fn into_state(self) -> (HighlightState, ParseState) {
        self.inner.state()
    }

    /// Highlights one line of content (without line terminator). Internally a
    /// `'\n'` is appended because the `*_newlines` syntax sets expect
    /// newline-terminated lines. Returned spans are byte ranges into `content`.
    pub fn highlight_line(&mut self, content: &str) -> Result<Vec<HighlightSpan>, String> {
        let mut line = String::with_capacity(content.len() + 1);
        line.push_str(content);
        line.push('\n');
        let regions = self
            .inner
            .highlight_line(&line, self.syntax_set)
            .map_err(|e| format!("syntect highlight error: {e}"))?;

        let content_len = content.len();
        let mut spans: Vec<HighlightSpan> = Vec::with_capacity(regions.len());
        let mut offset = 0usize;
        for (style, text) in regions {
            let start = offset;
            offset += text.len();
            let end = offset.min(content_len);
            if start >= content_len || end <= start {
                continue;
            }
            let style = SyntaxStyle::from(style);
            if let Some(last) = spans.last_mut() {
                if last.end as usize == start && last.style == style {
                    last.end = end as u32;
                    continue;
                }
            }
            spans.push(HighlightSpan {
                start: start as u32,
                end: end as u32,
                style,
            });
        }
        Ok(spans)
    }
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

    fn assert_spans_valid(content: &str, spans: &[HighlightSpan]) {
        let mut cursor = 0usize;
        for span in spans {
            assert!(span.start < span.end, "empty/inverted span {span:?}");
            assert!((span.end as usize) <= content.len(), "span out of bounds {span:?}");
            assert!(content.is_char_boundary(span.start as usize));
            assert!(content.is_char_boundary(span.end as usize));
            assert_eq!(span.start as usize, cursor, "spans must cover the line contiguously: {spans:?}");
            cursor = span.end as usize;
        }
        assert_eq!(cursor, content.len(), "spans must cover the whole line: {spans:?}");
    }

    #[test]
    fn default_and_two_face_language_matrix() {
        let default = SyntaxEngine::new(SyntaxSetKind::Default, "base16-ocean.dark").unwrap();
        let two_face_engine = SyntaxEngine::new(SyntaxSetKind::TwoFace, "base16-ocean.dark").unwrap();
        let cases = [
            ("rs", "main.rs"),
            ("c", "main.c"),
            ("h", "main.h"),
            ("cpp", "main.cpp"),
            ("hpp", "main.hpp"),
            ("cs", "Program.cs"),
            ("go", "main.go"),
            ("py", "main.py"),
            ("js", "main.js"),
            ("jsx", "main.jsx"),
            ("ts", "main.ts"),
            ("tsx", "main.tsx"),
            ("json", "data.json"),
            ("toml", "Cargo.toml"),
            ("yaml", "config.yaml"),
            ("yml", "config.yml"),
            ("md", "README.md"),
            ("markdown", "doc.markdown"),
            ("txt", "notes.txt"),
            ("Dockerfile", "Dockerfile"),
            ("sql", "query.sql"),
            ("sh", "run.sh"),
            ("ps1", "run.ps1"),
            ("java", "Main.java"),
            ("rb", "main.rb"),
        ];
        eprintln!("language matrix (extension -> syntax name):");
        let mut default_missing = Vec::new();
        let mut two_face_missing = Vec::new();
        for (token, _path) in cases {
            let d = default.syntax_set().find_syntax_by_extension(token).map(|s| s.name.clone());
            let t = two_face_engine.syntax_set().find_syntax_by_extension(token).map(|s| s.name.clone());
            eprintln!("  {token:>10} | default={d:?} | two-face={t:?}");
            if d.is_none() {
                default_missing.push(token);
            }
            if t.is_none() {
                two_face_missing.push(token);
            }
        }
        eprintln!("default missing: {default_missing:?}");
        eprintln!("two-face missing: {two_face_missing:?}");

        // Default set must include the core languages.
        for required in ["rs", "c", "h", "cpp", "cs", "go", "py", "js", "json", "yaml", "md"] {
            assert!(
                default.syntax_set().find_syntax_by_extension(required).is_some(),
                "default set missing {required}"
            );
        }
        // Two-face must cover TypeScript / TSX / TOML as well.
        for required in [
            "rs", "c", "h", "cpp", "cs", "go", "py", "js", "ts", "tsx", "json", "toml", "yaml", "md",
        ] {
            assert!(
                two_face_engine.syntax_set().find_syntax_by_extension(required).is_some(),
                "two-face set missing {required}"
            );
        }
        assert_eq!(default.syntax_name_for_path("src/lib.rs"), "Rust");
        assert_eq!(two_face_engine.syntax_name_for_path("src/app.ts"), "TypeScript");
        assert_eq!(two_face_engine.syntax_name_for_path("Cargo.toml"), "TOML");
        assert_eq!(default.syntax_name_for_path("unknown.zzz"), "Plain Text");
    }

    #[test]
    fn trailing_spans_cover_content_with_cjk_and_emoji() {
        let engine = SyntaxEngine::new(SyntaxSetKind::Default, "base16-ocean.dark").unwrap();
        let mut hl = engine.highlighter_for_path("main.rs");
        for line in SAMPLE_RUST {
            let spans = hl.highlight_line(line).unwrap();
            assert_spans_valid(line, &spans);
        }
        // Empty line -> empty spans.
        assert!(hl.highlight_line("").unwrap().is_empty());

        let engine_tf = SyntaxEngine::new(SyntaxSetKind::TwoFace, "base16-ocean.dark").unwrap();
        let mut hl = engine_tf.highlighter_for_path("main.ts");
        let line = "const greeting: string = \"你好, 世界 👋\"; // comment";
        let spans = hl.highlight_line(line).unwrap();
        assert_spans_valid(line, &spans);
        assert!(spans.len() > 2, "expected multiple styled spans, got {spans:?}");
        let distinct: std::collections::HashSet<_> = spans.iter().map(|s| s.style).collect();
        assert!(distinct.len() > 1, "expected multiple colours");
    }

    #[test]
    fn parse_state_carries_across_lines_and_can_be_resumed() {
        let engine = SyntaxEngine::new(SyntaxSetKind::Default, "base16-ocean.dark").unwrap();
        let all = engine.highlight_lines("main.rs", SAMPLE_RUST.iter().copied()).unwrap();
        assert_eq!(all.len(), SAMPLE_RUST.len());
        for (line, spans) in SAMPLE_RUST.iter().zip(&all) {
            assert_spans_valid(line, spans);
        }

        // The block-comment line must be styled like a comment, not like code.
        let comment_line_spans = &all[4];
        let code_line_spans = &all[2];
        assert_ne!(comment_line_spans[0].style, code_line_spans[0].style);

        // Split highlighting mid-file, save state, resume in a new highlighter.
        let mut first = engine.highlighter_for_path("main.rs");
        let mut head = Vec::new();
        for line in &SAMPLE_RUST[..5] {
            head.push(first.highlight_line(line).unwrap());
        }
        let (hstate, pstate) = first.into_state();
        let mut resumed = LineHighlighter::from_state(
            engine.syntax_set(),
            engine.theme(),
            hstate,
            pstate,
        );
        let mut tail = Vec::new();
        for line in &SAMPLE_RUST[5..] {
            tail.push(resumed.highlight_line(line).unwrap());
        }
        assert_eq!(&head[..], &all[..5]);
        assert_eq!(&tail[..], &all[5..]);
    }

    #[test]
    fn custom_sublime_syntax_yaml_can_be_added() {
        let yaml = r#"%YAML 1.2
---
name: DemoLang
file_extensions: [demo]
scope: source.demo
contexts:
  main:
    - match: '\bfn\b'
      scope: keyword.control.demo
    - match: '"[^"]*"'
      scope: string.quoted.double.demo
    - match: '\b[0-9]+\b'
      scope: constant.numeric.demo
"#;
        let mut engine = SyntaxEngine::new(SyntaxSetKind::Default, "base16-ocean.dark").unwrap();
        let name = engine.add_syntax_yaml(yaml).unwrap();
        assert_eq!(name, "DemoLang");
        assert_eq!(engine.syntax_name_for_path("hello.demo"), "DemoLang");
        let spans = engine.highlight_lines("hello.demo", ["fn run() { \"x\" 42 }"]).unwrap();
        assert_spans_valid("fn run() { \"x\" 42 }", &spans[0]);
        let distinct: std::collections::HashSet<_> = spans[0].iter().map(|s| s.style).collect();
        assert!(distinct.len() >= 3, "expected keyword/string/number colours: {spans:?}");
    }

    #[test]
    fn folder_loading_and_unknown_theme_errors() {
        let err = SyntaxEngine::new(SyntaxSetKind::Default, "does-not-exist").err().unwrap();
        assert!(err.contains("unknown theme"), "error: {err}");
        assert!(err.contains("base16-ocean.dark"), "error should list themes: {err}");

        let dir = std::env::temp_dir().join(format!("diff-libs-syntax-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let yaml = r#"%YAML 1.2
---
name: FolderLang
file_extensions: [fld]
scope: source.fld
contexts:
  main:
    - match: '\bclass\b'
      scope: keyword.control.fld
"#;
        std::fs::write(dir.join("FolderLang.sublime-syntax"), yaml).unwrap();
        let mut engine = SyntaxEngine::new(SyntaxSetKind::Default, "base16-ocean.dark").unwrap();
        engine.add_syntaxes_from_folder(&dir).unwrap();
        assert_eq!(engine.syntax_name_for_path("a.fld"), "FolderLang");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
