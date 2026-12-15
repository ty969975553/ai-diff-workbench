//! 面向 UI 的文本文件加载与行索引（[`TextDocument`]）。
//!
//! [`TextDocument`] 拥有一个 [`DecodedText`] 以及预先计算好的行索引，使按行读取
//! [`TextDocument::line`] 与 [`TextDocument::line_eol`] 为 O(1)。文件 IO 只在
//! [`TextDocument::load_file`] 中发生，调用方应把该同步函数放到后台线程执行。

use std::path::{Path, PathBuf};

use super::encoding::{DecodeResult, DecodedText, EncodeError, TextEncoding, decode_bytes};
use super::eol::{EolInfo, detect_eol, split_lines};

/// 允许同步加载的最大文件字节数：256 MiB。
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// 加载或解码文本文件时的错误。
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// 读取文件元数据或内容时发生 IO 错误。
    #[error("failed to read file {}: {source}", path.display())]
    Io {
        /// 出错的文件路径。
        path: PathBuf,
        /// 底层 IO 错误。
        #[source]
        source: std::io::Error,
    },
    /// 文件被判定为二进制（前 8 KiB 含 NUL 或带 UTF-32 BOM）。
    #[error("binary file")]
    Binary {
        /// 二进制文件的路径；由内存字节构造时为 `None`。
        path: Option<PathBuf>,
    },
    /// 文件超过 [`MAX_FILE_BYTES`] 上限。
    #[error("file {} is {bytes} bytes, exceeding the {limit}-byte limit", path.display())]
    TooLarge {
        /// 超限的文件路径。
        path: PathBuf,
        /// 文件大小（字节）。
        bytes: u64,
        /// 允许的最大字节数。
        limit: u64,
    },
}

/// 已解码的文本文件，带 O(1) 行索引，供 UI 渲染与状态栏使用。
///
/// 行切分语义与 [`split_lines`] 一致：空文本有 0 行，`"a\n"` 有 1 行，`"\n"` 有 1 行空内容。
/// 行内容不含终止符，终止符通过 [`TextDocument::line_eol`] 单独读取。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDocument {
    /// 解码后的文本与编码 / 换行元数据。
    decoded: DecodedText,
    /// 每行在 `decoded.text` 中的字节范围（行内容与行终止符）。
    lines: Vec<LineSpan>,
    /// 最长行的字符数（Unicode 标量值个数），用于水平滚动宽度估算。
    max_line_chars: usize,
}

/// 一行在文本中的字节范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineSpan {
    /// 行内容起始字节偏移。
    content_start: usize,
    /// 行内容结束字节偏移（即终止符起点）。
    content_end: usize,
    /// 终止符结束字节偏移。
    eol_end: usize,
}

/// 同步读取并解码文件（等价于 [`TextDocument::load_file`]）。
///
/// 调用方应在后台线程调用本函数。文件超过 [`MAX_FILE_BYTES`] 返回
/// [`LoadError::TooLarge`]；IO 失败返回 [`LoadError::Io`]；二进制内容返回
/// [`LoadError::Binary`]（带文件路径）。
pub fn load_file(path: &Path) -> Result<TextDocument, LoadError> {
    TextDocument::load_file(path)
}

impl TextDocument {
    /// 从原始字节解码并建立行索引。
    ///
    /// 二进制内容（前 8 KiB 含 NUL 或带 UTF-32 BOM）返回
    /// [`LoadError::Binary`]（`path` 为 `None`）。不检查 [`MAX_FILE_BYTES`]，该限制只在
    /// 加载文件时适用。
    pub fn from_bytes(bytes: &[u8]) -> Result<TextDocument, LoadError> {
        match decode_bytes(bytes) {
            DecodeResult::Text(decoded) => Ok(Self::from_decoded(decoded)),
            DecodeResult::Binary => Err(LoadError::Binary { path: None }),
        }
    }

    /// 由已有的 UTF-8 文本构造文档（无 BOM、`fallback_used` 为 `false`）。
    ///
    /// 用于生成演示内容等场景；换行符按 [`detect_eol`] 统计。
    pub fn from_text(text: &str) -> TextDocument {
        let decoded = DecodedText {
            text: text.to_owned(),
            encoding: TextEncoding::Utf8,
            had_bom: false,
            eol: detect_eol(text),
            fallback_used: false,
        };
        Self::from_decoded(decoded)
    }

    /// 同步读取并解码文件。
    ///
    /// 调用方应在后台线程调用本函数，避免阻塞 UI。文件超过 [`MAX_FILE_BYTES`] 返回
    /// [`LoadError::TooLarge`]；IO 失败返回 [`LoadError::Io`]；二进制内容返回
    /// [`LoadError::Binary`]（带文件路径）。
    pub fn load_file(path: &Path) -> Result<TextDocument, LoadError> {
        let bytes = read_limited(path)?;
        match decode_bytes(&bytes) {
            DecodeResult::Text(decoded) => Ok(Self::from_decoded(decoded)),
            DecodeResult::Binary => Err(LoadError::Binary {
                path: Some(path.to_path_buf()),
            }),
        }
    }

    /// 行数，语义与 [`split_lines`] 一致：空文本 0 行，`"a\n"` 1 行。
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 第 `index` 行的内容（不含行终止符）；越界返回 `None`。
    pub fn line(&self, index: usize) -> Option<&str> {
        let span = self.lines.get(index)?;
        self.decoded.text.get(span.content_start..span.content_end)
    }

    /// 第 `index` 行的终止符（`"\n"`、`"\r\n"`、`"\r"`，或最后一行无终止符时 `""`）；
    /// 越界返回 `None`。
    pub fn line_eol(&self, index: usize) -> Option<&str> {
        let span = self.lines.get(index)?;
        self.decoded.text.get(span.content_end..span.eol_end)
    }

    /// 最长行的字符数（Unicode 标量值个数，不含行终止符），用于水平滚动范围估算。
    pub fn max_line_chars(&self) -> usize {
        self.max_line_chars
    }

    /// 检测或声明的编码。
    pub fn encoding(&self) -> &TextEncoding {
        &self.decoded.encoding
    }

    /// 输入是否带有 BOM。
    pub fn has_bom(&self) -> bool {
        self.decoded.had_bom
    }

    /// 换行符统计信息。
    pub fn eol(&self) -> &EolInfo {
        &self.decoded.eol
    }

    /// 编码是否为猜测 / 回退结果（而非 UTF-8 或带 BOM 的 UTF-16）。
    pub fn fallback_used(&self) -> bool {
        self.decoded.fallback_used
    }

    /// 解码后文本的 UTF-8 字节数（不含 BOM），即 `text().len()`。
    pub fn byte_len(&self) -> usize {
        self.decoded.text.len()
    }

    /// 完整的解码文本，保留原始行终止符。
    pub fn text(&self) -> &str {
        &self.decoded.text
    }

    /// 按原编码与 BOM 设置重新编码，逐字节还原原始输入。
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        self.decoded.encode()
    }

    /// 由已解码文本建立行索引。
    fn from_decoded(decoded: DecodedText) -> TextDocument {
        let (lines, max_line_chars) = build_index(&decoded.text);
        TextDocument {
            decoded,
            lines,
            max_line_chars,
        }
    }
}

/// 扫描文本一次，生成每行的字节范围与最长行字符数。
fn build_index(text: &str) -> (Vec<LineSpan>, usize) {
    let slices = split_lines(text);
    let mut spans = Vec::with_capacity(slices.len());
    let mut max_chars = 0usize;
    let mut offset = 0usize;
    for slice in slices {
        let content_start = offset;
        let content_end = content_start + slice.content.len();
        let eol_end = content_start + slice.raw.len();
        spans.push(LineSpan {
            content_start,
            content_end,
            eol_end,
        });
        max_chars = max_chars.max(slice.content.chars().count());
        offset = eol_end;
    }
    (spans, max_chars)
}

/// 读取文件内容，并在读取前后按 [`MAX_FILE_BYTES`] 检查大小。
fn read_limited(path: &Path) -> Result<Vec<u8>, LoadError> {
    let metadata = std::fs::metadata(path).map_err(|source| io_error(path, source))?;
    check_file_size(metadata.len(), MAX_FILE_BYTES, path)?;
    let bytes = std::fs::read(path).map_err(|source| io_error(path, source))?;
    let read_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    check_file_size(read_len, MAX_FILE_BYTES, path)?;
    Ok(bytes)
}

/// 构造带路径的 [`LoadError::Io`]。
fn io_error(path: &Path, source: std::io::Error) -> LoadError {
    LoadError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// 若 `bytes` 超过 `limit` 则返回 [`LoadError::TooLarge`]。
fn check_file_size(bytes: u64, limit: u64, path: &Path) -> Result<(), LoadError> {
    if bytes > limit {
        Err(LoadError::TooLarge {
            path: path.to_path_buf(),
            bytes,
            limit,
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::EolStyle;

    #[test]
    fn from_text_indexes_lines_in_o1() {
        let doc = TextDocument::from_text("第一行\nsecond line\r\nthird");
        assert_eq!(doc.encoding(), &TextEncoding::Utf8);
        assert!(!doc.has_bom());
        assert!(!doc.fallback_used());
        assert_eq!(doc.eol().style, EolStyle::Mixed);
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line(0), Some("第一行"));
        assert_eq!(doc.line(0).map(|l| l.chars().count()), Some(3));
        assert_eq!(doc.line_eol(0), Some("\n"));
        assert_eq!(doc.line(1), Some("second line"));
        assert_eq!(doc.line_eol(1), Some("\r\n"));
        assert_eq!(doc.line(2), Some("third"));
        assert_eq!(doc.line_eol(2), Some(""));
        assert_eq!(doc.line(3), None);
        assert_eq!(doc.line_eol(3), None);
        assert_eq!(doc.max_line_chars(), "second line".chars().count());
        assert_eq!(doc.byte_len(), doc.text().len());
        assert_eq!(doc.encode().unwrap(), doc.text().as_bytes());
    }

    #[test]
    fn empty_document_has_zero_lines() {
        let doc = TextDocument::from_text("");
        assert_eq!(doc.line_count(), 0);
        assert_eq!(doc.line(0), None);
        assert_eq!(doc.line_eol(0), None);
        assert_eq!(doc.max_line_chars(), 0);
        assert_eq!(doc.eol().style, EolStyle::None);
        assert_eq!(doc.encode().unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn trailing_newline_does_not_add_empty_line() {
        let doc = TextDocument::from_text("a\n");
        assert_eq!(doc.line_count(), 1);
        assert_eq!(doc.line(0), Some("a"));
        assert_eq!(doc.line_eol(0), Some("\n"));
        assert_eq!(doc.line(1), None);
    }

    #[test]
    fn from_bytes_reports_binary_without_path() {
        let result = TextDocument::from_bytes(b"abc\0def");
        assert!(matches!(
            result,
            Err(LoadError::Binary { ref path }) if path.is_none()
        ));
        let doc = TextDocument::from_bytes(b"abc").unwrap();
        assert_eq!(doc.line_count(), 1);
        assert_eq!(doc.line(0), Some("abc"));
    }

    #[test]
    fn check_file_size_reports_too_large_with_details() {
        let path = Path::new("example.txt");
        let err = check_file_size(11, 10, path).unwrap_err();
        match err {
            LoadError::TooLarge { path, bytes, limit } => {
                assert_eq!(path, PathBuf::from("example.txt"));
                assert_eq!(bytes, 11);
                assert_eq!(limit, 10);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(check_file_size(10, 10, path).is_ok());
    }

    #[test]
    fn read_limited_reports_missing_file_io_error() {
        let path = Path::new("definitely-missing-rw-diff-engine-test-file.txt");
        let err = read_limited(path).unwrap_err();
        match err {
            LoadError::Io {
                path: err_path,
                source,
            } => {
                assert_eq!(err_path, path);
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
