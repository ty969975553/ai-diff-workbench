//! Side-by-side row alignment.
//!
//! Inside a change block all deleted lines come before all added lines in the
//! unified model. This module pairs them into side-by-side rows using either
//! positional pairing or an order-preserving similarity alignment, computes
//! inline highlights for the paired lines and records the resulting
//! [`RowAlignment`]s on the hunk. Both the side-by-side and unified views are
//! derived from this single representation.

use crate::inline::{highlight_inline, text_similarity};
use crate::model::{
    DiffLine, DiffLineKind, DiffOptions, PairingHeuristic, RowAlignment, SideBySideRowKind,
};

/// Above this many DP cells `m * n`, similarity pairing falls back to
/// positional pairing to keep the UI responsive on pathological blocks.
pub const MAX_PAIR_CELLS: usize = 10_000;

/// Builds `DiffHunk::alignment` and fills `DiffLine::highlights` for paired
/// lines in-place.
pub(crate) fn build_alignment_and_highlights(
    lines: &mut [DiffLine],
    options: &DiffOptions,
) -> Vec<RowAlignment> {
    // 1. Collect context rows and change-block line index ranges.
    enum Item {
        Context(usize),
        Block { old: Vec<usize>, new: Vec<usize> },
    }

    let mut items: Vec<Item> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        match lines[i].kind {
            DiffLineKind::Context => {
                items.push(Item::Context(i));
                i += 1;
            }
            DiffLineKind::Deleted | DiffLineKind::Added => {
                let mut old = Vec::new();
                let mut new = Vec::new();
                while i < lines.len() && lines[i].kind != DiffLineKind::Context {
                    match lines[i].kind {
                        DiffLineKind::Deleted => old.push(i),
                        DiffLineKind::Added => new.push(i),
                        DiffLineKind::Context => unreachable!(),
                    }
                    i += 1;
                }
                items.push(Item::Block { old, new });
            }
        }
    }

    // 2. Pair each change block, compute inline highlights from immutable
    //    content first, then write highlights back.
    let mut plan: Vec<Vec<RowAlignment>> = Vec::with_capacity(items.len());
    for item in &items {
        match item {
            Item::Context(idx) => plan.push(vec![RowAlignment {
                kind: SideBySideRowKind::Context,
                left: Some(*idx),
                right: Some(*idx),
                similarity: None,
            }]),
            Item::Block { old, new } => {
                let mut rows = pair_block(old, new, &lines.iter().map(|l| l.content.as_str()).collect::<Vec<_>>(), options.pairing);
                // Compute inline highlights for pairs (immutable borrow of lines).
                let mut inline_results = Vec::new();
                for row in &rows {
                    if let (Some(li), Some(ri)) = (row.left, row.right) {
                        let pair = highlight_inline(&lines[li].content, &lines[ri].content, &options.inline);
                        inline_results.push((li, ri, pair.old_ranges, pair.new_ranges));
                    }
                }
                for (li, ri, old_ranges, new_ranges) in inline_results {
                    lines[li].highlights = old_ranges;
                    lines[ri].highlights = new_ranges;
                }
                plan.push(std::mem::take(&mut rows));
            }
        }
    }
    plan.into_iter().flatten().collect()
}

/// Pairs deleted line indices with added line indices for one change block.
/// Returned rows reference indices into the same `lines` slice.
fn pair_block(
    old: &[usize],
    new: &[usize],
    contents: &[&str],
    heuristic: PairingHeuristic,
) -> Vec<RowAlignment> {
    if old.is_empty() && new.is_empty() {
        return Vec::new();
    }
    if old.is_empty() {
        return new
            .iter()
            .map(|&ni| RowAlignment {
                kind: SideBySideRowKind::Added,
                left: None,
                right: Some(ni),
                similarity: None,
            })
            .collect();
    }
    if new.is_empty() {
        return old
            .iter()
            .map(|&oi| RowAlignment {
                kind: SideBySideRowKind::Deleted,
                left: Some(oi),
                right: None,
                similarity: None,
            })
            .collect();
    }

    match heuristic {
        PairingHeuristic::Positional => pair_positional(old, new),
        PairingHeuristic::Similarity { min_similarity } => {
            if old.len().saturating_mul(new.len()) > MAX_PAIR_CELLS {
                pair_positional(old, new)
            } else {
                pair_similarity(old, new, contents, min_similarity)
            }
        }
    }
}

fn pair_positional(old: &[usize], new: &[usize]) -> Vec<RowAlignment> {
    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    let paired = old.len().min(new.len());
    for i in 0..paired {
        rows.push(RowAlignment {
            kind: SideBySideRowKind::Modified,
            left: Some(old[i]),
            right: Some(new[i]),
            similarity: None,
        });
    }
    for &oi in &old[paired..] {
        rows.push(RowAlignment {
            kind: SideBySideRowKind::Deleted,
            left: Some(oi),
            right: None,
            similarity: None,
        });
    }
    for &ni in &new[paired..] {
        rows.push(RowAlignment {
            kind: SideBySideRowKind::Added,
            left: None,
            right: Some(ni),
            similarity: None,
        });
    }
    rows
}

fn pair_similarity(old: &[usize], new: &[usize], contents: &[&str], min_similarity: f32) -> Vec<RowAlignment> {
    let m = old.len();
    let n = new.len();
    let mut sim = vec![0f32; m * n];
    for i in 0..m {
        for j in 0..n {
            sim[i * n + j] = text_similarity(contents[old[i]], contents[new[j]]);
        }
    }

    // Weighted LCS DP: maximize total similarity, zero cost for skipping.
    let stride = n + 1;
    let mut dp = vec![0f32; (m + 1) * (n + 1)];
    for i in 1..=m {
        for j in 1..=n {
            let skip_old = dp[(i - 1) * stride + j];
            let skip_new = dp[i * stride + j - 1];
            let mut best = skip_old.max(skip_new);
            let s = sim[(i - 1) * n + (j - 1)];
            if s >= min_similarity {
                let diag = dp[(i - 1) * stride + j - 1] + s;
                if diag > best {
                    best = diag;
                }
            }
            dp[i * stride + j] = best;
        }
    }

    // Backtrack; prefer diagonal on ties so qualifying pairs become Modified rows.
    let mut matches: Vec<(usize, usize, f32)> = Vec::new();
    let mut i = m;
    let mut j = n;
    while i > 0 && j > 0 {
        let cur = dp[i * stride + j];
        let s = sim[(i - 1) * n + (j - 1)];
        let diag = if s >= min_similarity {
            Some(dp[(i - 1) * stride + j - 1] + s)
        } else {
            None
        };
        if let Some(diag_val) = diag {
            if (cur - diag_val).abs() <= 1e-6 {
                matches.push((i - 1, j - 1, s));
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if (cur - dp[(i - 1) * stride + j]).abs() <= 1e-6 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    matches.reverse();

    // Emit rows in order; unmatched old lines then unmatched new lines per gap.
    let mut rows = Vec::with_capacity(m.max(n));
    let mut oi = 0usize;
    let mut nj = 0usize;
    for (mi, mj, s) in matches {
        while oi < mi {
            rows.push(RowAlignment {
                kind: SideBySideRowKind::Deleted,
                left: Some(old[oi]),
                right: None,
                similarity: None,
            });
            oi += 1;
        }
        while nj < mj {
            rows.push(RowAlignment {
                kind: SideBySideRowKind::Added,
                left: None,
                right: Some(new[nj]),
                similarity: None,
            });
            nj += 1;
        }
        rows.push(RowAlignment {
            kind: SideBySideRowKind::Modified,
            left: Some(old[mi]),
            right: Some(new[mj]),
            similarity: Some(s),
        });
        oi = mi + 1;
        nj = mj + 1;
    }
    while oi < m {
        rows.push(RowAlignment {
            kind: SideBySideRowKind::Deleted,
            left: Some(old[oi]),
            right: None,
            similarity: None,
        });
        oi += 1;
    }
    while nj < n {
        rows.push(RowAlignment {
            kind: SideBySideRowKind::Added,
            left: None,
            right: Some(new[nj]),
            similarity: None,
        });
        nj += 1;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{InlineMode, InlineOptions};

    fn line(kind: DiffLineKind, old: Option<u32>, new: Option<u32>, content: &str) -> DiffLine {
        DiffLine {
            kind,
            old_line: old,
            new_line: new,
            content: content.to_string(),
            highlights: Vec::new(),
        }
    }

    fn block_lines(old: &[&str], new: &[&str]) -> Vec<DiffLine> {
        let mut lines = Vec::new();
        for (i, s) in old.iter().enumerate() {
            lines.push(line(DiffLineKind::Deleted, Some(i as u32 + 1), None, s));
        }
        for (i, s) in new.iter().enumerate() {
            lines.push(line(DiffLineKind::Added, None, Some(i as u32 + 1), s));
        }
        lines
    }

    #[test]
    fn positional_vs_similarity_pairing_quality() {
        let old = [
            "    let total = 0;",
            "    let count = 0;",
            "    for item in items {",
            "        total += item.value;",
            "        count += 1;",
            "    }",
        ];
        let new = [
            "    // compute totals",
            "    let total = 0;",
            "    let count = 1;",
            "    for item in items {",
            "        total += item.value * 2;",
            "        count += 1;",
            "    }",
        ];
        // Expected logical pairing: old[k] -> new[k + 1]; new[0] is a new comment.
        let lines = block_lines(&old, &new);
        let contents: Vec<&str> = lines.iter().map(|l| l.content.as_str()).collect();
        let old_idx: Vec<usize> = (0..old.len()).collect();
        let new_idx: Vec<usize> = (old.len()..old.len() + new.len()).collect();

        let pos = pair_block(&old_idx, &new_idx, &contents, PairingHeuristic::Positional);
        let sim = pair_block(
            &old_idx,
            &new_idx,
            &contents,
            PairingHeuristic::Similarity { min_similarity: 0.4 },
        );

        // Positional: 6 Modified + 1 Added, pairs are structurally shifted.
        assert_eq!(
            pos.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![
                SideBySideRowKind::Modified,
                SideBySideRowKind::Modified,
                SideBySideRowKind::Modified,
                SideBySideRowKind::Modified,
                SideBySideRowKind::Modified,
                SideBySideRowKind::Modified,
                SideBySideRowKind::Added,
            ]
        );
        // Similarity: comment becomes Added, then 6 Modified rows aligned correctly.
        assert_eq!(sim[0].kind, SideBySideRowKind::Added);
        assert_eq!(sim[0].right, Some(old.len()));
        assert_eq!(sim.len(), 7);
        let correct_pos = pos
            .iter()
            .filter(|r| matches!((r.left, r.right), (Some(l), Some(rgt)) if l + old.len() + 1 == rgt))
            .count();
        let correct_sim = sim
            .iter()
            .filter(|r| matches!((r.left, r.right), (Some(l), Some(rgt)) if l + old.len() + 1 == rgt))
            .count();
        assert_eq!(correct_pos, 0, "positional should be shifted");
        assert_eq!(correct_sim, 6, "similarity should recover all 6 logical pairs");
        let sim_sum: f32 = sim.iter().filter_map(|r| r.similarity).sum();
        // Positional rows carry no similarity score; compare via inline similarity instead.
        let pos_sim: f32 = pos
            .iter()
            .filter_map(|r| match (r.left, r.right) {
                (Some(l), Some(rr)) => Some(text_similarity(contents[l], contents[rr])),
                _ => None,
            })
            .sum();
        assert!(sim_sum > pos_sim, "similarity total {sim_sum} should beat positional {pos_sim}");
        assert!(sim_sum.is_finite() && pos_sim.is_finite());
    }

    #[test]
    fn inline_highlights_attached_to_paired_lines_only() {
        let old = ["let value = compute_total(items);"];
        let new = ["let value = compute_total(items, limit);"];
        let mut lines = block_lines(&old, &new);
        let mut options = DiffOptions::default();
        options.pairing = PairingHeuristic::Positional;
        options.inline = InlineOptions {
            enabled: true,
            mode: InlineMode::Word,
            min_similarity: 0.4,
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options);
        assert_eq!(alignment.len(), 1);
        assert_eq!(alignment[0].kind, SideBySideRowKind::Modified);
        // Pure insertion: nothing removed from the old line, the added ", limit"
        // (plus adjacent punctuation as tokenised) is highlighted on the new line.
        assert!(lines[0].highlights.is_empty());
        assert!(!lines[1].highlights.is_empty());
        let added: String = lines[1]
            .highlights
            .iter()
            .map(|h| &lines[1].content[h.range()])
            .collect();
        assert!(added.contains("limit"), "added highlight: {added:?}");
    }

    #[test]
    fn too_different_pairs_keep_row_but_no_inline_highlight() {
        let old = ["fn a() { return 1; }"];
        let new = ["completely unrelated sentence about lunch"];
        let mut lines = block_lines(&old, &new);
        let mut options = DiffOptions::default();
        options.pairing = PairingHeuristic::Positional;
        options.inline = InlineOptions {
            enabled: true,
            mode: InlineMode::Word,
            min_similarity: 0.4,
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options);
        assert_eq!(alignment[0].kind, SideBySideRowKind::Modified);
        assert!(lines[0].highlights.is_empty());
        assert!(lines[1].highlights.is_empty());
    }

    #[test]
    fn similarity_pairing_does_not_pair_dissimilar_lines() {
        let old = ["fn a() { return 1; }"];
        let new = ["completely unrelated sentence about lunch"];
        let mut lines = block_lines(&old, &new);
        let mut options = DiffOptions::default();
        options.pairing = PairingHeuristic::Similarity { min_similarity: 0.4 };
        let alignment = build_alignment_and_highlights(&mut lines, &options);
        assert_eq!(
            alignment.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![SideBySideRowKind::Deleted, SideBySideRowKind::Added]
        );
        assert!(lines[0].highlights.is_empty() && lines[1].highlights.is_empty());
    }

    #[test]
    fn context_and_pure_add_delete_rows() {
        // Context + pure addition + context
        let mut lines = vec![
            line(DiffLineKind::Context, Some(1), Some(1), "ctx1"),
            line(DiffLineKind::Added, None, Some(2), "new line 2"),
            line(DiffLineKind::Added, None, Some(3), "new line 3"),
            line(DiffLineKind::Context, Some(2), Some(4), "ctx2"),
        ];
        let options = DiffOptions {
            inline: InlineOptions {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options);
        let kinds: Vec<_> = alignment.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                SideBySideRowKind::Context,
                SideBySideRowKind::Added,
                SideBySideRowKind::Added,
                SideBySideRowKind::Context
            ]
        );
        assert!(alignment[1].left.is_none() && alignment[1].right == Some(1));
        assert!(alignment[2].left.is_none() && alignment[2].right == Some(2));
    }

    #[test]
    fn side_by_side_and_unified_rows_share_model() {
        let lines = vec![
            line(DiffLineKind::Context, Some(1), Some(1), "head"),
            line(DiffLineKind::Deleted, Some(2), None, "old"),
            line(DiffLineKind::Added, None, Some(2), "new"),
            line(DiffLineKind::Context, Some(3), Some(3), "tail"),
        ];
        let hunk = crate::model::DiffHunk {
            id: "id".into(),
            old_start: 1,
            old_count: 3,
            new_start: 1,
            new_count: 3,
            lines,
            alignment: vec![
                RowAlignment {
                    kind: SideBySideRowKind::Context,
                    left: Some(0),
                    right: Some(0),
                    similarity: None,
                },
                RowAlignment {
                    kind: SideBySideRowKind::Modified,
                    left: Some(1),
                    right: Some(2),
                    similarity: Some(0.5),
                },
                RowAlignment {
                    kind: SideBySideRowKind::Context,
                    left: Some(3),
                    right: Some(3),
                    similarity: None,
                },
            ],
        };
        let sbs = hunk.side_by_side_rows();
        assert_eq!(sbs.len(), 3);
        assert_eq!(sbs[1].kind, SideBySideRowKind::Modified);
        assert_eq!(sbs[1].left.unwrap().line_no, 2);
        assert_eq!(sbs[1].right.unwrap().line_no, 2);
        let unified = hunk.unified_rows();
        assert_eq!(unified.len(), 4);
        assert_eq!(
            unified.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![
                DiffLineKind::Context,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
                DiffLineKind::Context
            ]
        );
        assert_eq!(unified[1].old_line, Some(2));
        assert_eq!(unified[2].new_line, Some(2));
        assert_eq!(&hunk.line(unified[2].line_index).content, "new");
    }
}
