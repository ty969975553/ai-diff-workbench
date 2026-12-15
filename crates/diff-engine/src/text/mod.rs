//! 文本解码 / 编码、换行符检测与行切分（spec §3.2 第 18 项、§11 第 7 项，DECISIONS D-006）。
//!
//! 往返约定：对任意非二进制字节序列，[`decode_bytes`] 得到的 [`DecodedText`] 经
//! [`DecodedText::encode`] 重新编码后与输入逐字节一致。Apply 依赖该约定保留编码、BOM 与
//! 换行符。若无法确定确切编码，则使用无损的字节保底表示并标记 `fallback_used == true`；
//! 编码包含保底范围之外的字符时返回明确的 [`EncodeError`]，绝不悄悄损坏字节。
//!
//! 主要类型：
//! - [`decode_bytes`] / [`encode_text`] / [`DecodedText`] / [`TextEncoding`] / [`EncodeError`]：
//!   字节与文本之间的无损转换。
//! - [`detect_eol`] / [`split_lines`] / [`EolInfo`] / [`EolStyle`] / [`LineSlice`]：换行符与行切分。
//! - [`TextDocument`] / [`load_file`] / [`LoadError`]：供 UI 使用的已解码文件与 O(1) 行索引。

mod document;
mod encoding;
mod eol;

pub use document::{LoadError, MAX_FILE_BYTES, TextDocument, load_file};
pub use encoding::{
    BINARY_SNIFF_BYTES, DETECT_SAMPLE_BYTES, DecodeResult, DecodedText, EncodeError, TextEncoding,
    decode_bytes, encode_text, is_binary,
};
pub use eol::{EolInfo, EolStyle, LineSlice, detect_eol, split_lines};
