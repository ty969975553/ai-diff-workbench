//! Line diff built on gitoxide's `gix-imara-diff` 0.3.4 (a maintained,
//! git-aligned fork of `imara-diff` 0.2.0; identical API for everything used
//! here, so switching to upstream is a one-line `use` change).
//!
//! The engine never exposes imara types: it interns normalized line keys,
//! runs Histogram or Myers, applies imara's post-processing (with the
//! indentation slider heuristic), expands changes with context, pairs changed
//! lines for the side-by-side view, computes inline highlights and assigns
//! stable hunk IDs.

use std::cmp::min;
use std::collections::HashMap;
use std::ops::Range;

use gix_imara_diff::{Algorithm as ImaraAlgorithm, Diff, IndentHeuristic, IndentLevel, NoSliderHeuristic, Token};

use crate::align::build_alignment_and_highlights;
use crate::hunk_id::assign_hunk_ids;
use crate::model::{
    DiffAlgorithm, DiffFile, DiffHunk, DiffLine, DiffLineKind, DiffOptions, FileStatus,
};
use crate::text::{decode_bytes, split_lines, DecodeResult, LineSlice};
use std::borrow::Cow;

/// Computes a diff for two already-decoded texts (defaults to `FileStatus::Modified`).
pub fn diff_text(path: &str, old_text: &str, new_text: &str, options: &DiffOptions) -> DiffFile {
    diff_text_with_status(path, None, FileStatus::Modified, old_text, new_text, options)
}

/// Computes a diff for two decoded texts with explicit path/status metadata.
pub fn diff_text_with_status(
    path: &str,
    old_path: Option<&str>,
    status: FileStatus,
    old_text: &str,
    new_text: &str,
    options: &DiffOptions,
) -> DiffFile {
    let mut hunks = compute_hunks(old_text, new_text, options);
    assign_hunk_ids(path, &mut hunks);
    DiffFile {
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
        status,
        hunks,
    }
}

/// Decodes both sides (UTF-8 / UTF-16 BOM / GB18030 / lossless fallback) and
/// diffs them. If either side is classified binary, returns `FileStatus::Binary`
/// with no hunks. Callers that need the decoded metadata for Apply should
/// decode first and use [`diff_text_with_status`].
pub fn diff_bytes(path: &str, old_bytes: &[u8], new_bytes: &[u8], options: &DiffOptions) -> DiffFile {
    let old = decode_bytes(old_bytes);
    let new = decode_bytes(new_bytes);
    match (old, new) {
        (DecodeResult::Text(old), DecodeResult::Text(new)) => diff_text(path, &old.text, &new.text, options),
        _ => DiffFile {
            path: path.to_string(),
            old_path: None,
            status: FileStatus::Binary,
            hunks: Vec::new(),
        },
    }
}

pub(crate) fn compute_hunks(old_text: &str, new_text: &str, options: &DiffOptions) -> Vec<DiffHunk> {
    compute_hunks_inner(old_text, new_text, options)
}

fn compute_hunks_inner<'a>(old_text: &'a str, new_text: &'a str, options: &DiffOptions) -> Vec<DiffHunk> {
    let old_lines = split_lines(old_text);
    let new_lines = split_lines(new_text);
    let (before_tokens, after_tokens, token_indents) = intern_lines(&old_lines, &new_lines, options);
    let num_tokens = token_indents.len() as u32;

    let algorithm = match options.algorithm {
        DiffAlgorithm::Histogram => ImaraAlgorithm::Histogram,
        DiffAlgorithm::Myers => ImaraAlgorithm::Myers,
    };
    let mut diff = Diff::default();
    diff.compute_with(algorithm, &before_tokens, &after_tokens, num_tokens);
    if options.indent_heuristic {
        let heuristic = IndentHeuristic::new(|token: Token| token_indents[token.0 as usize]);
        diff.postprocess_with(&before_tokens, &after_tokens, heuristic);
    } else {
        diff.postprocess_with(&before_tokens, &after_tokens, NoSliderHeuristic);
    }

    let changes: Vec<(Range<u32>, Range<u32>)> = diff.hunks().map(|h| (h.before, h.after)).collect();
    if changes.is_empty() {
        return Vec::new();
    }

    let old_len = old_lines.len() as u32;
    let new_len = new_lines.len() as u32;
    let context = options.context_lines;

    // Group changes whose expanded context ranges touch or overlap. Two changes
    // are merged when the number of unchanged lines between them is <= 2*context.
    let mut groups: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut idx = 0usize;
    while idx < changes.len() {
        let old_begin = changes[idx].0.start;
        let mut old_end = changes[idx].0.end;
        let new_begin = changes[idx].1.start;
        let mut new_end = changes[idx].1.end;
        let mut next = idx + 1;
        while next < changes.len() {
            let gap = changes[next].0.start.saturating_sub(changes[next - 1].0.end);
            if gap <= context.saturating_mul(2) {
                old_end = changes[next].0.end;
                new_end = changes[next].1.end;
                next += 1;
            } else {
                break;
            }
        }
        let expanded_old_start = old_begin.saturating_sub(context);
        let expanded_old_end = min(old_end.saturating_add(context), old_len);
        let expanded_new_start = new_begin.saturating_sub(context);
        let expanded_new_end = min(new_end.saturating_add(context), new_len);
        groups.push((
            expanded_old_start,
            expanded_old_end,
            expanded_new_start,
            expanded_new_end,
        ));
        idx = next;
    }

    let mut hunks = Vec::with_capacity(groups.len());
    for (old_start_idx, old_end_idx, new_start_idx, new_end_idx) in groups {
        let mut lines: Vec<DiffLine> =
            Vec::with_capacity(((old_end_idx - old_start_idx) + (new_end_idx - new_start_idx)) as usize);
        let mut oi = old_start_idx;
        let mut ni = new_start_idx;
        while oi < old_end_idx || ni < new_end_idx {
            if oi < old_end_idx && diff.is_removed(oi) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Deleted,
                    old_line: Some(oi + 1),
                    new_line: None,
                    content: old_lines[oi as usize].content.to_string(),
                    highlights: Vec::new(),
                });
                oi += 1;
            } else if ni < new_end_idx && diff.is_added(ni) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(ni + 1),
                    content: new_lines[ni as usize].content.to_string(),
                    highlights: Vec::new(),
                });
                ni += 1;
            } else {
                debug_assert!(
                    oi < old_end_idx && ni < new_end_idx,
                    "unaligned context: oi={oi} old_end={old_end_idx} ni={ni} new_end={new_end_idx}"
                );
                lines.push(DiffLine {
                    kind: DiffLineKind::Context,
                    old_line: Some(oi + 1),
                    new_line: Some(ni + 1),
                    content: old_lines[oi as usize].content.to_string(),
                    highlights: Vec::new(),
                });
                oi += 1;
                ni += 1;
            }
        }

        let alignment = build_alignment_and_highlights(&mut lines, options);
        let old_count = old_end_idx - old_start_idx;
        let new_count = new_end_idx - new_start_idx;
        // git unified-diff convention: 1-based start, or the line *before* an
        // empty range (0 at start of file).
        let old_start = if old_count == 0 { old_start_idx } else { old_start_idx + 1 };
        let new_start = if new_count == 0 { new_start_idx } else { new_start_idx + 1 };
        let hunk = DiffHunk {
            id: String::new(),
            old_start,
            old_count,
            new_start,
            new_count,
            lines,
            alignment,
        };
        hunks.push(hunk);
    }
    hunks
}

/// Builds interned token streams for both sides in one shared interner.
/// Token ids are also indexed by `token_indents` for imara's indent heuristic.
fn intern_lines<'a>(
    old_lines: &[LineSlice<'a>],
    new_lines: &[LineSlice<'a>],
    options: &DiffOptions,
) -> (Vec<Token>, Vec<Token>, Vec<IndentLevel>) {
    let capacity = old_lines.len() + new_lines.len();
    let mut map: HashMap<Cow<'a, str>, Token> = HashMap::with_capacity(capacity);
    let mut token_indents: Vec<IndentLevel> = Vec::with_capacity(capacity);
    let mut before = Vec::with_capacity(old_lines.len());
    let mut after = Vec::with_capacity(new_lines.len());

    let mut intern = |key: Cow<'a, str>, indent: IndentLevel| -> Token {
        if let Some(&token) = map.get(&key) {
            token
        } else {
            let token = Token(token_indents.len() as u32);
            token_indents.push(indent);
            map.insert(key, token);
            token
        }
    };

    for line in old_lines {
        let key = compare_key(line, options);
        let indent = IndentLevel::for_line(line.content.chars(), 8);
        before.push(intern(key, indent));
    }
    for line in new_lines {
        let key = compare_key(line, options);
        let indent = IndentLevel::for_line(line.content.chars(), 8);
        after.push(intern(key, indent));
    }
    (before, after, token_indents)
}

fn compare_key<'a>(line: &LineSlice<'a>, options: &DiffOptions) -> Cow<'a, str> {
    if options.ignore_whitespace {
        // git -w: ignore all whitespace (including CR/LF and a missing final newline).
        let mut out = String::with_capacity(line.raw.len());
        for ch in line.raw.chars() {
            if !is_git_space(ch) {
                out.push(ch);
            }
        }
        Cow::Owned(out)
    } else if options.ignore_eol {
        // Ignore the line terminator entirely: CRLF == LF == CR == no terminator
        // (matches `git diff --ignore-cr-at-eol`, which also treats a missing
        // final newline as equal).
        Cow::Borrowed(line.content)
    } else {
        // Exact comparison uses the raw line including its terminator, which
        // matches git: CRLF vs LF differs, and a missing final newline differs.
        Cow::Borrowed(line.raw)
    }
}

fn is_git_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DiffLineKind, InlineMode, PairingHeuristic, RowAlignment, SideBySideRowKind};

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn headers(file: &DiffFile) -> Vec<String> {
        file.hunks.iter().map(|h| h.header()).collect()
    }

    #[test]
    fn identical_files_have_no_hunks() {
        let a = "a\nb\nc\n";
        let file = diff_text("f.txt", a, a, &DiffOptions::default());
        assert!(file.hunks.is_empty());
        assert_eq!(file.status, FileStatus::Modified);
    }

    #[test]
    fn single_line_modification_with_context() {
        let old = lines(12);
        let mut new_lines: Vec<String> = (1..=12).map(|i| format!("line {i}\n")).collect();
        new_lines[4] = "CHANGED\n".into();
        let new: String = new_lines.concat();
        let file = diff_text("f.txt", &old, &new, &DiffOptions::default());
        assert_eq!(headers(&file), vec!["@@ -2,7 +2,7 @@"]);
        let hunk = &file.hunks[0];
        assert_eq!((hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count), (2, 7, 2, 7));
        assert_eq!(hunk.lines.len(), 8);
        assert_eq!(hunk.lines[0].kind, DiffLineKind::Context);
        assert_eq!(hunk.lines[0].old_line, Some(2));
        assert_eq!(hunk.lines[0].new_line, Some(2));
        assert_eq!(hunk.lines[3].kind, DiffLineKind::Deleted);
        assert_eq!(hunk.lines[3].content, "line 5");
        assert_eq!(hunk.lines[3].old_line, Some(5));
        assert_eq!(hunk.lines[3].new_line, None);
        assert_eq!(hunk.lines[4].kind, DiffLineKind::Added);
        assert_eq!(hunk.lines[4].content, "CHANGED");
        assert_eq!(hunk.lines[4].old_line, None);
        assert_eq!(hunk.lines[4].new_line, Some(5));
        assert_eq!(hunk.lines[7].old_line, Some(8));
    }

    #[test]
    fn context_zero_headers_match_git_convention() {
        let mut options = DiffOptions::default();
        options.context_lines = 0;
        let file = diff_text("f.txt", "a\nb\nc\n", "a\nc\n", &options);
        assert_eq!(headers(&file), vec!["@@ -2 +1,0 @@"]);
        let ins = diff_text("f.txt", "a\nb\nc\n", "a\nb\nX\nc\n", &options);
        assert_eq!(headers(&ins), vec!["@@ -2,0 +3 @@"]);
        let empty_to_one = diff_text("f.txt", "", "x\n", &options);
        assert_eq!(headers(&empty_to_one), vec!["@@ -0,0 +1 @@"]);
        let all_deleted = diff_text("f.txt", "a\nb\nc\n", "", &options);
        assert_eq!(headers(&all_deleted), vec!["@@ -1,3 +0,0 @@"]);
        let first_deleted = diff_text("f.txt", "a\nb\nc\n", "b\nc\n", &options);
        assert_eq!(headers(&first_deleted), vec!["@@ -1 +0,0 @@"]);
        let add_end = diff_text("f.txt", "a\nb\n", "a\nb\nc\n", &options);
        assert_eq!(headers(&add_end), vec!["@@ -2,0 +3 @@"]);
    }

    #[test]
    fn hunks_merge_when_gap_is_at_most_twice_context() {
        // Changes at 1-based lines 5 and 12 -> 6 unchanged lines between them.
        let a: Vec<String> = (1..=19).map(|i| format!("L{i}\n")).collect();
        let mut b = a.clone();
        b[4] = "CHG1\n".into();
        b[11] = "CHG2\n".into();
        let a = a.concat();
        let b = b.concat();

        let mut opts = DiffOptions::default();
        opts.context_lines = 3;
        let merged = diff_text("f.txt", &a, &b, &opts);
        assert_eq!(merged.hunks.len(), 1);
        assert_eq!(headers(&merged), vec!["@@ -2,14 +2,14 @@"]);

        // With context 2 the 6-line gap is > 2*2, so two hunks remain.
        opts.context_lines = 2;
        let split = diff_text("f.txt", &a, &b, &opts);
        assert_eq!(split.hunks.len(), 2);
        assert_eq!(headers(&split), vec!["@@ -3,5 +3,5 @@", "@@ -10,5 +10,5 @@"]);
    }

    #[test]
    fn missing_trailing_newline_is_a_change() {
        let file = diff_text("f.txt", "a\nb\n", "a\nb", &DiffOptions::default());
        assert_eq!(file.hunks.len(), 1);
        let hunk = &file.hunks[0];
        assert_eq!((hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count), (1, 2, 1, 2));
        let changed: Vec<_> = hunk
            .lines
            .iter()
            .filter(|l| l.kind != DiffLineKind::Context)
            .map(|l| (l.kind, l.content.as_str()))
            .collect();
        assert_eq!(
            changed,
            vec![
                (DiffLineKind::Deleted, "b"),
                (DiffLineKind::Added, "b"),
            ]
        );
    }

    #[test]
    fn crlf_vs_lf_is_a_change_unless_ignore_eol() {
        let old = "line one\nline two\nline three\n";
        let new = "line one\r\nline two\r\nline three\r\n";

        let strict = diff_text("f.txt", old, new, &DiffOptions::default());
        assert_eq!(strict.hunks.len(), 1);
        assert_eq!(strict.hunks[0].lines.len(), 6);
        assert!(strict.hunks[0].lines.iter().all(|l| l.kind != DiffLineKind::Context));
        // Display content has no terminator; inline highlight stays empty
        // because the visible text is identical.
        assert!(strict.hunks[0].lines.iter().all(|l| l.content.starts_with("line ")));
        assert!(strict.hunks[0].lines.iter().all(|l| l.highlights.is_empty()));

        let mut opts = DiffOptions::default();
        opts.ignore_eol = true;
        let ignored = diff_text("f.txt", old, new, &opts);
        assert!(ignored.hunks.is_empty());

        // A missing trailing newline is also ignored under ignore_eol
        // (matches git --ignore-cr-at-eol on LF/CRLF files).
        let missing = diff_text("f.txt", "a\nb\n", "a\nb", &opts);
        assert!(missing.hunks.is_empty());
    }

    #[test]
    fn ignore_whitespace_compares_normalized_but_displays_original() {
        let old = "let x = 1;  \nlet y = 2;\nfn f() {\n";
        let new = "let x = 1;\nlet  y = 2;\nfn g() {\n";

        let strict = diff_text("f.rs", old, new, &DiffOptions::default());
        assert!(!strict.hunks.is_empty());

        let mut opts = DiffOptions::default();
        opts.ignore_whitespace = true;
        let ignored = diff_text("f.rs", old, new, &opts);
        assert_eq!(ignored.hunks.len(), 1);
        let hunk = &ignored.hunks[0];
        let deleted: Vec<_> = hunk.lines.iter().filter(|l| l.kind == DiffLineKind::Deleted).collect();
        let added: Vec<_> = hunk.lines.iter().filter(|l| l.kind == DiffLineKind::Added).collect();
        assert_eq!(deleted.len(), 1);
        assert_eq!(added.len(), 1);
        assert_eq!(deleted[0].content, "fn f() {");
        assert_eq!(added[0].content, "fn g() {");
        // The whitespace-different lines became context and keep original text.
        assert!(hunk
            .lines
            .iter()
            .any(|l| l.kind == DiffLineKind::Context && l.content == "let x = 1;  "));

        // git -w also ignores the missing final newline.
        let w_newline = diff_text("f.txt", "a\nb\n", "a\nb", &opts);
        assert!(w_newline.hunks.is_empty());
    }

    #[test]
    fn side_by_side_alignment_and_unified_rows_end_to_end() {
        let old = "fn head() {}\n\nfn body() {\n    let total = 0;\n    let count = 0;\n    for item in items {\n        total += item.value;\n        count += 1;\n    }\n}\n";
        let new = "fn head() {}\n\nfn body() {\n    // compute totals\n    let total = seed;\n    let count = 1;\n    for entry in items {\n        total += entry.amount;\n        count += 1;\n    }\n}\n";
        let mut opts = DiffOptions::default();
        opts.pairing = PairingHeuristic::Similarity { min_similarity: 0.4 };
        opts.inline = crate::model::InlineOptions {
            enabled: true,
            mode: InlineMode::Word,
            min_similarity: 0.4,
        };
        let file = diff_text("src/body.rs", old, new, &opts);
        assert_eq!(file.hunks.len(), 1);
        let hunk = &file.hunks[0];
        let sbs = hunk.side_by_side_rows();
        assert!(!sbs.is_empty());
        // Context rows around the block
        assert_eq!(sbs[0].kind, SideBySideRowKind::Context);
        assert_eq!(sbs[0].old_line, Some(1));
        assert_eq!(sbs[0].new_line, Some(1));
        assert_eq!(sbs[0].left.unwrap().line_index, sbs[0].right.unwrap().line_index);
        // Every modified row has both sides and its content is accessible.
        for row in &sbs {
            match row.kind {
                SideBySideRowKind::Modified => {
                    assert!(row.left.is_some() && row.right.is_some());
                    assert_eq!(row.old_line, row.left.map(|c| c.line_no));
                    assert_eq!(row.new_line, row.right.map(|c| c.line_no));
                }
                SideBySideRowKind::Deleted => assert!(row.left.is_some() && row.right.is_none()),
                SideBySideRowKind::Added => assert!(row.left.is_none() && row.right.is_some()),
                SideBySideRowKind::Context => assert!(row.left.is_some() && row.right.is_some()),
            }
        }
        let unified = hunk.unified_rows();
        // Unified rows derive from the same hunk.lines: one entry per model line.
        assert_eq!(unified.len(), hunk.lines.len());
        for (i, row) in unified.iter().enumerate() {
            assert_eq!(row.line_index, i);
            assert_eq!(row.kind, hunk.lines[i].kind);
            assert_eq!(row.old_line, hunk.lines[i].old_line);
            assert_eq!(row.new_line, hunk.lines[i].new_line);
        }
        // Paired lines received inline highlights.
        let highlighted = hunk.lines.iter().filter(|l| !l.highlights.is_empty()).count();
        assert!(highlighted > 0, "expected inline highlights on paired modified lines");
    }

    #[test]
    fn end_to_end_similarity_pairing_beats_positional_on_inserted_line_block() {
        let old = "fn start() {}\nfn old_one() { let a = 1; }\nfn old_two() { let b = 2; }\nfn old_three() { let c = 3; }\nfn end() {}\n";
        let new = "fn start() {}\n// inserted note\nfn new_one() { let a = 10; }\nfn new_two() { let b = 20; }\nfn new_three() { let c = 30; }\nfn end() {}\n";

        let mut sim_opts = DiffOptions::default();
        sim_opts.context_lines = 3;
        sim_opts.pairing = PairingHeuristic::Similarity { min_similarity: 0.4 };
        let sim_file = diff_text("src/demo.rs", old, new, &sim_opts);
        assert_eq!(sim_file.hunks.len(), 1);
        let sim_hunk = &sim_file.hunks[0];
        let sim_rows = sim_hunk.side_by_side_rows();

        let shape = |rows: &[crate::model::SideBySideRow]| -> Vec<(SideBySideRowKind, Option<u32>, Option<u32>)> {
            rows.iter().map(|r| (r.kind, r.old_line, r.new_line)).collect()
        };
        assert_eq!(
            shape(&sim_rows),
            vec![
                (SideBySideRowKind::Context, Some(1), Some(1)),
                (SideBySideRowKind::Added, None, Some(2)),
                (SideBySideRowKind::Modified, Some(2), Some(3)),
                (SideBySideRowKind::Modified, Some(3), Some(4)),
                (SideBySideRowKind::Modified, Some(4), Some(5)),
                (SideBySideRowKind::Context, Some(5), Some(6)),
            ]
        );
        // The inserted comment became an Added filler row on the right.
        let added_cell = sim_rows[1].right.unwrap();
        assert_eq!(sim_hunk.line(added_cell.line_index).content, "// inserted note");
        // The three logical pairs are aligned and highlighted.
        for row in &sim_rows[2..5] {
            let left = sim_hunk.line(row.left.unwrap().line_index);
            let right = sim_hunk.line(row.right.unwrap().line_index);
            assert!(left.content.starts_with("fn old_"), "left={}", left.content);
            assert!(right.content.starts_with("fn new_"), "right={}", right.content);
            assert!(row.similarity.unwrap() > 0.5, "similarity={:?}", row.similarity);
            assert!(!left.highlights.is_empty() && !right.highlights.is_empty());
        }

        // Positional pairing mis-aligns the inserted comment and shifts every pair.
        let mut pos_opts = sim_opts.clone();
        pos_opts.pairing = PairingHeuristic::Positional;
        let pos_file = diff_text("src/demo.rs", old, new, &pos_opts);
        let pos_rows = pos_file.hunks[0].side_by_side_rows();
        assert_eq!(
            shape(&pos_rows),
            vec![
                (SideBySideRowKind::Context, Some(1), Some(1)),
                (SideBySideRowKind::Modified, Some(2), Some(2)),
                (SideBySideRowKind::Modified, Some(3), Some(3)),
                (SideBySideRowKind::Modified, Some(4), Some(4)),
                (SideBySideRowKind::Added, None, Some(5)),
                (SideBySideRowKind::Context, Some(5), Some(6)),
            ]
        );
        // Positional first pair is old_one vs the inserted comment (wrong).
        let pos_first_left = pos_file.hunks[0].line(pos_rows[1].left.unwrap().line_index);
        let pos_first_right = pos_file.hunks[0].line(pos_rows[1].right.unwrap().line_index);
        assert!(pos_first_left.content.starts_with("fn old_one"));
        assert_eq!(pos_first_right.content, "// inserted note");
        assert!(pos_rows[1].similarity.is_none());

        // Unified rows are identical regardless of pairing heuristic.
        assert_eq!(sim_hunk.unified_rows(), pos_file.hunks[0].unified_rows());
        assert_eq!(sim_hunk.unified_rows().len(), 9);
        assert_eq!(
            sim_hunk.unified_rows().iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![
                DiffLineKind::Context,
                DiffLineKind::Deleted,
                DiffLineKind::Deleted,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
                DiffLineKind::Added,
                DiffLineKind::Added,
                DiffLineKind::Added,
                DiffLineKind::Context,
            ]
        );
    }

    #[test]
    fn hunk_ids_stable_across_unrelated_edit() {
        let old = lines(40);
        let mut new1: Vec<String> = (1..=40).map(|i| format!("line {i}\n")).collect();
        new1[4] = "changed five\n".into();
        new1[29] = "changed thirty\n".into();
        let new1 = new1.concat();
        let mut options = DiffOptions::default();
        options.context_lines = 0;
        let file1 = diff_text("f.txt", &old, &new1, &options);
        assert_eq!(file1.hunks.len(), 2);

        // Unrelated change at the top shifts both existing hunks.
        let mut old2: Vec<String> = (1..=40).map(|i| format!("line {i}\n")).collect();
        old2.insert(0, "new header line\n".into());
        let old2 = old2.concat();
        let mut new2: Vec<String> = (1..=40).map(|i| format!("line {i}\n")).collect();
        new2.insert(0, "new header v2\n".into());
        // Original line 5 and 30 now sit at indices 5 and 30 after the insert.
        new2[5] = "changed five\n".into();
        new2[30] = "changed thirty\n".into();
        let new2 = new2.concat();
        let file2 = diff_text("f.txt", &old2, &new2, &options);
        assert_eq!(file2.hunks.len(), 3);
        assert_eq!(file1.hunks[0].id, file2.hunks[1].id);
        assert_eq!(file1.hunks[1].id, file2.hunks[2].id);
        assert_ne!(file1.hunks[0].id, file2.hunks[0].id);
    }

    #[test]
    fn diff_bytes_handles_encoding_and_binary() {
        let old = "line one\nline two\n";
        let new = "line one\nline two changed\n";
        // UTF-16LE with BOM
        let mut old_bytes = vec![0xFF, 0xFE];
        for u in old.encode_utf16() {
            old_bytes.extend_from_slice(&u.to_le_bytes());
        }
        let mut new_bytes = vec![0xFF, 0xFE];
        for u in new.encode_utf16() {
            new_bytes.extend_from_slice(&u.to_le_bytes());
        }
        let file = diff_bytes("f.txt", &old_bytes, &new_bytes, &DiffOptions::default());
        assert_eq!(file.status, FileStatus::Modified);
        assert_eq!(file.hunks.len(), 1);

        let bin = diff_bytes("f.bin", b"abc\0def", b"abc\0xyz", &DiffOptions::default());
        assert_eq!(bin.status, FileStatus::Binary);
        assert!(bin.hunks.is_empty());
    }

    #[test]
    fn indent_heuristic_flag_does_not_crash_and_postprocess_runs() {
        let old = "fn a() {\n    x;\n}\n\nfn b() {\n    x;\n}\n";
        let new = "fn a() {\n    x;\n}\n\nfn b() {\n    x;\n    x;\n}\n";
        for indent in [true, false] {
            let mut opts = DiffOptions::default();
            opts.indent_heuristic = indent;
            let file = diff_text("f.rs", old, new, &opts);
            assert_eq!(file.hunks.len(), 1);
            assert_eq!(headers(&file), vec!["@@ -4,4 +4,5 @@"]);
            assert_eq!(file.hunks[0].old_count, 4);
            assert_eq!(file.hunks[0].new_count, 5);
        }
    }

    #[test]
    fn myers_algorithm_produces_valid_hunks() {
        let old = lines(10);
        let mut new_lines: Vec<String> = (1..=10).map(|i| format!("line {i}\n")).collect();
        new_lines[2] = "edited three\n".into();
        let new = new_lines.concat();
        let mut opts = DiffOptions::default();
        opts.algorithm = DiffAlgorithm::Myers;
        let file = diff_text("f.txt", &old, &new, &opts);
        assert_eq!(headers(&file), vec!["@@ -1,6 +1,6 @@"]);
        let _ = &mut opts;
    }

    #[test]
    fn alignment_never_leaks_internal_types() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DiffFile>();
        assert_send_sync::<DiffHunk>();
        let _align: RowAlignment = {
            let file = diff_text("f", "a\n", "b\n", &DiffOptions::default());
            file.hunks[0].alignment[0].clone()
        };
    }
}
