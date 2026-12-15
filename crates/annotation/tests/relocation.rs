//! 锚点创建与重定位矩阵的必要测试（spec §5.5、ROADMAP Phase 4）。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rw_annotation::{
    AnnotationError, CONTEXT_RADIUS, FUZZY_SUGGESTION_THRESHOLD, LineRange, LineSource, Relocation,
    SELECTED_TEXT_MAX_CHARS, StaleReason, content_hash, context_hash, create_anchor,
    normalize_line, relocate, split_lines, text_similarity, try_create_anchor,
};
use rw_core::{AnchorSide, CodeAnchor, VersionId};

fn version() -> VersionId {
    VersionId::new()
}

fn anchor_at(lines: &[&str], start: u32, end: u32) -> CodeAnchor {
    create_anchor(
        lines,
        AnchorSide::Version,
        start,
        end,
        version(),
        "src/main.rs",
        "blob-1",
    )
}

fn assert_moved(result: &Relocation, start: u32, end: u32) {
    assert_eq!(
        result,
        &Relocation::Moved { start, end },
        "expected Moved({start}..={end}), got {result:?}"
    );
}

// ---------------------------------------------------------------------------
// create_anchor / 哈希与规范化
// ---------------------------------------------------------------------------

#[test]
fn create_anchor_fills_all_fields() {
    let lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 3;",
        "}",
    ];
    let anchor = anchor_at(&lines, 2, 3);
    assert_eq!(anchor.file, "src/main.rs");
    assert_eq!(anchor.side, AnchorSide::Version);
    assert_eq!(anchor.start_line, 2);
    assert_eq!(anchor.end_line, 3);
    assert_eq!(anchor.original_line, 2);
    assert_eq!(anchor.selected_text, "    let a = 1;\n    let b = 2;");
    assert_eq!(anchor.blob_hash, "blob-1");
    assert_eq!(anchor.content_hash, content_hash(&lines, 2, 3).unwrap());
    assert_eq!(anchor.context_hash, context_hash(&lines, 2, 3).unwrap());
    assert_eq!(anchor.content_hash.len(), 64);
    assert_eq!(anchor.context_hash.len(), 64);
    assert!(anchor.is_range_valid());
}

#[test]
fn crlf_and_lf_produce_identical_hashes_and_text() {
    let lf = ["fn main() {", "    let a = 1;   ", "}"];
    let crlf = ["fn main() {\r", "    let a = 1;  \r", "}\r"];
    let a = anchor_at(&lf, 2, 2);
    let b = anchor_at(&crlf, 2, 2);
    assert_eq!(a.content_hash, b.content_hash);
    assert_eq!(a.context_hash, b.context_hash);
    assert_eq!(a.selected_text, "    let a = 1;");
    assert_eq!(a.selected_text, b.selected_text);
    // 以 LF 视图重定位 CRLF 创建的锚点仍为 Exact。
    assert_eq!(relocate(&b, &lf), Relocation::Exact { start: 2, end: 2 });
    assert_eq!(relocate(&a, &crlf), Relocation::Exact { start: 2, end: 2 });
}

#[test]
fn normalize_line_strips_only_trailing_whitespace() {
    assert_eq!(normalize_line("  let x = 1;  \t\r\n"), "  let x = 1;");
    assert_eq!(normalize_line("    indented"), "    indented");
    assert_eq!(normalize_line(""), "");
}

#[test]
fn split_lines_handles_eol_variants() {
    assert!(split_lines("").is_empty());
    assert_eq!(split_lines("a\n"), vec!["a"]);
    assert_eq!(split_lines("a\r\nb\r\n"), vec!["a", "b"]);
    assert_eq!(split_lines("a\n\nb"), vec!["a", "", "b"]);
    assert_eq!(split_lines("\n"), vec![""]);
}

#[test]
fn context_hash_clamps_at_edges_and_excludes_selected_lines() {
    // 整文件选中时前后文均为空：与单行文件的空上下文相同。
    let whole = ["a", "b", "c", "d"];
    let single = ["x"];
    assert_eq!(
        context_hash(&whole, 1, 4).unwrap(),
        context_hash(&single, 1, 1).unwrap()
    );
    // 文件头部之后的第 4 行起不再影响首行上下文（K = 3）。
    let short = ["a", "b", "c", "d", "e"];
    let long = ["a", "b", "c", "d", "e", "f", "g"];
    assert_eq!(
        context_hash(&short, 1, 1).unwrap(),
        context_hash(&long, 1, 1).unwrap()
    );
    assert_eq!(CONTEXT_RADIUS, 3);
    // 上下文不含被选中行本身。
    let original = ["a", "b", "c", "d", "e"];
    let changed = ["a", "b", "X", "d", "e"];
    assert_eq!(
        context_hash(&original, 3, 3).unwrap(),
        context_hash(&changed, 3, 3).unwrap()
    );
    // 越界或空文件返回 None。
    assert!(context_hash(&short, 6, 6).is_none());
    assert!(content_hash(&short, 0, 1).is_none());
    assert!(content_hash::<[&str]>(&[], 1, 1).is_none());
}

#[test]
fn selected_text_is_truncated_on_char_boundary() {
    let long_line = "中".repeat(SELECTED_TEXT_MAX_CHARS + 500);
    let lines = [long_line.as_str()];
    let anchor = anchor_at(&lines, 1, 1);
    assert_eq!(
        anchor.selected_text.chars().count(),
        SELECTED_TEXT_MAX_CHARS
    );
    assert!(long_line.starts_with(&anchor.selected_text));
    // 哈希仍基于完整内容，不受 selected_text 截断影响。
    assert_eq!(anchor.content_hash, content_hash(&lines, 1, 1).unwrap());
}

#[test]
fn try_create_anchor_rejects_invalid_ranges() {
    let lines = ["a", "b", "c"];
    let err =
        try_create_anchor(&lines, AnchorSide::Original, 0, 1, version(), "f", "blob").unwrap_err();
    assert!(matches!(err, AnnotationError::InvalidRange { .. }));
    assert!(try_create_anchor(&lines, AnchorSide::Original, 3, 2, version(), "f", "b").is_err());
    assert!(try_create_anchor(&lines, AnchorSide::Original, 2, 4, version(), "f", "b").is_err());
    let empty: [&str; 0] = [];
    assert!(try_create_anchor(&empty, AnchorSide::Original, 1, 1, version(), "f", "b").is_err());
    let ok = try_create_anchor(&lines, AnchorSide::Original, 2, 3, version(), "f", "b").unwrap();
    assert_eq!(ok.original_line, 2);
    assert_eq!(ok.selected_text, "b\nc");
}

#[test]
fn create_anchor_clamps_out_of_range_and_empty_files() {
    let lines = ["a", "b", "c"];
    let clamped = anchor_at(&lines, 2, 99);
    assert_eq!((clamped.start_line, clamped.end_line), (2, 3));
    let reversed = anchor_at(&lines, 3, 1);
    assert_eq!((reversed.start_line, reversed.end_line), (3, 3));
    let zero = anchor_at(&lines, 0, 0);
    assert_eq!(
        (zero.start_line, zero.end_line, zero.original_line),
        (1, 1, 1)
    );

    let empty: [&str; 0] = [];
    let empty_anchor = anchor_at(&empty, 1, 1);
    assert_eq!((empty_anchor.start_line, empty_anchor.end_line), (1, 1));
    assert!(empty_anchor.selected_text.is_empty());
    assert_eq!(empty_anchor.content_hash, rw_annotation::sha256_hex(b""));
    assert_eq!(
        relocate(&empty_anchor, &empty),
        Relocation::Stale {
            reason: StaleReason::EmptyFile,
            suggestion: None,
        }
    );
}

// ---------------------------------------------------------------------------
// relocate 矩阵
// ---------------------------------------------------------------------------

#[test]
fn unchanged_file_is_exact() {
    let lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 3;",
        "}",
    ];
    let anchor = anchor_at(&lines, 3, 3);
    let result = relocate(&anchor, &lines);
    assert_eq!(result, Relocation::Exact { start: 3, end: 3 });
    assert!(result.is_exact());
    assert_eq!(result.range(), Some(LineRange::new(3, 3)));
    // 上下文变化但内容不变仍是 Exact。
    let mut context_changed = lines;
    context_changed[0] = "// new header";
    context_changed[4] = "// new footer";
    assert_eq!(
        relocate(&anchor, &context_changed),
        Relocation::Exact { start: 3, end: 3 }
    );
}

#[test]
fn lines_inserted_above_moves_anchor() {
    let lines = ["fn main() {", "    let a = 1;", "    let b = 2;", "}"];
    let anchor = anchor_at(&lines, 3, 3);
    let new_lines = [
        "// license",
        "// header",
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "}",
    ];
    assert_moved(&relocate(&anchor, &new_lines), 5, 5);
}

#[test]
fn lines_deleted_above_moves_anchor() {
    let lines = ["// one", "// two", "fn main() {", "    let a = 1;", "}"];
    let anchor = anchor_at(&lines, 4, 4);
    let new_lines = ["fn main() {", "    let a = 1;", "}"];
    assert_moved(&relocate(&anchor, &new_lines), 2, 2);
}

#[test]
fn moved_block_is_relocated() {
    let lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 3;",
        "}",
    ];
    let anchor = anchor_at(&lines, 3, 4);
    let new_lines = [
        "// comment",
        "// comment 2",
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 3;",
        "}",
    ];
    assert_moved(&relocate(&anchor, &new_lines), 5, 6);
}

#[test]
fn duplicate_blocks_are_disambiguated_by_context() {
    let original = [
        "fn a() {",
        "    let x = 1;",
        "    let y = 2;",
        "    let dup = 1;",
        "    let z = 3;",
        "    let w = 4;",
        "    return (x, y, dup, z, w);",
        "}",
    ];
    let anchor = anchor_at(&original, 4, 4);
    let new_lines = [
        "// header 1",
        "// header 2",
        "fn a() {",
        "    let x = 1;",
        "    let y = 2;",
        "    let dup = 1;",
        "    let z = 3;",
        "    let w = 4;",
        "    return (x, y, dup, z, w);",
        "}",
        "fn b() {",
        "    let p = 9;",
        "    let q = 8;",
        "    let dup = 1;",
        "    let r = 7;",
        "    let s = 6;",
        "    return (p, q, dup, r, s);",
        "}",
    ];
    assert_moved(&relocate(&anchor, &new_lines), 6, 6);
}

#[test]
fn duplicate_blocks_with_identical_context_are_ambiguous() {
    let original = [
        "header1",
        "fn a() {",
        "    let x = 1;",
        "    let y = 2;",
        "    let dup = 1;",
        "    let z = 3;",
        "    let w = 4;",
        "}",
        "footer",
    ];
    let anchor = anchor_at(&original, 5, 5);
    let new_lines = [
        "prefix",
        "intro",
        "fn a() {",
        "    let x = 1;",
        "    let y = 2;",
        "    let dup = 1;",
        "    let z = 3;",
        "    let w = 4;",
        "}",
        "gap",
        "fn a() {",
        "    let x = 1;",
        "    let y = 2;",
        "    let dup = 1;",
        "    let z = 3;",
        "    let w = 4;",
        "}",
    ];
    let result = relocate(&anchor, &new_lines);
    assert_eq!(
        result,
        Relocation::Ambiguous {
            candidates: vec![LineRange::new(6, 6), LineRange::new(14, 14)],
        }
    );
    assert!(result.is_ambiguous());
    assert!(result.range().is_none());
    assert_eq!(result.candidates().len(), 2);
}

#[test]
fn duplicate_blocks_without_matching_context_are_ambiguous_not_guessed() {
    let original = [
        "fn a() {",
        "    let x = 1;",
        "    let dup = 1;",
        "    let y = 2;",
        "}",
    ];
    let anchor = anchor_at(&original, 3, 3);
    let new_lines = [
        "header",
        "fn b() {",
        "    let p = 1;",
        "    let dup = 1;",
        "    let q = 2;",
        "}",
        "fn c() {",
        "    let r = 1;",
        "    let dup = 1;",
        "    let s = 2;",
        "}",
    ];
    let result = relocate(&anchor, &new_lines);
    assert_eq!(
        result,
        Relocation::Ambiguous {
            candidates: vec![LineRange::new(4, 4), LineRange::new(9, 9)],
        }
    );
}

#[test]
fn rewritten_code_is_stale_with_suggestion() {
    let lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let value = compute_sync(request);",
        "    let c = 3;",
        "    let d = 4;",
        "}",
    ];
    let anchor = anchor_at(&lines, 4, 4);
    let new_lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let value = compute_async(request);",
        "    let c = 3;",
        "    let d = 4;",
        "}",
    ];
    let result = relocate(&anchor, &new_lines);
    let suggestion = match &result {
        Relocation::Stale { reason, suggestion } => {
            assert_eq!(*reason, StaleReason::ContentNotFound);
            suggestion.expect("rewritten line should yield a fuzzy suggestion")
        }
        other => panic!("expected Stale, got {other:?}"),
    };
    assert_eq!((suggestion.start_line, suggestion.end_line), (4, 4));
    assert!(suggestion.similarity >= FUZZY_SUGGESTION_THRESHOLD);
    assert!(suggestion.similarity <= 1.0);
    assert_eq!(result.suggestion(), Some(&suggestion));
    assert!(result.is_stale());
    assert!(result.range().is_none());
}

#[test]
fn deleted_code_is_stale_without_suggestion() {
    let lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let value = compute_sync(request);",
        "    let c = 3;",
        "}",
    ];
    let anchor = anchor_at(&lines, 4, 4);
    let new_lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 3;",
        "}",
    ];
    assert_eq!(
        relocate(&anchor, &new_lines),
        Relocation::Stale {
            reason: StaleReason::ContentNotFound,
            suggestion: None,
        }
    );
}

#[test]
fn emptied_file_is_stale() {
    let lines = ["fn main() {", "    let a = 1;", "}"];
    let anchor = anchor_at(&lines, 2, 2);
    let empty: [&str; 0] = [];
    assert_eq!(
        relocate(&anchor, &empty),
        Relocation::Stale {
            reason: StaleReason::EmptyFile,
            suggestion: None,
        }
    );
}

#[test]
fn anchor_at_first_and_last_line() {
    let lines = ["first", "second", "third", "fourth"];
    let first = anchor_at(&lines, 1, 1);
    let last = anchor_at(&lines, 4, 4);
    assert_eq!(
        relocate(&first, &lines),
        Relocation::Exact { start: 1, end: 1 }
    );
    assert_eq!(
        relocate(&last, &lines),
        Relocation::Exact { start: 4, end: 4 }
    );

    let shifted = ["// new", "first", "second", "third", "fourth", "// tail"];
    assert_moved(&relocate(&first, &shifted), 2, 2);
    assert_moved(&relocate(&last, &shifted), 5, 5);

    let shorter = ["first", "second", "third"];
    assert_eq!(
        relocate(&last, &shorter),
        Relocation::Stale {
            reason: StaleReason::ContentNotFound,
            suggestion: None,
        }
    );
}

#[test]
fn cjk_content_is_supported() {
    let lines = [
        "// 中文注释",
        "fn 计算() {",
        "    let 结果 = 1;",
        "    println!(\"结果：{}\", 结果);",
        "}",
    ];
    let anchor = anchor_at(&lines, 3, 3);
    assert_eq!(anchor.selected_text, "    let 结果 = 1;");
    let shifted = [
        "// 新增说明",
        "// 中文注释",
        "fn 计算() {",
        "    let 结果 = 1;",
        "    println!(\"结果：{}\", 结果);",
        "}",
    ];
    assert_moved(&relocate(&anchor, &shifted), 4, 4);

    let rewritten = [
        "// 中文注释",
        "fn 计算() {",
        "    let 结果 = 2;",
        "    println!(\"结果：{}\", 结果);",
        "}",
    ];
    let result = relocate(&anchor, &rewritten);
    let suggestion = result
        .suggestion()
        .expect("CJK rewrite should yield suggestion");
    assert_eq!((suggestion.start_line, suggestion.end_line), (3, 3));
    assert!(suggestion.similarity >= FUZZY_SUGGESTION_THRESHOLD);
}

#[test]
fn multi_line_anchor_requires_full_window_match() {
    let lines = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 3;",
        "}",
    ];
    let anchor = anchor_at(&lines, 2, 4);
    assert_eq!(
        relocate(&anchor, &lines),
        Relocation::Exact { start: 2, end: 4 }
    );

    // 区间内任一行被改写 -> 不做部分绑定，Stale。
    let partial = [
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    let c = 4;",
        "}",
    ];
    let result = relocate(&anchor, &partial);
    assert!(result.is_stale());
    assert!(matches!(
        result,
        Relocation::Stale {
            reason: StaleReason::ContentNotFound,
            ..
        }
    ));

    // 文件缩短到不足锚点行数 -> Stale 且无建议。
    let shortened = ["fn main() {", "    let a = 1;"];
    assert_eq!(
        relocate(&anchor, &shortened),
        Relocation::Stale {
            reason: StaleReason::ContentNotFound,
            suggestion: None,
        }
    );
}

#[test]
fn invalid_anchor_range_is_stale_invalid_anchor() {
    let lines = ["a", "b"];
    let mut anchor = anchor_at(&lines, 1, 1);
    anchor.start_line = 2;
    anchor.end_line = 1;
    assert!(!anchor.is_range_valid());
    assert_eq!(
        relocate(&anchor, &lines),
        Relocation::Stale {
            reason: StaleReason::InvalidAnchor,
            suggestion: None,
        }
    );
}

#[test]
fn text_similarity_is_bounded_and_directional_independent() {
    assert_eq!(text_similarity("abc", "abc"), 1.0);
    assert_eq!(text_similarity("", "abc"), 0.0);
    assert_eq!(text_similarity("abc", "xyz"), 0.0);
    let forward = text_similarity(
        "let value = compute_sync(req);",
        "let value = compute_async(req);",
    );
    let backward = text_similarity(
        "let value = compute_async(req);",
        "let value = compute_sync(req);",
    );
    assert!((forward - backward).abs() < f64::EPSILON);
    assert!(forward > 0.6);
}

// ---------------------------------------------------------------------------
// 自定义 LineSource
// ---------------------------------------------------------------------------

struct ReversedSource(Vec<&'static str>);

impl LineSource for ReversedSource {
    fn line_count(&self) -> usize {
        self.0.len()
    }

    fn line(&self, index: usize) -> Option<&str> {
        self.0
            .get(self.0.len().checked_sub(1)?.checked_sub(index)?)
            .copied()
    }
}

#[test]
fn slice_reference_line_source_is_accepted() {
    let lines: &[&str] = &["alpha", "beta", "gamma"];
    let anchor = create_anchor(&lines, AnchorSide::Version, 2, 2, version(), "f", "b");
    assert_eq!(anchor.selected_text, "beta");
    assert_eq!(
        relocate(&anchor, &lines),
        Relocation::Exact { start: 2, end: 2 }
    );
}

#[test]
fn custom_line_source_is_accepted() {
    let source = ReversedSource(vec!["a", "b", "c"]);
    let anchor = create_anchor(&source, AnchorSide::Original, 1, 1, version(), "f", "b");
    assert_eq!(anchor.selected_text, "c");
    assert_eq!(
        relocate(&anchor, &source),
        Relocation::Exact { start: 1, end: 1 }
    );
}
