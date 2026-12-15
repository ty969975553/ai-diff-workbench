//! Diff 数据模型（spec §13）。
//!
//! GUI 只接触本模块的纯数据结构；`gix-imara-diff`、`similar`、`syntect` 的类型
//! 永远不会越过 crate 边界。一次 Diff 同时产出：
//! - [`DiffHunk`] / [`DiffLine`]：unified 视图与批注/Apply 所需的分块模型；
//! - [`FileDiff::rows`]：覆盖左右两个完整文件、按行有序的 Lenz 风格双栏行对齐；
//! - [`FileDiff::hunk_row_ranges`]：hunk 到双栏行区间的导航表；
//! - [`UnifiedRow`]：由同一份 hunk 数据派生的 Unified 视图行。

/// 文件级状态。任一侧被视为二进制时不产生行级 Diff，状态为 [`FileStatus::Binary`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileStatus {
    /// 新增文件（旧侧为空）。
    Added,
    /// 删除文件（新侧为空）。
    Deleted,
    /// 修改文件。
    Modified,
    /// 重命名（`old_path` 记录旧路径；由 Git 后端识别后传入）。
    Renamed,
    /// 复制（`old_path` 记录来源路径；由 Git 后端识别后传入）。
    Copied,
    /// 二进制文件，无行级内容。
    Binary,
}

/// Unified 模型中的行类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    /// 未变更的上下文行。
    Context,
    /// 被删除的行（旧侧存在）。
    Deleted,
    /// 被添加的行（新侧存在）。
    Added,
}

/// 行内强调区间：`content` 中的 UTF-8 字节范围，端点均位于字符边界。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InlineChange {
    /// 起始字节偏移（包含）。
    pub start: u32,
    /// 结束字节偏移（不包含）。
    pub end: u32,
}

impl InlineChange {
    /// 由字节偏移构造区间；调用方保证 `start <= end` 且位于字符边界。
    pub fn new(start: usize, end: usize) -> Self {
        InlineChange {
            start: start as u32,
            end: end as u32,
        }
    }

    /// 以 `Range<usize>` 形式返回区间，便于切片索引。
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }

    /// 是否为空区间（`start >= end`）。
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// Hunk 中的一行（unified 顺序：上下文 / 删除块 / 添加块）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    /// 行类型。
    pub kind: DiffLineKind,
    /// 旧文件中的 1-based 行号（上下文与删除行有值）。
    pub old_line: Option<u32>,
    /// 新文件中的 1-based 行号（上下文与添加行有值）。
    pub new_line: Option<u32>,
    /// 行内容，不含行终止符（CR / LF / CRLF）。
    pub content: String,
    /// 行内高亮区间（相对 `content` 的 UTF-8 字节偏移）；无高亮时为空。
    pub highlights: Vec<InlineChange>,
}

/// Hunk 内部并排行类型（保留自调研原型，供 hunk 局部视图使用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SideBySideRowKind {
    /// 左右相同的上下文行。
    Context,
    /// 配对后的修改行。
    Modified,
    /// 仅旧侧存在的删除行。
    Deleted,
    /// 仅新侧存在的添加行。
    Added,
}

/// 对齐项：以 [`DiffHunk::lines`] 的下标表示的一行并排对齐。
#[derive(Debug, Clone, PartialEq)]
pub struct RowAlignment {
    /// 并排行的类型。
    pub kind: SideBySideRowKind,
    /// 旧侧行在 `DiffHunk::lines` 中的下标。
    pub left: Option<usize>,
    /// 新侧行在 `DiffHunk::lines` 中的下标。
    pub right: Option<usize>,
    /// `Modified` 行的相似度（0..=1），其他行为 `None`。
    pub similarity: Option<f32>,
}

/// Hunk 局部并排行：左右单元格由 [`SideBySideCell`] 描述。
#[derive(Debug, Clone, PartialEq)]
pub struct SideBySideRow {
    /// 并排行类型。
    pub kind: SideBySideRowKind,
    /// 旧侧 1-based 行号；仅旧侧为占位行时为 `None`。
    pub old_line: Option<u32>,
    /// 新侧 1-based 行号；仅新侧为占位行时为 `None`。
    pub new_line: Option<u32>,
    /// 旧侧单元格；`None` 表示占位行（filler）。
    pub left: Option<SideBySideCell>,
    /// 新侧单元格；`None` 表示占位行（filler）。
    pub right: Option<SideBySideCell>,
    /// `Modified` 行的相似度（0..=1）。
    pub similarity: Option<f32>,
}

/// Hunk 局部并排行的单元格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SideBySideCell {
    /// 该侧 1-based 行号。
    pub line_no: u32,
    /// 对应 [`DiffHunk::lines`] 的下标，通过 [`DiffHunk::line`] 读取内容与高亮。
    pub line_index: usize,
}

/// 一个带上下文、行内高亮与稳定 ID 的 hunk。
///
/// `old_start` / `new_start` 遵循 git unified diff 约定：1-based；当对应
/// `count == 0` 时，`start` 表示空范围之前那一行的行号（文件开头为 0）。
/// [`DiffHunk::header`] 按 git 格式输出 `@@ -a,b +c,d @@`。
#[derive(Debug, Clone, PartialEq)]
pub struct DiffHunk {
    /// 稳定 ID：只哈希路径与被修改行（不含行号与上下文），详见 `hunk_id` 模块。
    pub id: String,
    /// 旧侧起始行号（git 约定，见类型文档）。
    pub old_start: u32,
    /// 旧侧行数。
    pub old_count: u32,
    /// 新侧起始行号（git 约定，见类型文档）。
    pub new_start: u32,
    /// 新侧行数。
    pub new_count: u32,
    /// unified 顺序的行列表。
    pub lines: Vec<DiffLine>,
    /// hunk 局部的并排行对齐（相对 `lines` 下标）。
    pub alignment: Vec<RowAlignment>,
}

impl DiffHunk {
    /// 按 git 格式格式化 hunk 头：`@@ -a,b +c,d @@`（`count == 1` 时省略 `,1`）。
    pub fn header(&self) -> String {
        format!(
            "@@ -{} +{} @@",
            format_hunk_range(self.old_start, self.old_count),
            format_hunk_range(self.new_start, self.new_count)
        )
    }

    /// 由 [`DiffHunk::alignment`] 构造 hunk 局部的并排行列表。
    ///
    /// 缺失行号（理论上不会出现）时对应单元格为占位行，不会 panic。
    pub fn side_by_side_rows(&self) -> Vec<SideBySideRow> {
        self.alignment
            .iter()
            .map(|a| {
                let left = a.left.and_then(|idx| {
                    let line = self.lines.get(idx)?;
                    let line_no = line.old_line?;
                    Some(SideBySideCell {
                        line_no,
                        line_index: idx,
                    })
                });
                let right = a.right.and_then(|idx| {
                    let line = self.lines.get(idx)?;
                    let line_no = line.new_line?;
                    Some(SideBySideCell {
                        line_no,
                        line_index: idx,
                    })
                });
                SideBySideRow {
                    kind: a.kind,
                    old_line: left.map(|c| c.line_no),
                    new_line: right.map(|c| c.line_no),
                    left,
                    right,
                    similarity: a.similarity,
                }
            })
            .collect()
    }

    /// 按下标读取 hunk 中的一行；越界返回 `None`。
    pub fn line(&self, index: usize) -> Option<&DiffLine> {
        self.lines.get(index)
    }
}

/// 格式化 git hunk 头的一侧范围。
pub(crate) fn format_hunk_range(start: u32, count: u32) -> String {
    if count == 1 {
        format!("{start}")
    } else {
        format!("{start},{count}")
    }
}

/// 全文件双栏行类型（Lenz 风格查看器的行模型）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffRowKind {
    /// 左右相同（包括 hunk 内的上下文行与 hunk 之间未变更的行）。
    Equal,
    /// 左右配对后的修改行（左右都非占位）。
    Modified,
    /// 仅旧侧存在（右侧为占位行 / filler）。
    Deleted,
    /// 仅新侧存在（左侧为占位行 / filler）。
    Added,
}

/// 全文件双栏对齐中的一行。
///
/// `left` / `right` 是 `TextDocument` 中 0-based 的行下标；占位一侧为 `None`。
/// 全文件所有行按顺序恰好出现一次：`left` 非空的行依次覆盖旧文件
/// `0..old.line_count()`，`right` 非空的行依次覆盖新文件 `0..new.line_count()`。
#[derive(Debug, Clone, PartialEq)]
pub struct DiffRow {
    /// 行类型。
    pub kind: DiffRowKind,
    /// 旧文件（左侧）0-based 行下标；占位行时为 `None`。
    pub left: Option<usize>,
    /// 新文件（右侧）0-based 行下标；占位行时为 `None`。
    pub right: Option<usize>,
    /// 所属 hunk 下标；hunk 外的未变更行为 `None`。
    pub hunk_index: Option<usize>,
    /// 左侧行内高亮区间（UTF-8 字节范围，相对旧文件该行内容）。
    pub left_highlights: Vec<InlineChange>,
    /// 右侧行内高亮区间（UTF-8 字节范围，相对新文件该行内容）。
    pub right_highlights: Vec<InlineChange>,
    /// `Modified` 行的相似度（0..=1）。
    pub similarity: Option<f32>,
}

/// Unified 视图中的一行，由 [`FileDiff::unified_rows`] 从 hunk 数据派生。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedRow {
    /// 行类型。
    pub kind: DiffLineKind,
    /// 旧侧 1-based 行号。
    pub old_line: Option<u32>,
    /// 新侧 1-based 行号。
    pub new_line: Option<u32>,
    /// 所属 hunk 下标。
    pub hunk_index: usize,
    /// 在 `FileDiff::hunks[hunk_index].lines` 中的下标。
    pub line_index: usize,
}

/// Diff 统计信息（按全文件双栏行计数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiffStats {
    /// 纯新增行数（`Added` 行）。
    pub added: usize,
    /// 纯删除行数（`Deleted` 行）。
    pub deleted: usize,
    /// 配对的修改行数（`Modified` 行）。
    pub modified: usize,
    /// hunk 数量。
    pub hunks: usize,
}

/// 一次完整文件 Diff 的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct FileDiff {
    /// 文件路径（用于稳定 hunk ID 与 UI 显示）。
    pub path: String,
    /// 旧路径（重命名 / 复制时由调用方提供）。
    pub old_path: Option<String>,
    /// 文件状态。
    pub status: FileStatus,
    /// 带上下文的 hunk 列表。
    pub hunks: Vec<DiffHunk>,
    /// 覆盖左右完整文件的双栏行对齐（按行有序，供虚拟化渲染按下标读取）。
    pub rows: Vec<DiffRow>,
    /// hunk -> 行区间表，与 `hunks` 一一对应；区间包含该 hunk 的上下文行。
    pub hunk_row_ranges: Vec<std::ops::Range<usize>>,
    /// 统计信息。
    pub stats: DiffStats,
}

impl FileDiff {
    /// 两侧内容是否完全相同（没有任何 hunk）。
    pub fn is_identical(&self) -> bool {
        self.hunks.is_empty()
    }

    /// 是否为二进制文件 Diff。
    pub fn is_binary(&self) -> bool {
        self.status == FileStatus::Binary
    }

    /// 按下标读取双栏行；越界返回 `None`。
    pub fn row(&self, index: usize) -> Option<&DiffRow> {
        self.rows.get(index)
    }

    /// 取 hunk 对应的双栏行区间；下标越界返回 `None`。
    pub fn hunk_row_range(&self, hunk_index: usize) -> Option<std::ops::Range<usize>> {
        self.hunk_row_ranges.get(hunk_index).cloned()
    }

    /// 由同一份 hunk 数据派生 Unified 视图行（顺序即 git unified 顺序）。
    pub fn unified_rows(&self) -> Vec<UnifiedRow> {
        let mut rows = Vec::new();
        for (hunk_index, hunk) in self.hunks.iter().enumerate() {
            for (line_index, line) in hunk.lines.iter().enumerate() {
                rows.push(UnifiedRow {
                    kind: line.kind,
                    old_line: line.old_line,
                    new_line: line.new_line,
                    hunk_index,
                    line_index,
                });
            }
        }
        rows
    }

    /// 通过 [`UnifiedRow`] 取对应的 [`DiffLine`]（内容与高亮）。
    pub fn unified_line(&self, row: &UnifiedRow) -> Option<&DiffLine> {
        self.hunks.get(row.hunk_index)?.lines.get(row.line_index)
    }

    /// 判断指定双栏行是否为「仅空白差异」的配对行。
    ///
    /// 只要左右两侧都有行内容，且两侧文本只差空白（例如 `Modified` 的空白修改行，
    /// 或启用 `ignore_whitespace` 后成为 `Equal` 的行）就返回 `true`；占位行、
    /// 两侧完全相同或存在非空白差异时返回 `false`。空白字符集与 git `-w` 一致：
    /// 空格、`\t`、`\n`、`\r`、`\x0b`、`\x0c`。
    pub fn row_is_whitespace_only(
        &self,
        row_index: usize,
        old: &crate::text::TextDocument,
        new: &crate::text::TextDocument,
    ) -> bool {
        let Some(row) = self.rows.get(row_index) else {
            return false;
        };
        let (Some(left), Some(right)) = (row.left, row.right) else {
            return false;
        };
        let (Some(old_line), Some(new_line)) = (old.line(left), new.line(right)) else {
            return false;
        };
        is_whitespace_only_change(old_line, new_line)
    }
}

/// 文件状态是否二进制。
impl FileStatus {
    /// 是否为二进制状态。
    pub fn is_binary(self) -> bool {
        matches!(self, FileStatus::Binary)
    }
}

/// 判断两行是否只差空白字符（旧侧或新侧任一非空白差异即 `false`）。
///
/// 相同文本返回 `false`（不存在差异）；比较前去除与 git `-w` 相同的 ASCII
/// 空白集合。用于 UI 自行绘制空白字符标记（spec §3.2 第 17 项）。
pub fn is_whitespace_only_change(old: &str, new: &str) -> bool {
    if old == new {
        return false;
    }
    let old_norm: String = old.chars().filter(|c| !is_git_space(*c)).collect();
    let new_norm: String = new.chars().filter(|c| !is_git_space(*c)).collect();
    old_norm == new_norm
}

/// 与 git `-w` 一致的空白字符集合。
pub(crate) fn is_git_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// 行级 Diff 算法（仅暴露这两种，GUI 不接触 `gix-imara-diff` 的枚举）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiffAlgorithm {
    /// git 默认的 Histogram 算法。
    #[default]
    Histogram,
    /// Myers 算法（配合缩进启发式后处理）。
    Myers,
}

/// 变更块内删除行与添加行如何配对为双栏行。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PairingHeuristic {
    /// 第 i 条删除行与第 i 条添加行配对，多余行成为占位行。
    Positional,
    /// 保序的加权 LCS（无 gap 惩罚），只配对相似度不低于 `min_similarity`
    /// 的行；块内 `m * n > MAX_PAIR_CELLS` 时回退为 [`PairingHeuristic::Positional`]。
    Similarity {
        /// 配对所需的最小相似度（0..=1）。
        min_similarity: f32,
    },
}

impl Default for PairingHeuristic {
    fn default() -> Self {
        PairingHeuristic::Similarity {
            min_similarity: 0.4,
        }
    }
}

/// 行内（within-line）高亮的切分模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineMode {
    /// Unicode 词边界（UAX #29）：标识符、标点、CJK 单字各自成词，默认模式。
    Word,
    /// Unicode 标量值（每个 `char` 一个 token）。
    Char,
    /// 扩展字素簇（emoji ZWJ 序列 / 肤色修饰符保持整体）。
    Grapheme,
    /// 关闭行内高亮。
    Off,
}

/// 行内 Diff 选项。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineOptions {
    /// 切分模式；默认 [`InlineMode::Word`]。
    pub mode: InlineMode,
    /// 低于该相似度的行对不生成行内高亮（整行视为替换）；默认 0.4。
    pub min_similarity: f32,
    /// 任一侧行内容超过该 UTF-8 字节数时跳过行内高亮（大行保护）；
    /// 默认 [`DEFAULT_INLINE_MAX_LINE_BYTES`]。
    pub max_line_bytes: usize,
}

/// 默认的「超过该字节数则跳过行内高亮」阈值：10,000 字节（大行保护）。
pub const DEFAULT_INLINE_MAX_LINE_BYTES: usize = 10_000;

impl Default for InlineOptions {
    fn default() -> Self {
        InlineOptions {
            mode: InlineMode::Word,
            min_similarity: 0.4,
            max_line_bytes: DEFAULT_INLINE_MAX_LINE_BYTES,
        }
    }
}

/// 计算一次 Diff 的全部选项。
#[derive(Debug, Clone, PartialEq)]
pub struct DiffOptions {
    /// 行级算法；默认 Histogram。
    pub algorithm: DiffAlgorithm,
    /// 每个变更两侧保留的上下文行数（git `-U`）；默认 3。
    pub context_lines: u32,
    /// 是否使用 imara 的缩进滑块启发式后处理；默认 `true`。
    pub indent_heuristic: bool,
    /// 忽略全部空白后再比较（git `-w` 语义）；显示仍用原文。
    pub ignore_whitespace: bool,
    /// 忽略行终止符差异（CRLF / LF / CR / 缺少末尾换行视为相同）；
    /// 显示仍保留原文。
    pub ignore_eol: bool,
    /// 双栏配对的启发式；默认 [`PairingHeuristic::Similarity`]（0.4）。
    pub pairing: PairingHeuristic,
    /// 行内高亮选项；默认 Word / 0.4 / 10,000 字节。
    pub inline: InlineOptions,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions {
            algorithm: DiffAlgorithm::Histogram,
            context_lines: 3,
            indent_heuristic: true,
            ignore_whitespace: false,
            ignore_eol: false,
            pairing: PairingHeuristic::default(),
            inline: InlineOptions::default(),
        }
    }
}

/// Diff 计算错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiffError {
    /// 计算被调用方通过取消标志中止。
    #[error("diff was cancelled")]
    Cancelled,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_change_range_and_empty() {
        let change = InlineChange::new(2, 5);
        assert_eq!(change.range(), 2..5);
        assert!(!change.is_empty());
        assert!(InlineChange::new(2, 2).is_empty());
    }

    #[test]
    fn whitespace_only_change_detection() {
        assert!(is_whitespace_only_change("let x = 1;", "let  x  =  1;\t"));
        assert!(is_whitespace_only_change("a b", "ab"));
        assert!(!is_whitespace_only_change("same", "same"));
        assert!(!is_whitespace_only_change("let x = 1;", "let x = 2;"));
        assert!(!is_whitespace_only_change("a", "b"));
    }

    #[test]
    fn hunk_header_formatting_matches_git() {
        let hunk = DiffHunk {
            id: String::new(),
            old_start: 2,
            old_count: 1,
            new_start: 2,
            new_count: 0,
            lines: Vec::new(),
            alignment: Vec::new(),
        };
        assert_eq!(hunk.header(), "@@ -2 +2,0 @@");
        let hunk_multi = DiffHunk {
            old_count: 3,
            new_count: 4,
            ..hunk
        };
        assert_eq!(hunk_multi.header(), "@@ -2,3 +2,4 @@");
    }

    #[test]
    fn side_by_side_rows_skip_missing_line_numbers() {
        let hunk = DiffHunk {
            id: "id".into(),
            old_start: 1,
            old_count: 1,
            new_start: 1,
            new_count: 1,
            lines: vec![
                DiffLine {
                    kind: DiffLineKind::Deleted,
                    old_line: Some(1),
                    new_line: None,
                    content: "old".into(),
                    highlights: Vec::new(),
                },
                DiffLine {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(1),
                    content: "new".into(),
                    highlights: Vec::new(),
                },
            ],
            alignment: vec![RowAlignment {
                kind: SideBySideRowKind::Modified,
                left: Some(0),
                right: Some(1),
                similarity: Some(0.5),
            }],
        };
        let rows = hunk.side_by_side_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].old_line, Some(1));
        assert_eq!(rows[0].new_line, Some(1));
        assert!(hunk.line(0).is_some());
        assert!(hunk.line(9).is_none());
    }

    #[test]
    fn default_options_are_sensible() {
        let opts = DiffOptions::default();
        assert_eq!(opts.algorithm, DiffAlgorithm::Histogram);
        assert_eq!(opts.context_lines, 3);
        assert!(opts.indent_heuristic);
        assert!(!opts.ignore_whitespace);
        assert!(!opts.ignore_eol);
        assert_eq!(
            opts.pairing,
            PairingHeuristic::Similarity {
                min_similarity: 0.4
            }
        );
        assert_eq!(opts.inline.mode, InlineMode::Word);
        assert_eq!(opts.inline.min_similarity, 0.4);
        assert_eq!(opts.inline.max_line_bytes, DEFAULT_INLINE_MAX_LINE_BYTES);
    }
}
