//! # rw-diff-engine
//!
//! 与 GUI 无关的文本与 Diff 引擎（spec §12、§13）。
//!
//! - Phase 0：`text` 模块——字节解码/编码（UTF-8/BOM、UTF-16、GB18030 回退）、EOL 检测、
//!   二进制识别、无损往返保证，以及面向 UI 的 [`TextDocument`] 行索引
//!   （spec §3.2 第 18 项、§11 第 7 项）。
//! - Phase 1：行级 / Word / Character Diff、Hunk、双栏行对齐（见 `docs/ROADMAP.md`）。

#![forbid(unsafe_code)]

pub mod text;

pub use text::{
    BINARY_SNIFF_BYTES, DETECT_SAMPLE_BYTES, DecodeResult, DecodedText, EncodeError, EolInfo,
    EolStyle, LineSlice, LoadError, MAX_FILE_BYTES, TextDocument, TextEncoding, decode_bytes,
    detect_eol, encode_text, is_binary, load_file, split_lines,
};
