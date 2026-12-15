//! Text decoding / encoding, EOL detection and line splitting.
//!
//! The round-trip contract: for any non-binary byte sequence,
//! `decode_bytes(bytes) -> DecodedText` followed by `decoded.encode()` returns
//! the identical bytes. This is what lets Apply preserve encoding, BOM and
//! line endings. If the exact encoding cannot be determined, a lossless
//! byte-preserving fallback is used and flagged (`fallback_used == true`), and
//! encoding text that contains characters outside the fallback range fails
//! with an explicit [`EncodeError`] instead of silently corrupting bytes.

use std::fmt;

use encoding_rs::{Encoding, GB18030, GBK, UTF_16BE, UTF_16LE, UTF_8};

/// How many bytes at the start of a file are inspected for NUL (binary heuristic).
pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Upper bound of bytes fed to chardetng for legacy encoding detection.
pub const DETECT_SAMPLE_BYTES: usize = 64 * 1024;

/// Detected/declared text encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// GB18030 (superset of GBK; used for both GB18030 and GBK input).
    Gb18030,
    /// Canonical WHATWG encoding name guessed by chardetng (e.g. "windows-1252",
    /// "Big5", "Shift_JIS"). Round-trip checked before being accepted.
    Legacy(String),
    /// Lossless last resort: byte `b` maps to `char::from(b)` (U+0000..=U+00FF).
    ByteFallback,
}

impl TextEncoding {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    UnknownEncoding(String),
    Unencodable { encoding: String },
    ByteFallbackOutOfRange { code_point: u32 },
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::UnknownEncoding(e) => write!(f, "unknown encoding: {e}"),
            EncodeError::Unencodable { encoding } => {
                write!(f, "text contains a character that cannot be encoded as {encoding}")
            }
            EncodeError::ByteFallbackOutOfRange { code_point } => write!(
                f,
                "character U+{code_point:04X} cannot be represented in byte-preserving fallback encoding"
            ),
        }
    }
}

impl std::error::Error for EncodeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EolStyle {
    /// No line terminator at all.
    None,
    Lf,
    CrLf,
    Cr,
    Mixed,
}

/// EOL statistics and verification metadata for a decoded text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EolInfo {
    pub style: EolStyle,
    /// Whether the text ends with a line terminator.
    pub trailing_newline: bool,
    pub lf_count: u32,
    pub crlf_count: u32,
    pub cr_count: u32,
}

impl EolInfo {
    /// The terminator to use for newly inserted lines: the most frequent one,
    /// defaulting to `"\n"` when the file has none.
    pub fn dominant(&self) -> &'static str {
        if self.crlf_count >= self.lf_count && self.crlf_count >= self.cr_count && self.crlf_count > 0 {
            "\r\n"
        } else if self.lf_count >= self.cr_count && self.lf_count > 0 {
            "\n"
        } else if self.cr_count > 0 {
            "\r"
        } else {
            "\n"
        }
    }
}

/// Successfully decoded text plus everything needed to re-encode it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    /// Decoded text, with the original line terminators preserved verbatim.
    pub text: String,
    pub encoding: TextEncoding,
    pub had_bom: bool,
    pub eol: EolInfo,
    /// True when the encoding was guessed / fell back rather than being
    /// UTF-8, UTF-16 (BOM) or explicit. UI can show a badge.
    pub fallback_used: bool,
}

impl DecodedText {
    /// Re-encodes `self.text` with the same encoding and BOM.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        encode_text(&self.text, &self.encoding, self.had_bom)
    }

    /// Encodes replacement text (e.g. after applying hunks) using the same
    /// encoding and BOM settings. Callers must keep the original line
    /// terminators on untouched lines.
    pub fn encode_with_text(&self, text: &str) -> Result<Vec<u8>, EncodeError> {
        encode_text(text, &self.encoding, self.had_bom)
    }

    pub fn lines(&self) -> Vec<LineSlice<'_>> {
        split_lines(&self.text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeResult {
    Text(DecodedText),
    /// NUL byte found in the first 8 KiB (and not a BOM-marked UTF-16 file).
    Binary,
}

/// One line: content without terminator, its terminator, and the exact raw slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSlice<'a> {
    pub content: &'a str,
    /// `"\r\n"`, `"\n"`, `"\r"` or `""` (last line without a trailing newline).
    pub eol: &'a str,
    /// `content` followed by `eol`, exactly as it appeared in the input text.
    pub raw: &'a str,
}

/// Binary heuristic: a NUL byte within the first 8 KiB.
pub fn is_binary(bytes: &[u8]) -> bool {
    let n = bytes.len().min(BINARY_SNIFF_BYTES);
    bytes[..n].contains(&0)
}

/// Detects EOL style, counts terminators and checks for a trailing newline.
pub fn detect_eol(text: &str) -> EolInfo {
    let b = text.as_bytes();
    let mut crlf_count = 0u32;
    let mut lf_count = 0u32;
    let mut cr_count = 0u32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' => {
                if i + 1 < b.len() && b[i + 1] == b'\n' {
                    crlf_count += 1;
                    i += 2;
                } else {
                    cr_count += 1;
                    i += 1;
                }
            }
            b'\n' => {
                lf_count += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let non_zero = (crlf_count > 0) as u8 + (lf_count > 0) as u8 + (cr_count > 0) as u8;
    let style = if non_zero == 0 {
        EolStyle::None
    } else if non_zero > 1 {
        EolStyle::Mixed
    } else if crlf_count > 0 {
        EolStyle::CrLf
    } else if lf_count > 0 {
        EolStyle::Lf
    } else {
        EolStyle::Cr
    };
    let trailing_newline = matches!(b.last(), Some(b'\n' | b'\r'));
    EolInfo {
        style,
        trailing_newline,
        lf_count,
        crlf_count,
        cr_count,
    }
}

/// Splits text into lines on `\r\n`, `\n` or lone `\r`. A trailing terminator
/// does not create an extra empty line (`"a\n"` has one line). Empty text has
/// zero lines.
pub fn split_lines(text: &str) -> Vec<LineSlice<'_>> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(text.bytes().filter(|&c| c == b'\n').count() + 1);
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                out.push(LineSlice {
                    content: &text[start..i],
                    eol: "\n",
                    raw: &text[start..i + 1],
                });
                i += 1;
                start = i;
            }
            b'\r' => {
                if i + 1 < b.len() && b[i + 1] == b'\n' {
                    out.push(LineSlice {
                        content: &text[start..i],
                        eol: "\r\n",
                        raw: &text[start..i + 2],
                    });
                    i += 2;
                    start = i;
                } else {
                    out.push(LineSlice {
                        content: &text[start..i],
                        eol: "\r",
                        raw: &text[start..i + 1],
                    });
                    i += 1;
                    start = i;
                }
            }
            _ => i += 1,
        }
    }
    if start < b.len() {
        out.push(LineSlice {
            content: &text[start..],
            eol: "",
            raw: &text[start..],
        });
    }
    out
}

/// Decodes raw file bytes.
///
/// Order:
/// 1. BOM (UTF-8 / UTF-16LE / UTF-16BE) — checked before the NUL binary
///    heuristic because UTF-16 text legitimately contains NUL bytes.
/// 2. Binary heuristic (NUL in first 8 KiB).
/// 3. Strict UTF-8.
/// 4. chardetng guess (GBK/GB18030 mapped to GB18030) accepted only if strict
///    decode + re-encode reproduces the input bytes exactly.
/// 5. Strict GB18030 fallback (same round-trip check).
/// 6. Lossless byte-preserving fallback.
pub fn decode_bytes(bytes: &[u8]) -> DecodeResult {
    // UTF-32 BOMs are not text encodings supported here; keep them binary
    // (UTF-16 BOMs are checked first below because UTF-16 content has NULs).
    if bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) || bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        return DecodeResult::Binary;
    }
    // 1. BOM handling.
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let rest = &bytes[bom_len..];
        if encoding == UTF_8 {
            if let Ok(s) = std::str::from_utf8(rest) {
                return DecodeResult::Text(make_decoded(
                    s.to_owned(),
                    TextEncoding::Utf8,
                    true,
                    false,
                ));
            }
        } else if encoding == UTF_16LE || encoding == UTF_16BE {
            if let Some(s) = encoding.decode_without_bom_handling_and_without_replacement(rest) {
                let enc = if encoding == UTF_16LE {
                    TextEncoding::Utf16Le
                } else {
                    TextEncoding::Utf16Be
                };
                return DecodeResult::Text(make_decoded(s.into_owned(), enc, true, false));
            }
        }
        // BOM present but payload malformed: fall through to a lossless fallback
        // over the whole byte sequence (the BOM bytes are preserved by the
        // fallback encoding, and `had_bom` stays false because the dedicated
        // BOM encoding path did not validate).
    } else if is_binary(bytes) {
        return DecodeResult::Binary;
    }

    // 3. Strict UTF-8 (also covers pure ASCII).
    if let Ok(s) = std::str::from_utf8(bytes) {
        return DecodeResult::Text(make_decoded(
            s.to_owned(),
            TextEncoding::Utf8,
            false,
            false,
        ));
    }

    // 4. chardetng guess, round-trip checked.
    if let Some(guess) = chardetng_guess(bytes) {
        if guess != UTF_8 {
            let candidate = if guess == GBK || guess == GB18030 {
                GB18030
            } else {
                guess
            };
            if let Some(decoded) = try_strict_legacy(bytes, candidate) {
                return DecodeResult::Text(decoded);
            }
        }
    }

    // 5. GB18030 / GBK fallback, round-trip checked.
    if let Some(decoded) = try_strict_legacy(bytes, GB18030) {
        return DecodeResult::Text(decoded);
    }

    // 6. Lossless byte-preserving fallback.
    let text: String = bytes.iter().map(|&b| char::from(b)).collect();
    DecodeResult::Text(make_decoded(
        text,
        TextEncoding::ByteFallback,
        false,
        true,
    ))
}

fn chardetng_guess(bytes: &[u8]) -> Option<&'static Encoding> {
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    let sample = &bytes[..bytes.len().min(DETECT_SAMPLE_BYTES)];
    detector.feed(sample, true);
    Some(detector.guess(None, chardetng::Utf8Detection::Deny))
}

fn try_strict_legacy(bytes: &[u8], encoding: &'static Encoding) -> Option<DecodedText> {
    // Only accept encodings we can also encode (otherwise round-trip is impossible).
    if encoding == UTF_8 || encoding == UTF_16LE || encoding == UTF_16BE {
        return None;
    }
    if encoding.output_encoding() != encoding {
        return None;
    }
    let decoded = encoding.decode_without_bom_handling_and_without_replacement(bytes)?;
    let text = decoded.into_owned();
    // Verify byte-for-byte round-trip before accepting the guess.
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

fn make_decoded(text: String, encoding: TextEncoding, had_bom: bool, fallback_used: bool) -> DecodedText {
    let eol = detect_eol(&text);
    DecodedText {
        text,
        encoding,
        had_bom,
        eol,
        fallback_used,
    }
}

/// Encodes text with the given encoding and BOM setting.
/// Fails with [`EncodeError`] if any character cannot be represented.
pub fn encode_text(text: &str, encoding: &TextEncoding, had_bom: bool) -> Result<Vec<u8>, EncodeError> {
    match encoding {
        TextEncoding::Utf8 => {
            let mut out = Vec::with_capacity(text.len() + if had_bom { 3 } else { 0 });
            if had_bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(text.as_bytes());
            Ok(out)
        }
        TextEncoding::Utf16Le => Ok(encode_utf16(text, true, had_bom)),
        TextEncoding::Utf16Be => Ok(encode_utf16(text, false, had_bom)),
        TextEncoding::Gb18030 => encode_with_rs(text, GB18030, "GB18030/GBK"),
        TextEncoding::Legacy(name) => {
            let enc = Encoding::for_label(name.as_bytes())
                .ok_or_else(|| EncodeError::UnknownEncoding(name.clone()))?;
            encode_with_rs(text, enc, name)
        }
        TextEncoding::ByteFallback => {
            let mut out = Vec::with_capacity(text.len());
            for ch in text.chars() {
                let cp = ch as u32;
                if cp > 0xFF {
                    return Err(EncodeError::ByteFallbackOutOfRange { code_point: cp });
                }
                out.push(cp as u8);
            }
            Ok(out)
        }
    }
}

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

fn encode_with_rs(text: &str, enc: &'static Encoding, label: &str) -> Result<Vec<u8>, EncodeError> {
    let (bytes, used, had_errors) = enc.encode(text);
    if had_errors || used != enc {
        return Err(EncodeError::Unencodable {
            encoding: label.to_string(),
        });
    }
    Ok(bytes.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_ok(bytes: &[u8]) -> DecodedText {
        match decode_bytes(bytes) {
            DecodeResult::Text(t) => t,
            DecodeResult::Binary => panic!("unexpected binary classification"),
        }
    }

    #[test]
    fn eol_detection_covers_every_style() {
        let lf = detect_eol("a\nb\n");
        assert_eq!(lf.style, EolStyle::Lf);
        assert!(lf.trailing_newline);
        assert_eq!((lf.lf_count, lf.crlf_count, lf.cr_count), (2, 0, 0));

        let crlf = detect_eol("a\r\nb\r\n");
        assert_eq!(crlf.style, EolStyle::CrLf);
        assert!(crlf.trailing_newline);
        assert_eq!((crlf.lf_count, crlf.crlf_count, crlf.cr_count), (0, 2, 0));

        let cr = detect_eol("a\rb\r");
        assert_eq!(cr.style, EolStyle::Cr);
        assert!(cr.trailing_newline);
        assert_eq!((cr.lf_count, cr.crlf_count, cr.cr_count), (0, 0, 2));

        let mixed = detect_eol("a\r\nb\nc\r");
        assert_eq!(mixed.style, EolStyle::Mixed);
        assert!(mixed.trailing_newline);
        assert_eq!((mixed.lf_count, mixed.crlf_count, mixed.cr_count), (1, 1, 1));
        assert_eq!(mixed.dominant(), "\r\n");

        let none = detect_eol("single line");
        assert_eq!(none.style, EolStyle::None);
        assert!(!none.trailing_newline);
        assert_eq!(none.dominant(), "\n");
    }

    #[test]
    fn split_lines_and_raw_roundtrip() {
        for text in [
            "",
            "a",
            "a\n",
            "a\nb",
            "a\nb\n",
            "\n",
            "\n\n",
            "a\r\nb\r\n",
            "a\rb\r",
            "mixed\r\nlf\ncr\rend",
            "中文\r\nemoji 🚀\n",
        ] {
            let lines = split_lines(text);
            let rebuilt: String = lines.iter().map(|l| l.raw).collect();
            assert_eq!(rebuilt, text, "raw roundtrip for {text:?}");
            for l in &lines {
                assert_eq!(l.raw, format!("{}{}", l.content, l.eol));
                assert!(!l.content.contains('\n') && !l.content.contains('\r'));
            }
        }
        let l = split_lines("a\nb\n");
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].content, l[0].eol), ("a", "\n"));
        assert_eq!((l[1].content, l[1].eol), ("b", "\n"));
        let empty = split_lines("");
        assert!(empty.is_empty());
        let blank = split_lines("\n");
        assert_eq!(blank.len(), 1);
        assert_eq!((blank[0].content, blank[0].eol), ("", "\n"));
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
        assert_eq!(d.encoding, TextEncoding::Gb18030, "detected {:?}", d.encoding);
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
        assert_eq!(d.encoding, TextEncoding::Gb18030, "detected {:?}", d.encoding);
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
            assert!(d.fallback_used, "should be flagged as fallback for {bytes:?}");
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
        assert_eq!(decode_bytes(&[0xFF, 0xFE, 0x00, 0x00, b'a', 0, 0, 0]), DecodeResult::Binary);
        assert_eq!(decode_bytes(&[0x00, 0x00, 0xFE, 0xFF, 0, 0, 0, b'a']), DecodeResult::Binary);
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
        let mut lines: Vec<String> = d.lines().iter().map(|l| format!("{}{}", l.content, l.eol)).collect();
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
        let mut lines: Vec<String> = d.lines().iter().map(|l| format!("{}{}", l.content, l.eol)).collect();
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
        let gbk = TextEncoding::Gb18030;
        // Emoji is included in GB18030, so pick a PUA/unencodable-ish check via ByteFallback first.
        let fb = TextEncoding::ByteFallback;
        let err = encode_text("abc\u{4E2D}", &fb, false).unwrap_err();
        assert!(matches!(err, EncodeError::ByteFallbackOutOfRange { code_point: 0x4E2D }));
        assert_eq!(encode_text("abc\u{00FF}", &fb, false).unwrap(), b"abc\xFF");
        // Legacy single-byte encoding rejects CJK when encoding edited text.
        let w1252 = TextEncoding::Legacy("windows-1252".into());
        assert!(encode_text("中文", &w1252, false).is_err());
        let _ = gbk;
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
