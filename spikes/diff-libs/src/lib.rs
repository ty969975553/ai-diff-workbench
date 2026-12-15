//! Topic E spike: diff & highlighting libraries (imara-diff / gix-imara-diff,
//! similar, syntect, encoding_rs + chardetng).
//!
//! Public API lives in `model`, `text`, `lines`, `inline`, `align`, `hunk_id`
//! and `syntax`. No third-party diff/highlight type crosses this crate's
//! public boundary.

#![forbid(unsafe_code)]

pub mod align;
pub mod compat;
pub mod testgen;
pub mod hunk_id;
pub mod inline;
pub mod lines;
pub mod model;
pub mod syntax;
pub mod text;

pub use align::MAX_PAIR_CELLS;
pub use hunk_id::{assign_hunk_ids, hunk_fingerprint};
pub use inline::{highlight_inline, text_similarity, InlinePair};
pub use lines::{diff_bytes, diff_text, diff_text_with_status};
pub use model::{
    DiffAlgorithm, DiffFile, DiffHunk, DiffLine, DiffLineKind, DiffOptions, FileStatus, InlineChange,
    InlineMode, InlineOptions, PairingHeuristic, RowAlignment, SideBySideCell, SideBySideRow,
    SideBySideRowKind, UnifiedRow,
};
pub use syntax::{
    HighlightSpan, LineHighlighter, SyntaxEngine, SyntaxSetKind, SyntaxStyle, FONT_BOLD, FONT_ITALIC,
    FONT_UNDERLINE,
};
pub use text::{
    decode_bytes, detect_eol, encode_text, is_binary, split_lines, DecodeResult, DecodedText, EncodeError,
    EolInfo, EolStyle, LineSlice, TextEncoding, BINARY_SNIFF_BYTES, DETECT_SAMPLE_BYTES,
};
