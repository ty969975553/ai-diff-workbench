//! # rw-diff-engine
//!
//! 与 GUI 无关的文本与 Diff 引擎（spec §12、§13）。
//!
//! - `text`：字节解码/编码（UTF-8/BOM、UTF-16、GB18030 回退）、EOL 检测、
//!   二进制识别、无损往返保证，以及面向 UI 的 [`TextDocument`] 行索引
//!   （spec §3.2 第 18 项、§11 第 7 项，D-006）。
//! - `model`：spec §13 的纯数据模型（[`FileDiff`] / [`DiffHunk`] / [`DiffLine`] /
//!   [`InlineChange`] / [`DiffRow`] / [`UnifiedRow`]）与 [`DiffOptions`]。
//! - `lines`：基于 `gix-imara-diff` 的行级 Diff（Histogram / Myers、缩进启发式、
//!   上下文 hunk、忽略空白 / 忽略 EOL、全文件双栏行对齐、可取消）。
//! - `align`：双栏配对（位置 / 相似度 + [`MAX_PAIR_CELLS`] 回退）。
//! - `inline`：基于 `similar` 3.3.0 的 Word / Character 行内高亮（阈值 0.4、
//!   UTF-8 字节范围、大行字节上限）。
//! - `hunk_id`：稳定 hunk ID（SHA-256，只依赖路径与被修改行）。
//! - `syntax`：基于 `syntect` + two-face 的 GPUI 无关语法高亮（[`SyntaxHighlighter`]），
//!   以及视口懒增量高亮（[`IncrementalHighlighter`]：检查点 + 每行 span 缓存，D-005）。
//!
//! GUI 永远不会接触 `gix-imara-diff` / `similar` / `syntect` 的类型。
//! 所有耗时入口都是纯同步函数，调用方应放到后台线程执行；Diff 与语法高亮均
//! 提供基于 [`std::sync::atomic::AtomicBool`] 的取消版本。

#![forbid(unsafe_code)]

/// 双栏配对与行内高亮挂载。
pub mod align;
/// 稳定 Hunk ID。
pub mod hunk_id;
/// 行内 Word / Character / Grapheme Diff。
pub mod inline;
/// 行级 Diff 与全文件双栏对齐。
pub mod lines;
/// Diff 数据模型与选项。
pub mod model;
/// 语法高亮。
pub mod syntax;
/// 文本解码、编码、EOL 与 [`TextDocument`] 行索引。
pub mod text;

pub use align::MAX_PAIR_CELLS;
pub use hunk_id::{assign_hunk_ids, hunk_fingerprint};
pub use inline::{InlinePair, highlight_inline, text_similarity};
pub use lines::{
    diff_bytes, diff_documents, diff_documents_cancellable, diff_file, diff_file_cancellable,
};
pub use model::{
    DEFAULT_INLINE_MAX_LINE_BYTES, DiffAlgorithm, DiffError, DiffHunk, DiffLine, DiffLineKind,
    DiffOptions, DiffRow, DiffRowKind, DiffStats, FileDiff, FileStatus, InlineChange, InlineMode,
    InlineOptions, PairingHeuristic, RowAlignment, SideBySideCell, SideBySideRow,
    SideBySideRowKind, UnifiedRow, is_whitespace_only_change,
};
pub use syntax::{
    DEFAULT_SYNTAX_CHECKPOINT_INTERVAL, DEFAULT_SYNTAX_THEME, HighlightCheckpoint,
    HighlightedDocument, HighlightedRange, IncrementalHighlighter, LineHighlighter,
    MAX_SYNTAX_LINE_LIMIT, Syntax, SyntaxColor, SyntaxError, SyntaxHighlighter, SyntaxSpan,
};
pub use text::{
    BINARY_SNIFF_BYTES, DETECT_SAMPLE_BYTES, DecodeResult, DecodedText, EncodeError, EolInfo,
    EolStyle, LineSlice, LoadError, MAX_FILE_BYTES, TextDocument, TextEncoding, decode_bytes,
    detect_eol, encode_text, is_binary, load_file, split_lines,
};
