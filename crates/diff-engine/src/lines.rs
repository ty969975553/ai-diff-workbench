//! 行级 Diff 引擎，基于 gitoxide 维护的 `gix-imara-diff`（D-003）。
//!
//! 管线：把两侧行按比较键（精确 / 忽略空白 / 忽略 EOL）intern 为 token →
//! 运行 Histogram 或 Myers → 缩进启发式后处理 → 合并上下文为 hunk →
//! 展开 unified 行 → hunk 内双栏配对与行内高亮 → 稳定 hunk ID →
//! 构造覆盖左右完整文件的双栏行对齐与导航表。
//!
//! 引擎不向外暴露任何 imara 类型；所有结果都是 [`crate::model`] 的纯数据。

use std::borrow::Cow;
use std::cmp::min;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use gix_imara_diff::{
    Algorithm as ImaraAlgorithm, Diff, IndentHeuristic, IndentLevel, NoSliderHeuristic, Token,
};

use crate::align::build_alignment_and_highlights;
use crate::hunk_id::assign_hunk_ids;
use crate::model::{
    DiffAlgorithm, DiffError, DiffHunk, DiffLine, DiffLineKind, DiffOptions, DiffRow, DiffRowKind,
    DiffStats, FileDiff, FileStatus,
};
use crate::text::{DecodeResult, LineSlice, TextDocument, decode_bytes, split_lines};

/// 对一个完整文件计算 Diff，返回包含全文件双栏行对齐的 [`FileDiff`]。
///
/// 纯函数、同步执行、不触碰文件系统；UI 应在后台线程调用。路径为空、状态由
/// 两侧行数推断（旧侧空 → `Added`，新侧空 → `Deleted`，否则 `Modified`）；
/// 需要真实路径（用于稳定 hunk ID）或重命名等元数据时请用 [`diff_file`]。
pub fn diff_documents(old: &TextDocument, new: &TextDocument, options: &DiffOptions) -> FileDiff {
    let status = infer_status(old, new);
    diff_file("", None, status, old, new, options)
}

/// 可取消版本的 [`diff_documents`]。
///
/// 在各阶段（intern 前后、每个 hunk、每个配对块、每行配对）检查 `cancel`；
/// 一旦置位返回 [`DiffError::Cancelled`]。
pub fn diff_documents_cancellable(
    old: &TextDocument,
    new: &TextDocument,
    options: &DiffOptions,
    cancel: &AtomicBool,
) -> Result<FileDiff, DiffError> {
    let status = infer_status(old, new);
    diff_file_cancellable("", None, status, old, new, options, cancel)
}

/// 带路径与元数据的完整 Diff。
///
/// `path` 参与稳定 hunk ID 计算；`old_path` / `status` 供重命名、复制等场景
/// 由 Git 后端传入。其余语义同 [`diff_documents`]。
pub fn diff_file(
    path: &str,
    old_path: Option<&str>,
    status: FileStatus,
    old: &TextDocument,
    new: &TextDocument,
    options: &DiffOptions,
) -> FileDiff {
    match compute_file_diff(path, old_path, status, old, new, options, None) {
        Ok(diff) => diff,
        // 未提供取消标志时取消分支不可达；返回空结果保持无 panic 约定。
        Err(_) => empty_file_diff(path, old_path, status),
    }
}

/// 带路径与元数据的可取消完整 Diff。
///
/// 参数语义同 [`diff_file`]；取消时返回 [`DiffError::Cancelled`]。
pub fn diff_file_cancellable(
    path: &str,
    old_path: Option<&str>,
    status: FileStatus,
    old: &TextDocument,
    new: &TextDocument,
    options: &DiffOptions,
    cancel: &AtomicBool,
) -> Result<FileDiff, DiffError> {
    compute_file_diff(path, old_path, status, old, new, options, Some(cancel))
}

/// 对原始字节先解码再计算 Diff；任一侧被判定为二进制时返回
/// `FileStatus::Binary` 且无 hunks / 行对齐。
pub fn diff_bytes(
    path: &str,
    old_bytes: &[u8],
    new_bytes: &[u8],
    options: &DiffOptions,
) -> FileDiff {
    match (decode_bytes(old_bytes), decode_bytes(new_bytes)) {
        (DecodeResult::Text(old), DecodeResult::Text(new)) => {
            let old_doc = TextDocument::from_text(&old.text);
            let new_doc = TextDocument::from_text(&new.text);
            let status = infer_status(&old_doc, &new_doc);
            diff_file(path, None, status, &old_doc, &new_doc, options)
        }
        _ => empty_file_diff(path, None, FileStatus::Binary),
    }
}

/// 根据两侧行数推断文件状态。
fn infer_status(old: &TextDocument, new: &TextDocument) -> FileStatus {
    match (old.line_count(), new.line_count()) {
        (0, 0) => FileStatus::Modified,
        (0, _) => FileStatus::Added,
        (_, 0) => FileStatus::Deleted,
        _ => FileStatus::Modified,
    }
}

/// 构造空的 [`FileDiff`]（二进制或不可达的取消兜底）。
fn empty_file_diff(path: &str, old_path: Option<&str>, status: FileStatus) -> FileDiff {
    FileDiff {
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
        status,
        hunks: Vec::new(),
        rows: Vec::new(),
        hunk_row_ranges: Vec::new(),
        stats: DiffStats::default(),
    }
}

/// 主流程：行级 diff → 构造 hunk → 全文件行对齐 → 稳定 ID → 统计。
fn compute_file_diff(
    path: &str,
    old_path: Option<&str>,
    status: FileStatus,
    old: &TextDocument,
    new: &TextDocument,
    options: &DiffOptions,
    cancel: Option<&AtomicBool>,
) -> Result<FileDiff, DiffError> {
    check_cancelled(cancel)?;
    let computed = compute_hunks(old.text(), new.text(), options, cancel)?;
    let (rows, hunk_row_ranges) =
        build_rows(old.line_count(), new.line_count(), &computed, cancel)?;
    let mut hunks: Vec<DiffHunk> = computed.into_iter().map(|c| c.hunk).collect();
    assign_hunk_ids(path, &mut hunks);
    let stats = compute_stats(&rows, hunks.len());
    Ok(FileDiff {
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
        status,
        hunks,
        rows,
        hunk_row_ranges,
        stats,
    })
}

/// 内部 hunk 结果：保留未扩展行号位置（0-based 索引）用于拼装全文件行对齐。
struct ComputedHunk {
    /// 旧侧范围起始行下标（0-based）。
    old_start_idx: usize,
    /// 旧侧范围结束行下标（不含）。
    old_end_idx: usize,
    /// 新侧范围起始行下标（0-based）。
    new_start_idx: usize,
    /// 新侧范围结束行下标（不含）。
    new_end_idx: usize,
    /// 对外的 hunk 模型。
    hunk: DiffHunk,
}

/// 计算带上下文的 hunk 列表。
fn compute_hunks(
    old_text: &str,
    new_text: &str,
    options: &DiffOptions,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<ComputedHunk>, DiffError> {
    let old_lines = split_lines(old_text);
    let new_lines = split_lines(new_text);
    check_cancelled(cancel)?;
    let (before_tokens, after_tokens, token_indents) =
        intern_lines(&old_lines, &new_lines, options);
    let num_tokens = token_indents.len() as u32;

    let algorithm = match options.algorithm {
        DiffAlgorithm::Histogram => ImaraAlgorithm::Histogram,
        DiffAlgorithm::Myers => ImaraAlgorithm::Myers,
    };
    let mut diff = Diff::default();
    diff.compute_with(algorithm, &before_tokens, &after_tokens, num_tokens);
    if options.indent_heuristic {
        let blank_indent = IndentLevel::for_line(std::iter::empty::<char>(), 8);
        let heuristic = IndentHeuristic::new(|token: Token| {
            token_indents
                .get(token.0 as usize)
                .copied()
                .unwrap_or(blank_indent)
        });
        diff.postprocess_with(&before_tokens, &after_tokens, heuristic);
    } else {
        diff.postprocess_with(&before_tokens, &after_tokens, NoSliderHeuristic);
    }
    check_cancelled(cancel)?;

    let changes: Vec<(Range<u32>, Range<u32>)> =
        diff.hunks().map(|h| (h.before, h.after)).collect();
    if changes.is_empty() {
        return Ok(Vec::new());
    }

    let groups = merge_change_groups(
        &changes,
        options.context_lines,
        old_lines.len(),
        new_lines.len(),
    );
    let mut computed = Vec::with_capacity(groups.len());
    for (old_start_idx, old_end_idx, new_start_idx, new_end_idx) in groups {
        check_cancelled(cancel)?;
        let mut lines = build_hunk_lines(
            &old_lines,
            &new_lines,
            &diff,
            old_start_idx,
            old_end_idx,
            new_start_idx,
            new_end_idx,
        );
        let alignment = build_alignment_and_highlights(&mut lines, options, cancel)?;
        let old_count = old_end_idx - old_start_idx;
        let new_count = new_end_idx - new_start_idx;
        // git unified-diff 约定：1-based 起点；空范围取范围之前的行号（文件开头为 0）。
        let old_start = if old_count == 0 {
            old_start_idx
        } else {
            old_start_idx + 1
        };
        let new_start = if new_count == 0 {
            new_start_idx
        } else {
            new_start_idx + 1
        };
        computed.push(ComputedHunk {
            old_start_idx,
            old_end_idx,
            new_start_idx,
            new_end_idx,
            hunk: DiffHunk {
                id: String::new(),
                old_start: old_start as u32,
                old_count: old_count as u32,
                new_start: new_start as u32,
                new_count: new_count as u32,
                lines,
                alignment,
            },
        });
    }
    Ok(computed)
}

/// 合并变更并扩展到上下文；相邻变更间未变更行数 `<= 2 * context` 时合并。
///
/// 返回 `(old_start, old_end, new_start, new_end)` 的 0-based 半开区间列表。
fn merge_change_groups(
    changes: &[(Range<u32>, Range<u32>)],
    context: u32,
    old_len: usize,
    new_len: usize,
) -> Vec<(usize, usize, usize, usize)> {
    let mut groups: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut idx = 0usize;
    while idx < changes.len() {
        let old_begin = changes[idx].0.start;
        let mut old_end = changes[idx].0.end;
        let new_begin = changes[idx].1.start;
        let mut new_end = changes[idx].1.end;
        let mut next = idx + 1;
        while next < changes.len() {
            let gap = changes[next]
                .0
                .start
                .saturating_sub(changes[next - 1].0.end);
            if gap <= context.saturating_mul(2) {
                old_end = changes[next].0.end;
                new_end = changes[next].1.end;
                next += 1;
            } else {
                break;
            }
        }
        let expanded_old_start = old_begin.saturating_sub(context) as usize;
        let expanded_old_end = min(old_end.saturating_add(context), old_len as u32) as usize;
        let expanded_new_start = new_begin.saturating_sub(context) as usize;
        let expanded_new_end = min(new_end.saturating_add(context), new_len as u32) as usize;
        groups.push((
            expanded_old_start,
            expanded_old_end,
            expanded_new_start,
            expanded_new_end,
        ));
        idx = next;
    }
    groups
}

/// 把一段 hunk 范围展开为 unified 顺序的 [`DiffLine`]（上下文 / 删除块 / 添加块）。
fn build_hunk_lines(
    old_lines: &[LineSlice<'_>],
    new_lines: &[LineSlice<'_>],
    diff: &Diff,
    old_start: usize,
    old_end: usize,
    new_start: usize,
    new_end: usize,
) -> Vec<DiffLine> {
    let mut lines: Vec<DiffLine> =
        Vec::with_capacity((old_end - old_start) + (new_end - new_start));
    let mut oi = old_start;
    let mut ni = new_start;
    while oi < old_end || ni < new_end {
        if oi < old_end && diff.is_removed(oi as u32) {
            if let Some(slice) = old_lines.get(oi) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Deleted,
                    old_line: Some(oi as u32 + 1),
                    new_line: None,
                    content: slice.content.to_string(),
                    highlights: Vec::new(),
                });
            }
            oi += 1;
        } else if ni < new_end && diff.is_added(ni as u32) {
            if let Some(slice) = new_lines.get(ni) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(ni as u32 + 1),
                    content: slice.content.to_string(),
                    highlights: Vec::new(),
                });
            }
            ni += 1;
        } else if oi < old_end && ni < new_end {
            if let Some(slice) = old_lines.get(oi) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Context,
                    old_line: Some(oi as u32 + 1),
                    new_line: Some(ni as u32 + 1),
                    content: slice.content.to_string(),
                    highlights: Vec::new(),
                });
            }
            oi += 1;
            ni += 1;
        } else if oi < old_end {
            if let Some(slice) = old_lines.get(oi) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Deleted,
                    old_line: Some(oi as u32 + 1),
                    new_line: None,
                    content: slice.content.to_string(),
                    highlights: Vec::new(),
                });
            }
            oi += 1;
        } else {
            if let Some(slice) = new_lines.get(ni) {
                lines.push(DiffLine {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(ni as u32 + 1),
                    content: slice.content.to_string(),
                    highlights: Vec::new(),
                });
            }
            ni += 1;
        }
    }
    lines
}

/// 在一张共享 interner 中为两侧行建立 token 流；同时记录每个 token 首次出现
/// 行的缩进级别，供 imara 的缩进启发式使用。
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

    for line in old_lines {
        let key = compare_key(line, options);
        let indent = IndentLevel::for_line(line.content.chars(), 8);
        before.push(intern(&mut map, &mut token_indents, key, indent));
    }
    for line in new_lines {
        let key = compare_key(line, options);
        let indent = IndentLevel::for_line(line.content.chars(), 8);
        after.push(intern(&mut map, &mut token_indents, key, indent));
    }
    (before, after, token_indents)
}

/// 把比较键 intern 为 token 并记录缩进级别。
fn intern<'a>(
    map: &mut HashMap<Cow<'a, str>, Token>,
    token_indents: &mut Vec<IndentLevel>,
    key: Cow<'a, str>,
    indent: IndentLevel,
) -> Token {
    if let Some(&token) = map.get(&key) {
        token
    } else {
        let token = Token(token_indents.len() as u32);
        token_indents.push(indent);
        map.insert(key, token);
        token
    }
}

/// 按选项生成一行的比较键。
fn compare_key<'a>(line: &LineSlice<'a>, options: &DiffOptions) -> Cow<'a, str> {
    if options.ignore_whitespace {
        // git -w：忽略全部空白（含 CR/LF 与缺少末尾换行）。
        let mut out = String::with_capacity(line.raw.len());
        for ch in line.raw.chars() {
            if !crate::model::is_git_space(ch) {
                out.push(ch);
            }
        }
        Cow::Owned(out)
    } else if options.ignore_eol {
        // 忽略行终止符：CRLF == LF == CR == 无终止符（与 git --ignore-cr-at-eol 一致）。
        Cow::Borrowed(line.content)
    } else {
        // 精确比较包含行终止符：CRLF vs LF、缺少末尾换行都算变化（与 git 默认一致）。
        Cow::Borrowed(line.raw)
    }
}

/// 检查可选取消标志。
fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<(), DiffError> {
    match cancel {
        Some(flag) if flag.load(Ordering::Relaxed) => Err(DiffError::Cancelled),
        _ => Ok(()),
    }
}

/// 构造覆盖左右两个完整文件的双栏行对齐与 hunk 行区间表。
fn build_rows(
    old_len: usize,
    new_len: usize,
    computed: &[ComputedHunk],
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<DiffRow>, Vec<Range<usize>>), DiffError> {
    let mut rows: Vec<DiffRow> = Vec::with_capacity(old_len + new_len);
    let mut ranges: Vec<Range<usize>> = Vec::with_capacity(computed.len());
    let mut old_cursor = 0usize;
    let mut new_cursor = 0usize;

    for (hunk_idx, ch) in computed.iter().enumerate() {
        check_cancelled(cancel)?;
        // hunk 之前未变更的间隙（不计入任何 hunk）。
        if ch.old_start_idx > old_cursor || ch.new_start_idx > new_cursor {
            push_gap_rows(
                &mut rows,
                old_cursor,
                new_cursor,
                ch.old_start_idx,
                ch.new_start_idx,
            );
        }
        let range_start = rows.len();
        for align in &ch.hunk.alignment {
            let left_line = align.left.and_then(|idx| ch.hunk.lines.get(idx));
            let right_line = align.right.and_then(|idx| ch.hunk.lines.get(idx));
            let kind = match align.kind {
                crate::model::SideBySideRowKind::Context => DiffRowKind::Equal,
                crate::model::SideBySideRowKind::Modified => DiffRowKind::Modified,
                crate::model::SideBySideRowKind::Deleted => DiffRowKind::Deleted,
                crate::model::SideBySideRowKind::Added => DiffRowKind::Added,
            };
            rows.push(DiffRow {
                kind,
                left: left_line.and_then(|l| l.old_line).map(line_no_to_index),
                right: right_line.and_then(|l| l.new_line).map(line_no_to_index),
                hunk_index: Some(hunk_idx),
                left_highlights: left_line.map(|l| l.highlights.clone()).unwrap_or_default(),
                right_highlights: right_line.map(|l| l.highlights.clone()).unwrap_or_default(),
                similarity: align.similarity,
            });
        }
        ranges.push(range_start..rows.len());
        old_cursor = ch.old_end_idx;
        new_cursor = ch.new_end_idx;
    }

    // 末尾剩余未变更区域。
    if old_cursor < old_len || new_cursor < new_len {
        push_gap_rows(&mut rows, old_cursor, new_cursor, old_len, new_len);
    }
    Ok((rows, ranges))
}

/// 把 1-based 行号转换为 0-based 行下标。
fn line_no_to_index(line_no: u32) -> usize {
    line_no.saturating_sub(1) as usize
}

/// 为未变更间隙追加 `Equal` 行（防御性地处理两侧数量不等的情况）。
fn push_gap_rows(
    rows: &mut Vec<DiffRow>,
    old_start: usize,
    new_start: usize,
    old_end: usize,
    new_end: usize,
) {
    let old_count = old_end.saturating_sub(old_start);
    let new_count = new_end.saturating_sub(new_start);
    let both = old_count.min(new_count);
    for k in 0..both {
        rows.push(DiffRow {
            kind: DiffRowKind::Equal,
            left: Some(old_start + k),
            right: Some(new_start + k),
            hunk_index: None,
            left_highlights: Vec::new(),
            right_highlights: Vec::new(),
            similarity: None,
        });
    }
    for k in both..old_count {
        rows.push(DiffRow {
            kind: DiffRowKind::Deleted,
            left: Some(old_start + k),
            right: None,
            hunk_index: None,
            left_highlights: Vec::new(),
            right_highlights: Vec::new(),
            similarity: None,
        });
    }
    for k in both..new_count {
        rows.push(DiffRow {
            kind: DiffRowKind::Added,
            left: None,
            right: Some(new_start + k),
            hunk_index: None,
            left_highlights: Vec::new(),
            right_highlights: Vec::new(),
            similarity: None,
        });
    }
}

/// 按全文件双栏行统计新增 / 删除 / 修改行数与 hunk 数。
fn compute_stats(rows: &[DiffRow], hunks: usize) -> DiffStats {
    let mut stats = DiffStats {
        hunks,
        ..DiffStats::default()
    };
    for row in rows {
        match row.kind {
            DiffRowKind::Added => stats.added += 1,
            DiffRowKind::Deleted => stats.deleted += 1,
            DiffRowKind::Modified => stats.modified += 1,
            DiffRowKind::Equal => {}
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        DiffLineKind, InlineMode, InlineOptions, PairingHeuristic, RowAlignment, SideBySideRowKind,
    };

    fn lines_text(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn headers(file: &FileDiff) -> Vec<String> {
        file.hunks.iter().map(|h| h.header()).collect()
    }

    fn diff(path: &str, old: &str, new: &str, options: &DiffOptions) -> FileDiff {
        let old_doc = TextDocument::from_text(old);
        let new_doc = TextDocument::from_text(new);
        diff_file(
            path,
            None,
            FileStatus::Modified,
            &old_doc,
            &new_doc,
            options,
        )
    }

    fn assert_rows_cover(diff: &FileDiff, old: &TextDocument, new: &TextDocument) {
        let mut old_iter = 0usize;
        let mut new_iter = 0usize;
        for row in &diff.rows {
            match row.kind {
                DiffRowKind::Equal | DiffRowKind::Modified => {
                    assert_eq!(row.left, Some(old_iter), "left index order broken");
                    assert_eq!(row.right, Some(new_iter), "right index order broken");
                    old_iter += 1;
                    new_iter += 1;
                }
                DiffRowKind::Deleted => {
                    assert_eq!(row.left, Some(old_iter));
                    assert!(row.right.is_none());
                    old_iter += 1;
                }
                DiffRowKind::Added => {
                    assert!(row.left.is_none());
                    assert_eq!(row.right, Some(new_iter));
                    new_iter += 1;
                }
            }
        }
        assert_eq!(old_iter, old.line_count(), "旧文件每一行必须恰好出现一次");
        assert_eq!(new_iter, new.line_count(), "新文件每一行必须恰好出现一次");

        assert_eq!(diff.hunk_row_ranges.len(), diff.hunks.len());
        for (hunk_index, range) in diff.hunk_row_ranges.iter().enumerate() {
            assert!(range.start < range.end, "hunk {hunk_index} 必须有行");
            assert!(range.end <= diff.rows.len());
            for idx in range.clone() {
                assert_eq!(diff.rows[idx].hunk_index, Some(hunk_index));
            }
        }
        for (idx, row) in diff.rows.iter().enumerate() {
            if let Some(h) = row.hunk_index {
                let range = &diff.hunk_row_ranges[h];
                assert!(range.contains(&idx), "row {idx} 应在 hunk {h} 区间内");
            }
        }
    }

    #[test]
    fn identical_files_have_no_hunks_and_all_equal_rows() {
        let a = "a\nb\nc\n";
        let old_doc = TextDocument::from_text(a);
        let new_doc = TextDocument::from_text(a);
        let file = diff_documents(&old_doc, &new_doc, &DiffOptions::default());
        assert!(file.hunks.is_empty());
        assert!(file.is_identical());
        assert_eq!(file.status, FileStatus::Modified);
        assert_eq!(file.rows.len(), 3);
        assert!(file.rows.iter().all(|r| r.kind == DiffRowKind::Equal));
        assert_eq!(
            file.stats,
            DiffStats {
                hunks: 0,
                ..Default::default()
            }
        );
        assert_rows_cover(&file, &old_doc, &new_doc);
    }

    #[test]
    fn single_line_modification_with_context() {
        let old = lines_text(12);
        let mut new_lines: Vec<String> = (1..=12).map(|i| format!("line {i}\n")).collect();
        new_lines[4] = "CHANGED\n".into();
        let new: String = new_lines.concat();
        let file = diff("f.txt", &old, &new, &DiffOptions::default());
        assert_eq!(headers(&file), vec!["@@ -2,7 +2,7 @@"]);
        let hunk = &file.hunks[0];
        assert_eq!(
            (
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count
            ),
            (2, 7, 2, 7)
        );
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
        let options = DiffOptions {
            context_lines: 0,
            ..Default::default()
        };
        let file = diff("f.txt", "a\nb\nc\n", "a\nc\n", &options);
        assert_eq!(headers(&file), vec!["@@ -2 +1,0 @@"]);
        let ins = diff("f.txt", "a\nb\nc\n", "a\nb\nX\nc\n", &options);
        assert_eq!(headers(&ins), vec!["@@ -2,0 +3 @@"]);
        let empty_to_one = diff("f.txt", "", "x\n", &options);
        assert_eq!(headers(&empty_to_one), vec!["@@ -0,0 +1 @@"]);
        let all_deleted = diff("f.txt", "a\nb\nc\n", "", &options);
        assert_eq!(headers(&all_deleted), vec!["@@ -1,3 +0,0 @@"]);
        let first_deleted = diff("f.txt", "a\nb\nc\n", "b\nc\n", &options);
        assert_eq!(headers(&first_deleted), vec!["@@ -1 +0,0 @@"]);
        let add_end = diff("f.txt", "a\nb\n", "a\nb\nc\n", &options);
        assert_eq!(headers(&add_end), vec!["@@ -2,0 +3 @@"]);
    }

    #[test]
    fn hunks_merge_when_gap_is_at_most_twice_context() {
        let a: Vec<String> = (1..=19).map(|i| format!("L{i}\n")).collect();
        let mut b = a.clone();
        b[4] = "CHG1\n".into();
        b[11] = "CHG2\n".into();
        let a = a.concat();
        let b = b.concat();

        let mut opts = DiffOptions {
            context_lines: 3,
            ..Default::default()
        };
        let merged = diff("f.txt", &a, &b, &opts);
        assert_eq!(merged.hunks.len(), 1);
        assert_eq!(headers(&merged), vec!["@@ -2,14 +2,14 @@"]);

        opts.context_lines = 2;
        let split = diff("f.txt", &a, &b, &opts);
        assert_eq!(split.hunks.len(), 2);
        assert_eq!(
            headers(&split),
            vec!["@@ -3,5 +3,5 @@", "@@ -10,5 +10,5 @@"]
        );
    }

    #[test]
    fn missing_trailing_newline_is_a_change() {
        let file = diff("f.txt", "a\nb\n", "a\nb", &DiffOptions::default());
        assert_eq!(file.hunks.len(), 1);
        let hunk = &file.hunks[0];
        assert_eq!(
            (
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count
            ),
            (1, 2, 1, 2)
        );
        let changed: Vec<_> = hunk
            .lines
            .iter()
            .filter(|l| l.kind != DiffLineKind::Context)
            .map(|l| (l.kind, l.content.as_str()))
            .collect();
        assert_eq!(
            changed,
            vec![(DiffLineKind::Deleted, "b"), (DiffLineKind::Added, "b"),]
        );
    }

    #[test]
    fn crlf_vs_lf_is_a_change_unless_ignore_eol() {
        let old = "line one\nline two\nline three\n";
        let new = "line one\r\nline two\r\nline three\r\n";

        let strict = diff("f.txt", old, new, &DiffOptions::default());
        assert_eq!(strict.hunks.len(), 1);
        assert_eq!(strict.hunks[0].lines.len(), 6);
        assert!(
            strict.hunks[0]
                .lines
                .iter()
                .all(|l| l.kind != DiffLineKind::Context)
        );
        assert!(
            strict.hunks[0]
                .lines
                .iter()
                .all(|l| l.content.starts_with("line "))
        );
        assert!(
            strict.hunks[0]
                .lines
                .iter()
                .all(|l| l.highlights.is_empty())
        );

        let opts = DiffOptions {
            ignore_eol: true,
            ..Default::default()
        };
        let ignored = diff("f.txt", old, new, &opts);
        assert!(ignored.hunks.is_empty());
        let missing = diff("f.txt", "a\nb\n", "a\nb", &opts);
        assert!(missing.hunks.is_empty());
    }

    #[test]
    fn ignore_whitespace_compares_normalized_but_displays_original() {
        let old = "let x = 1;  \nlet y = 2;\nfn f() {\n";
        let new = "let x = 1;\nlet  y = 2;\nfn g() {\n";

        let strict = diff("f.rs", old, new, &DiffOptions::default());
        assert!(!strict.hunks.is_empty());

        let opts = DiffOptions {
            ignore_whitespace: true,
            ..Default::default()
        };
        let ignored = diff("f.rs", old, new, &opts);
        assert_eq!(ignored.hunks.len(), 1);
        let hunk = &ignored.hunks[0];
        let deleted: Vec<_> = hunk
            .lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Deleted)
            .collect();
        let added: Vec<_> = hunk
            .lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .collect();
        assert_eq!(deleted.len(), 1);
        assert_eq!(added.len(), 1);
        assert_eq!(deleted[0].content, "fn f() {");
        assert_eq!(added[0].content, "fn g() {");
        assert!(
            hunk.lines
                .iter()
                .any(|l| l.kind == DiffLineKind::Context && l.content == "let x = 1;  ")
        );

        let w_newline = diff("f.txt", "a\nb\n", "a\nb", &opts);
        assert!(w_newline.hunks.is_empty());
    }

    #[test]
    fn side_by_side_alignment_and_unified_rows_end_to_end() {
        let old = "fn head() {}\n\nfn body() {\n    let total = 0;\n    let count = 0;\n    for item in items {\n        total += item.value;\n        count += 1;\n    }\n}\n";
        let new = "fn head() {}\n\nfn body() {\n    // compute totals\n    let total = seed;\n    let count = 1;\n    for entry in items {\n        total += entry.amount;\n        count += 1;\n    }\n}\n";
        let opts = DiffOptions {
            pairing: PairingHeuristic::Similarity {
                min_similarity: 0.4,
            },
            inline: InlineOptions {
                mode: InlineMode::Word,
                min_similarity: 0.4,
                ..Default::default()
            },
            ..Default::default()
        };
        let file = diff("src/body.rs", old, new, &opts);
        assert_eq!(file.hunks.len(), 1);
        let hunk = &file.hunks[0];
        let sbs = hunk.side_by_side_rows();
        assert!(!sbs.is_empty());
        assert_eq!(sbs[0].kind, SideBySideRowKind::Context);
        assert_eq!(sbs[0].old_line, Some(1));
        assert_eq!(sbs[0].new_line, Some(1));
        assert_eq!(
            sbs[0].left.unwrap().line_index,
            sbs[0].right.unwrap().line_index
        );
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
        let unified = file.unified_rows();
        assert_eq!(unified.len(), hunk.lines.len());
        for (i, row) in unified.iter().enumerate() {
            assert_eq!(row.line_index, i);
            assert_eq!(row.hunk_index, 0);
            assert_eq!(row.kind, hunk.lines[i].kind);
            assert_eq!(row.old_line, hunk.lines[i].old_line);
            assert_eq!(row.new_line, hunk.lines[i].new_line);
        }
        let highlighted = hunk
            .lines
            .iter()
            .filter(|l| !l.highlights.is_empty())
            .count();
        assert!(highlighted > 0, "配对修改行应有行内高亮");
        let old_doc = TextDocument::from_text(old);
        let new_doc = TextDocument::from_text(new);
        assert_rows_cover(&file, &old_doc, &new_doc);
    }

    #[test]
    fn end_to_end_similarity_pairing_beats_positional_on_inserted_line_block() {
        let old = "fn start() {}\nfn old_one() { let a = 1; }\nfn old_two() { let b = 2; }\nfn old_three() { let c = 3; }\nfn end() {}\n";
        let new = "fn start() {}\n// inserted note\nfn new_one() { let a = 10; }\nfn new_two() { let b = 20; }\nfn new_three() { let c = 30; }\nfn end() {}\n";
        let sim_opts = DiffOptions {
            pairing: PairingHeuristic::Similarity {
                min_similarity: 0.4,
            },
            ..Default::default()
        };
        let sim_file = diff("src/demo.rs", old, new, &sim_opts);
        assert_eq!(sim_file.hunks.len(), 1);
        let sim_rows = sim_file.hunks[0].side_by_side_rows();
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
        let added_cell = sim_rows[1].right.unwrap();
        assert_eq!(
            sim_file.hunks[0]
                .line(added_cell.line_index)
                .unwrap()
                .content,
            "// inserted note"
        );
        for row in &sim_rows[2..5] {
            let left = sim_file.hunks[0]
                .line(row.left.unwrap().line_index)
                .unwrap();
            let right = sim_file.hunks[0]
                .line(row.right.unwrap().line_index)
                .unwrap();
            assert!(left.content.starts_with("fn old_"), "left={}", left.content);
            assert!(
                right.content.starts_with("fn new_"),
                "right={}",
                right.content
            );
            assert!(
                row.similarity.unwrap() > 0.5,
                "similarity={:?}",
                row.similarity
            );
            assert!(!left.highlights.is_empty() && !right.highlights.is_empty());
        }

        let mut pos_opts = sim_opts.clone();
        pos_opts.pairing = PairingHeuristic::Positional;
        let pos_file = diff("src/demo.rs", old, new, &pos_opts);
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
        let pos_first_left = pos_file.hunks[0]
            .line(pos_rows[1].left.unwrap().line_index)
            .unwrap();
        let pos_first_right = pos_file.hunks[0]
            .line(pos_rows[1].right.unwrap().line_index)
            .unwrap();
        assert!(pos_first_left.content.starts_with("fn old_one"));
        assert_eq!(pos_first_right.content, "// inserted note");
        assert!(pos_rows[1].similarity.is_none());

        assert_eq!(sim_file.unified_rows(), pos_file.unified_rows());
        assert_eq!(sim_file.unified_rows().len(), 9);
        assert_eq!(
            sim_file
                .unified_rows()
                .iter()
                .map(|r| r.kind)
                .collect::<Vec<_>>(),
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
        let old = lines_text(40);
        let mut new1: Vec<String> = (1..=40).map(|i| format!("line {i}\n")).collect();
        new1[4] = "changed five\n".into();
        new1[29] = "changed thirty\n".into();
        let new1 = new1.concat();
        let options = DiffOptions {
            context_lines: 0,
            ..Default::default()
        };
        let file1 = diff("f.txt", &old, &new1, &options);
        assert_eq!(file1.hunks.len(), 2);

        let mut old2: Vec<String> = (1..=40).map(|i| format!("line {i}\n")).collect();
        old2.insert(0, "new header line\n".into());
        let old2 = old2.concat();
        let mut new2: Vec<String> = (1..=40).map(|i| format!("line {i}\n")).collect();
        new2.insert(0, "new header v2\n".into());
        new2[5] = "changed five\n".into();
        new2[30] = "changed thirty\n".into();
        let new2 = new2.concat();
        let file2 = diff("f.txt", &old2, &new2, &options);
        assert_eq!(file2.hunks.len(), 3);
        assert_eq!(file1.hunks[0].id, file2.hunks[1].id);
        assert_eq!(file1.hunks[1].id, file2.hunks[2].id);
        assert_ne!(file1.hunks[0].id, file2.hunks[0].id);
    }

    #[test]
    fn diff_bytes_handles_encoding_and_binary() {
        let old = "line one\nline two\n";
        let new = "line one\nline two changed\n";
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
        assert!(bin.is_binary());
        assert!(bin.rows.is_empty());
    }

    #[test]
    fn status_is_inferred_for_added_and_deleted_documents() {
        let empty = TextDocument::from_text("");
        let text = TextDocument::from_text("a\nb\n");
        let added = diff_documents(&empty, &text, &DiffOptions::default());
        assert_eq!(added.status, FileStatus::Added);
        let deleted = diff_documents(&text, &empty, &DiffOptions::default());
        assert_eq!(deleted.status, FileStatus::Deleted);
        let both_empty = diff_documents(&empty, &empty, &DiffOptions::default());
        assert_eq!(both_empty.status, FileStatus::Modified);
        assert!(both_empty.is_identical());
        assert!(both_empty.rows.is_empty());
    }

    #[test]
    fn indent_heuristic_flag_does_not_crash_and_postprocess_runs() {
        let old = "fn a() {\n    x;\n}\n\nfn b() {\n    x;\n}\n";
        let new = "fn a() {\n    x;\n}\n\nfn b() {\n    x;\n    x;\n}\n";
        for indent in [true, false] {
            let opts = DiffOptions {
                indent_heuristic: indent,
                ..Default::default()
            };
            let file = diff("f.rs", old, new, &opts);
            assert_eq!(file.hunks.len(), 1);
            assert_eq!(headers(&file), vec!["@@ -4,4 +4,5 @@"]);
            assert_eq!(file.hunks[0].old_count, 4);
            assert_eq!(file.hunks[0].new_count, 5);
        }
    }

    #[test]
    fn myers_algorithm_produces_valid_hunks() {
        let old = lines_text(10);
        let mut new_lines: Vec<String> = (1..=10).map(|i| format!("line {i}\n")).collect();
        new_lines[2] = "edited three\n".into();
        let new = new_lines.concat();
        let opts = DiffOptions {
            algorithm: DiffAlgorithm::Myers,
            ..Default::default()
        };
        let file = diff("f.txt", &old, &new, &opts);
        assert_eq!(headers(&file), vec!["@@ -1,6 +1,6 @@"]);
    }

    #[test]
    fn alignment_never_leaks_internal_types() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<FileDiff>();
        assert_send_sync::<DiffHunk>();
        let file = diff("f", "a\n", "b\n", &DiffOptions::default());
        let _align: RowAlignment = file.hunks[0].alignment[0].clone();
    }
}

#[cfg(test)]
mod rows_tests {
    use super::*;
    use crate::model::{DiffOptions, DiffRowKind, FileStatus, InlineOptions};
    use std::sync::atomic::AtomicBool;

    fn assert_rows_cover(diff: &FileDiff, old: &TextDocument, new: &TextDocument) {
        let mut old_iter = 0usize;
        let mut new_iter = 0usize;
        for row in &diff.rows {
            match row.kind {
                DiffRowKind::Equal | DiffRowKind::Modified => {
                    assert_eq!(row.left, Some(old_iter));
                    assert_eq!(row.right, Some(new_iter));
                    old_iter += 1;
                    new_iter += 1;
                }
                DiffRowKind::Deleted => {
                    assert_eq!(row.left, Some(old_iter));
                    assert!(row.right.is_none());
                    old_iter += 1;
                }
                DiffRowKind::Added => {
                    assert!(row.left.is_none());
                    assert_eq!(row.right, Some(new_iter));
                    new_iter += 1;
                }
            }
        }
        assert_eq!(old_iter, old.line_count());
        assert_eq!(new_iter, new.line_count());
        for (hunk_index, range) in diff.hunk_row_ranges.iter().enumerate() {
            assert!(range.start < range.end);
            for idx in range.clone() {
                assert_eq!(diff.rows[idx].hunk_index, Some(hunk_index));
            }
        }
        for (idx, row) in diff.rows.iter().enumerate() {
            if let Some(h) = row.hunk_index {
                assert!(diff.hunk_row_ranges[h].contains(&idx));
            }
        }
    }

    #[test]
    fn full_file_rows_cover_both_documents_in_order_across_hunks() {
        let old_lines: Vec<String> = (1..=60).map(|i| format!("line {i}")).collect();
        let mut new_lines = old_lines.clone();
        new_lines[4] = "line 5 updated".into();
        new_lines.remove(14);
        new_lines.remove(14);
        new_lines.insert(30, "inserted after thirty".into());
        new_lines[40] = "line 41 renamed".into();
        let old = TextDocument::from_text(&(old_lines.join("\n") + "\n"));
        let new = TextDocument::from_text(&(new_lines.join("\n") + "\n"));
        let options = DiffOptions::default();
        let file = diff_file("demo.txt", None, FileStatus::Modified, &old, &new, &options);
        assert_eq!(file.hunks.len(), 4);
        assert_rows_cover(&file, &old, &new);
        assert!(!file.is_identical());

        let equal_rows = file
            .rows
            .iter()
            .filter(|r| r.kind == DiffRowKind::Equal)
            .count();
        let modified = file
            .rows
            .iter()
            .filter(|r| r.kind == DiffRowKind::Modified)
            .count();
        let deleted = file
            .rows
            .iter()
            .filter(|r| r.kind == DiffRowKind::Deleted)
            .count();
        let added = file
            .rows
            .iter()
            .filter(|r| r.kind == DiffRowKind::Added)
            .count();
        assert_eq!(modified, 2, "两条修改行应配对为 Modified");
        assert_eq!(file.stats.modified, modified);
        assert_eq!(file.stats.deleted, deleted);
        assert_eq!(file.stats.added, added);
        assert_eq!(file.stats.hunks, 4);
        assert_eq!(equal_rows + modified + deleted + added, file.rows.len());

        // 旧的未变更行在双栏视图中仍按顺序出现；hunk 外的行 hunk_index 为 None。
        let gaps = file.rows.iter().filter(|r| r.hunk_index.is_none()).count();
        assert!(gaps > 0);
    }

    #[test]
    fn rows_cover_added_deleted_and_empty_side_documents() {
        let old = TextDocument::from_text("");
        let new = TextDocument::from_text("one\ntwo\nthree\n");
        let file = diff_file(
            "new.txt",
            None,
            FileStatus::Added,
            &old,
            &new,
            &DiffOptions::default(),
        );
        assert_eq!(file.rows.len(), 3);
        assert!(file.rows.iter().all(|r| r.kind == DiffRowKind::Added));
        assert_rows_cover(&file, &old, &new);

        let file = diff_file(
            "gone.txt",
            None,
            FileStatus::Deleted,
            &new,
            &old,
            &DiffOptions::default(),
        );
        assert_eq!(file.rows.len(), 3);
        assert!(file.rows.iter().all(|r| r.kind == DiffRowKind::Deleted));
        assert_rows_cover(&file, &new, &old);

        let both_empty = TextDocument::from_text("");
        let file = diff_documents(&both_empty, &both_empty, &DiffOptions::default());
        assert!(file.rows.is_empty());
        assert_rows_cover(&file, &both_empty, &both_empty);
    }

    #[test]
    fn rows_carry_inline_highlights_matching_hunk_lines() {
        let old = "fn start() {}\n    let total = 0;\n    let value = compute_total(items);\nfn end() {}\n";
        let new = "fn start() {}\n    let total = 1;\n    let value = compute_total(items, limit);\nfn end() {}\n";
        let old_doc = TextDocument::from_text(old);
        let new_doc = TextDocument::from_text(new);
        let file = diff_file(
            "demo.rs",
            None,
            FileStatus::Modified,
            &old_doc,
            &new_doc,
            &DiffOptions::default(),
        );
        let mut highlighted_rows = 0usize;
        for (idx, row) in file.rows.iter().enumerate() {
            if row.kind != DiffRowKind::Modified {
                continue;
            }
            let hunk_index = row.hunk_index.unwrap();
            let hunk = &file.hunks[hunk_index];
            let left_line = hunk
                .lines
                .iter()
                .find(|l| {
                    l.kind == DiffLineKind::Deleted
                        && l.old_line == Some(row.left.unwrap() as u32 + 1)
                })
                .unwrap();
            let right_line = hunk
                .lines
                .iter()
                .find(|l| {
                    l.kind == DiffLineKind::Added
                        && l.new_line == Some(row.right.unwrap() as u32 + 1)
                })
                .unwrap();
            assert_eq!(row.left_highlights, left_line.highlights);
            assert_eq!(row.right_highlights, right_line.highlights);
            if !row.left_highlights.is_empty() || !row.right_highlights.is_empty() {
                highlighted_rows += 1;
                // 高亮范围必须位于字符边界且可切片。
                let old_text = old_doc.line(row.left.unwrap()).unwrap();
                let new_text = new_doc.line(row.right.unwrap()).unwrap();
                for r in &row.left_highlights {
                    assert!(old_text.is_char_boundary(r.start as usize));
                    assert!(old_text.is_char_boundary(r.end as usize));
                }
                for r in &row.right_highlights {
                    assert!(new_text.is_char_boundary(r.start as usize));
                    assert!(new_text.is_char_boundary(r.end as usize));
                }
                let _ = idx;
            }
        }
        assert_eq!(highlighted_rows, 2);
    }

    #[test]
    fn whitespace_only_pair_helper_distinguishes_glyph_diff() {
        let old = "let x = 1;  \nlet y = 2;\n";
        let new = "let x = 1;\nlet y = 3;\n";
        let old_doc = TextDocument::from_text(old);
        let new_doc = TextDocument::from_text(new);
        let options = DiffOptions {
            context_lines: 0,
            ..Default::default()
        };
        let file = diff_file(
            "ws.rs",
            None,
            FileStatus::Modified,
            &old_doc,
            &new_doc,
            &options,
        );
        let whitespace_row = file
            .rows
            .iter()
            .position(|r| r.kind == DiffRowKind::Modified && r.left == Some(0))
            .unwrap();
        let real_row = file
            .rows
            .iter()
            .position(|r| r.kind == DiffRowKind::Modified && r.left == Some(1))
            .unwrap();
        assert!(file.row_is_whitespace_only(whitespace_row, &old_doc, &new_doc));
        assert!(!file.row_is_whitespace_only(real_row, &old_doc, &new_doc));
        assert!(!file.row_is_whitespace_only(999, &old_doc, &new_doc));

        // 忽略空白后空白修改行成为 Equal 行，辅助函数仍能识别出仅空白差异。
        let ignored_options = DiffOptions {
            ignore_whitespace: true,
            ..Default::default()
        };
        let ignored = diff_file(
            "ws.rs",
            None,
            FileStatus::Modified,
            &old_doc,
            &new_doc,
            &ignored_options,
        );
        let equal_row = ignored
            .rows
            .iter()
            .position(|r| r.kind == DiffRowKind::Equal && r.left == Some(0))
            .unwrap();
        assert!(ignored.row_is_whitespace_only(equal_row, &old_doc, &new_doc));
    }

    #[test]
    fn inline_highlight_skips_lines_over_max_line_bytes() {
        let mut old_content = String::from("let value = ");
        old_content.push_str(&"a".repeat(120));
        old_content.push(';');
        let new_content = old_content.replacen("aaaa;", "aaab;", 1);
        let old_doc = TextDocument::from_text(&format!("{old_content}\n"));
        let new_doc = TextDocument::from_text(&format!("{new_content}\n"));

        let mut options = DiffOptions::default();
        options.inline.max_line_bytes = 64;
        let skipped = diff_file(
            "long.txt",
            None,
            FileStatus::Modified,
            &old_doc,
            &new_doc,
            &options,
        );
        assert_eq!(skipped.hunks.len(), 1);
        assert!(
            skipped
                .rows
                .iter()
                .all(|r| r.left_highlights.is_empty() && r.right_highlights.is_empty())
        );

        options.inline = InlineOptions::default();
        let highlighted = diff_file(
            "long.txt",
            None,
            FileStatus::Modified,
            &old_doc,
            &new_doc,
            &options,
        );
        assert!(
            highlighted
                .rows
                .iter()
                .any(|r| !r.right_highlights.is_empty())
        );
    }

    #[test]
    fn cancellation_returns_error_when_flag_is_set() {
        let old = TextDocument::from_text("a\nb\n");
        let new = TextDocument::from_text("a\nc\n");
        let cancel = AtomicBool::new(true);
        let result = diff_documents_cancellable(&old, &new, &DiffOptions::default(), &cancel);
        assert_eq!(result, Err(DiffError::Cancelled));

        let cancel = AtomicBool::new(false);
        let ok = diff_documents_cancellable(&old, &new, &DiffOptions::default(), &cancel);
        assert!(ok.is_ok());
    }
}
