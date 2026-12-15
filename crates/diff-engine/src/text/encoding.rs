//! 字节解码与重新编码（编码检测、BOM、严格校验与无损往返）。
//!
//! 检测顺序：BOM（UTF-8 / UTF-16LE / UTF-16BE）→ 二进制启发式（前 8 KiB 含 NUL）
//! → 严格 UTF-8 → chardetng 猜测（仅接受严格解码且逐字节往返一致的结果）
//! → 严格 GB18030 回退 → 无损字节保底编码（`ByteFallback`）。

use encoding_rs::{Encoding, GB18030, GBK, UTF_8, UTF_16BE, UTF_16LE};

use super::eol::{EolInfo, LineSlice, detect_eol, split_lines};

/// 文件开头用于检测 NUL（二进制启发式）的字节数：8 KiB。
pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// 送入 chardetng 进行传统编码检测的最大采样字节数：64 KiB。
pub const DETECT_SAMPLE_BYTES: usize = 64 * 1024;

/// 检测到或声明的文本编码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEncoding {
    /// UTF-8（可带或不带 BOM）。
    Utf8,
    /// UTF-16LE（仅通过 BOM 识别）。
    Utf16Le,
    /// UTF-16BE（仅通过 BOM 识别）。
    Utf16Be,
    /// GB18030（GBK 的超集；GB18030 与 GBK 输入统一映射到这里）。
    Gb18030,
    /// chardetng 猜测出的 WHATWG 规范编码名（例如 `"windows-1252"`、`"Big5"`）。
    /// 只有逐字节往返校验通过才会被采用。
    Legacy(String),
    /// 无损的最终兜底：字节 `b` 映射为 `char::from(b)`（U+0000..=U+00FF）。
    ByteFallback,
}

impl TextEncoding {
    /// 供状态栏与日志显示的编码标签。
    pub fn label(&self) -> &str {
        match self {
            TextEncoding::Utf8 => "UTF-8",
            TextEncoding::Utf16Le => "UTF-16LE",
            TextEncoding::Utf16Be => "UTF-16BE",
            TextEncoding::Gb18030 => "GB18030/GBK",
            TextEncoding::Legacy(name) => name.as_str(),
            TextEncoding::ByteFallback => "ByteFallback",
        }
    }
}

/// 文本编码失败的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EncodeError {
    /// 无法根据标签找到对应的编码器。
    #[error("unknown encoding: {0}")]
    UnknownEncoding(String),
    /// 文本含有目标编码无法表示的字符。
    #[error("text contains a character that cannot be encoded as {encoding}")]
    Unencodable {
        /// 目标编码的名称。
        encoding: String,
    },
    /// 字节保底编码只能表示 U+0000..=U+00FF 范围内的字符。
    #[error(
        "character U+{code_point:04X} cannot be represented in byte-preserving fallback encoding"
    )]
    ByteFallbackOutOfRange {
        /// 无法表示的 Unicode 标量值。
        code_point: u32,
    },
}

/// 成功解码的文本以及重新编码所需的全部元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    /// 解码后的文本，原样保留原始行终止符。
    pub text: String,
    /// 检测或声明得到的编码。
    pub encoding: TextEncoding,
    /// 输入是否带有对应编码的 BOM。
    pub had_bom: bool,
    /// 换行符统计信息。
    pub eol: EolInfo,
    /// 编码是猜测或回退结果而非 UTF-8 / UTF-16（BOM）时为 `true`，UI 可据此显示徽标。
    pub fallback_used: bool,
}

impl DecodedText {
    /// 按原编码与 BOM 设置重新编码 `self.text`。
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        encode_text(&self.text, &self.encoding, self.had_bom)
    }

    /// 按原编码与 BOM 设置编码替换文本（例如应用 Hunk 之后）。
    ///
    /// 调用方负责为未修改的行保留原始行终止符。
    pub fn encode_with_text(&self, text: &str) -> Result<Vec<u8>, EncodeError> {
        encode_text(text, &self.encoding, self.had_bom)
    }

    /// 按当前文本切分出的行切片。
    pub fn lines(&self) -> Vec<LineSlice<'_>> {
        split_lines(&self.text)
    }
}

/// 字节解码的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeResult {
    /// 成功解码为文本。
    Text(DecodedText),
    /// 判定为二进制文件（前 8 KiB 含 NUL，或带 UTF-32 BOM），不属于支持的文本编码。
    Binary,
}

/// 二进制启发式：前 8 KiB 内出现 NUL 字节。
///
/// 带 UTF-16 BOM 的文件内容本身会合法地包含 NUL，因此 [`decode_bytes`] 会先检查 BOM
/// 再调用本函数。
pub fn is_binary(bytes: &[u8]) -> bool {
    let scanned = bytes.len().min(BINARY_SNIFF_BYTES);
    bytes[..scanned].contains(&0)
}

/// 解码原始文件字节。
///
/// 顺序：
/// 1. BOM（UTF-8 / UTF-16LE / UTF-16BE）——先于 NUL 二进制启发式，因为 UTF-16 文本
///    合法地包含 NUL 字节；UTF-32 BOM 直接判为二进制。
/// 2. 二进制启发式（前 8 KiB 含 NUL）。
/// 3. 严格 UTF-8。
/// 4. chardetng 猜测（GBK / GB18030 映射为 GB18030），仅当严格解码后重新编码能逐字节
///    还原输入时才接受。
/// 5. 严格 GB18030 回退（同样要求逐字节往返一致）。
/// 6. 无损的字节保底编码。
pub fn decode_bytes(bytes: &[u8]) -> DecodeResult {
    // UTF-32 BOM 不受支持，保持二进制分类；UTF-16 BOM 必须在其之前处理，因为其内容是
    // 正常的 NUL 字节序列。
    if starts_with_utf32_bom(bytes) {
        return DecodeResult::Binary;
    }
    if let Some(decoded) = decode_with_bom(bytes) {
        return DecodeResult::Text(decoded);
    }
    if Encoding::for_bom(bytes).is_none() && is_binary(bytes) {
        return DecodeResult::Binary;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return DecodeResult::Text(make_decoded(
            text.to_owned(),
            TextEncoding::Utf8,
            false,
            false,
        ));
    }
    if let Some(decoded) = decode_guessed_legacy(bytes) {
        return DecodeResult::Text(decoded);
    }
    if let Some(decoded) = try_strict_legacy(bytes, GB18030) {
        return DecodeResult::Text(decoded);
    }
    let text: String = bytes.iter().map(|&byte| char::from(byte)).collect();
    DecodeResult::Text(make_decoded(text, TextEncoding::ByteFallback, false, true))
}

/// 检查 UTF-32 BOM（LE 或 BE），这类字节序列按二进制处理。
fn starts_with_utf32_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) || bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF])
}

/// 处理带 BOM 的输入。
///
/// BOM 存在但负载不合法时返回 `None`，由调用方走无损回退路径（此时 `had_bom` 保持
/// `false`，因为专用的 BOM 编码路径没有通过校验）。
fn decode_with_bom(bytes: &[u8]) -> Option<DecodedText> {
    let (encoding, bom_len) = Encoding::for_bom(bytes)?;
    let rest = &bytes[bom_len..];
    if encoding == UTF_8 {
        let text = std::str::from_utf8(rest).ok()?;
        return Some(make_decoded(
            text.to_owned(),
            TextEncoding::Utf8,
            true,
            false,
        ));
    }
    if encoding == UTF_16LE || encoding == UTF_16BE {
        let text = encoding
            .decode_without_bom_handling_and_without_replacement(rest)?
            .into_owned();
        let text_encoding = if encoding == UTF_16LE {
            TextEncoding::Utf16Le
        } else {
            TextEncoding::Utf16Be
        };
        return Some(make_decoded(text, text_encoding, true, false));
    }
    None
}

/// 使用 chardetng 猜测传统编码并通过逐字节往返校验后才接受。
fn decode_guessed_legacy(bytes: &[u8]) -> Option<DecodedText> {
    let guess = chardetng_guess(bytes)?;
    if guess == UTF_8 {
        return None;
    }
    let candidate = if guess == GBK || guess == GB18030 {
        GB18030
    } else {
        guess
    };
    try_strict_legacy(bytes, candidate)
}

/// 用 chardetng 猜测编码（采样前 [`DETECT_SAMPLE_BYTES`] 字节）。
fn chardetng_guess(bytes: &[u8]) -> Option<&'static Encoding> {
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    let sample = &bytes[..bytes.len().min(DETECT_SAMPLE_BYTES)];
    detector.feed(sample, true);
    Some(detector.guess(None, chardetng::Utf8Detection::Deny))
}

/// 尝试用某个传统编码严格解码；只有重新编码能逐字节还原输入时才接受。
fn try_strict_legacy(bytes: &[u8], encoding: &'static Encoding) -> Option<DecodedText> {
    // 只接受同时可编码的编码，否则无法保证往返。
    if encoding == UTF_8 || encoding == UTF_16LE || encoding == UTF_16BE {
        return None;
    }
    if encoding.output_encoding() != encoding {
        return None;
    }
    let text = encoding
        .decode_without_bom_handling_and_without_replacement(bytes)?
        .into_owned();
    // 接受猜测之前逐字节验证往返。
    let (reencoded, used, had_errors) = encoding.encode(&text);
    if had_errors || used != encoding || reencoded.as_ref() != bytes {
        return None;
    }
    let text_encoding = if encoding == GB18030 || encoding == GBK {
        TextEncoding::Gb18030
    } else {
        TextEncoding::Legacy(encoding.name().to_string())
    };
    Some(make_decoded(text, text_encoding, false, true))
}

/// 组装解码结果并检测换行符。
fn make_decoded(
    text: String,
    encoding: TextEncoding,
    had_bom: bool,
    fallback_used: bool,
) -> DecodedText {
    let eol = detect_eol(&text);
    DecodedText {
        text,
        encoding,
        had_bom,
        eol,
        fallback_used,
    }
}

/// 按指定编码与 BOM 设置编码文本。
///
/// 若任何字符无法用目标编码表示，则返回 [`EncodeError`] 而不是悄悄损坏数据。
pub fn encode_text(
    text: &str,
    encoding: &TextEncoding,
    had_bom: bool,
) -> Result<Vec<u8>, EncodeError> {
    match encoding {
        TextEncoding::Utf8 => Ok(encode_utf8(text, had_bom)),
        TextEncoding::Utf16Le => Ok(encode_utf16(text, true, had_bom)),
        TextEncoding::Utf16Be => Ok(encode_utf16(text, false, had_bom)),
        TextEncoding::Gb18030 => encode_with_rs(text, GB18030, "GB18030/GBK"),
        TextEncoding::Legacy(name) => {
            let encoding = Encoding::for_label(name.as_bytes())
                .ok_or_else(|| EncodeError::UnknownEncoding(name.clone()))?;
            encode_with_rs(text, encoding, name)
        }
        TextEncoding::ByteFallback => encode_byte_fallback(text),
    }
}

/// 编码为 UTF-8，可选写入 BOM。
fn encode_utf8(text: &str, had_bom: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + if had_bom { 3 } else { 0 });
    if had_bom {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

/// 编码为 UTF-16LE / UTF-16BE（带 BOM 时写入对应字节序的 BOM）。
fn encode_utf16(text: &str, little_endian: bool, had_bom: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    if had_bom {
        if little_endian {
            out.extend_from_slice(&[0xFF, 0xFE]);
        } else {
            out.extend_from_slice(&[0xFE, 0xFF]);
        }
    }
    for unit in text.encode_utf16() {
        if little_endian {
            out.extend_from_slice(&unit.to_le_bytes());
        } else {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    }
    out
}

/// 使用 encoding_rs 编码，并校验没有字符丢失或编码漂移。
fn encode_with_rs(
    text: &str,
    encoding: &'static Encoding,
    label: &str,
) -> Result<Vec<u8>, EncodeError> {
    let (bytes, used, had_errors) = encoding.encode(text);
    if had_errors || used != encoding {
        return Err(EncodeError::Unencodable {
            encoding: label.to_string(),
        });
    }
    Ok(bytes.into_owned())
}

/// 无损字节保底编码：每个标量值必须落在 U+0000..=U+00FF。
fn encode_byte_fallback(text: &str) -> Result<Vec<u8>, EncodeError> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let code_point = ch as u32;
        if code_point > 0xFF {
            return Err(EncodeError::ByteFallbackOutOfRange { code_point });
        }
        out.push(code_point as u8);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::EolStyle;

    fn decode_ok(bytes: &[u8]) -> DecodedText {
        match decode_bytes(bytes) {
            DecodeResult::Text(text) => text,
            DecodeResult::Binary => panic!("unexpected binary classification"),
        }
    }

    #[test]
    fn utf8_with_and_without_bom_roundtrips() {
        let text = "fn main() {\r\n    println!(\"hello 世界 🚀\");\r\n}\r\n";
        let plain = text.as_bytes();
        let d = decode_ok(plain);
        assert_eq!(d.encoding, TextEncoding::Utf8);
        assert!(!d.had_bom);
        assert!(!d.fallback_used);
        assert_eq!(d.text, text);
        assert_eq!(d.eol.style, EolStyle::CrLf);
        assert_eq!(d.encode().unwrap(), plain);

        let mut with_bom = vec![0xEF, 0xBB, 0xBF];
        with_bom.extend_from_slice(plain);
        let d = decode_ok(&with_bom);
        assert_eq!(d.encoding, TextEncoding::Utf8);
        assert!(d.had_bom);
        assert_eq!(d.text, text);
        assert_eq!(d.encode().unwrap(), with_bom);
    }

    #[test]
    fn utf16_bom_roundtrips_and_is_not_binary() {
        let text = "fn main() {\r\n    // 中文 🚀\r\n}\r\n";
        let units: Vec<u16> = text.encode_utf16().collect();

        let mut le = vec![0xFF, 0xFE];
        for u in &units {
            le.extend_from_slice(&u.to_le_bytes());
        }
        // UTF-16LE of ASCII contains NUL bytes; BOM must win over binary sniffing.
        assert!(le.contains(&0));
        let d = decode_ok(&le);
        assert_eq!(d.encoding, TextEncoding::Utf16Le);
        assert!(d.had_bom);
        assert_eq!(d.text, text);
        assert_eq!(d.eol.style, EolStyle::CrLf);
        assert_eq!(d.encode().unwrap(), le);

        let mut be = vec![0xFE, 0xFF];
        for u in &units {
            be.extend_from_slice(&u.to_be_bytes());
        }
        let d = decode_ok(&be);
        assert_eq!(d.encoding, TextEncoding::Utf16Be);
        assert!(d.had_bom);
        assert_eq!(d.text, text);
        assert_eq!(d.encode().unwrap(), be);
    }

    #[test]
    fn gb18030_and_gbk_fallback_roundtrip() {
        let text = "这是一个中文测试文件。\r\n第二行：你好，世界！\n第三行：AI 代码审查工作台。\n";
        let (gb18030_bytes, _, err) = GB18030.encode(text);
        assert!(!err);
        let gb18030_bytes = gb18030_bytes.into_owned();
        let d = decode_ok(&gb18030_bytes);
        assert_eq!(
            d.encoding,
            TextEncoding::Gb18030,
            "detected {:?}",
            d.encoding
        );
        assert!(d.fallback_used);
        assert!(!d.had_bom);
        assert_eq!(d.text, text);
        assert_eq!(d.eol.style, EolStyle::Mixed);
        assert_eq!(d.encode().unwrap(), gb18030_bytes);

        // GBK-encodable subset: encoder output must round-trip as well.
        let gbk_text = "中文测试：你好，世界！\n";
        let (gbk_bytes, _, err) = GBK.encode(gbk_text);
        assert!(!err);
        let gbk_bytes = gbk_bytes.into_owned();
        let d = decode_ok(&gbk_bytes);
        assert_eq!(
            d.encoding,
            TextEncoding::Gb18030,
            "detected {:?}",
            d.encoding
        );
        assert_eq!(d.text, gbk_text);
        assert_eq!(d.encode().unwrap(), gbk_bytes);
    }

    #[test]
    fn invalid_bytes_never_lose_data() {
        // Invalid UTF-8 with undefined-ish bytes: must decode losslessly (legacy or byte fallback)
        // and re-encode to the exact input.
        for bytes in [
            &b"valid ascii\n\xff\xfe invalid\n"[..],
            &b"\x81\x8d\x8f\x90\x9d\n"[..],
            &b"prefix\xc3\x28suffix\r\n"[..],
            &b"\x80\x81\x82\x83\x84"[..],
        ] {
            let d = decode_ok(bytes);
            assert!(
                d.fallback_used,
                "should be flagged as fallback for {bytes:?}"
            );
            assert_eq!(d.encode().unwrap(), bytes, "roundtrip failed for {bytes:?}");
        }
    }

    #[test]
    fn invalid_utf8_with_bom_is_lossless() {
        let bytes = [0xEF, 0xBB, 0xBF, b'a', 0xFF, b'\n'];
        let d = decode_ok(&bytes);
        assert_eq!(d.encode().unwrap(), bytes);
    }

    #[test]
    fn binary_detection_uses_first_8k_only() {
        assert!(is_binary(b"hello\0world"));
        let mut at_boundary = vec![b'a'; BINARY_SNIFF_BYTES];
        at_boundary[BINARY_SNIFF_BYTES - 1] = 0;
        assert!(is_binary(&at_boundary));
        let mut after_boundary = vec![b'a'; BINARY_SNIFF_BYTES + 16];
        after_boundary[BINARY_SNIFF_BYTES] = 0;
        assert!(!is_binary(&after_boundary));
        assert_eq!(decode_bytes(b"abc\0def"), DecodeResult::Binary);
        // But a BOM-marked UTF-16 file with NULs is text.
        let utf16 = [0xFF, 0xFE, b'a', 0, b'\n', 0];
        assert!(matches!(decode_bytes(&utf16), DecodeResult::Text(_)));
        // UTF-32 BOMs stay binary (their payload contains NULs anyway).
        assert_eq!(
            decode_bytes(&[0xFF, 0xFE, 0x00, 0x00, b'a', 0, 0, 0]),
            DecodeResult::Binary
        );
        assert_eq!(
            decode_bytes(&[0x00, 0x00, 0xFE, 0xFF, 0, 0, 0, b'a']),
            DecodeResult::Binary
        );
    }

    #[test]
    fn apply_edit_preserves_bom_encoding_and_eol() {
        // UTF-8 BOM + CRLF: replacing one line must keep the BOM and all CRLFs.
        let original = "line one\r\nline two\r\nline three\r\n";
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(original.as_bytes());
        let d = decode_ok(&bytes);
        assert_eq!((d.encoding.clone(), d.had_bom), (TextEncoding::Utf8, true));
        assert_eq!(d.eol.style, EolStyle::CrLf);
        let mut lines: Vec<String> = d
            .lines()
            .iter()
            .map(|l| format!("{}{}", l.content, l.eol))
            .collect();
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| l.ends_with("\r\n")));
        lines[1] = format!("line two edited{}", d.eol.dominant());
        let new_text = lines.concat();
        let encoded = d.encode_with_text(&new_text).unwrap();
        let mut expected = vec![0xEF, 0xBB, 0xBF];
        expected.extend_from_slice(new_text.as_bytes());
        assert_eq!(encoded, expected);
        assert_eq!(decode_ok(&encoded).text, new_text);

        // GB18030 + CRLF: same guarantee after an edit.
        let gb_text = "第一行\r\n第二行\r\n第三行\r\n";
        let (gb_bytes, _, err) = GB18030.encode(gb_text);
        assert!(!err);
        let gb_bytes = gb_bytes.into_owned();
        let d = decode_ok(&gb_bytes);
        assert_eq!(d.encoding, TextEncoding::Gb18030);
        assert_eq!(d.eol.style, EolStyle::CrLf);
        let mut lines: Vec<String> = d
            .lines()
            .iter()
            .map(|l| format!("{}{}", l.content, l.eol))
            .collect();
        lines[1] = "第二行：已修改\r\n".to_string();
        let new_text = lines.concat();
        let encoded = d.encode_with_text(&new_text).unwrap();
        let (expected, _, err) = GB18030.encode(&new_text);
        assert!(!err);
        assert_eq!(encoded, expected.into_owned());
        assert_eq!(decode_ok(&encoded).text, new_text);
    }

    #[test]
    fn encode_errors_instead_of_corrupting() {
        // Emoji is included in GB18030, so pick a PUA/unencodable-ish check via ByteFallback first.
        let fb = TextEncoding::ByteFallback;
        let err = encode_text("abc\u{4E2D}", &fb, false).unwrap_err();
        assert!(matches!(
            err,
            EncodeError::ByteFallbackOutOfRange { code_point: 0x4E2D }
        ));
        assert_eq!(encode_text("abc\u{00FF}", &fb, false).unwrap(), b"abc\xFF");
        // Legacy single-byte encoding rejects CJK when encoding edited text.
        let w1252 = TextEncoding::Legacy("windows-1252".into());
        assert!(encode_text("中文", &w1252, false).is_err());
    }

    #[test]
    fn empty_file_is_text_with_zero_lines() {
        let d = decode_ok(b"");
        assert_eq!(d.encoding, TextEncoding::Utf8);
        assert_eq!(d.text, "");
        assert_eq!(d.eol.style, EolStyle::None);
        assert!(d.lines().is_empty());
        assert_eq!(d.encode().unwrap(), b"");
    }
}
