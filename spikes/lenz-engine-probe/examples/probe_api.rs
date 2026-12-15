//! Compile-verified usage of the lenz-engine public API (run: `cargo run --example probe_api`).
use lenz_engine::{
    Budget, HighlightLevel, LineEnding, MergeOptions, Options, Refinement, WhitespaceMode, compare_lines,
    diff_lines, line_ending, merge_lines, refine, split_lines, word_changes,
};

fn main() {
    let left = "fn main() {\n    let x = 1;\n    println!(\"old\");\n}\n";
    let right = "fn main() {\r\n    let y = 1;\r\n    println!(\"new\");\r\n}\r\n";

    // CRLF and LF compare by content; the convention is reported separately.
    assert_eq!(line_ending(left), LineEnding::Lf);
    assert_eq!(line_ending(right), LineEnding::CrLf);

    let l = split_lines(left);
    let r = split_lines(right);
    let options = Options { whitespace: WhitespaceMode::Default, ignore_case: false, highlight: HighlightLevel::Word };

    // Step 1: line-level blocks, cheap, safe to run on a large file off the UI thread.
    let blocks = compare_lines(&l, &r, &options);
    // Step 2: lazily refine each block (word/char inline changes) with a budget.
    let mut budget = Budget::default();
    for (i, block) in blocks.iter().enumerate() {
        let text_before = l[block.left.start as usize..block.left.end as usize].join("\n");
        match refine(&l, &r, block, &options, &mut budget) {
            Refinement::Refined(b) => {
                println!("block {i}: left {:?} right {:?} len_before={}", b.left, b.right, text_before.len());
                if let Some(inline) = &b.inline {
                    for c in inline {
                        println!("  inline left {:?} right {:?}", c.left, c.right);
                    }
                }
            }
            Refinement::TooBig => println!("block {i}: too big to refine, line-only"),
            Refinement::Dropped => println!("block {i}: whitespace only"),
        }
    }

    // One-shot full compare (never gives up; use only for small inputs).
    let full = lenz_engine::compare(&l, &r, &Options { highlight: HighlightLevel::Char, ..options });
    assert_eq!(full.len(), blocks.len());

    // Plain Myers LCS without IntelliJ pairing (e.g. merge output vs edited text).
    let _ = diff_lines(&l, &r);

    // Word-level UTF-8 byte ranges between two texts.
    let words = word_changes("let total = item.count;", "let sum = entry.count;");
    println!("word_changes: {words:?}");

    // Three-way merge blocks + simple conflict resolver.
    let base = split_lines("a\nb\nc\n");
    let ours = split_lines("a\nB\nc\n");
    let theirs = split_lines("a\nb\nC\n");
    let merge = merge_lines(&ours, &base, &theirs, &MergeOptions { whitespace: WhitespaceMode::Default });
    println!("merge blocks: {}", merge.len());
    for b in &merge {
        println!("  {:?} left={:?} base={:?} right={:?} resolvable={}", b.kind, b.left, b.base, b.right, b.resolvable);
    }
    let resolved = lenz_engine::resolve_simple("a\nB\nC\n", "a\nb\nc\n", "a\nB\nc\n");
    println!("resolve_simple: {resolved:?}");
}
