//! Public diff model (spec section 13).
//!
//! Nothing in this module (nor anything a GUI needs to touch) mentions
//! `imara_diff`, `gix_imara_diff` or `similar` types. The diff engine
//! translates library output into these plain data structures.

/// File-level status. `Binary` is used when either side is detected as binary
/// (NUL byte in the first 8 KiB) and therefore no line diff is produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    Binary,
}

/// Kind of a line in the unified / model representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Context,
    Deleted,
    Added,
}

/// Byte range (UTF-8 boundaries) inside [`DiffLine::content`] that should be
/// emphasized as an inline change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InlineChange {
    pub start: u32,
    pub end: u32,
}

impl InlineChange {
    pub fn new(start: usize, end: usize) -> Self {
        debug_assert!(start <= end);
        debug_assert!(end <= u32::MAX as usize);
        InlineChange {
            start: start as u32,
            end: end as u32,
        }
    }

    pub fn range(&self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }

    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// One line of a hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    /// 1-based line number in the old file (present for context and deleted lines).
    pub old_line: Option<u32>,
    /// 1-based line number in the new file (present for context and added lines).
    pub new_line: Option<u32>,
    /// Line text without its line terminator (CR / LF / CRLF).
    pub content: String,
    /// Inline emphasis ranges, as UTF-8 byte offsets into `content`.
    /// Empty for context lines, unpaired added/deleted lines, or when inline
    /// diffing was suppressed (too different / disabled).
    pub highlights: Vec<InlineChange>,
}

/// Side-by-side row classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SideBySideRowKind {
    Context,
    Modified,
    Deleted,
    Added,
}

/// Alignment entry: one side-by-side row expressed as indices into
/// [`DiffHunk::lines`]. Stored on the hunk so that both the side-by-side view
/// and the unified view are derived from the same single diff computation.
#[derive(Debug, Clone, PartialEq)]
pub struct RowAlignment {
    pub kind: SideBySideRowKind,
    /// Index into `DiffHunk::lines` of the old-side line (context or deleted).
    pub left: Option<usize>,
    /// Index into `DiffHunk::lines` of the new-side line (context or added).
    pub right: Option<usize>,
    /// Similarity score (0..=1) for `Modified` rows, `None` otherwise.
    pub similarity: Option<f32>,
}

/// Side-by-side row: left (old) cell and right (new) cell, either of which may
/// be a filler (`None`) for pure deletions/additions.
#[derive(Debug, Clone, PartialEq)]
pub struct SideBySideRow {
    pub kind: SideBySideRowKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub left: Option<SideBySideCell>,
    pub right: Option<SideBySideCell>,
    pub similarity: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SideBySideCell {
    /// 1-based line number on this side.
    pub line_no: u32,
    /// Index into [`DiffHunk::lines`]; use [`DiffHunk::line`] to read content/highlights.
    pub line_index: usize,
}

/// Unified-view row derived from the same model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedRow {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// Index into [`DiffHunk::lines`].
    pub line_index: usize,
}

/// A hunk with context lines, inline highlights and a stable ID.
///
/// `old_start`/`new_start` follow git's unified-diff convention: they are
/// 1-based, except when the corresponding count is 0, in which case `start`
/// is the 1-based line number *after* which the empty range sits (0 for the
/// start of a file). `header()` formats them exactly like git does.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffHunk {
    pub id: String,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<DiffLine>,
    /// Side-by-side pairing for this hunk (an addition to spec section 13's
    /// minimal struct so both view models come from one alignment pass).
    pub alignment: Vec<RowAlignment>,
}

impl DiffHunk {
    /// Formats the hunk header range part like git: `@@ -a,b +c,d @@`
    /// (`",1"` is omitted by git and by us; `",0"` is kept).
    pub fn header(&self) -> String {
        format!(
            "@@ -{} +{} @@",
            format_hunk_range(self.old_start, self.old_count),
            format_hunk_range(self.new_start, self.new_count)
        )
    }

    /// Builds side-by-side rows from `self.alignment`.
    pub fn side_by_side_rows(&self) -> Vec<SideBySideRow> {
        self.alignment
            .iter()
            .map(|a| {
                let left = a.left.map(|idx| {
                    let line = &self.lines[idx];
                    SideBySideCell {
                        line_no: line.old_line.expect("left alignment cell must have old_line"),
                        line_index: idx,
                    }
                });
                let right = a.right.map(|idx| {
                    let line = &self.lines[idx];
                    SideBySideCell {
                        line_no: line.new_line.expect("right alignment cell must have new_line"),
                        line_index: idx,
                    }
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

    /// Builds unified rows from the same `self.lines` (which are already in
    /// git unified order: context / deleted block / added block).
    pub fn unified_rows(&self) -> Vec<UnifiedRow> {
        self.lines
            .iter()
            .enumerate()
            .map(|(line_index, line)| UnifiedRow {
                kind: line.kind,
                old_line: line.old_line,
                new_line: line.new_line,
                line_index,
            })
            .collect()
    }

    pub fn line(&self, index: usize) -> &DiffLine {
        &self.lines[index]
    }
}

/// Formats one side of a git hunk header.
pub(crate) fn format_hunk_range(start: u32, count: u32) -> String {
    if count == 1 {
        format!("{start}")
    } else {
        format!("{start},{count}")
    }
}

/// Complete diff for one file.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub hunks: Vec<DiffHunk>,
}

impl DiffFile {
    pub fn is_binary(&self) -> bool {
        self.status == FileStatus::Binary
    }
}

/// Available line-diff algorithms. Only these two are exposed to callers;
/// the GUI never sees `imara_diff::Algorithm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffAlgorithm {
    Histogram,
    Myers,
}

impl Default for DiffAlgorithm {
    fn default() -> Self {
        DiffAlgorithm::Histogram
    }
}

/// How deleted and added lines inside one change block are paired into
/// side-by-side rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PairingHeuristic {
    /// Pair the i-th deleted line with the i-th added line, then emit the
    /// remaining lines as filler rows.
    Positional,
    /// Order-preserving alignment (weighted LCS / Needleman-Wunsch without
    /// gap penalty) that only pairs lines whose similarity is at least
    /// `min_similarity`. Falls back to positional pairing when the block is
    /// larger than the configured DP cap.
    Similarity { min_similarity: f32 },
}

impl Default for PairingHeuristic {
    fn default() -> Self {
        PairingHeuristic::Similarity {
            min_similarity: 0.4,
        }
    }
}

/// Tokenisation used for inline (within-line) highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineMode {
    /// Unicode word boundaries (UAX #29): identifiers, punctuation and CJK
    /// ideographs are separate tokens; whitespace runs are tokens too.
    Word,
    /// Unicode scalar values (one token per `char`).
    Char,
    /// Extended grapheme clusters (keeps emoji ZWJ sequences / skin-tone
    /// modifiers together).
    Grapheme,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineOptions {
    pub enabled: bool,
    pub mode: InlineMode,
    /// If the pair's similarity is below this ratio, no inline highlights are
    /// produced ("too different -> no inline highlight").
    pub min_similarity: f32,
}

impl Default for InlineOptions {
    fn default() -> Self {
        InlineOptions {
            enabled: true,
            mode: InlineMode::Word,
            min_similarity: 0.4,
        }
    }
}

/// All options for computing a diff.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffOptions {
    pub algorithm: DiffAlgorithm,
    /// Number of context lines around each change (git `-U`). Default 3.
    pub context_lines: u32,
    /// Run imara-diff's post-processing with the indentation slider heuristic
    /// (when false, post-processing still runs but with `NoSliderHeuristic`).
    pub indent_heuristic: bool,
    /// Ignore all whitespace when comparing lines (git `-w` semantics: spaces,
    /// tabs, CR/LF and a missing final newline are ignored). Display text is
    /// still the original text.
    pub ignore_whitespace: bool,
    /// Ignore line-ending style: CRLF, LF, lone CR and a missing final
    /// terminator all compare equal (`content` only), matching
    /// `git diff --ignore-cr-at-eol` on LF/CRLF files. Display text and
    /// original terminators are preserved.
    pub ignore_eol: bool,
    pub pairing: PairingHeuristic,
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
