//! 双栏行对齐（hunk 内部配对、全文件对齐由 `lines` 模块完成）。
//!
//! 在一个变更块内，unified 模型把所有删除行排在所有添加行之前。本模块把
//! 它们配对为双栏行：`Positional` 按位置配对；`Similarity` 先计算 `m × n`
//! 相似度矩阵，再做保序加权 LCS（无 gap 惩罚，只允许相似度达到阈值的配对）。
//! 同时为配对行计算行内高亮（[`InlineOptions`]）。两侧视图与行内高亮都来自
//! 这一次对齐结果。

use std::sync::atomic::{AtomicBool, Ordering};

use crate::inline::{highlight_inline, text_similarity};
use crate::model::{
    DiffError, DiffLine, DiffLineKind, DiffOptions, PairingHeuristic, RowAlignment,
    SideBySideRowKind,
};

/// 相似度配对 DP 的单元格上限：当块内 `删除行数 × 添加行数` 超过该值时回退
/// 为 [`PairingHeuristic::Positional`]，避免病态大块产生 O(m·n) 卡顿。
pub const MAX_PAIR_CELLS: usize = 10_000;

/// 构造 `DiffHunk::alignment` 并就地填充配对行的 `DiffLine::highlights`。
///
/// `cancel` 为可选的取消标志（`true` 表示取消），在块与配对循环间检查。
pub(crate) fn build_alignment_and_highlights(
    lines: &mut [DiffLine],
    options: &DiffOptions,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<RowAlignment>, DiffError> {
    enum Item {
        Context(usize),
        Block { old: Vec<usize>, new: Vec<usize> },
    }

    // 1. 拆分上下文行与变更块（删除行下标、添加行下标）。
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
                while i < lines.len() {
                    match lines[i].kind {
                        DiffLineKind::Deleted => {
                            old.push(i);
                            i += 1;
                        }
                        DiffLineKind::Added => {
                            new.push(i);
                            i += 1;
                        }
                        DiffLineKind::Context => break,
                    }
                }
                items.push(Item::Block { old, new });
            }
        }
    }

    // 2. 在只读阶段完成配对与行内高亮计算，随后统一写回高亮。
    let contents: Vec<&str> = lines.iter().map(|l| l.content.as_str()).collect();
    let mut alignment: Vec<RowAlignment> = Vec::new();
    let mut pending: Vec<(
        usize,
        usize,
        Vec<crate::model::InlineChange>,
        Vec<crate::model::InlineChange>,
    )> = Vec::new();

    for item in &items {
        check_cancel(cancel)?;
        match item {
            Item::Context(idx) => alignment.push(RowAlignment {
                kind: SideBySideRowKind::Context,
                left: Some(*idx),
                right: Some(*idx),
                similarity: None,
            }),
            Item::Block { old, new } => {
                let rows = pair_block(old, new, &contents, options.pairing);
                for row in &rows {
                    check_cancel(cancel)?;
                    if let (Some(li), Some(ri)) = (row.left, row.right) {
                        let pair = highlight_inline(contents[li], contents[ri], &options.inline);
                        pending.push((li, ri, pair.old_ranges, pair.new_ranges));
                    }
                }
                alignment.extend(rows);
            }
        }
    }
    drop(contents);

    for (li, ri, old_ranges, new_ranges) in pending {
        if let Some(line) = lines.get_mut(li) {
            line.highlights = old_ranges;
        }
        if let Some(line) = lines.get_mut(ri) {
            line.highlights = new_ranges;
        }
    }
    Ok(alignment)
}

/// 检查可选取消标志。
fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), DiffError> {
    match cancel {
        Some(flag) if flag.load(Ordering::Relaxed) => Err(DiffError::Cancelled),
        _ => Ok(()),
    }
}

/// 为一个变更块配对删除行与添加行；返回的行引用同一 `lines` 切片的下标。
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

/// 按位置配对：第 i 个删除行配第 i 个添加行，多余行成为占位行。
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

/// 计算 `m × n` 的行相似度矩阵（行优先）。
fn similarity_matrix(old: &[usize], new: &[usize], contents: &[&str]) -> Vec<f32> {
    let m = old.len();
    let n = new.len();
    let mut sim = vec![0f32; m * n];
    for i in 0..m {
        for j in 0..n {
            sim[i * n + j] = text_similarity(contents[old[i]], contents[new[j]]);
        }
    }
    sim
}

/// 在相似度矩阵上做加权 LCS DP 并回溯，返回按顺序排列的配对 `(old_idx, new_idx, sim)`。
fn weighted_lcs_matches(
    sim: &[f32],
    m: usize,
    n: usize,
    min_similarity: f32,
) -> Vec<(usize, usize, f32)> {
    // 加权 LCS 动态规划：最大化相似度总和，跳过行没有代价。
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

    // 回溯；遇到并列优先走对角线，使达到阈值的配对成为 Modified 行。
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
        if let Some(diag_val) = diag
            && (cur - diag_val).abs() <= 1e-6
        {
            matches.push((i - 1, j - 1, s));
            i -= 1;
            j -= 1;
            continue;
        }
        if (cur - dp[(i - 1) * stride + j]).abs() <= 1e-6 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    matches.reverse();
    matches
}

/// 保序相似度配对：加权 LCS DP，仅当相似度达到阈值时允许对角线配对。
fn pair_similarity(
    old: &[usize],
    new: &[usize],
    contents: &[&str],
    min_similarity: f32,
) -> Vec<RowAlignment> {
    let m = old.len();
    let n = new.len();
    let sim = similarity_matrix(old, new, contents);
    let matches = weighted_lcs_matches(&sim, m, n, min_similarity);

    // 按顺序输出各行；每个间隙内先输出未匹配的删除行，再输出未匹配的添加行。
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
    use crate::model::{DiffHunk, DiffLineKind, FileDiff, InlineMode, InlineOptions};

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

    fn inline_options(mode: InlineMode) -> InlineOptions {
        InlineOptions {
            mode,
            min_similarity: 0.4,
            ..Default::default()
        }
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
        let lines = block_lines(&old, &new);
        let contents: Vec<&str> = lines.iter().map(|l| l.content.as_str()).collect();
        let old_idx: Vec<usize> = (0..old.len()).collect();
        let new_idx: Vec<usize> = (old.len()..old.len() + new.len()).collect();

        let pos = pair_block(&old_idx, &new_idx, &contents, PairingHeuristic::Positional);
        let sim = pair_block(
            &old_idx,
            &new_idx,
            &contents,
            PairingHeuristic::Similarity {
                min_similarity: 0.4,
            },
        );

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
        assert_eq!(sim[0].kind, SideBySideRowKind::Added);
        assert_eq!(sim[0].right, Some(old.len()));
        assert_eq!(sim.len(), 7);
        let correct_pos = pos
            .iter()
            .filter(
                |r| matches!((r.left, r.right), (Some(l), Some(rgt)) if l + old.len() + 1 == rgt),
            )
            .count();
        let correct_sim = sim
            .iter()
            .filter(
                |r| matches!((r.left, r.right), (Some(l), Some(rgt)) if l + old.len() + 1 == rgt),
            )
            .count();
        assert_eq!(correct_pos, 0, "positional 应错位");
        assert_eq!(correct_sim, 6, "similarity 应恢复全部 6 对逻辑配对");
        let sim_sum: f32 = sim.iter().filter_map(|r| r.similarity).sum();
        let pos_sim: f32 = pos
            .iter()
            .filter_map(|r| match (r.left, r.right) {
                (Some(l), Some(rr)) => Some(text_similarity(contents[l], contents[rr])),
                _ => None,
            })
            .sum();
        assert!(
            sim_sum > pos_sim,
            "similarity 总相似度 {sim_sum} 应高于 positional {pos_sim}"
        );
        assert!(sim_sum.is_finite() && pos_sim.is_finite());
    }

    #[test]
    fn similarity_pairing_falls_back_to_positional_above_cell_cap() {
        // 101 × 100 = 10,100 > MAX_PAIR_CELLS，应回退为位置配对而不是慢速 DP。
        let old: Vec<String> = (0..101).map(|i| format!("old line {i}")).collect();
        let new: Vec<String> = (0..100).map(|i| format!("new line {i}")).collect();
        let mut lines = Vec::new();
        for (i, s) in old.iter().enumerate() {
            lines.push(line(DiffLineKind::Deleted, Some(i as u32 + 1), None, s));
        }
        for (i, s) in new.iter().enumerate() {
            lines.push(line(DiffLineKind::Added, None, Some(i as u32 + 1), s));
        }
        let options = DiffOptions {
            pairing: PairingHeuristic::Similarity {
                min_similarity: 0.4,
            },
            inline: InlineOptions {
                mode: InlineMode::Off,
                ..Default::default()
            },
            ..Default::default()
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options, None).unwrap();
        assert_eq!(alignment.len(), 101);
        assert!(
            alignment[..100]
                .iter()
                .all(|r| r.kind == SideBySideRowKind::Modified)
        );
        assert_eq!(alignment[100].kind, SideBySideRowKind::Deleted);
        // 位置配对不记录 similarity。
        assert!(alignment.iter().all(|r| r.similarity.is_none()));
    }

    #[test]
    fn inline_highlights_attached_to_paired_lines_only() {
        let old = ["let value = compute_total(items);"];
        let new = ["let value = compute_total(items, limit);"];
        let mut lines = block_lines(&old, &new);
        let options = DiffOptions {
            pairing: PairingHeuristic::Positional,
            inline: inline_options(InlineMode::Word),
            ..Default::default()
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options, None).unwrap();
        assert_eq!(alignment.len(), 1);
        assert_eq!(alignment[0].kind, SideBySideRowKind::Modified);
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
        let options = DiffOptions {
            pairing: PairingHeuristic::Positional,
            inline: inline_options(InlineMode::Word),
            ..Default::default()
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options, None).unwrap();
        assert_eq!(alignment[0].kind, SideBySideRowKind::Modified);
        assert!(lines[0].highlights.is_empty());
        assert!(lines[1].highlights.is_empty());
    }

    #[test]
    fn similarity_pairing_does_not_pair_dissimilar_lines() {
        let old = ["fn a() { return 1; }"];
        let new = ["completely unrelated sentence about lunch"];
        let mut lines = block_lines(&old, &new);
        let options = DiffOptions {
            pairing: PairingHeuristic::Similarity {
                min_similarity: 0.4,
            },
            inline: inline_options(InlineMode::Word),
            ..Default::default()
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options, None).unwrap();
        assert_eq!(
            alignment.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![SideBySideRowKind::Deleted, SideBySideRowKind::Added]
        );
        assert!(lines[0].highlights.is_empty() && lines[1].highlights.is_empty());
    }

    #[test]
    fn context_and_pure_add_delete_rows() {
        let mut lines = vec![
            line(DiffLineKind::Context, Some(1), Some(1), "ctx1"),
            line(DiffLineKind::Added, None, Some(2), "new line 2"),
            line(DiffLineKind::Added, None, Some(3), "new line 3"),
            line(DiffLineKind::Context, Some(2), Some(4), "ctx2"),
        ];
        let options = DiffOptions {
            inline: InlineOptions {
                mode: InlineMode::Off,
                ..Default::default()
            },
            ..Default::default()
        };
        let alignment = build_alignment_and_highlights(&mut lines, &options, None).unwrap();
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
        let hunk = DiffHunk {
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

        let file = FileDiff {
            path: "f".into(),
            old_path: None,
            status: crate::model::FileStatus::Modified,
            hunks: vec![hunk],
            rows: Vec::new(),
            hunk_row_ranges: Vec::new(),
            stats: Default::default(),
        };
        let unified = file.unified_rows();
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
        assert_eq!(file.unified_line(&unified[2]).unwrap().content, "new");
    }

    #[test]
    fn cancelled_flag_stops_alignment() {
        let old = ["a"];
        let new = ["a"];
        let mut lines = block_lines(&old, &new);
        // 不取消时正常返回；预先置位时返回 Cancelled。
        let flag = AtomicBool::new(true);
        let options = DiffOptions::default();
        let err = build_alignment_and_highlights(&mut lines, &options, Some(&flag)).unwrap_err();
        assert_eq!(err, DiffError::Cancelled);
    }
}
