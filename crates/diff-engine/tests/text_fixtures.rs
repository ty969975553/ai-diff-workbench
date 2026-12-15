//! 使用真实夹具文件验证解码元数据、按行访问、最长行字符数与逐字节往返编码。

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use rw_diff_engine::{EolStyle, LoadError, TextDocument, TextEncoding, decode_bytes, load_file};

const UTF8_LF_TEXT: &str = concat!(
    "// 用户服务：处理登录与权限校验\n",
    "pub fn greet(name: &str) -> String {\n",
    "    // 返回问候语：这一行特意写得很长，用来验证最长行按字符而不是字节计数\n",
    "    let prefix = \"你好，世界！\";\n",
    "    format!(\"{prefix}, {name} 🚀\")\n",
    "}\n"
);

const UTF8_BOM_CRLF_TEXT: &str = concat!(
    "// UTF-8 BOM 与 CRLF 测试\r\n",
    "fn main() {\r\n",
    "    println!(\"你好，Windows！\");\r\n",
    "}\r\n"
);

const UTF16LE_TEXT: &str = concat!(
    "// UTF-16LE 测试文件\n",
    "fn add(a: i32, b: i32) -> i32 {\n",
    "    a + b // 中文注释 🚀\n",
    "}\n"
);

const GBK_TEXT: &str = concat!(
    "中文测试：你好，世界！\n",
    "第二行：AI 代码审查工作台。\n",
    "第三行：保留原始编码与换行符。\n"
);

const MIXED_EOL_TEXT: &str = "第一行\r\n第二行\n第三行\r第四行\r\n第五行\n";

const NO_TRAILING_TEXT: &str = "line one 第一行\nline two 第二行\nlast line without newline";

/// 夹具目录：`crates/diff-engine/tests/fixtures`。
fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

/// 单个夹具文件的绝对路径。
fn fixture_path(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// 读取夹具的原始字节。
#[allow(clippy::expect_used)]
fn fixture_bytes(name: &str) -> Vec<u8> {
    fs::read(fixture_path(name)).expect("fixture file must exist")
}

#[test]
fn utf8_lf_fixture_decodes_indexes_and_roundtrips() {
    let raw = fixture_bytes("utf8_lf.txt");
    let path = fixture_path("utf8_lf.txt");
    let doc = load_file(&path).unwrap();
    assert_eq!(doc, TextDocument::from_bytes(&raw).unwrap());

    assert_eq!(doc.encoding(), &TextEncoding::Utf8);
    assert_eq!(doc.encoding().label(), "UTF-8");
    assert!(!doc.has_bom());
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::Lf);
    assert!(doc.eol().trailing_newline);
    assert_eq!(
        (doc.eol().lf_count, doc.eol().crlf_count, doc.eol().cr_count),
        (6, 0, 0)
    );

    assert_eq!(doc.line_count(), 6);
    assert_eq!(doc.line(0), Some("// 用户服务：处理登录与权限校验"));
    assert_eq!(doc.line(1), Some("pub fn greet(name: &str) -> String {"));
    assert_eq!(
        doc.line(2),
        Some("    // 返回问候语：这一行特意写得很长，用来验证最长行按字符而不是字节计数")
    );
    assert_eq!(doc.line(3), Some("    let prefix = \"你好，世界！\";"));
    assert_eq!(doc.line(4), Some("    format!(\"{prefix}, {name} 🚀\")"));
    assert_eq!(doc.line(5), Some("}"));
    assert_eq!(doc.line(6), None);

    for index in 0..doc.line_count() {
        assert_eq!(doc.line_eol(index), Some("\n"));
    }
    assert_eq!(doc.line_eol(6), None);

    // 最长行是第 3 行：40 个字符，UTF-8 字节数为 106。
    assert_eq!(doc.max_line_chars(), 40);
    assert_eq!(doc.line(2).unwrap().chars().count(), 40);
    assert_eq!(doc.line(2).unwrap().len(), 106);

    assert_eq!(doc.text(), UTF8_LF_TEXT);
    assert_eq!(doc.byte_len(), raw.len());
    assert_eq!(doc.byte_len(), doc.text().len());
    assert_eq!(doc.encode().unwrap(), raw);
}

#[test]
fn utf8_bom_crlf_fixture_keeps_bom_and_crlf() {
    let raw = fixture_bytes("utf8_bom_crlf.txt");
    assert_eq!(&raw[..3], &[0xEF, 0xBB, 0xBF]);
    let doc = load_file(&fixture_path("utf8_bom_crlf.txt")).unwrap();

    assert_eq!(doc.encoding(), &TextEncoding::Utf8);
    assert!(doc.has_bom());
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::CrLf);
    assert!(doc.eol().trailing_newline);
    assert_eq!(
        (doc.eol().lf_count, doc.eol().crlf_count, doc.eol().cr_count),
        (0, 4, 0)
    );

    assert_eq!(doc.line_count(), 4);
    assert_eq!(doc.line(0), Some("// UTF-8 BOM 与 CRLF 测试"));
    assert_eq!(doc.line(1), Some("fn main() {"));
    assert_eq!(doc.line(2), Some("    println!(\"你好，Windows！\");"));
    assert_eq!(doc.line(3), Some("}"));
    assert_eq!(doc.line_eol(0), Some("\r\n"));
    assert_eq!(doc.line_eol(3), Some("\r\n"));
    assert_eq!(doc.max_line_chars(), 28);

    // BOM 不进入文本，但重新编码时会补回。
    assert_eq!(doc.text(), UTF8_BOM_CRLF_TEXT);
    assert_eq!(doc.byte_len(), raw.len() - 3);
    assert_eq!(doc.byte_len(), 84);
    assert_eq!(doc.encode().unwrap(), raw);
}

#[test]
fn utf16le_bom_fixture_decodes_and_roundtrips() {
    let raw = fixture_bytes("utf16le_bom.txt");
    assert_eq!(&raw[..2], &[0xFF, 0xFE]);
    let doc = load_file(&fixture_path("utf16le_bom.txt")).unwrap();

    assert_eq!(doc.encoding(), &TextEncoding::Utf16Le);
    assert_eq!(doc.encoding().label(), "UTF-16LE");
    assert!(doc.has_bom());
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::Lf);
    assert!(doc.eol().trailing_newline);
    assert_eq!(
        (doc.eol().lf_count, doc.eol().crlf_count, doc.eol().cr_count),
        (4, 0, 0)
    );

    assert_eq!(doc.line_count(), 4);
    assert_eq!(doc.line(0), Some("// UTF-16LE 测试文件"));
    assert_eq!(doc.line(1), Some("fn add(a: i32, b: i32) -> i32 {"));
    assert_eq!(doc.line(2), Some("    a + b // 中文注释 🚀"));
    assert_eq!(doc.line(3), Some("}"));
    assert_eq!(doc.line_eol(0), Some("\n"));
    assert_eq!(doc.line_eol(3), Some("\n"));

    // emoji 🚀 在 UTF-16 中占 2 个代码单元，但在字符计数中算 1 个字符。
    assert_eq!(doc.max_line_chars(), 31);
    assert_eq!(doc.text(), UTF16LE_TEXT);
    assert_eq!(doc.byte_len(), 90);
    assert_eq!(doc.text().len(), 90);
    assert_eq!(doc.encode().unwrap(), raw);
}

#[test]
fn gbk_fixture_decodes_as_gb18030_with_lossless_reencode() {
    let raw = fixture_bytes("gbk_chinese.txt");
    let doc = load_file(&fixture_path("gbk_chinese.txt")).unwrap();

    assert_eq!(doc.encoding(), &TextEncoding::Gb18030);
    assert_eq!(doc.encoding().label(), "GB18030/GBK");
    assert!(doc.fallback_used());
    assert!(!doc.has_bom());
    assert_eq!(doc.eol().style, EolStyle::Lf);
    assert!(doc.eol().trailing_newline);

    assert_eq!(doc.line_count(), 3);
    assert_eq!(doc.line(0), Some("中文测试：你好，世界！"));
    assert_eq!(doc.line(1), Some("第二行：AI 代码审查工作台。"));
    assert_eq!(doc.line(2), Some("第三行：保留原始编码与换行符。"));
    assert_eq!(doc.line_eol(0), Some("\n"));
    assert_eq!(doc.line(3), None);
    assert_eq!(doc.max_line_chars(), 15);

    assert_eq!(doc.text(), GBK_TEXT);
    assert_eq!(doc.byte_len(), 120);
    // 重新编码必须还原 GBK 字节，而不是 UTF-8。
    let encoded = doc.encode().unwrap();
    assert_eq!(encoded, raw);
    assert_ne!(encoded, GBK_TEXT.as_bytes());
}

#[test]
fn mixed_eol_fixture_reports_style_counts_and_per_line_terminators() {
    let raw = fixture_bytes("mixed_eol.txt");
    let doc = load_file(&fixture_path("mixed_eol.txt")).unwrap();

    assert_eq!(doc.encoding(), &TextEncoding::Utf8);
    assert!(!doc.has_bom());
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::Mixed);
    assert!(doc.eol().trailing_newline);
    assert_eq!(
        (doc.eol().lf_count, doc.eol().crlf_count, doc.eol().cr_count),
        (2, 2, 1)
    );
    assert_eq!(doc.eol().dominant(), "\r\n");

    assert_eq!(doc.line_count(), 5);
    let expected = [
        ("第一行", "\r\n"),
        ("第二行", "\n"),
        ("第三行", "\r"),
        ("第四行", "\r\n"),
        ("第五行", "\n"),
    ];
    for (index, (content, eol)) in expected.iter().enumerate() {
        assert_eq!(doc.line(index), Some(*content));
        assert_eq!(doc.line_eol(index), Some(*eol));
    }
    assert_eq!(doc.line(5), None);
    assert_eq!(doc.max_line_chars(), 3);
    assert_eq!(doc.text(), MIXED_EOL_TEXT);
    assert_eq!(doc.byte_len(), 52);
    assert_eq!(doc.encode().unwrap(), raw);
}

#[test]
fn no_trailing_newline_fixture_has_empty_eol_on_last_line() {
    let raw = fixture_bytes("no_trailing_newline.txt");
    let doc = load_file(&fixture_path("no_trailing_newline.txt")).unwrap();

    assert_eq!(doc.encoding(), &TextEncoding::Utf8);
    assert!(!doc.has_bom());
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::Lf);
    assert!(!doc.eol().trailing_newline);
    assert_eq!(
        (doc.eol().lf_count, doc.eol().crlf_count, doc.eol().cr_count),
        (2, 0, 0)
    );

    assert_eq!(doc.line_count(), 3);
    assert_eq!(doc.line(0), Some("line one 第一行"));
    assert_eq!(doc.line(1), Some("line two 第二行"));
    assert_eq!(doc.line(2), Some("last line without newline"));
    assert_eq!(doc.line_eol(0), Some("\n"));
    assert_eq!(doc.line_eol(1), Some("\n"));
    assert_eq!(doc.line_eol(2), Some(""));
    assert_eq!(doc.max_line_chars(), 25);
    assert_eq!(doc.text(), NO_TRAILING_TEXT);
    assert_eq!(doc.byte_len(), raw.len());
    assert_eq!(doc.encode().unwrap(), raw);
}

#[test]
fn empty_fixture_has_zero_lines_and_roundtrips() {
    let raw = fixture_bytes("empty.txt");
    assert!(raw.is_empty());
    let doc = load_file(&fixture_path("empty.txt")).unwrap();

    assert_eq!(doc.encoding(), &TextEncoding::Utf8);
    assert!(!doc.has_bom());
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::None);
    assert!(!doc.eol().trailing_newline);
    assert_eq!(
        (doc.eol().lf_count, doc.eol().crlf_count, doc.eol().cr_count),
        (0, 0, 0)
    );
    assert_eq!(doc.line_count(), 0);
    assert_eq!(doc.line(0), None);
    assert_eq!(doc.line_eol(0), None);
    assert_eq!(doc.max_line_chars(), 0);
    assert_eq!(doc.byte_len(), 0);
    assert_eq!(doc.text(), "");
    assert_eq!(doc.encode().unwrap(), raw);
    assert_eq!(doc, TextDocument::from_text(""));
    assert_eq!(doc, TextDocument::from_bytes(&[]).unwrap());
}

#[test]
fn binary_fixture_is_rejected_and_reports_path() {
    let path = fixture_path("binary_nul.bin");
    let raw = fixture_bytes("binary_nul.bin");
    assert!(raw.contains(&0));
    assert!(matches!(
        decode_bytes(&raw),
        rw_diff_engine::DecodeResult::Binary
    ));

    match TextDocument::from_bytes(&raw) {
        Err(LoadError::Binary { path: err_path }) => assert!(err_path.is_none()),
        other => panic!("expected Binary error without path, got {other:?}"),
    }
    match load_file(&path) {
        Err(LoadError::Binary { path: err_path }) => {
            assert_eq!(err_path, Some(path));
        }
        other => panic!("expected Binary error with path, got {other:?}"),
    }
}

#[test]
fn load_file_reports_io_errors_for_missing_files_and_directories() {
    let missing = fixture_path("does_not_exist.txt");
    match load_file(&missing) {
        Err(LoadError::Io {
            path: err_path,
            source,
        }) => {
            assert_eq!(err_path, missing);
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("expected Io error for missing file, got {other:?}"),
    }
    match load_file(&fixtures_dir()) {
        Err(LoadError::Io { path: err_path, .. }) => assert_eq!(err_path, fixtures_dir()),
        other => panic!("expected Io error for directory, got {other:?}"),
    }
}

#[test]
fn generated_ten_thousand_line_document_indexes_all_lines() {
    const LINES: usize = 10_000;
    const LONG_LINE_INDEX: usize = 4_321;
    const LONG_LINE: &str = "超长行：中文注释";

    let mut long_line = String::new();
    for _ in 0..5 {
        long_line.push_str(LONG_LINE);
    }
    let expected_long_chars = LONG_LINE.chars().count() * 5;
    assert_eq!(expected_long_chars, 40);

    let mut text = String::with_capacity(LINES * 40);
    for index in 0..LINES {
        if index == LONG_LINE_INDEX {
            text.push_str(&long_line);
        } else {
            write!(text, "第 {index:05} 行 line content {}", index % 97).unwrap();
        }
        text.push('\n');
    }

    let doc = TextDocument::from_text(&text);
    assert_eq!(doc, TextDocument::from_bytes(text.as_bytes()).unwrap());
    assert_eq!(doc.encoding(), &TextEncoding::Utf8);
    assert!(!doc.fallback_used());
    assert_eq!(doc.eol().style, EolStyle::Lf);
    assert!(doc.eol().trailing_newline);
    assert_eq!(doc.eol().lf_count, LINES as u32);

    assert_eq!(doc.line_count(), LINES);
    assert_eq!(doc.line(0), Some("第 00000 行 line content 0"));
    assert_eq!(doc.line(7_000), Some("第 07000 行 line content 16"));
    assert_eq!(doc.line(9_999), Some("第 09999 行 line content 8"));
    assert_eq!(doc.line(LONG_LINE_INDEX), Some(long_line.as_str()));
    assert_eq!(doc.line(LINES), None);
    assert_eq!(doc.line_eol(LONG_LINE_INDEX), Some("\n"));
    assert_eq!(doc.line_eol(LINES - 1), Some("\n"));
    assert_eq!(doc.line_eol(LINES), None);

    let long = doc.line(LONG_LINE_INDEX).unwrap();
    assert_eq!(long.chars().count(), expected_long_chars);
    assert_eq!(long.len(), 120);
    assert_eq!(doc.max_line_chars(), expected_long_chars);
    assert_eq!(doc.text(), text);
    assert_eq!(doc.byte_len(), text.len());
    assert_eq!(doc.encode().unwrap(), text.as_bytes());
}
