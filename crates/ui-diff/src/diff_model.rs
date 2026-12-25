//! 与 GPUI 无关的 Diff Viewer 视图模型（[`DiffViewModel`]）。
//!
//! 所有显示模式、行映射、选区、Hunk 导航与决策、查找、滚动锚点与状态机逻辑都在这里，
//! 可以在普通单元测试中完整验证；GPUI 视图（[`crate::diff_view::DiffView`]）只负责把
//! 模型渲染为元素并把用户输入转发回来。
//!
//! 本模块只依赖标准库、[`crate::model`] 的查找实现与 `rw-diff-engine` 的领域类型，
//! 不引入任何 GPUI 类型。

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use rw_diff_engine::{
    DiffLine, DiffOptions, DiffRow, DiffRowKind, FileDiff, HighlightedDocument, InlineChange,
    InlineMode, SyntaxSpan, TextDocument, UnifiedRow,
};

use crate::decisions::{HunkDecision, HunkDecisionChange, HunkDecisionSet};
use crate::model::{
    DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE_PX, FONT_SIZE_STEP_PX, MAX_FONT_SIZE_PX,
    MIN_FONT_SIZE_PX, char_width_px, find_matches,
};

/// 水平滚动范围估算中额外的左侧代码内边距与尾部留白（逻辑像素）。
const HORIZONTAL_PADDING_PX: f32 = 36.0;
/// 行号栏宽度（与 `diff_render::GUTTER_WIDTH_PX` 保持一致）。
const GUTTER_WIDTH_PX: f32 = 64.0;
/// Unified 模式增删标记列宽度（与 `diff_render::UNIFIED_MARKER_WIDTH_PX` 保持一致）。
const UNIFIED_MARKER_WIDTH_PX: f32 = 18.0;
/// 双栏 / 独立 / 统一模式两栏之间的分隔线宽度（与 `diff_render` 保持一致）。
const PANE_DIVIDER_WIDTH_PX: f32 = 1.0;
/// 默认左右分栏比例（左栏占可用宽度的比例）。
pub const DEFAULT_SPLIT_RATIO: f32 = 0.5;
/// 分栏比例允许范围（左栏最少占 20%、最多占 80%）。
pub const MIN_SPLIT_RATIO: f32 = 0.2;
/// 分栏比例允许范围上限。
pub const MAX_SPLIT_RATIO: f32 = 0.8;
/// 单个窗格最小宽度（像素）；窗口足够宽时用它限制分隔条拖动范围。
pub const MIN_PANE_WIDTH_PX: f32 = 240.0;
/// 键盘左右方向键与滚动条箭头按钮的单次水平滚动步长（显示列数）。
pub const HORIZONTAL_STEP_CHARS: f32 = 4.0;
/// 点击水平滚动条轨道空白处时的翻页比例（占该栏可见代码宽度）。
const HORIZONTAL_PAGE_FRACTION: f32 = 0.88;

/// 水平滚动所属的窗格；双栏 / 独立模式左右各一份，统一模式一份。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffPane {
    /// 左侧 / 旧版本窗格。
    Left,
    /// 右侧 / 新版本窗格。
    Right,
    /// 统一视图（Unified）窗格。
    Unified,
}

impl DiffPane {
    /// 内部数组下标。
    const fn index(self) -> usize {
        match self {
            DiffPane::Left => 0,
            DiffPane::Right => 1,
            DiffPane::Unified => 2,
        }
    }

    /// 元素 ID 与日志使用的稳定短标签。
    pub const fn label(self) -> &'static str {
        match self {
            DiffPane::Left => "left",
            DiffPane::Right => "right",
            DiffPane::Unified => "unified",
        }
    }
}

/// 视口懒语法高亮的默认上下预取边距（行）。
pub const DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES: usize = 40;
/// 视口懒语法高亮请求在可见区间之外额外预取的块大小（行）。
pub const DEFAULT_SYNTAX_PREFETCH_LINES: usize = 128;

/// 差异所属的一侧（文档侧）。左侧是原始文档，右侧是新文档。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DiffSide {
    /// 左侧 / 旧版本（Original）。
    Left,
    /// 右侧 / 新版本（Modified）。
    Right,
}

impl DiffSide {
    /// 另一侧。
    pub fn opposite(self) -> Self {
        match self {
            DiffSide::Left => DiffSide::Right,
            DiffSide::Right => DiffSide::Left,
        }
    }

    /// 简短标签（`"left"` / `"right"`）。
    pub fn label(self) -> &'static str {
        match self {
            DiffSide::Left => "left",
            DiffSide::Right => "right",
        }
    }
}

/// Diff Viewer 的显示模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffDisplayMode {
    /// 双栏同步模式（默认）：单个虚拟化列表，左右由对齐填充行保持同行。
    SideBySide,
    /// 独立滚动模式：两个各自显示完整文件的列表，互不联动。
    Independent,
    /// Unified 模式：单一列表，显示旧 / 新行号、增删标记与 hunk 行。
    Unified,
}

/// 可被独立滚动的列表标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffListId {
    /// 双栏同步模式的联合列表（左右对齐行）。
    Shared,
    /// Unified 模式的列表。
    Unified,
    /// 独立滚动模式的左侧列表（旧文档整文件）。
    Left,
    /// 独立滚动模式的右侧列表（新文档整文件）。
    Right,
}

/// 一次滚动到指定列表指定行的请求（由视图在下一帧交给 `UniformListScrollHandle`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DiffScrollTarget {
    /// 目标列表。
    pub list: DiffListId,
    /// 目标行（0 开始，列表内的显示行）。
    pub row: usize,
}

/// 视图的数据状态（`Binary` / `Identical` 由已加载的 [`FileDiff`] 派生）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffViewStatus {
    /// 尚未设置任何 Diff。
    Empty,
    /// 宿主正在后台计算 Diff。
    Loading,
    /// 加载 / 计算失败。
    Error(String),
    /// 已设置 Diff（可能为二进制或内容相同，用 [`DiffViewModel::is_binary`] /
    /// [`DiffViewModel::is_identical`] 判断）。
    Ready,
}

/// 1 开始的闭区间行范围（文档行号与 `DiffLine::{old_line,new_line}` 一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineRange {
    /// 起始行（1 开始，包含）。
    pub start: u32,
    /// 结束行（1 开始，包含）。
    pub end: u32,
}

impl LineRange {
    /// 由任意两个端点构造规范化的闭区间（自动保证 `start <= end`）。
    pub fn new(a: u32, b: u32) -> Self {
        if a <= b {
            LineRange { start: a, end: b }
        } else {
            LineRange { start: b, end: a }
        }
    }

    /// 单行范围。
    pub fn single(line: u32) -> Self {
        LineRange {
            start: line,
            end: line,
        }
    }

    /// 是否包含指定行（1 开始）。
    pub fn contains(&self, line: u32) -> bool {
        self.start <= line && line <= self.end
    }

    /// 区间包含的行数（`end - start + 1`）。
    pub fn line_count(&self) -> u32 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }

    /// 紧凑范围文本：单行 `12`，多行 `12-20`。
    pub fn compact(&self) -> String {
        if self.start == self.end {
            self.start.to_string()
        } else {
            format!("{}-{}", self.start, self.end)
        }
    }
}

/// 位置标记文本：单行 `path:line`、多行 `path:start-end`。
///
/// 这是 VS Code 终端与编辑器链接识别（Ctrl+点击跳转）通用的 `path:line` 风格，
/// 也是「复制位置」写剪贴板的标准格式。
pub fn format_location(path: &str, range: LineRange) -> String {
    format!("{path}:{}", range.compact())
}

/// VS Code / GitHub Markdown 可点击文件链接：单行 `[file.cpp:12](path#L12)`、
/// 多行 `[file.cpp:12-20](path#L12-L20)`。
///
/// 粘贴进 Markdown 文档、Issue、PR 描述、AI 对话或 VS Code Markdown 预览时点击可跳到
/// 对应文件与行；比裸 `path#Lline` 更通用（裸文本不会自动成为链接）。
pub fn format_markdown_link(path: &str, range: LineRange) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let target = encode_markdown_path(&path.replace('\\', "/"));
    if range.start == range.end {
        format!("[{name}:{}]({target}#L{})", range.start, range.start)
    } else {
        format!(
            "[{name}:{}]({target}#L{}-L{})",
            range.compact(),
            range.start,
            range.end
        )
    }
}

/// 对 Markdown 链接目标路径做最小百分号编码（空格、括号、`#`、`%` 等），保留 `/ : - _ . ~`。
fn encode_markdown_path(path: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(path.len());
    for byte in path.as_bytes() {
        let ch = char::from(*byte);
        let keep = byte.is_ascii_alphanumeric() || matches!(ch, '/' | ':' | '-' | '_' | '.' | '~');
        if keep {
            out.push(ch);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 某一侧的一段连续行选区（anchor / focus 方向无关，1 开始闭区间）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineSelection {
    /// 选区所在的一侧。
    pub side: DiffSide,
    /// 拖选起点行（1 开始）。
    pub anchor: u32,
    /// 拖选当前焦点行（1 开始）。
    pub focus: u32,
}

impl LineSelection {
    /// 规范化后的闭区间行范围。
    pub fn range(&self) -> LineRange {
        LineRange::new(self.anchor, self.focus)
    }

    /// 指定侧与行号是否落在选区内。
    pub fn contains(&self, side: DiffSide, line: u32) -> bool {
        self.side == side && self.range().contains(line)
    }
}

/// 宿主提供的行级批注标记表（行号 1 开始，对应文档行号）。
///
/// 只在宿主标记过的行上显示「查看批注」与行号栏标记。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineMarkers {
    left: BTreeMap<u32, usize>,
    right: BTreeMap<u32, usize>,
}

impl LineMarkers {
    /// 创建空的标记表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置某一侧某一行的批注数量；`count == 0` 表示移除标记。
    pub fn set(&mut self, side: DiffSide, line: u32, count: usize) {
        if line == 0 {
            return;
        }
        let map = self.map_mut(side);
        if count == 0 {
            map.remove(&line);
        } else {
            map.insert(line, count);
        }
    }

    /// 某一侧某一行（1 开始）的批注数量。
    pub fn count(&self, side: DiffSide, line: u32) -> usize {
        self.map(side).get(&line).copied().unwrap_or(0)
    }

    /// 是否存在至少一条批注标记。
    pub fn has_any(&self) -> bool {
        !self.left.is_empty() || !self.right.is_empty()
    }

    /// 清空所有标记。
    pub fn clear(&mut self) {
        self.left.clear();
        self.right.clear();
    }

    fn map(&self, side: DiffSide) -> &BTreeMap<u32, usize> {
        match side {
            DiffSide::Left => &self.left,
            DiffSide::Right => &self.right,
        }
    }

    fn map_mut(&mut self, side: DiffSide) -> &mut BTreeMap<u32, usize> {
        match side {
            DiffSide::Left => &mut self.left,
            DiffSide::Right => &mut self.right,
        }
    }
}

/// 独立滚动模式下，某一侧某一行的 Diff 元数据。
#[derive(Clone, Debug, PartialEq)]
pub struct SideLineInfo {
    /// 该行在全文件对齐中的行类型（`Equal` / `Modified` / `Deleted` / `Added`）。
    pub kind: DiffRowKind,
    /// 所属 hunk 下标；未变更且不在 hunk 内时为 `None`。
    pub hunk_index: Option<usize>,
    /// 该行的行内高亮区间（UTF-8 字节范围）。
    pub highlights: Vec<InlineChange>,
}

impl Default for SideLineInfo {
    fn default() -> Self {
        SideLineInfo {
            kind: DiffRowKind::Equal,
            hunk_index: None,
            highlights: Vec::new(),
        }
    }
}

/// 文件内查找的一次命中。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffFindMatch {
    /// 命中所在一侧。
    pub side: DiffSide,
    /// 命中所在线（0 开始的文档行号）。
    pub line: u32,
    /// 命中起始字节偏移（UTF-8 字符边界）。
    pub start_byte: usize,
    /// 命中结束字节偏移（不含，UTF-8 字符边界）。
    pub end_byte: usize,
}

impl DiffFindMatch {
    /// 命中的 UTF-8 字节范围。
    pub fn byte_range(&self) -> Range<usize> {
        self.start_byte..self.end_byte
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScrollAnchor {
    left: Option<usize>,
    right: Option<usize>,
}

#[derive(Clone, Debug, Default)]
struct LazySyntax {
    spans: BTreeMap<usize, Vec<SyntaxSpan>>,
}

impl LazySyntax {
    fn clear(&mut self) {
        self.spans.clear();
    }

    fn contains(&self, line: usize) -> bool {
        self.spans.contains_key(&line)
    }

    fn spans(&self, line: usize) -> &[SyntaxSpan] {
        self.spans.get(&line).map_or(&[], Vec::as_slice)
    }
}

/// Diff Viewer 的完整视图模型（与 GPUI 无关）。
///
/// 持有已加载的 [`FileDiff`] 与两侧文档、显示模式、滚动位置、选区、查找、语法高亮、
/// 批注标记与 hunk 决策；所有行 / 选区 / 导航操作都在这里完成并可单元测试。
#[derive(Clone, Debug)]
pub struct DiffViewModel {
    status: DiffViewStatus,
    left_title: String,
    right_title: String,
    path: String,
    diff: Option<FileDiff>,
    left: Option<Arc<TextDocument>>,
    right: Option<Arc<TextDocument>>,
    left_syntax: Option<HighlightedDocument>,
    right_syntax: Option<HighlightedDocument>,
    left_lazy_syntax: LazySyntax,
    right_lazy_syntax: LazySyntax,
    syntax_coverage: [Option<Range<usize>>; 2],
    decision_scope: Option<String>,
    options: DiffOptions,
    display_mode: DiffDisplayMode,
    last_split_mode: DiffDisplayMode,
    show_whitespace: bool,
    wrap_lines: bool,
    decisions: HunkDecisionSet,
    markers: LineMarkers,
    selection: Option<LineSelection>,
    left_rows: Vec<SideLineInfo>,
    right_rows: Vec<SideLineInfo>,
    unified_rows: Vec<UnifiedRow>,
    unified_hunk_ranges: Vec<Range<usize>>,
    hunk_left_starts: Vec<Option<usize>>,
    hunk_right_starts: Vec<Option<usize>>,
    left_line_row: Vec<usize>,
    right_line_row: Vec<usize>,
    sbs_top: usize,
    unified_top: usize,
    left_top: usize,
    right_top: usize,
    pending_scrolls: Vec<DiffScrollTarget>,
    current_hunk: Option<usize>,
    find_query: String,
    find_matches: Vec<DiffFindMatch>,
    find_current: Option<usize>,
    find_line_spans: BTreeMap<(DiffSide, u32), Vec<(usize, usize)>>,
    split_ratio: f32,
    h_offsets_px: [f32; 3],
    viewport_width_px: f32,
    max_line_cols: [usize; 2],
    font_size_px: f32,
    font_family: String,
}

impl Default for DiffViewModel {
    fn default() -> Self {
        Self::new()
    }
}

impl DiffViewModel {
    /// 创建空视图模型（默认 SideBySide、默认 [`DiffOptions`]、隐藏空白显示）。
    pub fn new() -> Self {
        DiffViewModel {
            status: DiffViewStatus::Empty,
            left_title: String::new(),
            right_title: String::new(),
            path: String::new(),
            diff: None,
            left: None,
            right: None,
            left_syntax: None,
            right_syntax: None,
            left_lazy_syntax: LazySyntax::default(),
            right_lazy_syntax: LazySyntax::default(),
            syntax_coverage: [None, None],
            decision_scope: None,
            options: DiffOptions::default(),
            display_mode: DiffDisplayMode::SideBySide,
            last_split_mode: DiffDisplayMode::SideBySide,
            show_whitespace: false,
            wrap_lines: false,
            decisions: HunkDecisionSet::new(),
            markers: LineMarkers::new(),
            selection: None,
            left_rows: Vec::new(),
            right_rows: Vec::new(),
            unified_rows: Vec::new(),
            unified_hunk_ranges: Vec::new(),
            hunk_left_starts: Vec::new(),
            hunk_right_starts: Vec::new(),
            left_line_row: Vec::new(),
            right_line_row: Vec::new(),
            sbs_top: 0,
            unified_top: 0,
            left_top: 0,
            right_top: 0,
            pending_scrolls: Vec::new(),
            current_hunk: None,
            find_query: String::new(),
            find_matches: Vec::new(),
            find_current: None,
            find_line_spans: BTreeMap::new(),
            split_ratio: DEFAULT_SPLIT_RATIO,
            h_offsets_px: [0.0; 3],
            viewport_width_px: 0.0,
            max_line_cols: [0; 2],
            font_size_px: DEFAULT_FONT_SIZE_PX,
            font_family: DEFAULT_FONT_FAMILY.to_string(),
        }
    }

    // ---- 输入与状态 -------------------------------------------------------

    /// 清空内容与状态（保留 DiffOptions、显示模式与空白显示开关等用户偏好）。
    pub fn clear(&mut self) {
        let options = self.options.clone();
        let mode = self.display_mode;
        let last_split = self.last_split_mode;
        let show_whitespace = self.show_whitespace;
        let viewport_width_px = self.viewport_width_px;
        let split_ratio = self.split_ratio;
        let font_size_px = self.font_size_px;
        let font_family = self.font_family.clone();
        *self = Self::new();
        self.options = options;
        self.display_mode = mode;
        self.last_split_mode = last_split;
        self.show_whitespace = show_whitespace;
        self.viewport_width_px = viewport_width_px;
        self.split_ratio = split_ratio;
        self.font_size_px = font_size_px;
        self.font_family = font_family;
    }

    /// 进入加载状态（清空旧内容）。
    pub fn set_loading(&mut self) {
        self.reset_loaded_content();
        self.status = DiffViewStatus::Loading;
    }

    /// 进入错误状态（清空旧内容并保存面向用户的错误信息）。
    pub fn set_error(&mut self, message: impl Into<String>) {
        self.reset_loaded_content();
        self.status = DiffViewStatus::Error(message.into());
    }

    /// 设置一份完整 Diff 与两侧文档，进入就绪状态。
    ///
    /// 若此前已有 Diff，会通过滚动锚点尽量保持当前顶部行位置（例如宿主按新的
    /// [`DiffOptions`] 重新计算 Diff 后回传）；同一路径的 hunk 决策按稳定 hunk ID 保留。
    /// 切换文件时请先 [`DiffViewModel::clear`] 或直接传入新路径（决策会被清空）。
    ///
    /// 决策作用域会保持调用 [`DiffViewModel::set_decision_scope`] 设置的值；跨版本 / 跨对比
    /// 切换同一路径时应改用 [`DiffViewModel::set_diff_scoped`] 传入作用域键。
    pub fn set_diff(
        &mut self,
        diff: FileDiff,
        left: Arc<TextDocument>,
        right: Arc<TextDocument>,
        left_title: impl Into<String>,
        right_title: impl Into<String>,
        path: impl Into<String>,
    ) {
        self.apply_diff(
            diff,
            left,
            right,
            left_title.into(),
            right_title.into(),
            path.into(),
        );
    }

    /// 设置完整 Diff 并同时指定决策作用域键（如「对比标识 + 版本 ID + 路径」）。
    ///
    /// 作用域键变化时立即清空当前决策与撤销 / 重做历史，即使文件路径相同也不会把
    /// 一个版本 / 对比的 hunk 决策泄漏到另一个（spec §3.2 第 13–14 项、§11、§20.8）。
    /// `scope == None` 表示清除作用域键（恢复旧的仅按路径行为）。
    #[allow(clippy::too_many_arguments)]
    pub fn set_diff_scoped(
        &mut self,
        diff: FileDiff,
        left: Arc<TextDocument>,
        right: Arc<TextDocument>,
        left_title: impl Into<String>,
        right_title: impl Into<String>,
        path: impl Into<String>,
        scope: Option<&str>,
    ) {
        let _ = self.set_decision_scope(scope.map(str::to_string));
        self.apply_diff(
            diff,
            left,
            right,
            left_title.into(),
            right_title.into(),
            path.into(),
        );
    }

    #[allow(clippy::too_many_lines)]
    fn apply_diff(
        &mut self,
        diff: FileDiff,
        left: Arc<TextDocument>,
        right: Arc<TextDocument>,
        left_title: String,
        right_title: String,
        requested_path: String,
    ) {
        let anchor = self.capture_anchor();
        let previous_hunk_id = self.current_hunk_id();
        let new_path = if requested_path.is_empty() {
            diff.path.clone()
        } else {
            requested_path
        };
        let same_file = self.diff.is_some() && self.path == new_path;
        if !same_file {
            self.decisions.clear();
        }
        // 同一文件按新选项重算 Diff 时两侧文档不变，保留已注入的语法高亮与懒加载缓存。
        let same_left_doc = same_file
            && self
                .left
                .as_ref()
                .is_some_and(|existing| Arc::ptr_eq(existing, &left));
        let same_right_doc = same_file
            && self
                .right
                .as_ref()
                .is_some_and(|existing| Arc::ptr_eq(existing, &right));
        let kept_left_syntax = if same_left_doc {
            self.left_syntax.take()
        } else {
            None
        };
        let kept_right_syntax = if same_right_doc {
            self.right_syntax.take()
        } else {
            None
        };
        let kept_left_lazy = if same_left_doc {
            std::mem::take(&mut self.left_lazy_syntax)
        } else {
            self.left_lazy_syntax.clear();
            LazySyntax::default()
        };
        let kept_right_lazy = if same_right_doc {
            std::mem::take(&mut self.right_lazy_syntax)
        } else {
            self.right_lazy_syntax.clear();
            LazySyntax::default()
        };
        let kept_left_coverage = if same_left_doc {
            self.syntax_coverage[0].take()
        } else {
            None
        };
        let kept_right_coverage = if same_right_doc {
            self.syntax_coverage[1].take()
        } else {
            None
        };

        let derived = DerivedTables::build(&diff, &left, &right);
        let max_line_cols = [left.max_line_display_cols(), right.max_line_display_cols()];
        if !same_file {
            self.h_offsets_px = [0.0; 3];
        }

        self.diff = Some(diff);
        self.left = Some(left);
        self.right = Some(right);
        self.left_title = left_title;
        self.right_title = right_title;
        self.path = new_path;
        self.left_syntax = kept_left_syntax;
        self.right_syntax = kept_right_syntax;
        self.left_lazy_syntax = kept_left_lazy;
        self.right_lazy_syntax = kept_right_lazy;
        self.syntax_coverage[0] = kept_left_coverage;
        self.syntax_coverage[1] = kept_right_coverage;
        self.left_rows = derived.left_rows;
        self.right_rows = derived.right_rows;
        self.unified_rows = derived.unified_rows;
        self.unified_hunk_ranges = derived.unified_hunk_ranges;
        self.hunk_left_starts = derived.hunk_left_starts;
        self.hunk_right_starts = derived.hunk_right_starts;
        self.left_line_row = derived.left_line_row;
        self.right_line_row = derived.right_line_row;
        self.max_line_cols = max_line_cols;
        self.status = DiffViewStatus::Ready;
        self.selection = None;
        self.pending_scrolls.clear();
        self.prune_decisions_to_current_diff();
        self.current_hunk = previous_hunk_id.and_then(|id| {
            self.diff
                .as_ref()?
                .hunks
                .iter()
                .position(|hunk| hunk.id == id)
        });
        if let Some(anchor) = anchor {
            self.restore_anchor(anchor);
            self.queue_current_mode_scroll();
        } else {
            self.sbs_top = 0;
            self.unified_top = 0;
            self.left_top = 0;
            self.right_top = 0;
        }
        self.rebuild_find_matches();
        self.clamp_h_offsets();
    }

    /// 当前状态。
    pub fn status(&self) -> &DiffViewStatus {
        &self.status
    }

    /// 是否已就绪（`Ready`）。
    pub fn is_ready(&self) -> bool {
        self.status == DiffViewStatus::Ready
    }

    /// 是否为二进制文件（无行级内容）。
    pub fn is_binary(&self) -> bool {
        self.is_ready() && self.diff.as_ref().is_some_and(FileDiff::is_binary)
    }

    /// 两侧内容是否完全相同（没有任何 hunk）。
    pub fn is_identical(&self) -> bool {
        self.is_ready() && self.diff.as_ref().is_some_and(FileDiff::is_identical)
    }

    /// 当前加载的 Diff（未就绪时为 `None`）。
    pub fn diff(&self) -> Option<&FileDiff> {
        if self.status == DiffViewStatus::Ready {
            self.diff.as_ref()
        } else {
            None
        }
    }

    /// 左侧（原始）文档。
    pub fn left_document(&self) -> Option<&TextDocument> {
        self.left.as_deref()
    }

    /// 右侧（新）文档。
    pub fn right_document(&self) -> Option<&TextDocument> {
        self.right.as_deref()
    }

    /// 左侧标题（宿主提供）。
    pub fn left_title(&self) -> &str {
        &self.left_title
    }

    /// 右侧标题（宿主提供）。
    pub fn right_title(&self) -> &str {
        &self.right_title
    }

    /// 文件路径（用于显示与「复制位置」）。
    pub fn path(&self) -> &str {
        &self.path
    }

    fn reset_loaded_content(&mut self) {
        self.diff = None;
        self.left = None;
        self.right = None;
        self.left_syntax = None;
        self.right_syntax = None;
        self.left_lazy_syntax.clear();
        self.right_lazy_syntax.clear();
        self.syntax_coverage = [None, None];
        self.decision_scope = None;
        self.left_rows.clear();
        self.right_rows.clear();
        self.unified_rows.clear();
        self.unified_hunk_ranges.clear();
        self.hunk_left_starts.clear();
        self.hunk_right_starts.clear();
        self.left_line_row.clear();
        self.right_line_row.clear();
        self.sbs_top = 0;
        self.unified_top = 0;
        self.left_top = 0;
        self.right_top = 0;
        self.pending_scrolls.clear();
        self.current_hunk = None;
        self.selection = None;
        self.decisions.clear();
        self.find_matches.clear();
        self.find_current = None;
        self.find_line_spans.clear();
        self.h_offsets_px = [0.0; 3];
        self.max_line_cols = [0; 2];
    }

    /// 手动清空所有待处理的滚动请求（一般无需调用）。
    pub fn clear_pending_scrolls(&mut self) {
        self.pending_scrolls.clear();
    }

    // ---- 选项与开关 -------------------------------------------------------

    /// 当前 [`DiffOptions`]。
    pub fn options(&self) -> &DiffOptions {
        &self.options
    }

    /// 设置新的 [`DiffOptions`]（宿主计算完新 Diff 后通过 `set_diff` 传入结果）。
    pub fn set_options(&mut self, options: DiffOptions) {
        self.options = options;
    }

    /// 循环切换行内高亮模式：`Word → Char → Off → Word`（其他模式回到 `Word`）。
    ///
    /// 返回更新后的选项副本，调用方应据此请求宿主重新计算 Diff。
    pub fn cycle_inline_mode(&mut self) -> DiffOptions {
        let next = match self.options.inline.mode {
            InlineMode::Word => InlineMode::Char,
            InlineMode::Char => InlineMode::Off,
            InlineMode::Off => InlineMode::Word,
            InlineMode::Grapheme => InlineMode::Word,
        };
        self.options.inline.mode = next;
        self.options.clone()
    }

    /// 设置行内高亮模式并返回更新后的选项副本。
    pub fn set_inline_mode(&mut self, mode: InlineMode) -> DiffOptions {
        self.options.inline.mode = mode;
        self.options.clone()
    }

    /// 切换忽略空白（git `-w` 语义），返回更新后的选项副本。
    pub fn toggle_ignore_whitespace(&mut self) -> DiffOptions {
        self.options.ignore_whitespace = !self.options.ignore_whitespace;
        self.options.clone()
    }

    /// 是否显示空白字符（空格为 `·`、制表符为 `→`）。
    pub fn show_whitespace(&self) -> bool {
        self.show_whitespace
    }

    /// 设置是否显示空白字符。
    pub fn set_show_whitespace(&mut self, show: bool) {
        self.show_whitespace = show;
    }

    /// 切换是否显示空白字符，返回切换后的状态。
    pub fn toggle_whitespace_display(&mut self) -> bool {
        self.show_whitespace = !self.show_whitespace;
        self.show_whitespace
    }

    // ---- 字号 -------------------------------------------------------------

    /// 当前字号（逻辑像素）。
    pub fn font_size(&self) -> f32 {
        self.font_size_px
    }

    /// 设置字号（钳制到 [`MIN_FONT_SIZE_PX`]..=[`MAX_FONT_SIZE_PX`]），返回实际生效的字号。
    pub fn set_font_size(&mut self, size_px: f32) -> f32 {
        if size_px.is_finite() {
            self.font_size_px = size_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX);
            self.clamp_h_offsets();
        }
        self.font_size_px
    }

    /// 增大一级字号，返回实际生效的字号。
    pub fn increase_font_size(&mut self) -> f32 {
        self.set_font_size(self.font_size_px + FONT_SIZE_STEP_PX)
    }

    /// 减小一级字号，返回实际生效的字号。
    pub fn decrease_font_size(&mut self) -> f32 {
        self.set_font_size(self.font_size_px - FONT_SIZE_STEP_PX)
    }

    /// 恢复默认字号，返回实际生效的字号。
    pub fn reset_font_size(&mut self) -> f32 {
        self.set_font_size(DEFAULT_FONT_SIZE_PX)
    }

    // ---- 字体族 -----------------------------------------------------------

    /// 当前代码字体族（如 `Cascadia Mono`）。
    pub fn font_family(&self) -> &str {
        &self.font_family
    }

    /// 设置代码字体族；空白时回退 [`DEFAULT_FONT_FAMILY`]，返回实际生效的字体族名。
    pub fn set_font_family(&mut self, family: &str) -> String {
        let trimmed = family.trim();
        self.font_family = if trimmed.is_empty() {
            DEFAULT_FONT_FAMILY.to_string()
        } else {
            trimmed.chars().take(64).collect()
        };
        self.font_family.clone()
    }

    // ---- 显示模式与滚动 ---------------------------------------------------

    /// 当前显示模式。
    pub fn display_mode(&self) -> DiffDisplayMode {
        self.display_mode
    }

    /// 切换显示模式；按当前顶部行的文档行锚点尽量保持位置不变。
    pub fn set_display_mode(&mut self, mode: DiffDisplayMode) {
        if mode == self.display_mode {
            return;
        }
        let anchor = self.capture_anchor();
        self.display_mode = mode;
        if mode != DiffDisplayMode::Unified {
            self.last_split_mode = mode;
        }
        if let Some(anchor) = anchor {
            self.restore_anchor(anchor);
        }
        self.pending_scrolls.clear();
        self.clamp_split_ratio();
        self.clamp_h_offsets();
        self.queue_current_mode_scroll();
    }

    /// 在 Unified 与上一次的分栏模式（SideBySide / Independent）之间切换，返回新模式。
    pub fn toggle_unified(&mut self) -> DiffDisplayMode {
        let target = if self.display_mode == DiffDisplayMode::Unified {
            self.last_split_mode
        } else {
            self.last_split_mode = self.display_mode;
            DiffDisplayMode::Unified
        };
        self.set_display_mode(target);
        self.display_mode
    }

    /// 在同步（SideBySide）与独立滚动（Independent）之间切换，返回新模式。
    ///
    /// 在 Unified 下切换会进入与上一次分栏模式相反的分栏模式。
    pub fn toggle_sync_mode(&mut self) -> DiffDisplayMode {
        let target = match self.display_mode {
            DiffDisplayMode::SideBySide => DiffDisplayMode::Independent,
            DiffDisplayMode::Independent => DiffDisplayMode::SideBySide,
            DiffDisplayMode::Unified => {
                if self.last_split_mode == DiffDisplayMode::Independent {
                    DiffDisplayMode::SideBySide
                } else {
                    DiffDisplayMode::Independent
                }
            }
        };
        self.set_display_mode(target);
        self.display_mode
    }

    /// 指定列表的行数（未加载或为空时为 0）。
    pub fn row_count(&self, list: DiffListId) -> usize {
        match list {
            DiffListId::Shared => self.diff.as_ref().map_or(0, |diff| diff.rows.len()),
            DiffListId::Unified => self.unified_rows.len(),
            DiffListId::Left => self.left.as_ref().map_or(0, |doc| doc.line_count()),
            DiffListId::Right => self.right.as_ref().map_or(0, |doc| doc.line_count()),
        }
    }

    /// 指定列表的已记录顶部行（0 开始）。
    pub fn scroll_top_for(&self, list: DiffListId) -> usize {
        match list {
            DiffListId::Shared => self.sbs_top,
            DiffListId::Unified => self.unified_top,
            DiffListId::Left => self.left_top,
            DiffListId::Right => self.right_top,
        }
    }

    /// 当前模式主列表的顶部行（独立模式下返回左侧顶部行）。
    pub fn scroll_top(&self) -> usize {
        match self.display_mode {
            DiffDisplayMode::SideBySide => self.sbs_top,
            DiffDisplayMode::Independent => self.left_top,
            DiffDisplayMode::Unified => self.unified_top,
        }
    }

    /// 更新指定列表的顶部行（由视图在滚动事件中调用）；自动钳制到有效范围。
    pub fn set_scroll_top(&mut self, list: DiffListId, top: usize) {
        let clamped = self.clamp_top(list, top);
        match list {
            DiffListId::Shared => self.sbs_top = clamped,
            DiffListId::Unified => self.unified_top = clamped,
            DiffListId::Left => self.left_top = clamped,
            DiffListId::Right => self.right_top = clamped,
        }
    }

    /// 取出待应用的滚动目标（视图在下一帧渲染前调用）。
    pub fn take_scroll_targets(&mut self) -> Vec<DiffScrollTarget> {
        std::mem::take(&mut self.pending_scrolls)
    }

    fn clamp_top(&self, list: DiffListId, top: usize) -> usize {
        let count = self.row_count(list);
        if count == 0 { 0 } else { top.min(count - 1) }
    }

    /// 滚动到指定一侧的指定文档行（行号 1 开始，闭区间语义与 [`LineRange`] 一致）。
    ///
    /// - 双栏同步模式：滚动到该行所在的对齐行；
    /// - 独立滚动模式：只滚动该侧列表；
    /// - Unified 模式：定位到该行所在的 hunk 行（不在 hunk 内时取之后最近的行）。
    ///
    /// 成功返回 `true` 并排队滚动目标（视图在下一帧应用）；未就绪、二进制、行号越界或
    /// 无法定位时返回 `false`。
    pub fn scroll_to_line(&mut self, side: DiffSide, line: u32) -> bool {
        if !self.is_ready() || self.is_binary() || line == 0 {
            return false;
        }
        let Ok(doc_line) = usize::try_from(line - 1) else {
            return false;
        };
        let line_count = match side {
            DiffSide::Left => self.left.as_ref().map_or(0, |doc| doc.line_count()),
            DiffSide::Right => self.right.as_ref().map_or(0, |doc| doc.line_count()),
        };
        if doc_line >= line_count {
            return false;
        }
        self.pending_scrolls.clear();
        match self.display_mode {
            DiffDisplayMode::SideBySide => {
                let row = match side {
                    DiffSide::Left => self.left_line_row.get(doc_line).copied(),
                    DiffSide::Right => self.right_line_row.get(doc_line).copied(),
                };
                let Some(row) = row else {
                    return false;
                };
                self.sbs_top = self.clamp_top(DiffListId::Shared, row);
                self.push_scroll(DiffListId::Shared, row);
                true
            }
            DiffDisplayMode::Independent => match side {
                DiffSide::Left => {
                    self.left_top = self.clamp_top(DiffListId::Left, doc_line);
                    self.push_scroll(DiffListId::Left, doc_line);
                    true
                }
                DiffSide::Right => {
                    self.right_top = self.clamp_top(DiffListId::Right, doc_line);
                    self.push_scroll(DiffListId::Right, doc_line);
                    true
                }
            },
            DiffDisplayMode::Unified => {
                let Some(row) = self.unified_row_for_side_line(side, doc_line) else {
                    return false;
                };
                self.unified_top = self.clamp_top(DiffListId::Unified, row);
                self.push_scroll(DiffListId::Unified, row);
                true
            }
        }
    }

    fn push_scroll(&mut self, list: DiffListId, row: usize) {
        if self.row_count(list) == 0 {
            return;
        }
        let row = self.clamp_top(list, row);
        let target = DiffScrollTarget { list, row };
        if !self.pending_scrolls.contains(&target) {
            self.pending_scrolls.push(target);
        }
    }

    /// 把当前模式的顶部行加入待滚动目标（切换换行/视图模式后同步滚动位置）。
    pub fn request_scroll_to_top(&mut self) {
        self.queue_current_mode_scroll();
    }

    fn queue_current_mode_scroll(&mut self) {
        match self.display_mode {
            DiffDisplayMode::SideBySide => self.push_scroll(DiffListId::Shared, self.sbs_top),
            DiffDisplayMode::Unified => self.push_scroll(DiffListId::Unified, self.unified_top),
            DiffDisplayMode::Independent => {
                self.push_scroll(DiffListId::Left, self.left_top);
                self.push_scroll(DiffListId::Right, self.right_top);
            }
        }
    }

    fn capture_anchor(&self) -> Option<ScrollAnchor> {
        let diff = self.diff.as_ref()?;
        match self.display_mode {
            DiffDisplayMode::SideBySide => {
                if diff.rows.is_empty() {
                    return None;
                }
                let row_index = self.sbs_top.min(diff.rows.len() - 1);
                let row = diff.rows.get(row_index)?;
                let mut left = row.left;
                let mut right = row.right;
                if left.is_none() || right.is_none() {
                    for candidate in diff.rows.iter().skip(row_index) {
                        if left.is_none() {
                            left = candidate.left;
                        }
                        if right.is_none() {
                            right = candidate.right;
                        }
                        if left.is_some() && right.is_some() {
                            break;
                        }
                    }
                }
                Some(ScrollAnchor { left, right })
            }
            DiffDisplayMode::Unified => {
                if self.unified_rows.is_empty() {
                    return None;
                }
                let row_index = self.unified_top.min(self.unified_rows.len() - 1);
                let row = self.unified_rows.get(row_index)?;
                let to_index = |line: u32| usize::try_from(line.saturating_sub(1)).ok();
                let mut left = row.old_line.and_then(to_index);
                let mut right = row.new_line.and_then(to_index);
                if left.is_none() || right.is_none() {
                    for candidate in self.unified_rows.iter().skip(row_index) {
                        if left.is_none() {
                            left = candidate.old_line.and_then(to_index);
                        }
                        if right.is_none() {
                            right = candidate.new_line.and_then(to_index);
                        }
                        if left.is_some() && right.is_some() {
                            break;
                        }
                    }
                }
                Some(ScrollAnchor { left, right })
            }
            DiffDisplayMode::Independent => Some(ScrollAnchor {
                left: Some(self.left_top),
                right: Some(self.right_top),
            }),
        }
    }

    fn restore_anchor(&mut self, anchor: ScrollAnchor) {
        match self.display_mode {
            DiffDisplayMode::SideBySide => {
                let row = anchor
                    .left
                    .and_then(|line| self.left_line_row.get(line).copied())
                    .or_else(|| {
                        anchor
                            .right
                            .and_then(|line| self.right_line_row.get(line).copied())
                    })
                    .unwrap_or(0);
                self.sbs_top = self.clamp_top(DiffListId::Shared, row);
            }
            DiffDisplayMode::Unified => {
                let row = anchor
                    .right
                    .and_then(|line| self.unified_row_for_side_line(DiffSide::Right, line))
                    .or_else(|| {
                        anchor
                            .left
                            .and_then(|line| self.unified_row_for_side_line(DiffSide::Left, line))
                    })
                    .unwrap_or(0);
                self.unified_top = self.clamp_top(DiffListId::Unified, row);
            }
            DiffDisplayMode::Independent => {
                self.left_top = self.clamp_top(DiffListId::Left, anchor.left.unwrap_or(0));
                self.right_top = self.clamp_top(DiffListId::Right, anchor.right.unwrap_or(0));
            }
        }
    }

    // ---- 水平滚动 ---------------------------------------------------------

    /// 设置视口宽度（视图测量后调用），用于计算分栏宽度与最大水平偏移。
    pub fn set_viewport_width_px(&mut self, width: f32) {
        if width.is_finite() && width > 0.0 {
            self.viewport_width_px = width;
            self.clamp_split_ratio();
            self.clamp_h_offsets();
        }
    }

    /// 是否启用超长行自动换行（启用时禁用水平滚动）。
    pub fn wrap_lines(&self) -> bool {
        self.wrap_lines
    }

    /// 设置超长行自动换行；开启时把所有窗格的水平偏移复位为 0。
    pub fn set_wrap_lines(&mut self, wrap: bool) {
        self.wrap_lines = wrap;
        if wrap {
            self.h_offsets_px = [0.0; 3];
        }
    }

    /// 左右分栏比例（左栏宽度占比，0.2..=0.8，受最小窗格宽度约束）。
    pub fn split_ratio(&self) -> f32 {
        self.split_ratio
    }

    /// 设置左右分栏比例（内部按窗口宽度与最小窗格宽度钳制），并重新钳制水平偏移。
    pub fn set_split_ratio(&mut self, ratio: f32) {
        if ratio.is_finite() {
            self.split_ratio = ratio;
            self.clamp_split_ratio();
            self.clamp_h_offsets();
        }
    }

    /// 当前窗口下允许的分栏比例范围（保证两栏都不窄于 [`MIN_PANE_WIDTH_PX`]）。
    fn split_ratio_bounds(&self) -> (f32, f32) {
        let usable = self.viewport_width_px - PANE_DIVIDER_WIDTH_PX;
        if usable <= 0.0 {
            return (MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
        }
        let min = (MIN_PANE_WIDTH_PX / usable).clamp(MIN_SPLIT_RATIO, 0.5);
        (min, 1.0 - min)
    }

    fn clamp_split_ratio(&mut self) {
        let (min, max) = self.split_ratio_bounds();
        self.split_ratio = self.split_ratio.clamp(min, max);
    }

    /// 某个窗格的实际宽度（像素）；双栏 / 独立模式按当前分栏比例分割视口。
    pub fn pane_width_px(&self, pane: DiffPane) -> f32 {
        let viewport = self.viewport_width_px.max(0.0);
        match pane {
            DiffPane::Unified => viewport,
            DiffPane::Left | DiffPane::Right => {
                if self.display_mode == DiffDisplayMode::Unified {
                    return viewport;
                }
                let left = viewport * self.split_ratio;
                match pane {
                    DiffPane::Left => left,
                    _ => (viewport - PANE_DIVIDER_WIDTH_PX - left).max(0.0),
                }
            }
        }
    }

    /// 某个窗格实际可见的代码区宽度（像素）：扣除行号栏、标记列与分栏。
    pub fn code_viewport_width_px(&self, pane: DiffPane) -> f32 {
        match pane {
            // 统一模式有旧 / 新两组行号栏与增删标记列。
            DiffPane::Unified => {
                (self.pane_width_px(pane) - 2.0 * GUTTER_WIDTH_PX - UNIFIED_MARKER_WIDTH_PX)
                    .max(0.0)
            }
            DiffPane::Left | DiffPane::Right => {
                (self.pane_width_px(pane) - GUTTER_WIDTH_PX).max(0.0)
            }
        }
    }

    /// 某个窗格对应文档的最长行显示列数。
    pub fn max_line_cols_for(&self, pane: DiffPane) -> usize {
        match pane {
            DiffPane::Left => self.max_line_cols[0],
            DiffPane::Right => self.max_line_cols[1],
            DiffPane::Unified => self.max_line_cols[0].max(self.max_line_cols[1]),
        }
    }

    /// 最大水平滚动偏移（像素，不小于 0）；自动换行模式下恒为 0。
    ///
    /// 每个窗格按自己的最长行与自己的实际代码区宽度独立计算：左 / 右栏互不影响，
    /// 统一模式扣除两组行号栏与标记列。
    pub fn max_h_offset_px(&self, pane: DiffPane) -> f32 {
        if self.wrap_lines || self.viewport_width_px <= 0.0 {
            return 0.0;
        }
        let max_cols = self.max_line_cols_for(pane);
        if max_cols == 0 {
            return 0.0;
        }
        let char_width = char_width_px(self.font_size_px);
        let content_width = max_cols as f32 * char_width + HORIZONTAL_PADDING_PX;
        (content_width - self.code_viewport_width_px(pane)).max(0.0)
    }

    /// 最近一次记录的视口宽度（像素）。
    pub fn viewport_width_px(&self) -> f32 {
        self.viewport_width_px
    }

    /// 两份文档中最长行的显示列数（日志与兼容用）。
    pub fn max_line_cols(&self) -> usize {
        self.max_line_cols[0].max(self.max_line_cols[1])
    }

    /// 某个窗格当前的像素水平偏移（向右为正）。
    pub fn h_offset_px(&self, pane: DiffPane) -> f32 {
        self.h_offsets_px[pane.index()]
    }

    /// 直接设置某个窗格的水平偏移（滑块拖动用），返回钳制后的值。
    pub fn set_h_offset_px(&mut self, pane: DiffPane, offset: f32) -> f32 {
        if !offset.is_finite() {
            return self.h_offset_px(pane);
        }
        let max = self.max_h_offset_px(pane);
        let clamped = offset.clamp(0.0, max);
        self.h_offsets_px[pane.index()] = clamped;
        clamped
    }

    /// 把指定窗格的水平偏移复位为 0。
    pub fn reset_h_offset(&mut self, pane: DiffPane) {
        self.h_offsets_px[pane.index()] = 0.0;
    }

    /// 把全部窗格的水平偏移复位为 0。
    pub fn reset_h_offsets(&mut self) {
        self.h_offsets_px = [0.0; 3];
    }

    /// 按增量滚动某个窗格的水平偏移（正数向右），返回钳制后的新偏移。
    pub fn scroll_horizontal_by(&mut self, pane: DiffPane, delta_px: f32) -> f32 {
        if !delta_px.is_finite() {
            return self.h_offset_px(pane);
        }
        let next = self.h_offset_px(pane) + delta_px;
        self.set_h_offset_px(pane, next)
    }

    /// 按显示列数滚动某个窗格的水平偏移（字符宽度按当前字号估算）。
    pub fn scroll_horizontal_chars(&mut self, pane: DiffPane, chars: f32) -> f32 {
        let step = char_width_px(self.font_size_px) * chars;
        self.scroll_horizontal_by(pane, step)
    }

    /// 按统一小步进（[`HORIZONTAL_STEP_CHARS`] 列）滚动；键盘与箭头按钮共用。
    pub fn scroll_horizontal_step(&mut self, pane: DiffPane, direction: f32) -> f32 {
        self.scroll_horizontal_chars(pane, direction * HORIZONTAL_STEP_CHARS)
    }

    /// 按可见代码宽度翻页滚动（-1 向左，+1 向右）；点击轨道空白处使用。
    pub fn scroll_horizontal_page(&mut self, pane: DiffPane, direction: f32) -> f32 {
        let page = (self.code_viewport_width_px(pane) * HORIZONTAL_PAGE_FRACTION).max(32.0);
        self.scroll_horizontal_by(pane, direction * page)
    }

    /// 水平滚动条指标：`(滑块位置比例 0..1, 滑块宽度比例 0..1)`；无溢出或换行模式返回 `None`。
    pub fn horizontal_scroll_metrics(&self, pane: DiffPane) -> Option<(f32, f32)> {
        if self.wrap_lines || self.viewport_width_px <= 0.0 {
            return None;
        }
        let max = self.max_h_offset_px(pane);
        if max <= 0.0 {
            return None;
        }
        let visible = self.code_viewport_width_px(pane);
        if visible <= 0.0 {
            return None;
        }
        let content = visible + max;
        let thumb = (visible / content).clamp(0.06, 1.0);
        let fraction = (self.h_offset_px(pane) / max).clamp(0.0, 1.0);
        Some((fraction, thumb))
    }

    /// 当前模式的主列表按行相对滚动（用于上下方向键）。
    pub fn scroll_rows_by(&mut self, delta: isize) {
        match self.display_mode {
            DiffDisplayMode::SideBySide => {
                let next = (self.sbs_top as isize + delta).max(0) as usize;
                self.sbs_top = self.clamp_top(DiffListId::Shared, next);
                self.push_scroll(DiffListId::Shared, self.sbs_top);
            }
            DiffDisplayMode::Unified => {
                let next = (self.unified_top as isize + delta).max(0) as usize;
                self.unified_top = self.clamp_top(DiffListId::Unified, next);
                self.push_scroll(DiffListId::Unified, self.unified_top);
            }
            DiffDisplayMode::Independent => {
                let next_left = (self.left_top as isize + delta).max(0) as usize;
                self.left_top = self.clamp_top(DiffListId::Left, next_left);
                self.push_scroll(DiffListId::Left, self.left_top);
                let next_right = (self.right_top as isize + delta).max(0) as usize;
                self.right_top = self.clamp_top(DiffListId::Right, next_right);
                self.push_scroll(DiffListId::Right, self.right_top);
            }
        }
    }

    fn clamp_h_offsets(&mut self) {
        for pane in [DiffPane::Left, DiffPane::Right, DiffPane::Unified] {
            let max = self.max_h_offset_px(pane);
            let offset = self.h_offsets_px[pane.index()];
            self.h_offsets_px[pane.index()] = if offset.is_finite() {
                offset.clamp(0.0, max)
            } else {
                0.0
            };
        }
    }

    // ---- 语法高亮与批注标记 -----------------------------------------------

    /// 设置某一侧的完整文档语法高亮结果（由宿主在后台用 `rw_diff_engine::SyntaxHighlighter` 计算）。
    ///
    /// 会清空该侧已有的视口懒高亮缓存与请求覆盖范围：完整结果优先，除非它被跳过 / 截断。
    pub fn set_syntax(&mut self, side: DiffSide, highlighted: HighlightedDocument) {
        match side {
            DiffSide::Left => {
                self.left_syntax = Some(highlighted);
                self.left_lazy_syntax.clear();
                self.syntax_coverage[0] = None;
            }
            DiffSide::Right => {
                self.right_syntax = Some(highlighted);
                self.right_lazy_syntax.clear();
                self.syntax_coverage[1] = None;
            }
        }
    }

    /// 注入某一侧一段连续行的增量语法 span（视口懒高亮后台计算完成后回传）。
    ///
    /// `start_line` 为 0 开始的行下标，`spans[i]` 对应 `start_line + i` 行；空行应传空 `Vec`。
    /// 超出该侧文档总行数的部分会被忽略。
    pub fn set_syntax_spans(
        &mut self,
        side: DiffSide,
        start_line: usize,
        spans: Vec<Vec<SyntaxSpan>>,
    ) {
        let total = match side {
            DiffSide::Left => self.left.as_ref().map(|doc| doc.line_count()),
            DiffSide::Right => self.right.as_ref().map(|doc| doc.line_count()),
        };
        let Some(total) = total else {
            return;
        };
        let lazy = match side {
            DiffSide::Left => &mut self.left_lazy_syntax,
            DiffSide::Right => &mut self.right_lazy_syntax,
        };
        for (offset, line_spans) in spans.into_iter().enumerate() {
            let line = start_line.saturating_add(offset);
            if line >= total {
                break;
            }
            lazy.spans.insert(line, line_spans);
        }
    }

    /// 清除某一侧的视口懒高亮缓存与请求覆盖范围（不改变完整文档高亮）。
    pub fn clear_syntax_spans(&mut self, side: DiffSide) {
        match side {
            DiffSide::Left => {
                self.left_lazy_syntax.clear();
                self.syntax_coverage[0] = None;
            }
            DiffSide::Right => {
                self.right_lazy_syntax.clear();
                self.syntax_coverage[1] = None;
            }
        }
    }

    /// 清除两侧语法高亮（完整结果与懒加载缓存；回退为纯文本）。
    pub fn clear_syntax(&mut self) {
        self.left_syntax = None;
        self.right_syntax = None;
        self.left_lazy_syntax.clear();
        self.right_lazy_syntax.clear();
        self.syntax_coverage = [None, None];
    }

    /// 某一侧是否已有完整、未跳过 / 未截断的整文档语法高亮。
    ///
    /// 为 `false` 时视图可通过 [`DiffViewModel::plan_syntax_requests`] 请求可视区间的懒高亮。
    pub fn syntax_ready_for_side(&self, side: DiffSide) -> bool {
        let full = match side {
            DiffSide::Left => self.left_syntax.as_ref(),
            DiffSide::Right => self.right_syntax.as_ref(),
        };
        full.is_some_and(|doc| !doc.skipped && !doc.truncated)
    }

    /// 该侧某一行是否已有语法 span（完整高亮覆盖 / 已跳过则回退懒缓存，或已写入懒缓存）。
    fn has_syntax_for_line(&self, side: DiffSide, line: usize) -> bool {
        let full = match side {
            DiffSide::Left => self.left_syntax.as_ref(),
            DiffSide::Right => self.right_syntax.as_ref(),
        };
        if let Some(doc) = full.filter(|doc| !doc.skipped)
            && doc.spans.get(line).is_some()
        {
            return true;
        }
        match side {
            DiffSide::Left => self.left_lazy_syntax.contains(line),
            DiffSide::Right => self.right_lazy_syntax.contains(line),
        }
    }

    /// 某一侧某一行（0 开始）的语法 span；未提供或已跳过 highlight 时为空切片。
    pub fn syntax_spans(&self, side: DiffSide, line: usize) -> &[SyntaxSpan] {
        let full = match side {
            DiffSide::Left => self.left_syntax.as_ref(),
            DiffSide::Right => self.right_syntax.as_ref(),
        };
        if let Some(spans) = full
            .filter(|doc| !doc.skipped)
            .and_then(|doc| doc.spans.get(line))
        {
            return spans.as_slice();
        }
        match side {
            DiffSide::Left => self.left_lazy_syntax.spans(line),
            DiffSide::Right => self.right_lazy_syntax.spans(line),
        }
    }

    /// 当前显示模式下，指定侧某一行（1 开始）所在的列表行下标。
    pub fn row_for_side_line(&self, side: DiffSide, line: u32) -> Option<usize> {
        let idx = usize::try_from(line.checked_sub(1)?).ok()?;
        match self.display_mode {
            DiffDisplayMode::SideBySide => match side {
                DiffSide::Left => self.left_line_row.get(idx).copied(),
                DiffSide::Right => self.right_line_row.get(idx).copied(),
            },
            DiffDisplayMode::Independent => Some(idx),
            DiffDisplayMode::Unified => self.unified_row_for_side_line(side, idx),
        }
    }

    /// 指定侧的文档总行数。
    pub fn side_line_count(&self, side: DiffSide) -> usize {
        match side {
            DiffSide::Left => self.left.as_ref().map_or(0, |doc| doc.line_count()),
            DiffSide::Right => self.right.as_ref().map_or(0, |doc| doc.line_count()),
        }
    }

    /// 计算一段列表行范围在当前显示模式下对应的两侧文档行范围（已加上上下 `margin` 行并钳制）。
    ///
    /// 返回每侧至多一个 `[start_line, end_line)`（0 开始）；未就绪、二进制或空行范围返回空。
    pub fn visible_line_ranges(
        &self,
        list: DiffListId,
        rows: Range<usize>,
        margin: usize,
    ) -> Vec<(DiffSide, Range<usize>)> {
        if !self.is_ready() || self.is_binary() || rows.start >= rows.end {
            return Vec::new();
        }
        let mut left_bounds: Option<(usize, usize)> = None;
        let mut right_bounds: Option<(usize, usize)> = None;
        let include = |bounds: &mut Option<(usize, usize)>, line: usize| match bounds {
            Some((min, max)) => {
                if line < *min {
                    *min = line;
                }
                if line > *max {
                    *max = line;
                }
            }
            None => *bounds = Some((line, line)),
        };
        match list {
            DiffListId::Shared => {
                for row in rows {
                    let Some(diff_row) = self.sbs_row(row) else {
                        continue;
                    };
                    if let Some(line) = diff_row.left {
                        include(&mut left_bounds, line);
                    }
                    if let Some(line) = diff_row.right {
                        include(&mut right_bounds, line);
                    }
                }
            }
            DiffListId::Unified => {
                for row in rows {
                    let Some(unified) = self.unified_rows.get(row) else {
                        continue;
                    };
                    let old = unified
                        .old_line
                        .and_then(|line| usize::try_from(line).ok())
                        .and_then(|line| line.checked_sub(1));
                    let new = unified
                        .new_line
                        .and_then(|line| usize::try_from(line).ok())
                        .and_then(|line| line.checked_sub(1));
                    if let Some(line) = old {
                        include(&mut left_bounds, line);
                    }
                    if let Some(line) = new {
                        include(&mut right_bounds, line);
                    }
                }
            }
            DiffListId::Left => {
                let total = self.side_line_count(DiffSide::Left);
                let start = rows.start.min(total);
                let end = rows.end.min(total);
                if start < end {
                    left_bounds = Some((start, end - 1));
                }
            }
            DiffListId::Right => {
                let total = self.side_line_count(DiffSide::Right);
                let start = rows.start.min(total);
                let end = rows.end.min(total);
                if start < end {
                    right_bounds = Some((start, end - 1));
                }
            }
        }
        let mut ranges = Vec::with_capacity(2);
        for (side, bounds) in [
            (DiffSide::Left, left_bounds),
            (DiffSide::Right, right_bounds),
        ] {
            let Some((min, max)) = bounds else {
                continue;
            };
            let total = self.side_line_count(side);
            let start = min.saturating_sub(margin);
            let end = max.saturating_add(1).saturating_add(margin).min(total);
            if start < end {
                ranges.push((side, start..end));
            }
        }
        ranges
    }

    /// 为当前可见行规划视口懒语法高亮请求，并更新已请求覆盖范围。
    ///
    /// - `rows` 为虚拟列表当前渲染的行区间；两侧各扩展 `margin` 行后再补充 `prefetch` 行预取；
    /// - 已有完整语法高亮（[`DiffViewModel::syntax_ready_for_side`]）或所需行已全部在缓存 /
    ///   已请求覆盖范围内时不产生请求；
    /// - 返回的区间为 0 开始的 `[start_line, end_line)`，宿主计算后通过
    ///   [`DiffViewModel::set_syntax_spans`] 回传即可。
    pub fn plan_syntax_requests(
        &mut self,
        list: DiffListId,
        rows: Range<usize>,
        margin: usize,
        prefetch: usize,
    ) -> Vec<(DiffSide, Range<usize>)> {
        let visible = self.visible_line_ranges(list, rows, margin);
        let mut requests = Vec::new();
        for (side, needed) in visible {
            if self.syntax_ready_for_side(side) {
                continue;
            }
            let total = self.side_line_count(side);
            if total == 0 || needed.start >= needed.end {
                continue;
            }
            let Some((first, last)) = self.missing_syntax_bounds(side, needed) else {
                continue;
            };
            let target = first..last.saturating_add(1);
            let index = match side {
                DiffSide::Left => 0,
                DiffSide::Right => 1,
            };
            let coverage = self.syntax_coverage[index].clone();
            let Some(cov) = coverage else {
                let start = target.start.saturating_sub(prefetch);
                let end = target.end.saturating_add(prefetch).min(total);
                let request = start..end;
                self.syntax_coverage[index] = Some(request.clone());
                requests.push((side, request));
                continue;
            };
            if cov.start <= target.start && target.end <= cov.end {
                continue;
            }
            if target.end < cov.start || target.start > cov.end {
                let start = target.start.saturating_sub(prefetch);
                let end = target.end.saturating_add(prefetch).min(total);
                let request = start..end;
                self.syntax_coverage[index] = Some(request.clone());
                requests.push((side, request));
                continue;
            }
            let mut new_start = cov.start;
            let mut new_end = cov.end;
            let extend_left = target.start < cov.start;
            let extend_right = target.end > cov.end;
            if extend_left && extend_right {
                new_start = target.start.saturating_sub(prefetch);
                new_end = target.end.saturating_add(prefetch).min(total);
                requests.push((side, new_start..new_end));
            } else if extend_left {
                new_start = target.start.saturating_sub(prefetch);
                requests.push((side, new_start..cov.start));
            } else if extend_right {
                new_end = target.end.saturating_add(prefetch).min(total);
                requests.push((side, cov.end..new_end));
            }
            if new_start != cov.start || new_end != cov.end {
                self.syntax_coverage[index] = Some(new_start..new_end);
            }
        }
        requests
    }

    fn missing_syntax_bounds(&self, side: DiffSide, range: Range<usize>) -> Option<(usize, usize)> {
        let end = range.end.min(self.side_line_count(side));
        if range.start >= end {
            return None;
        }
        let first = (range.start..end).find(|line| !self.has_syntax_for_line(side, *line))?;
        let last = (range.start..end)
            .rev()
            .find(|line| !self.has_syntax_for_line(side, *line))
            .unwrap_or(first);
        Some((first, last))
    }

    /// 设置决策作用域键（例如「对比标识 + 版本 ID + 路径」）。
    ///
    /// 键发生变化时清空当前决策与撤销 / 重做历史，防止同一路径的决策在不同版本或对比之间
    /// 泄漏；返回作用域键是否发生变化。
    pub fn set_decision_scope(&mut self, scope: Option<String>) -> bool {
        if self.decision_scope == scope {
            return false;
        }
        self.decision_scope = scope;
        self.decisions.clear();
        true
    }

    /// 当前决策作用域键；未设置时为 `None`。
    pub fn decision_scope(&self) -> Option<&str> {
        self.decision_scope.as_deref()
    }

    /// 清除决策作用域键（若与当前不同则同时清空当前决策）。
    pub fn clear_decision_scope(&mut self) -> bool {
        self.set_decision_scope(None)
    }

    /// 丢弃当前 Diff 中不存在的 Hunk 决策（例如切换版本或重算选项后）；返回移除数量。
    ///
    /// 撤销 / 重做历史中涉及被移除 Hunk 的项也会一并丢弃。
    pub fn prune_decisions_to_current_diff(&mut self) -> usize {
        let Some(diff) = self.diff.as_ref() else {
            let removed = self.decisions.decided_count();
            self.decisions.clear();
            return removed;
        };
        let valid: BTreeSet<&str> = diff.hunks.iter().map(|hunk| hunk.id.as_str()).collect();
        self.decisions
            .retain(|hunk_id| valid.contains(hunk_id))
            .len()
    }

    /// 当前 Diff 中已接受的稳定 Hunk ID（只包含当前 Diff 实际存在的 hunk）。
    pub fn accepted_hunk_ids(&self) -> Vec<String> {
        let Some(diff) = self.diff.as_ref() else {
            return Vec::new();
        };
        diff.hunks
            .iter()
            .filter(|hunk| self.decisions.decision(&hunk.id) == HunkDecision::Accepted)
            .map(|hunk| hunk.id.clone())
            .collect()
    }

    /// 设置宿主提供的行级批注标记表。
    pub fn set_line_markers(&mut self, markers: LineMarkers) {
        self.markers = markers;
    }

    /// 当前行级批注标记表。
    pub fn markers(&self) -> &LineMarkers {
        &self.markers
    }

    /// 某一侧某一行（1 开始）的批注数量。
    pub fn marker_count(&self, side: DiffSide, line: u32) -> usize {
        self.markers.count(side, line)
    }

    // ---- 行与映射查询 -----------------------------------------------------

    /// 双栏同步模式的一行（[`FileDiff::rows`] 下标）。
    pub fn sbs_row(&self, row: usize) -> Option<&DiffRow> {
        self.diff.as_ref()?.rows.get(row)
    }

    /// Unified 模式下的一行。
    pub fn unified_row(&self, row: usize) -> Option<&UnifiedRow> {
        self.unified_rows.get(row)
    }

    /// Unified 模式下的一行对应的 [`DiffLine`]（内容与高亮）。
    pub fn unified_line(&self, row: usize) -> Option<&DiffLine> {
        let unified = self.unified_rows.get(row)?;
        self.diff.as_ref()?.unified_line(unified)
    }

    /// 独立滚动模式下某一侧某一文档行（0 开始）的 Diff 元数据。
    pub fn side_line_info(&self, side: DiffSide, line: usize) -> Option<&SideLineInfo> {
        match side {
            DiffSide::Left => self.left_rows.get(line),
            DiffSide::Right => self.right_rows.get(line),
        }
    }

    /// 某一侧某一文档行（0 开始）的文本内容（不含行终止符）。
    pub fn line_text(&self, side: DiffSide, line: usize) -> Option<&str> {
        match side {
            DiffSide::Left => self.left.as_ref(),
            DiffSide::Right => self.right.as_ref(),
        }
        .and_then(|doc| doc.line(line))
    }

    /// 指定列表指定行的行类型；越界或未加载为 `None`。
    pub fn row_kind_for(&self, list: DiffListId, row: usize) -> Option<DiffRowKind> {
        match list {
            DiffListId::Shared => Some(self.sbs_row(row)?.kind),
            DiffListId::Left => Some(self.side_line_info(DiffSide::Left, row)?.kind),
            DiffListId::Right => Some(self.side_line_info(DiffSide::Right, row)?.kind),
            DiffListId::Unified => match self.unified_row(row)?.kind {
                rw_diff_engine::DiffLineKind::Context => Some(DiffRowKind::Equal),
                rw_diff_engine::DiffLineKind::Deleted => Some(DiffRowKind::Deleted),
                rw_diff_engine::DiffLineKind::Added => Some(DiffRowKind::Added),
            },
        }
    }

    /// 指定列表指定行所属的 hunk 下标。
    pub fn row_hunk_index(&self, list: DiffListId, row: usize) -> Option<usize> {
        match list {
            DiffListId::Shared => self.sbs_row(row)?.hunk_index,
            DiffListId::Left => self.side_line_info(DiffSide::Left, row)?.hunk_index,
            DiffListId::Right => self.side_line_info(DiffSide::Right, row)?.hunk_index,
            DiffListId::Unified => Some(self.unified_row(row)?.hunk_index),
        }
    }

    /// 指定列表指定行所属 hunk 的稳定 ID。
    pub fn row_hunk_id(&self, list: DiffListId, row: usize) -> Option<&str> {
        let hunk = self.row_hunk_index(list, row)?;
        self.diff.as_ref()?.hunks.get(hunk).map(|h| h.id.as_str())
    }

    /// 指定列表指定行在某一侧的 1 开始行号（该侧为占位行时为 `None`）。
    pub fn row_side_line(&self, list: DiffListId, row: usize, side: DiffSide) -> Option<u32> {
        let index = match list {
            DiffListId::Shared => {
                let diff_row = self.sbs_row(row)?;
                match side {
                    DiffSide::Left => diff_row.left?,
                    DiffSide::Right => diff_row.right?,
                }
            }
            DiffListId::Left => {
                if side != DiffSide::Left {
                    return None;
                }
                self.left_rows.get(row)?;
                row
            }
            DiffListId::Right => {
                if side != DiffSide::Right {
                    return None;
                }
                self.right_rows.get(row)?;
                row
            }
            DiffListId::Unified => {
                let unified = self.unified_row(row)?;
                match side {
                    DiffSide::Left => return unified.old_line,
                    DiffSide::Right => return unified.new_line,
                }
            }
        };
        u32::try_from(index.saturating_add(1)).ok()
    }

    /// 指定行的默认操作侧与 1 开始行号（用于批注、复制位置等行级操作）。
    ///
    /// 双栏中优先新侧（修改 / 新增 / 未变更行），纯删除行取旧侧；Unified 中删除行取旧侧，
    /// 其余取新侧。
    pub fn row_primary_side(&self, list: DiffListId, row: usize) -> Option<(DiffSide, u32)> {
        match list {
            DiffListId::Shared => {
                let diff_row = self.sbs_row(row)?;
                if diff_row.kind == DiffRowKind::Deleted {
                    let line = diff_row.left?;
                    return Some((DiffSide::Left, u32::try_from(line + 1).ok()?));
                }
                if let Some(line) = diff_row.right {
                    return Some((DiffSide::Right, u32::try_from(line + 1).ok()?));
                }
                let line = diff_row.left?;
                Some((DiffSide::Left, u32::try_from(line + 1).ok()?))
            }
            DiffListId::Left => self
                .row_side_line(list, row, DiffSide::Left)
                .map(|line| (DiffSide::Left, line)),
            DiffListId::Right => self
                .row_side_line(list, row, DiffSide::Right)
                .map(|line| (DiffSide::Right, line)),
            DiffListId::Unified => {
                let unified = self.unified_row(row)?;
                if unified.kind == rw_diff_engine::DiffLineKind::Deleted {
                    unified.old_line.map(|line| (DiffSide::Left, line))
                } else if let Some(line) = unified.new_line {
                    Some((DiffSide::Right, line))
                } else {
                    unified.old_line.map(|line| (DiffSide::Left, line))
                }
            }
        }
    }

    /// 该行是否包含变更（供「接受 Hunk / 拒绝 Hunk」悬停按钮判断「仅变更行」）。
    pub fn row_has_changed_line(&self, list: DiffListId, row: usize) -> bool {
        self.row_hunk_index(list, row).is_some()
            && self
                .row_kind_for(list, row)
                .is_some_and(|kind| kind != DiffRowKind::Equal)
    }

    /// 该行是否是其所属 hunk 在对应列表中的第一行（用于 gutter 决策标记）。
    pub fn row_is_hunk_start(&self, list: DiffListId, row: usize) -> bool {
        let Some(hunk) = self.row_hunk_index(list, row) else {
            return false;
        };
        match list {
            DiffListId::Shared => self
                .diff
                .as_ref()
                .and_then(|diff| diff.hunk_row_ranges.get(hunk))
                .is_some_and(|range| range.start == row),
            DiffListId::Unified => self
                .unified_hunk_ranges
                .get(hunk)
                .is_some_and(|range| range.start == row),
            DiffListId::Left => self.hunk_left_starts.get(hunk).copied().flatten() == Some(row),
            DiffListId::Right => self.hunk_right_starts.get(hunk).copied().flatten() == Some(row),
        }
    }

    /// 该行「复制代码」应复制的文本（原始文档内容，不含行终止符，也不含空白字形替换）。
    pub fn copy_text_for_row(&self, list: DiffListId, row: usize) -> Option<String> {
        match list {
            DiffListId::Shared => {
                let diff_row = self.sbs_row(row)?;
                if diff_row.kind == DiffRowKind::Deleted {
                    let line = diff_row.left?;
                    self.line_text(DiffSide::Left, line).map(str::to_string)
                } else if let Some(line) = diff_row.right {
                    self.line_text(DiffSide::Right, line).map(str::to_string)
                } else if let Some(line) = diff_row.left {
                    self.line_text(DiffSide::Left, line).map(str::to_string)
                } else {
                    None
                }
            }
            DiffListId::Left => self.line_text(DiffSide::Left, row).map(str::to_string),
            DiffListId::Right => self.line_text(DiffSide::Right, row).map(str::to_string),
            DiffListId::Unified => {
                let (side, line) = self.row_primary_side(list, row)?;
                let index = usize::try_from(line.saturating_sub(1)).ok()?;
                self.line_text(side, index).map(str::to_string)
            }
        }
    }

    /// 该行在指定侧的代码文本（SideBySide 悬停到左 / 右半行时按该侧复制）。
    pub fn copy_text_for_row_on_side(
        &self,
        list: DiffListId,
        row: usize,
        side: DiffSide,
    ) -> Option<String> {
        let line = self.row_side_line(list, row, side)?;
        let index = usize::try_from(line.saturating_sub(1)).ok()?;
        self.line_text(side, index).map(str::to_string)
    }

    /// 该行「复制位置」的文本：`path:line`（1 开始行号，主操作侧）。
    pub fn copy_location_for_row(&self, list: DiffListId, row: usize) -> Option<String> {
        let (side, line) = self.row_primary_side(list, row)?;
        Some(format_location(
            self.path_for_side(side),
            LineRange::single(line),
        ))
    }

    /// 该行在指定侧的「复制位置」文本：`path:line`。
    pub fn copy_location_for_row_on_side(
        &self,
        list: DiffListId,
        row: usize,
        side: DiffSide,
    ) -> Option<String> {
        let line = self.row_side_line(list, row, side)?;
        Some(format_location(
            self.path_for_side(side),
            LineRange::single(line),
        ))
    }

    /// 该行的 Markdown 可点击链接（`[file:line](path#Lline)`），`side` 为 `None` 时使用主操作侧。
    pub fn markdown_link_for_row(&self, list: DiffListId, row: usize) -> Option<String> {
        self.markdown_link_for_row_on_side(list, row, None)
    }

    /// 该行在指定侧（或主操作侧）的 Markdown 可点击链接。
    pub fn markdown_link_for_row_on_side(
        &self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
    ) -> Option<String> {
        let (side, line) = self.row_effective_side_line(list, row, side)?;
        Some(format_markdown_link(
            self.path_for_side(side),
            LineRange::single(line),
        ))
    }

    /// 该行应使用的侧与 1 开始行号：显式 `side` 在该行有行时优先，否则回退主操作侧。
    pub fn row_effective_side_line(
        &self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
    ) -> Option<(DiffSide, u32)> {
        match side {
            Some(side) => self
                .row_side_line(list, row, side)
                .map(|line| (side, line))
                .or_else(|| self.row_primary_side(list, row)),
            None => self.row_primary_side(list, row),
        }
    }

    /// 当前选区是否覆盖该行（按选区所在侧）；覆盖时返回选区侧与范围。
    ///
    /// 用于悬停操作条 / 右键菜单决定「复制选区 / 复制此行」及「为选区添加批注」，
    /// 避免选区外的行被过期选区劫持。
    pub fn row_selection_overlap(
        &self,
        list: DiffListId,
        row: usize,
    ) -> Option<(DiffSide, LineRange)> {
        let selection = self.selection?;
        let range = selection.range();
        let line = self.row_side_line(list, row, selection.side)?;
        range.contains(line).then_some((selection.side, range))
    }

    /// 当前选区的位置标记：`path:start-end`（单行时为 `path:line`）。
    pub fn selection_location(&self) -> Option<String> {
        let selection = self.selection?;
        Some(format_location(
            self.path_for_side(selection.side),
            selection.range(),
        ))
    }

    /// 当前选区的 Markdown 可点击链接：`[file:start-end](path#Lstart-Lend)`。
    pub fn selection_markdown_link(&self) -> Option<String> {
        let selection = self.selection?;
        Some(format_markdown_link(
            self.path_for_side(selection.side),
            selection.range(),
        ))
    }

    /// 添加批注的目标：悬停行落在选区内时使用选区；否则为该行默认侧的单行范围。
    pub fn annotation_target_for_row(
        &self,
        list: DiffListId,
        row: usize,
    ) -> Option<(DiffSide, LineRange)> {
        self.annotation_target_for_row_on_side(list, row, None)
    }

    /// 带显式侧（SideBySide 悬停半行）的添加批注目标。
    ///
    /// 仅当悬停行确实落在当前选区内时才使用选区；否则使用该行指定侧（或默认侧）的单行，
    /// 避免在另一行悬停时仍误用旧选区。
    pub fn annotation_target_for_row_on_side(
        &self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
    ) -> Option<(DiffSide, LineRange)> {
        if let Some(overlap) = self.row_selection_overlap(list, row) {
            return Some(overlap);
        }
        let (side, line) = self.row_effective_side_line(list, row, side)?;
        Some((side, LineRange::single(line)))
    }

    /// 查看批注的目标：仅在该行某一侧存在宿主标记时返回（优先默认侧）。
    pub fn view_annotation_target_for_row(
        &self,
        list: DiffListId,
        row: usize,
    ) -> Option<(DiffSide, LineRange)> {
        let primary = self.row_primary_side(list, row);
        if let Some((side, line)) = primary
            && self.marker_count(side, line) > 0
        {
            return Some((side, LineRange::single(line)));
        }
        for side in [DiffSide::Left, DiffSide::Right] {
            if Some(side) == primary.map(|(s, _)| s) {
                continue;
            }
            if let Some(line) = self.row_side_line(list, row, side)
                && self.marker_count(side, line) > 0
            {
                return Some((side, LineRange::single(line)));
            }
        }
        None
    }

    /// 指定侧对应的显示路径：左侧在重命名场景优先使用旧路径。
    pub fn path_for_side(&self, side: DiffSide) -> &str {
        if side == DiffSide::Left
            && let Some(old_path) = self.diff.as_ref().and_then(|d| d.old_path.as_deref())
        {
            return old_path;
        }
        &self.path
    }

    // ---- 选区 -------------------------------------------------------------

    /// 当前选区（某一侧连续行）。
    pub fn selection(&self) -> Option<LineSelection> {
        self.selection
    }

    /// 当前选区的侧与规范化行范围。
    pub fn selected_range(&self) -> Option<(DiffSide, LineRange)> {
        self.selection
            .map(|selection| (selection.side, selection.range()))
    }

    /// 选中某一侧的一段连续行范围；任一端点越界返回 `false`。
    pub fn select_range(&mut self, side: DiffSide, range: LineRange) -> bool {
        if !self.is_valid_side_line(side, range.start) || !self.is_valid_side_line(side, range.end)
        {
            return false;
        }
        self.selection = Some(LineSelection {
            side,
            anchor: range.start,
            focus: range.end,
        });
        true
    }

    /// 选中某一侧的整个文档（`Ctrl+A`）；空文档返回 `false`。
    pub fn select_all_on_side(&mut self, side: DiffSide) -> bool {
        let count = self.side_line_count(side);
        if count == 0 {
            return false;
        }
        let Ok(end) = u32::try_from(count) else {
            return false;
        };
        self.select_range(side, LineRange::new(1, end))
    }

    /// 在某一侧某一行（1 开始）开始新选区（单行）。无效行返回 `false`。
    pub fn begin_selection(&mut self, side: DiffSide, line: u32) -> bool {
        if !self.is_valid_side_line(side, line) {
            return false;
        }
        self.selection = Some(LineSelection {
            side,
            anchor: line,
            focus: line,
        });
        true
    }

    /// 扩展选区的焦点行；若当前选区不在指定侧则重新开始选区。
    ///
    /// 返回选区是否发生变化。
    pub fn extend_selection(&mut self, side: DiffSide, line: u32) -> bool {
        if !self.is_valid_side_line(side, line) {
            return false;
        }
        match self.selection.as_mut() {
            Some(selection) if selection.side == side => {
                if selection.focus == line {
                    return false;
                }
                selection.focus = line;
                true
            }
            _ => {
                self.selection = Some(LineSelection {
                    side,
                    anchor: line,
                    focus: line,
                });
                true
            }
        }
    }

    /// 拖选时把鼠标所在行映射到选区侧：优先保持当前选区所在侧；
    /// 该行在选区所在侧没有行时返回 `None`（调用方跳过该行，不重置选区）。
    ///
    /// 用于 Unified 模式跨过纯删除 / 纯新增行时保持多行选区连续。
    pub fn extend_target_for_row(
        &self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
    ) -> Option<(DiffSide, u32)> {
        match side {
            Some(side) => self.row_side_line(list, row, side).map(|line| (side, line)),
            None => match self.selection {
                Some(selection) => self
                    .row_side_line(list, row, selection.side)
                    .map(|line| (selection.side, line)),
                None => self.row_primary_side(list, row),
            },
        }
    }

    /// 清除选区。
    pub fn clear_selection(&mut self) {
        if let Some(selection) = self.selection.take() {
            let _ = selection;
        }
    }

    /// 当前选区覆盖的代码文本（按行拼接，行间使用 `\n`）。
    ///
    /// Unified 模式只复制当前选区侧**可见**的变更块行，绝不把两个变更块之间未显示的行
    /// 一起拷进剪贴板；双栏 / 独立模式按该侧文档连续行范围复制。
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let range = selection.range();
        if self.display_mode == DiffDisplayMode::Unified {
            let mut lines = Vec::new();
            for row in 0..self.unified_rows.len() {
                let Some(line) = self.row_side_line(DiffListId::Unified, row, selection.side)
                else {
                    continue;
                };
                if !range.contains(line) {
                    continue;
                }
                if let Some(index) = usize::try_from(line.saturating_sub(1)).ok()
                    && let Some(text) = self.line_text(selection.side, index)
                {
                    lines.push(text.to_string());
                }
            }
            return Some(lines.join("\n"));
        }
        let doc = self.doc_for_side(selection.side)?;
        let start = usize::try_from(range.start).ok()?.saturating_sub(1);
        let end = usize::try_from(range.end).ok()?.min(doc.line_count());
        if start >= end {
            return Some(String::new());
        }
        let mut lines = Vec::with_capacity(end - start);
        for index in start..end {
            if let Some(line) = doc.line(index) {
                lines.push(line);
            }
        }
        Some(lines.join("\n"))
    }

    fn doc_for_side(&self, side: DiffSide) -> Option<&TextDocument> {
        match side {
            DiffSide::Left => self.left.as_deref(),
            DiffSide::Right => self.right.as_deref(),
        }
    }

    fn is_valid_side_line(&self, side: DiffSide, line: u32) -> bool {
        if line == 0 {
            return false;
        }
        self.doc_for_side(side)
            .is_some_and(|doc| (line as usize) <= doc.line_count())
    }

    // ---- Hunk 导航与决策 --------------------------------------------------

    /// Hunk 总数。
    pub fn hunk_count(&self) -> usize {
        self.diff.as_ref().map_or(0, |diff| diff.hunks.len())
    }

    /// 当前 hunk 下标（由导航设置；未导航时为 `None`）。
    pub fn current_hunk(&self) -> Option<usize> {
        self.current_hunk.filter(|&index| index < self.hunk_count())
    }

    /// 当前 hunk 的 git 风格头部（`@@ -a,b +c,d @@`）。
    pub fn hunk_header(&self, index: usize) -> Option<String> {
        Some(self.diff.as_ref()?.hunks.get(index)?.header())
    }

    /// 指定 hunk 的位置标记：优先新侧的 `path:start-end`，纯删除块回退旧侧。
    pub fn hunk_location_label(&self, index: usize) -> Option<String> {
        let hunk = self.diff.as_ref()?.hunks.get(index)?;
        let (side, start, count) = if hunk.new_count > 0 {
            (DiffSide::Right, hunk.new_start, hunk.new_count)
        } else if hunk.old_count > 0 {
            (DiffSide::Left, hunk.old_start, hunk.old_count)
        } else {
            return None;
        };
        let end = start.saturating_add(count.saturating_sub(1));
        Some(format_location(
            self.path_for_side(side),
            LineRange::new(start, end),
        ))
    }

    /// 当前变更块的展示标签 `变更块 i/N`（未选中时 `变更块 -/N`）。
    ///
    /// 「变更块」即 git diff 中的 hunk（`@@ -a,b +c,d @@` 区块）。
    pub fn current_hunk_label(&self) -> String {
        let total = self.hunk_count();
        match self.current_hunk() {
            Some(index) => format!("变更块 {}/{}", index + 1, total),
            None => format!("变更块 -/{}", total),
        }
    }

    /// 按稳定 hunk ID 查找当前 Diff 中的下标。
    pub fn hunk_index_by_id(&self, hunk_id: &str) -> Option<usize> {
        self.diff
            .as_ref()?
            .hunks
            .iter()
            .position(|hunk| hunk.id == hunk_id)
    }

    /// 点击 / 选行时把当前变更块同步为命中行所属的变更块（不滚动）。
    ///
    /// 仅当该行属于某个变更块时更新；返回命中的变更块下标。
    pub fn sync_current_hunk_for_row(&mut self, list: DiffListId, row: usize) -> Option<usize> {
        let index = self.row_hunk_index(list, row)?;
        if index < self.hunk_count() {
            self.current_hunk = Some(index);
            Some(index)
        } else {
            None
        }
    }

    /// 键盘光标移动时把当前变更块同步为指定侧行号所属的变更块（不滚动）。
    pub fn sync_current_hunk_for_side_line(&mut self, side: DiffSide, line: u32) {
        let Some(row) = self.row_for_side_line(side, line) else {
            return;
        };
        let list = match self.display_mode {
            DiffDisplayMode::SideBySide => DiffListId::Shared,
            DiffDisplayMode::Independent => match side {
                DiffSide::Left => DiffListId::Left,
                DiffSide::Right => DiffListId::Right,
            },
            DiffDisplayMode::Unified => DiffListId::Unified,
        };
        if let Some(index) = self.row_hunk_index(list, row)
            && index < self.hunk_count()
        {
            self.current_hunk = Some(index);
        }
    }

    /// 指定变更块在首选的语义侧（新侧优先，纯删除回退旧侧）上的行范围。
    pub fn hunk_selection_range(&self, index: usize) -> Option<(DiffSide, LineRange)> {
        let hunk = self.diff.as_ref()?.hunks.get(index)?;
        let (side, start, count) = if hunk.new_count > 0 {
            (DiffSide::Right, hunk.new_start, hunk.new_count)
        } else if hunk.old_count > 0 {
            (DiffSide::Left, hunk.old_start, hunk.old_count)
        } else {
            return None;
        };
        if start == 0 {
            return None;
        }
        let end = start.saturating_add(count.saturating_sub(1));
        Some((side, LineRange::new(start, end)))
    }

    /// 选中指定变更块覆盖的行范围（不滚动）；越界或范围无效返回 `false`。
    pub fn select_hunk_range(&mut self, index: usize) -> bool {
        let Some((side, range)) = self.hunk_selection_range(index) else {
            return false;
        };
        if !self.select_range(side, range) {
            return false;
        }
        if index < self.hunk_count() {
            self.current_hunk = Some(index);
        }
        true
    }

    /// 跳到下一个 hunk（回绕）；更新当前 hunk 并入队滚动目标。
    pub fn next_hunk(&mut self) -> Option<usize> {
        self.next_hunk_with_wrap().map(|(index, _)| index)
    }

    /// 跳到下一个变更块（首尾循环）；返回 `(下标, 是否从最后一个回绕到第一个)`。
    pub fn next_hunk_with_wrap(&mut self) -> Option<(usize, bool)> {
        let total = self.hunk_count();
        if total == 0 {
            self.current_hunk = None;
            return None;
        }
        let (next, wrapped) = match self.current_hunk() {
            Some(index) if index + 1 >= total => (0, true),
            Some(index) => (index + 1, false),
            None => (0, false),
        };
        self.select_hunk(next).map(|index| (index, wrapped))
    }

    /// 跳到上一个变更块（首尾循环）；返回 `(下标, 是否从第一个回绕到最后一个)`。
    pub fn previous_hunk(&mut self) -> Option<usize> {
        self.previous_hunk_with_wrap().map(|(index, _)| index)
    }

    /// 跳到上一个变更块（首尾循环）；返回 `(下标, 是否从第一个回绕到最后一个)`。
    pub fn previous_hunk_with_wrap(&mut self) -> Option<(usize, bool)> {
        let total = self.hunk_count();
        if total == 0 {
            self.current_hunk = None;
            return None;
        }
        let (previous, wrapped) = match self.current_hunk() {
            Some(0) => (total - 1, true),
            Some(index) => (index - 1, false),
            None => (total - 1, false),
        };
        self.select_hunk(previous).map(|index| (index, wrapped))
    }

    /// 选中指定 hunk 并滚动到其开始行；越界返回 `None`。
    pub fn select_hunk(&mut self, index: usize) -> Option<usize> {
        if index >= self.hunk_count() {
            return None;
        }
        self.current_hunk = Some(index);
        self.scroll_to_hunk(index);
        Some(index)
    }

    fn scroll_to_hunk(&mut self, index: usize) {
        self.pending_scrolls.clear();
        match self.display_mode {
            DiffDisplayMode::SideBySide => {
                if let Some(range) = self
                    .diff
                    .as_ref()
                    .and_then(|diff| diff.hunk_row_ranges.get(index).cloned())
                {
                    self.sbs_top = self.clamp_top(DiffListId::Shared, range.start);
                    self.push_scroll(DiffListId::Shared, range.start);
                }
            }
            DiffDisplayMode::Unified => {
                if let Some(range) = self.unified_hunk_ranges.get(index).cloned() {
                    self.unified_top = self.clamp_top(DiffListId::Unified, range.start);
                    self.push_scroll(DiffListId::Unified, range.start);
                }
            }
            DiffDisplayMode::Independent => {
                if let Some(Some(row)) = self.hunk_left_starts.get(index).copied() {
                    self.left_top = self.clamp_top(DiffListId::Left, row);
                    self.push_scroll(DiffListId::Left, row);
                }
                if let Some(Some(row)) = self.hunk_right_starts.get(index).copied() {
                    self.right_top = self.clamp_top(DiffListId::Right, row);
                    self.push_scroll(DiffListId::Right, row);
                }
            }
        }
    }

    /// 决策集合（只读）。
    pub fn decisions(&self) -> &HunkDecisionSet {
        &self.decisions
    }

    /// 指定下标 hunk 的决策。
    pub fn hunk_decision(&self, index: usize) -> HunkDecision {
        self.diff
            .as_ref()
            .and_then(|diff| diff.hunks.get(index))
            .map_or(HunkDecision::Undecided, |hunk| {
                self.decisions.decision(&hunk.id)
            })
    }

    /// 指定行所属 hunk 的决策（不在 hunk 内为 `Undecided`）。
    pub fn row_decision(&self, list: DiffListId, row: usize) -> HunkDecision {
        match self.row_hunk_index(list, row) {
            Some(index) => self.hunk_decision(index),
            None => HunkDecision::Undecided,
        }
    }

    /// 按稳定 hunk ID 设置决策；发生变化时返回变更结果。
    pub fn set_hunk_decision(
        &mut self,
        hunk_id: &str,
        decision: HunkDecision,
    ) -> Option<HunkDecisionChange> {
        self.decisions.set(hunk_id, decision)
    }

    /// 按 hunk 下标设置决策；越界返回 `None`。
    pub fn set_hunk_decision_by_index(
        &mut self,
        index: usize,
        decision: HunkDecision,
    ) -> Option<HunkDecisionChange> {
        let id = self.diff.as_ref()?.hunks.get(index)?.id.clone();
        self.decisions.set(&id, decision)
    }

    /// 接受当前 hunk（需先通过导航选中）。
    pub fn accept_current_hunk(&mut self) -> Option<HunkDecisionChange> {
        let index = self.current_hunk()?;
        self.set_hunk_decision_by_index(index, HunkDecision::Accepted)
    }

    /// 拒绝当前 hunk（需先通过导航选中）。
    pub fn reject_current_hunk(&mut self) -> Option<HunkDecisionChange> {
        let index = self.current_hunk()?;
        self.set_hunk_decision_by_index(index, HunkDecision::Rejected)
    }

    /// 撤销最近一次 hunk 决策，返回撤销后的状态。
    pub fn undo_hunk_decision(&mut self) -> Option<HunkDecisionChange> {
        self.decisions.undo()
    }

    /// 重做最近一次被撤销的 hunk 决策，返回重做后的状态。
    pub fn redo_hunk_decision(&mut self) -> Option<HunkDecisionChange> {
        self.decisions.redo()
    }

    // ---- 查找 -------------------------------------------------------------

    /// 当前查找查询文本。
    pub fn find_query(&self) -> &str {
        &self.find_query
    }

    /// 全部命中（按当前双栏行顺序排列，左右两侧均覆盖）。
    pub fn find_matches(&self) -> &[DiffFindMatch] {
        &self.find_matches
    }

    /// 命中总数。
    pub fn find_total(&self) -> usize {
        self.find_matches.len()
    }

    /// 当前命中下标（0 开始）；无命中时为 `None`。
    pub fn find_current_index(&self) -> Option<usize> {
        self.find_current
    }

    /// 当前命中的副本。
    pub fn find_current(&self) -> Option<DiffFindMatch> {
        self.find_current
            .and_then(|index| self.find_matches.get(index).copied())
    }

    /// 某一侧某一文档行（0 开始）上的全部命中字节范围 `(start, end)`。
    pub fn find_spans_on_line(&self, side: DiffSide, doc_line: u32) -> &[(usize, usize)] {
        self.find_line_spans
            .get(&(side, doc_line))
            .map_or(&[], Vec::as_slice)
    }

    /// 设置查询文本并重新扫描两侧；当前命中重置为 `None`。
    pub fn set_query(&mut self, query: &str) {
        self.find_query = query.to_string();
        self.find_current = None;
        self.rebuild_find_matches();
    }

    /// 清空查找状态。
    pub fn clear_find(&mut self) {
        self.find_query.clear();
        self.find_matches.clear();
        self.find_current = None;
        self.find_line_spans.clear();
    }

    /// 跳到下一个命中（回绕）并入队滚动目标；无命中返回 `None`。
    pub fn find_next(&mut self) -> Option<DiffFindMatch> {
        self.step_find(true)
    }

    /// 跳到上一个命中（回绕）并入队滚动目标；无命中返回 `None`。
    pub fn find_previous(&mut self) -> Option<DiffFindMatch> {
        self.step_find(false)
    }

    fn step_find(&mut self, forward: bool) -> Option<DiffFindMatch> {
        let total = self.find_matches.len();
        if total == 0 {
            self.find_current = None;
            return None;
        }
        let next = match self.find_current {
            Some(index) if index < total => {
                if forward {
                    (index + 1) % total
                } else {
                    (index + total - 1) % total
                }
            }
            _ => {
                if forward {
                    0
                } else {
                    total - 1
                }
            }
        };
        self.find_current = Some(next);
        let hit = self.find_matches[next];
        self.queue_scroll_to_match(hit);
        Some(hit)
    }

    fn queue_scroll_to_match(&mut self, hit: DiffFindMatch) {
        self.pending_scrolls.clear();
        let line = hit.line as usize;
        match self.display_mode {
            DiffDisplayMode::SideBySide => {
                let row = match hit.side {
                    DiffSide::Left => self.left_line_row.get(line).copied(),
                    DiffSide::Right => self.right_line_row.get(line).copied(),
                }
                .unwrap_or(0);
                self.sbs_top = self.clamp_top(DiffListId::Shared, row);
                self.push_scroll(DiffListId::Shared, row);
            }
            DiffDisplayMode::Independent => match hit.side {
                DiffSide::Left => {
                    self.left_top = self.clamp_top(DiffListId::Left, line);
                    self.push_scroll(DiffListId::Left, line);
                }
                DiffSide::Right => {
                    self.right_top = self.clamp_top(DiffListId::Right, line);
                    self.push_scroll(DiffListId::Right, line);
                }
            },
            DiffDisplayMode::Unified => {
                if let Some(row) = self.unified_row_for_side_line(hit.side, line) {
                    self.unified_top = self.clamp_top(DiffListId::Unified, row);
                    self.push_scroll(DiffListId::Unified, row);
                }
            }
        }
    }

    fn rebuild_find_matches(&mut self) {
        let previous = self
            .find_current
            .and_then(|index| self.find_matches.get(index).copied());
        if self.find_query.is_empty() {
            self.find_matches.clear();
            self.find_line_spans.clear();
            self.find_current = None;
            return;
        }
        let Some(diff) = self.diff.as_ref() else {
            self.find_matches.clear();
            self.find_line_spans.clear();
            self.find_current = None;
            return;
        };
        let Some(left_doc) = self.left.as_deref() else {
            return;
        };
        let Some(right_doc) = self.right.as_deref() else {
            return;
        };
        let left_hits = group_matches(&find_matches(left_doc, &self.find_query));
        let right_hits = group_matches(&find_matches(right_doc, &self.find_query));

        let mut ordered = Vec::new();
        for row in &diff.rows {
            if let Some(line) = row.left {
                push_side_hits(&mut ordered, DiffSide::Left, line, &left_hits);
            }
            if let Some(line) = row.right {
                push_side_hits(&mut ordered, DiffSide::Right, line, &right_hits);
            }
        }

        let mut line_spans = BTreeMap::new();
        for (line, spans) in &left_hits {
            line_spans.insert((DiffSide::Left, *line), spans.clone());
        }
        for (line, spans) in &right_hits {
            line_spans.insert((DiffSide::Right, *line), spans.clone());
        }
        self.find_matches = ordered;
        self.find_line_spans = line_spans;
        self.find_current = previous.and_then(|prev| {
            self.find_matches
                .iter()
                .position(|candidate| *candidate == prev)
        });
    }

    fn unified_row_for_side_line(&self, side: DiffSide, line: usize) -> Option<usize> {
        if self.unified_rows.is_empty() {
            return None;
        }
        let target = u32::try_from(line.saturating_add(1)).ok()?;
        let mut nearest_after = None;
        for (index, row) in self.unified_rows.iter().enumerate() {
            let value = match side {
                DiffSide::Left => row.old_line,
                DiffSide::Right => row.new_line,
            };
            if let Some(value) = value {
                if value == target {
                    return Some(index);
                }
                if nearest_after.is_none() && value > target {
                    nearest_after = Some(index);
                }
            }
        }
        nearest_after.or_else(|| self.unified_rows.len().checked_sub(1))
    }

    fn current_hunk_id(&self) -> Option<String> {
        let index = self.current_hunk()?;
        Some(self.diff.as_ref()?.hunks.get(index)?.id.clone())
    }
}

fn group_matches(hits: &[crate::model::FindMatch]) -> BTreeMap<u32, Vec<(usize, usize)>> {
    let mut grouped: BTreeMap<u32, Vec<(usize, usize)>> = BTreeMap::new();
    for hit in hits {
        if let Ok(line) = u32::try_from(hit.line) {
            grouped
                .entry(line)
                .or_default()
                .push((hit.start_byte, hit.end_byte));
        }
    }
    grouped
}

fn push_side_hits(
    out: &mut Vec<DiffFindMatch>,
    side: DiffSide,
    line: usize,
    hits: &BTreeMap<u32, Vec<(usize, usize)>>,
) {
    let Ok(line32) = u32::try_from(line) else {
        return;
    };
    let Some(spans) = hits.get(&line32) else {
        return;
    };
    for &(start_byte, end_byte) in spans {
        out.push(DiffFindMatch {
            side,
            line: line32,
            start_byte,
            end_byte,
        });
    }
}

struct DerivedTables {
    left_rows: Vec<SideLineInfo>,
    right_rows: Vec<SideLineInfo>,
    unified_rows: Vec<UnifiedRow>,
    unified_hunk_ranges: Vec<Range<usize>>,
    hunk_left_starts: Vec<Option<usize>>,
    hunk_right_starts: Vec<Option<usize>>,
    left_line_row: Vec<usize>,
    right_line_row: Vec<usize>,
}

impl DerivedTables {
    fn build(diff: &FileDiff, left: &TextDocument, right: &TextDocument) -> Self {
        let left_rows = build_side_rows(diff, left.line_count(), true);
        let right_rows = build_side_rows(diff, right.line_count(), false);
        let unified_rows = diff.unified_rows();
        let unified_hunk_ranges = build_unified_hunk_ranges(diff);
        let (hunk_left_starts, hunk_right_starts) = build_hunk_side_starts(diff);
        let (left_line_row, right_line_row) =
            build_line_row_maps(diff, left.line_count(), right.line_count());
        DerivedTables {
            left_rows,
            right_rows,
            unified_rows,
            unified_hunk_ranges,
            hunk_left_starts,
            hunk_right_starts,
            left_line_row,
            right_line_row,
        }
    }
}

fn build_side_rows(diff: &FileDiff, line_count: usize, left_side: bool) -> Vec<SideLineInfo> {
    let mut rows = vec![SideLineInfo::default(); line_count];
    for row in &diff.rows {
        let (line, highlights) = if left_side {
            (row.left, &row.left_highlights)
        } else {
            (row.right, &row.right_highlights)
        };
        let Some(line) = line else {
            continue;
        };
        if let Some(slot) = rows.get_mut(line) {
            *slot = SideLineInfo {
                kind: row.kind,
                hunk_index: row.hunk_index,
                highlights: highlights.clone(),
            };
        }
    }
    rows
}

fn build_unified_hunk_ranges(diff: &FileDiff) -> Vec<Range<usize>> {
    let mut ranges = Vec::with_capacity(diff.hunks.len());
    let mut cursor = 0usize;
    for hunk in &diff.hunks {
        let end = cursor + hunk.lines.len();
        ranges.push(cursor..end);
        cursor = end;
    }
    ranges
}

fn build_hunk_side_starts(diff: &FileDiff) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let mut left_starts = vec![None; diff.hunks.len()];
    let mut right_starts = vec![None; diff.hunks.len()];
    for (index, range) in diff.hunk_row_ranges.iter().enumerate() {
        for row_index in range.clone() {
            let Some(row) = diff.rows.get(row_index) else {
                continue;
            };
            if let Some(slot) = left_starts.get_mut(index)
                && slot.is_none()
            {
                *slot = row.left;
            }
            if let Some(slot) = right_starts.get_mut(index)
                && slot.is_none()
            {
                *slot = row.right;
            }
        }
    }
    (left_starts, right_starts)
}

fn build_line_row_maps(
    diff: &FileDiff,
    left_count: usize,
    right_count: usize,
) -> (Vec<usize>, Vec<usize>) {
    let mut left_map = vec![0usize; left_count];
    let mut right_map = vec![0usize; right_count];
    for (row_index, row) in diff.rows.iter().enumerate() {
        if let Some(line) = row.left
            && let Some(slot) = left_map.get_mut(line)
        {
            *slot = row_index;
        }
        if let Some(line) = row.right
            && let Some(slot) = right_map.get_mut(line)
        {
            *slot = row_index;
        }
    }
    (left_map, right_map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_diff_engine::diff_file;

    fn diff_files(old: &str, new: &str) -> (FileDiff, Arc<TextDocument>, Arc<TextDocument>) {
        let left = Arc::new(TextDocument::from_text(old));
        let right = Arc::new(TextDocument::from_text(new));
        let diff = diff_file(
            "test.txt",
            None,
            rw_diff_engine::FileStatus::Modified,
            &left,
            &right,
            &DiffOptions::default(),
        );
        (diff, left, right)
    }

    fn model_for(old: &str, new: &str) -> DiffViewModel {
        let (diff, left, right) = diff_files(old, new);
        let mut model = DiffViewModel::new();
        model.set_diff(diff, left, right, "old.txt", "new.txt", "test.txt");
        model
    }

    fn two_hunk_model() -> DiffViewModel {
        let old: String = (1..=24).map(|i| format!("line {i}\n")).collect();
        let mut lines: Vec<String> = (1..=24).map(|i| format!("line {i}")).collect();
        lines[2] = "line 3 changed".to_string();
        lines[17] = "line 18 changed".to_string();
        let new = lines.join("\n") + "\n";
        model_for(&old, &new)
    }

    #[test]
    fn status_transitions_and_clear() {
        let mut model = DiffViewModel::new();
        assert_eq!(model.status(), &DiffViewStatus::Empty);
        assert!(!model.is_ready());
        model.set_loading();
        assert_eq!(model.status(), &DiffViewStatus::Loading);
        model.set_error("boom");
        assert_eq!(model.status(), &DiffViewStatus::Error("boom".into()));
        let (diff, left, right) = diff_files("a\n", "a\n");
        model.set_diff(diff, left, right, "l", "r", "f");
        assert!(model.is_ready());
        assert!(model.is_identical());
        assert!(!model.is_binary());
        model.clear();
        assert_eq!(model.status(), &DiffViewStatus::Empty);
        assert!(model.diff().is_none());
    }

    #[test]
    fn row_and_line_mapping_in_all_modes() {
        let old = "keep1\nlet x = 1;\nkeep2\nkeep3\n";
        let new = "keep1\nlet x = 2;\nkeep2\nkeep3\nadded\n";
        let model = model_for(old, new);
        assert_eq!(model.display_mode(), DiffDisplayMode::SideBySide);
        assert_eq!(model.row_count(DiffListId::Shared), 5);
        assert_eq!(model.row_count(DiffListId::Left), 4);
        assert_eq!(model.row_count(DiffListId::Right), 5);

        let kinds: Vec<_> = (0..5)
            .map(|row| model.row_kind_for(DiffListId::Shared, row).expect("kind"))
            .collect();
        assert_eq!(
            kinds,
            vec![
                DiffRowKind::Equal,
                DiffRowKind::Modified,
                DiffRowKind::Equal,
                DiffRowKind::Equal,
                DiffRowKind::Added,
            ]
        );
        // 双栏行号映射（1 开始）
        assert_eq!(
            model.row_side_line(DiffListId::Shared, 1, DiffSide::Left),
            Some(2)
        );
        assert_eq!(
            model.row_side_line(DiffListId::Shared, 1, DiffSide::Right),
            Some(2)
        );
        assert_eq!(
            model.row_side_line(DiffListId::Shared, 4, DiffSide::Left),
            None
        );
        assert_eq!(
            model.row_side_line(DiffListId::Shared, 4, DiffSide::Right),
            Some(5)
        );
        // 独立模式：左 4 行、右 5 行，无填充行
        assert_eq!(
            model.side_line_info(DiffSide::Left, 1).map(|i| i.kind),
            Some(DiffRowKind::Modified)
        );
        assert_eq!(
            model.side_line_info(DiffSide::Right, 1).map(|i| i.kind),
            Some(DiffRowKind::Modified)
        );
        assert_eq!(
            model.side_line_info(DiffSide::Right, 4).map(|i| i.kind),
            Some(DiffRowKind::Added)
        );
        // Unified 行数与 hunk 范围
        assert!(model.row_count(DiffListId::Unified) > 0);
        let first = model.unified_row(0).expect("first unified row");
        assert_eq!(first.hunk_index, 0);
        assert_eq!(
            model.row_kind_for(DiffListId::Unified, 0),
            Some(DiffRowKind::Equal)
        );
        let hunk_rows: Vec<_> = (0..model.row_count(DiffListId::Unified))
            .filter_map(|row| model.row_kind_for(DiffListId::Unified, row))
            .collect();
        assert!(hunk_rows.contains(&DiffRowKind::Added));
        assert!(hunk_rows.contains(&DiffRowKind::Deleted));
    }

    #[test]
    fn hunk_navigation_wraps_and_queues_scroll_targets() {
        let mut model = two_hunk_model();
        assert_eq!(model.hunk_count(), 2);
        assert_eq!(model.current_hunk(), None);
        assert_eq!(model.current_hunk_label(), "变更块 -/2");

        assert_eq!(model.next_hunk(), Some(0));
        assert_eq!(model.current_hunk(), Some(0));
        assert_eq!(model.current_hunk_label(), "变更块 1/2");
        let targets = model.take_scroll_targets();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].list, DiffListId::Shared);
        let expected_start = model
            .diff()
            .and_then(|d| d.hunk_row_ranges.first().cloned())
            .map(|r| r.start)
            .expect("range");
        assert_eq!(targets[0].row, expected_start);
        assert_eq!(model.scroll_top_for(DiffListId::Shared), expected_start);

        assert_eq!(model.next_hunk(), Some(1));
        assert_eq!(model.next_hunk(), Some(0));
        assert_eq!(model.previous_hunk(), Some(1));

        model.set_display_mode(DiffDisplayMode::Independent);
        model.take_scroll_targets();
        assert_eq!(model.next_hunk(), Some(0));
        let targets = model.take_scroll_targets();
        let lists: Vec<_> = targets.iter().map(|t| t.list).collect();
        assert!(lists.contains(&DiffListId::Left));
        assert!(lists.contains(&DiffListId::Right));

        model.set_display_mode(DiffDisplayMode::Unified);
        model.take_scroll_targets();
        assert!(model.previous_hunk().is_some());
        let targets = model.take_scroll_targets();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].list, DiffListId::Unified);
    }

    #[test]
    fn mode_switches_keep_top_position_approximately() {
        let model = model_for(
            &(1..=30).map(|i| format!("old {i}\n")).collect::<String>(),
            &(1..=30).map(|i| format!("new {i}\n")).collect::<String>(),
        );
        let mut model = model;
        let diff = model.diff().expect("diff");
        let target_row = 12usize.min(diff.rows.len() - 1);
        let expected_left = diff.rows[target_row]
            .left
            .or_else(|| diff.rows[target_row + 1..].iter().find_map(|r| r.left));
        let expected_right = diff.rows[target_row]
            .right
            .or_else(|| diff.rows[target_row + 1..].iter().find_map(|r| r.right));
        model.set_scroll_top(DiffListId::Shared, target_row);

        model.set_display_mode(DiffDisplayMode::Independent);
        assert_eq!(
            model.scroll_top_for(DiffListId::Left),
            expected_left.unwrap_or(0)
        );
        assert_eq!(
            model.scroll_top_for(DiffListId::Right),
            expected_right.unwrap_or(0)
        );
        let targets = model.take_scroll_targets();
        assert!(targets.iter().any(|t| t.list == DiffListId::Left));
        assert!(targets.iter().any(|t| t.list == DiffListId::Right));

        model.set_display_mode(DiffDisplayMode::Unified);
        let unified_top = model.scroll_top_for(DiffListId::Unified);
        assert!(unified_top < model.row_count(DiffListId::Unified));

        model.set_display_mode(DiffDisplayMode::SideBySide);
        let restored = model.scroll_top_for(DiffListId::Shared);
        assert!((restored as isize - target_row as isize).abs() <= 1);
    }

    #[test]
    fn toggles_switch_modes_and_remember_split_mode() {
        let mut model = model_for("a\n", "b\n");
        assert_eq!(model.toggle_unified(), DiffDisplayMode::Unified);
        assert_eq!(model.toggle_sync_mode(), DiffDisplayMode::Independent);
        assert_eq!(model.toggle_unified(), DiffDisplayMode::Unified);
        assert_eq!(model.toggle_unified(), DiffDisplayMode::Independent);
        assert_eq!(model.toggle_sync_mode(), DiffDisplayMode::SideBySide);
    }

    #[test]
    fn selection_ranges_are_normalized_and_emit_targets() {
        let mut model = model_for(
            "one\ntwo\nthree\nfour\n",
            "one\ntwo extended\nthree\nfour\n",
        );
        assert!(model.selection().is_none());
        assert!(model.begin_selection(DiffSide::Left, 2));
        assert!(!model.begin_selection(DiffSide::Left, 0));
        assert!(model.extend_selection(DiffSide::Left, 4));
        let range = model.selection().expect("selection").range();
        assert_eq!(range, LineRange::new(2, 4));
        assert_eq!(range.line_count(), 3);
        assert!(range.contains(3));
        assert_eq!(model.selected_text().as_deref(), Some("two\nthree\nfour"));
        // 悬停行落在选区内时添加批注返回选区
        let target = model
            .annotation_target_for_row(DiffListId::Shared, 1)
            .expect("target");
        assert_eq!(target, (DiffSide::Left, LineRange::new(2, 4)));
        // 悬停行不在选区内时不使用过期选区，返回该行默认侧的单行
        let target = model
            .annotation_target_for_row(DiffListId::Shared, 0)
            .expect("target");
        assert_eq!(target, (DiffSide::Right, LineRange::single(1)));

        // 反向扩展同样规范化
        model.set_display_mode(DiffDisplayMode::Unified);
        assert!(model.extend_selection(DiffSide::Left, 2));
        assert_eq!(model.selection().expect("selection").range().start, 2);

        // 在另一侧扩展会重置选区
        assert!(model.extend_selection(DiffSide::Right, 3));
        let selection = model.selection().expect("selection");
        assert_eq!(selection.side, DiffSide::Right);
        assert_eq!(selection.range(), LineRange::single(3));

        model.clear_selection();
        assert!(model.selection().is_none());
        // 无选区时添加批注取当前行默认侧的单行
        model.set_display_mode(DiffDisplayMode::SideBySide);
        let target = model
            .annotation_target_for_row(DiffListId::Shared, 1)
            .expect("target");
        assert_eq!(target, (DiffSide::Right, LineRange::single(2)));
    }

    #[test]
    fn line_markers_drive_view_annotations() {
        let mut model = model_for("a\nb\n", "a\nB\n");
        assert!(
            model
                .view_annotation_target_for_row(DiffListId::Shared, 1)
                .is_none()
        );
        let mut markers = LineMarkers::new();
        markers.set(DiffSide::Left, 2, 2);
        markers.set(DiffSide::Right, 2, 0);
        model.set_line_markers(markers);
        assert_eq!(model.marker_count(DiffSide::Left, 2), 2);
        assert_eq!(model.marker_count(DiffSide::Right, 2), 0);
        assert_eq!(
            model.view_annotation_target_for_row(DiffListId::Shared, 1),
            Some((DiffSide::Left, LineRange::single(2)))
        );
    }

    #[test]
    fn hunk_decisions_undo_redo_through_rows() {
        let mut model = two_hunk_model();
        assert_eq!(
            model.row_decision(DiffListId::Shared, 0),
            HunkDecision::Undecided
        );
        let row_with_hunk = (0..model.row_count(DiffListId::Shared))
            .find(|&row| model.row_has_changed_line(DiffListId::Shared, row))
            .expect("changed row");
        let hunk_index = model
            .row_hunk_index(DiffListId::Shared, row_with_hunk)
            .expect("hunk");
        let hunk_id = model
            .row_hunk_id(DiffListId::Shared, row_with_hunk)
            .expect("hunk id")
            .to_string();
        let change = model
            .set_hunk_decision(&hunk_id, HunkDecision::Accepted)
            .expect("changed");
        assert_eq!(change.decision, HunkDecision::Accepted);
        assert_eq!(
            model.row_decision(DiffListId::Shared, row_with_hunk),
            HunkDecision::Accepted
        );
        assert_eq!(model.hunk_decision(hunk_index), HunkDecision::Accepted);

        // 相同决策无历史项
        assert!(
            model
                .set_hunk_decision(&hunk_id, HunkDecision::Accepted)
                .is_none()
        );
        let undone = model.undo_hunk_decision().expect("undo");
        assert_eq!(undone.decision, HunkDecision::Undecided);
        assert_eq!(model.hunk_decision(hunk_index), HunkDecision::Undecided);
        let redone = model.redo_hunk_decision().expect("redo");
        assert_eq!(redone.decision, HunkDecision::Accepted);

        // 通过当前 hunk 接受 / 拒绝
        model.next_hunk();
        let rejected = model.reject_current_hunk().expect("reject current");
        assert_eq!(rejected.decision, HunkDecision::Rejected);
        assert_eq!(model.current_hunk(), Some(0));
    }

    #[test]
    fn inline_mode_cycle_and_options() {
        let mut model = DiffViewModel::new();
        assert_eq!(model.options().inline.mode, InlineMode::Word);
        assert_eq!(model.cycle_inline_mode().inline.mode, InlineMode::Char);
        assert_eq!(model.cycle_inline_mode().inline.mode, InlineMode::Off);
        assert_eq!(model.cycle_inline_mode().inline.mode, InlineMode::Word);
        assert!(!model.options().ignore_whitespace);
        let updated = model.toggle_ignore_whitespace();
        assert!(updated.ignore_whitespace);
        assert!(model.toggle_whitespace_display());
        assert!(model.show_whitespace());
        assert!(!model.toggle_whitespace_display());
        assert!(!model.show_whitespace());
    }

    #[test]
    fn find_searches_both_sides_with_cjk_and_emoji() {
        let old = "第一行\n中文测试😀\n结束\n";
        let new = "第一行\n中文测试😀 改\n结束\n";
        let mut model = model_for(old, new);
        model.set_query("中文");
        assert_eq!(model.find_query(), "中文");
        let matches = model.find_matches().to_vec();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].side, DiffSide::Left);
        assert_eq!(matches[1].side, DiffSide::Right);
        assert_eq!(matches[0].line, 1);
        assert_eq!(matches[0].byte_range(), 0..6);
        assert_eq!(model.find_spans_on_line(DiffSide::Left, 1), &[(0, 6)]);
        assert_eq!(model.find_spans_on_line(DiffSide::Right, 1), &[(0, 6)]);

        let first = model.find_next().expect("first");
        assert_eq!(first.side, DiffSide::Left);
        assert_eq!(model.find_current_index(), Some(0));
        let second = model.find_next().expect("second");
        assert_eq!(second.side, DiffSide::Right);
        assert_eq!(model.find_current_index(), Some(1));
        let wrapped = model.find_next().expect("wrap");
        assert_eq!(wrapped.side, DiffSide::Left);
        let previous = model.find_previous().expect("previous wrap");
        assert_eq!(previous.side, DiffSide::Right);

        let targets = model.take_scroll_targets();
        assert!(!targets.is_empty());
        assert_eq!(targets.last().map(|t| t.list), Some(DiffListId::Shared));

        // emoji 的 UTF-8 字节范围（12..16）也能命中
        model.set_query("😀");
        let emoji = model.find_matches().to_vec();
        assert_eq!(emoji.len(), 2);
        assert_eq!(emoji[0].byte_range(), 12..16);
        assert_eq!(emoji[1].byte_range(), 12..16);

        // Unified / 独立模式下查找同样能定位
        model.set_query("结束");
        model.set_display_mode(DiffDisplayMode::Independent);
        let hit = model.find_next().expect("hit in independent");
        let targets = model.take_scroll_targets();
        assert!(
            targets
                .iter()
                .any(|t| t.list == DiffListId::Right || t.list == DiffListId::Left)
        );
        assert_eq!(hit.side, DiffSide::Left);

        model.set_display_mode(DiffDisplayMode::Unified);
        model.set_query("中文");
        model.find_next();
        let targets = model.take_scroll_targets();
        assert_eq!(targets.first().map(|t| t.list), Some(DiffListId::Unified));

        model.clear_find();
        assert!(model.find_matches().is_empty());
        assert!(model.find_next().is_none());
    }

    #[test]
    fn syntax_spans_are_returned_per_side_and_line() {
        use rw_diff_engine::{HighlightedDocument, Syntax, SyntaxColor, SyntaxSpan};
        let mut model = model_for("alpha\nbeta\n", "alpha\nbeta!\n");
        let highlighted = HighlightedDocument {
            syntax: Syntax {
                name: "Plain Text".into(),
                scope: "text.plain".into(),
            },
            spans: vec![
                vec![SyntaxSpan {
                    start: 0,
                    end: 5,
                    foreground: SyntaxColor::new(1, 2, 3),
                    bold: true,
                    italic: false,
                }],
                vec![],
            ],
            total_lines: 2,
            skipped: false,
            truncated: false,
        };
        model.set_syntax(DiffSide::Left, highlighted);
        assert_eq!(model.syntax_spans(DiffSide::Left, 0).len(), 1);
        assert!(model.syntax_spans(DiffSide::Left, 1).is_empty());
        assert!(model.syntax_spans(DiffSide::Right, 0).is_empty());
        model.clear_syntax();
        assert!(model.syntax_spans(DiffSide::Left, 0).is_empty());
    }

    #[test]
    fn horizontal_scroll_is_per_pane_and_uses_actual_pane_width() {
        let long = "x".repeat(60);
        // 只有右栏有长行。
        let mut model = model_for("short\n", &format!("{long}\n"));
        model.set_viewport_width_px(1100.0);
        let left = DiffPane::Left;
        let right = DiffPane::Right;
        assert!(model.max_h_offset_px(right) > 0.0);
        assert_eq!(model.max_h_offset_px(left), 0.0);
        assert!(model.horizontal_scroll_metrics(right).is_some());
        assert!(model.horizontal_scroll_metrics(left).is_none());
        // 拖动右栏不影响左栏。
        assert_eq!(
            model.scroll_horizontal_by(right, 10_000.0),
            model.max_h_offset_px(right)
        );
        assert_eq!(model.h_offset_px(left), 0.0);
        assert!(model.h_offset_px(right) > 0.0);
        // 统一模式整行可用宽度更大，同一行不再溢出，水平偏移被钳回 0。
        model.set_display_mode(DiffDisplayMode::Unified);
        assert_eq!(model.max_h_offset_px(DiffPane::Unified), 0.0);
        assert_eq!(model.h_offset_px(DiffPane::Unified), 0.0);
        assert!(model.horizontal_scroll_metrics(DiffPane::Unified).is_none());
        // 切回双栏后重新出现溢出与滚动范围。
        model.set_display_mode(DiffDisplayMode::SideBySide);
        assert!(model.max_h_offset_px(right) > 0.0);
        assert!(model.horizontal_scroll_metrics(right).is_some());
    }

    #[test]
    fn split_ratio_changes_pane_widths_and_clamps_offsets() {
        let mut model = model_for(
            &format!("{}\n", "l".repeat(80)),
            &format!("{}\n", "r".repeat(80)),
        );
        model.set_viewport_width_px(1100.0);
        assert_eq!(model.split_ratio(), DEFAULT_SPLIT_RATIO);
        let left_before = model.max_h_offset_px(DiffPane::Left);
        let right_before = model.max_h_offset_px(DiffPane::Right);
        assert!(left_before > 0.0);
        assert!((left_before - right_before).abs() <= 1.0);
        model.set_split_ratio(0.7);
        assert!(model.max_h_offset_px(DiffPane::Left) < left_before);
        assert!(model.max_h_offset_px(DiffPane::Right) > right_before);
        model.set_split_ratio(0.99);
        assert!(model.split_ratio() <= MAX_SPLIT_RATIO);
        // 窗口缩窄时最小窗格宽度进一步收窄比例范围。
        model.set_split_ratio(0.8);
        model.set_viewport_width_px(600.0);
        let expected_max = 1.0 - MIN_PANE_WIDTH_PX / 599.0;
        assert!(model.split_ratio() <= expected_max + 1e-4);
        // 滚动偏移随窗格变窄被重新钳制到新的最大值。
        model.set_viewport_width_px(1100.0);
        model.set_split_ratio(0.5);
        model.scroll_horizontal_by(DiffPane::Left, 10_000.0);
        let max_before = model.h_offset_px(DiffPane::Left);
        assert!(max_before > 0.0);
        model.set_split_ratio(0.8);
        assert!(model.h_offset_px(DiffPane::Left) <= max_before);
        assert_eq!(
            model.h_offset_px(DiffPane::Left),
            model.max_h_offset_px(DiffPane::Left)
        );
    }

    #[test]
    fn horizontal_step_matches_keyboard_and_arrow_buttons() {
        let mut model = model_for("short\n", &format!("{}\n", "x".repeat(200)));
        model.set_viewport_width_px(1100.0);
        let right = DiffPane::Right;
        let char_width = crate::model::char_width_px(model.font_size());
        let step = char_width * HORIZONTAL_STEP_CHARS;
        let first = model.scroll_horizontal_step(right, 1.0);
        assert!((first - step).abs() < 0.001);
        let back = model.scroll_horizontal_step(right, -1.0);
        assert!((back - (first - step)).abs() < 0.001);
        // 轨道翻页远大于箭头 / 键盘单步，但不会一次跳到底。
        let page = model.scroll_horizontal_page(right, 1.0);
        assert!(page > step * 5.0);
        assert!(model.h_offset_px(right) < model.max_h_offset_px(right));
    }

    #[test]
    fn horizontal_scroll_is_clamped() {
        let mut model = model_for("short\n", &format!("{}\n", "x".repeat(400)));
        model.set_viewport_width_px(300.0);
        let pane = DiffPane::Right;
        assert!(model.max_h_offset_px(pane) > 0.0);
        assert_eq!(model.scroll_horizontal_by(pane, 100.0), 100.0);
        let max = model.max_h_offset_px(pane);
        assert_eq!(model.scroll_horizontal_by(pane, 100_000.0), max);
        assert_eq!(model.scroll_horizontal_by(pane, -100_000.0), 0.0);
    }
    #[test]
    fn binary_diff_reports_binary_state() {
        let diff = rw_diff_engine::diff_bytes(
            "blob.bin",
            &[0, 1, 2, 0, 3],
            &[0, 1, 2, 0, 4],
            &DiffOptions::default(),
        );
        let mut model = DiffViewModel::new();
        model.set_diff(
            diff,
            Arc::new(TextDocument::from_text("")),
            Arc::new(TextDocument::from_text("")),
            "old.bin",
            "new.bin",
            "blob.bin",
        );
        assert!(model.is_ready());
        assert!(model.is_binary());
        assert_eq!(model.row_count(DiffListId::Shared), 0);
        assert!(model.diff().is_some());
    }

    #[test]
    fn recompute_keeps_scroll_decisions_and_syntax() {
        use rw_diff_engine::{HighlightedDocument, Syntax, SyntaxColor, SyntaxSpan};
        let old: String = (1..=24).map(|i| format!("line {i}\n")).collect();
        let mut lines: Vec<String> = (1..=24).map(|i| format!("line {i}")).collect();
        lines[2] = "line 3 changed".to_string();
        lines[17] = "line 18 changed".to_string();
        let new = lines.join("\n") + "\n";
        let left = Arc::new(TextDocument::from_text(&old));
        let right = Arc::new(TextDocument::from_text(&new));
        let options = DiffOptions::default();
        let diff = diff_file(
            "same.txt",
            None,
            rw_diff_engine::FileStatus::Modified,
            &left,
            &right,
            &options,
        );
        let mut model = DiffViewModel::new();
        model.set_diff(diff, left.clone(), right.clone(), "l", "r", "same.txt");
        model.set_scroll_top(DiffListId::Shared, 8);
        let hunk_id = model
            .diff()
            .and_then(|diff| diff.hunks.first())
            .map(|hunk| hunk.id.clone())
            .expect("hunk");
        model.set_hunk_decision(&hunk_id, HunkDecision::Accepted);
        model.set_syntax(
            DiffSide::Left,
            HighlightedDocument {
                syntax: Syntax {
                    name: "Rust".into(),
                    scope: "source.rust".into(),
                },
                spans: vec![vec![SyntaxSpan {
                    start: 0,
                    end: 1,
                    foreground: SyntaxColor::new(1, 2, 3),
                    bold: false,
                    italic: false,
                }]],
                total_lines: left.line_count(),
                skipped: false,
                truncated: false,
            },
        );

        let diff2 = diff_file(
            "same.txt",
            None,
            rw_diff_engine::FileStatus::Modified,
            &left,
            &right,
            &options,
        );
        model.set_diff(diff2, left.clone(), right.clone(), "l", "r", "same.txt");
        assert_eq!(model.scroll_top_for(DiffListId::Shared), 8);
        let targets = model.take_scroll_targets();
        assert!(
            targets
                .iter()
                .any(|t| t.list == DiffListId::Shared && t.row == 8)
        );
        assert_eq!(model.hunk_decision(0), HunkDecision::Accepted);
        assert_eq!(model.syntax_spans(DiffSide::Left, 0).len(), 1);
    }

    #[test]
    fn font_size_is_clamped_persists_across_clear_and_updates_h_scroll() {
        let mut model = two_hunk_model();
        assert_eq!(model.font_size(), DEFAULT_FONT_SIZE_PX);
        assert_eq!(model.increase_font_size(), DEFAULT_FONT_SIZE_PX + 1.0);
        assert_eq!(model.decrease_font_size(), DEFAULT_FONT_SIZE_PX);
        assert_eq!(model.set_font_size(1000.0), MAX_FONT_SIZE_PX);
        assert_eq!(model.set_font_size(-5.0), MIN_FONT_SIZE_PX);
        assert_eq!(model.set_font_size(f32::NAN), MIN_FONT_SIZE_PX);
        assert_eq!(model.set_font_size(20.0), 20.0);
        model.set_viewport_width_px(100.0);
        let wide = model.max_h_offset_px(DiffPane::Right);
        assert!(wide > 0.0);
        model.reset_font_size();
        assert_eq!(model.font_size(), DEFAULT_FONT_SIZE_PX);
        assert!(model.max_h_offset_px(DiffPane::Right) < wide);
        model.set_font_size(18.0);
        model.clear();
        assert_eq!(model.font_size(), 18.0);
    }

    #[test]
    fn font_family_defaults_accepts_custom_and_persists_across_clear() {
        let mut model = DiffViewModel::new();
        assert_eq!(model.font_family(), DEFAULT_FONT_FAMILY);
        assert_eq!(model.set_font_family("  Consolas  "), "Consolas");
        assert_eq!(model.set_font_family("   "), DEFAULT_FONT_FAMILY);
        model.set_font_family("JetBrains Mono");
        model.clear();
        assert_eq!(model.font_family(), "JetBrains Mono");
    }

    #[test]
    fn scroll_to_line_maps_side_document_lines_in_each_mode() {
        let old = "keep1\nlet x = 1;\nkeep2\nkeep3\n";
        let new = "keep1\nlet x = 2;\nkeep2\nkeep3\nadded\n";
        let mut model = model_for(old, new);
        assert!(model.scroll_to_line(DiffSide::Right, 5));
        let targets = model.take_scroll_targets();
        assert_eq!(
            targets,
            vec![DiffScrollTarget {
                list: DiffListId::Shared,
                row: 4
            }]
        );
        assert!(model.scroll_to_line(DiffSide::Left, 4));
        let targets = model.take_scroll_targets();
        assert_eq!(
            targets,
            vec![DiffScrollTarget {
                list: DiffListId::Shared,
                row: 3
            }]
        );
        assert!(!model.scroll_to_line(DiffSide::Right, 0));
        assert!(!model.scroll_to_line(DiffSide::Right, 6));
        assert!(!model.scroll_to_line(DiffSide::Left, 5));
        assert!(!DiffViewModel::new().scroll_to_line(DiffSide::Left, 1));

        model.set_display_mode(DiffDisplayMode::Independent);
        model.take_scroll_targets();
        assert!(model.scroll_to_line(DiffSide::Right, 5));
        let targets = model.take_scroll_targets();
        assert_eq!(
            targets,
            vec![DiffScrollTarget {
                list: DiffListId::Right,
                row: 4
            }]
        );
        assert_eq!(model.scroll_top_for(DiffListId::Right), 4);

        model.set_display_mode(DiffDisplayMode::Unified);
        model.take_scroll_targets();
        assert!(model.scroll_to_line(DiffSide::Right, 2));
        let targets = model.take_scroll_targets();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].list, DiffListId::Unified);
        let row = targets[0].row;
        assert_eq!(
            model.unified_row(row).and_then(|r| r.new_line),
            Some(2),
            "unified row should point at new line 2"
        );
    }

    #[test]
    fn rq_03_decisions_are_scoped_and_pruned_to_current_diff() {
        let old: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        let mut lines: Vec<String> = (1..=40).map(|i| format!("line {i}")).collect();
        lines[4] = "line 5 changed".to_string();
        lines[25] = "line 26 changed".to_string();
        let new = lines.join("\n") + "\n";
        let (diff, left, right) = diff_files(&old, &new);
        let path = "src/lib.rs";
        let scope_a = "comparison:Original<->A|version:A|path:src/lib.rs";
        let scope_b = "comparison:Original<->B|version:B|path:src/lib.rs";
        let mut model = DiffViewModel::new();
        model.set_diff_scoped(
            diff,
            Arc::clone(&left),
            Arc::clone(&right),
            "Original",
            "A",
            path,
            Some(scope_a),
        );
        assert_eq!(model.decision_scope(), Some(scope_a));
        let hunk_id = model
            .diff()
            .and_then(|diff| diff.hunks.first())
            .map(|hunk| hunk.id.clone())
            .expect("first hunk");
        model
            .set_hunk_decision(&hunk_id, HunkDecision::Accepted)
            .expect("accept in A");
        assert_eq!(model.accepted_hunk_ids(), vec![hunk_id.clone()]);
        assert_eq!(model.hunk_decision(0), HunkDecision::Accepted);

        // 同一路径但不同版本作用域：决策被清空，绝不泄漏到版本 B。
        let (diff_b, left_b, right_b) = diff_files(&old, &new);
        model.set_diff_scoped(
            diff_b,
            left_b,
            right_b,
            "Original",
            "B",
            path,
            Some(scope_b),
        );
        assert_eq!(model.decision_scope(), Some(scope_b));
        assert_eq!(model.hunk_decision(0), HunkDecision::Undecided);
        assert!(model.accepted_hunk_ids().is_empty());
        assert!(!model.decisions().can_undo());

        // 同一路径同一作用域重算 Diff：保留仍然存在的 hunk 决策，但丢弃不存在的 ID。
        model
            .set_hunk_decision(&hunk_id, HunkDecision::Accepted)
            .expect("accept in B");
        model
            .set_hunk_decision("no-such-hunk-id", HunkDecision::Accepted)
            .expect("ghost decision");
        let (diff_recompute, left_r, right_r) = diff_files(&old, &new);
        model.set_diff_scoped(
            diff_recompute,
            left_r,
            right_r,
            "Original",
            "B",
            path,
            Some(scope_b),
        );
        assert_eq!(model.hunk_decision(0), HunkDecision::Accepted);
        assert_eq!(
            model.decisions().decision("no-such-hunk-id"),
            HunkDecision::Undecided
        );
        assert_eq!(model.accepted_hunk_ids(), vec![hunk_id]);

        // 修改作用域键同样清空决策（即使不重设 Diff）。
        assert!(model.set_decision_scope(Some(
            "comparison:Original<->C|version:C|path:src/lib.rs".into()
        )));
        assert_eq!(model.hunk_decision(0), HunkDecision::Undecided);
        assert!(!model.set_decision_scope(Some(
            "comparison:Original<->C|version:C|path:src/lib.rs".into()
        )));
    }

    #[test]
    fn pf_1_visible_ranges_and_lazy_syntax_requests() {
        use rw_diff_engine::{HighlightedDocument, Syntax, SyntaxColor, SyntaxSpan};
        let old: String = (1..=200)
            .map(|i| format!("let old_{i}: usize = {i};\n"))
            .collect();
        let mut lines: Vec<String> = (1..=200)
            .map(|i| format!("let new_{i}: usize = {i};"))
            .collect();
        lines[10] = "let changed = true;".to_string();
        let new = lines.join("\n") + "\n";
        let mut model = model_for(&old, &new);

        // 独立模式：可见行范围按文档行扩展上下 margin 并钳制。
        let ranges = model.visible_line_ranges(DiffListId::Left, 10..15, 3);
        assert_eq!(ranges, vec![(DiffSide::Left, 7..18)]);
        assert_eq!(
            model.visible_line_ranges(DiffListId::Left, 198..220, 5),
            vec![(DiffSide::Left, 193..200)]
        );
        // 同步模式覆盖两侧可见行。
        let shared = model.visible_line_ranges(DiffListId::Shared, 0..10, 2);
        assert_eq!(shared.len(), 2);
        assert_eq!(shared[0].0, DiffSide::Left);
        assert_eq!(shared[1].0, DiffSide::Right);

        // 首次请求：两侧各请求 0..32（可见 0..12 + 预取 20），重复调用不重复请求。
        let first = model.plan_syntax_requests(DiffListId::Shared, 0..10, 2, 20);
        assert_eq!(
            first,
            vec![(DiffSide::Left, 0..32), (DiffSide::Right, 0..32),]
        );
        assert!(
            model
                .plan_syntax_requests(DiffListId::Shared, 0..10, 2, 20)
                .is_empty()
        );

        // 回传懒高亮 span 后，可见行全部命中缓存，不再请求。
        let span = SyntaxSpan {
            start: 0,
            end: 3,
            foreground: SyntaxColor::new(10, 20, 30),
            bold: false,
            italic: false,
        };
        model.set_syntax_spans(DiffSide::Left, 0, vec![vec![span]; 32]);
        model.set_syntax_spans(DiffSide::Right, 0, vec![vec![]; 32]);
        assert_eq!(model.syntax_spans(DiffSide::Left, 5), &[span]);
        assert!(model.syntax_spans(DiffSide::Right, 5).is_empty());
        assert!(
            model
                .plan_syntax_requests(DiffListId::Shared, 0..10, 2, 20)
                .is_empty()
        );

        // 跳到远处区间：与之前的覆盖不相交，两侧请求带前后预取的新区间。
        let far = model.plan_syntax_requests(DiffListId::Shared, 100..110, 2, 20);
        assert_eq!(
            far,
            vec![(DiffSide::Left, 78..132), (DiffSide::Right, 78..132),]
        );
        assert!(
            far.iter()
                .all(|(_, range)| range.start >= 78 && range.end <= 200)
        );

        // 完整结果被跳过（例如超过旧上限）时仍规划懒高亮；完整结果可用时不再请求。
        let skipped = HighlightedDocument {
            syntax: Syntax {
                name: "Rust".into(),
                scope: "source.rust".into(),
            },
            spans: Vec::new(),
            total_lines: 200,
            skipped: true,
            truncated: false,
        };
        model.set_syntax(DiffSide::Left, skipped);
        assert!(!model.syntax_ready_for_side(DiffSide::Left));
        model.set_syntax_spans(DiffSide::Left, 0, vec![vec![span]; 32]);
        assert_eq!(model.syntax_spans(DiffSide::Left, 3), &[span]);

        let full = HighlightedDocument {
            syntax: Syntax {
                name: "Rust".into(),
                scope: "source.rust".into(),
            },
            spans: vec![vec![span]; 200],
            total_lines: 200,
            skipped: false,
            truncated: false,
        };
        model.set_syntax(DiffSide::Left, full);
        assert!(model.syntax_ready_for_side(DiffSide::Left));
        let requests = model.plan_syntax_requests(DiffListId::Shared, 120..124, 2, 20);
        assert!(requests.iter().all(|(side, _)| *side != DiffSide::Left));
    }

    #[test]
    fn block_copy_helpers_cover_side_range_and_markdown_link() {
        let mut model = model_for(
            "one\ntwo\nthree\nfour\n",
            "one\ntwo extended\nthree\nfour\n",
        );
        // Shared 行 1 是修改行：左 = 第 2 行旧文本，右 = 第 2 行新文本。
        assert_eq!(
            model
                .copy_text_for_row_on_side(DiffListId::Shared, 1, DiffSide::Left)
                .as_deref(),
            Some("two")
        );
        assert_eq!(
            model
                .copy_text_for_row_on_side(DiffListId::Shared, 1, DiffSide::Right)
                .as_deref(),
            Some("two extended")
        );
        assert_eq!(
            model
                .copy_location_for_row_on_side(DiffListId::Shared, 1, DiffSide::Left)
                .as_deref(),
            Some("test.txt:2")
        );
        assert_eq!(
            model
                .markdown_link_for_row_on_side(DiffListId::Shared, 1, Some(DiffSide::Left))
                .as_deref(),
            Some("[test.txt:2](test.txt#L2)")
        );
        assert_eq!(model.row_selection_overlap(DiffListId::Shared, 1), None);
        assert_eq!(
            format_markdown_link("dir with space/a#1.cpp", LineRange::new(3, 5)),
            "[a#1.cpp:3-5](dir%20with%20space/a%231.cpp#L3-L5)"
        );

        assert!(model.begin_selection(DiffSide::Left, 2));
        assert!(model.extend_selection(DiffSide::Left, 4));
        assert_eq!(
            model.row_selection_overlap(DiffListId::Shared, 1),
            Some((DiffSide::Left, LineRange::new(2, 4)))
        );
        assert_eq!(model.row_selection_overlap(DiffListId::Shared, 0), None);
        assert_eq!(model.selection_location().as_deref(), Some("test.txt:2-4"));
        assert_eq!(
            model.selection_markdown_link().as_deref(),
            Some("[test.txt:2-4](test.txt#L2-L4)")
        );
        assert_eq!(
            model.annotation_target_for_row_on_side(DiffListId::Shared, 1, Some(DiffSide::Left)),
            Some((DiffSide::Left, LineRange::new(2, 4)))
        );
        assert_eq!(
            model.annotation_target_for_row_on_side(DiffListId::Shared, 0, Some(DiffSide::Right)),
            Some((DiffSide::Right, LineRange::single(1)))
        );
    }

    #[test]
    fn hunk_sync_range_selection_and_select_all() {
        let mut model = two_hunk_model();
        assert_eq!(model.current_hunk(), None);
        let row = (0..model.row_count(DiffListId::Shared))
            .find(|&row| model.row_hunk_index(DiffListId::Shared, row) == Some(1))
            .expect("row in second hunk");
        assert_eq!(
            model.sync_current_hunk_for_row(DiffListId::Shared, row),
            Some(1)
        );
        assert_eq!(model.current_hunk(), Some(1));
        assert_eq!(
            model.current_hunk_label(),
            format!("变更块 2/{}", model.hunk_count())
        );
        let location = model.hunk_location_label(1).expect("hunk location");
        assert!(location.starts_with("test.txt:"));

        assert!(model.select_hunk_range(1));
        let selection = model.selection().expect("selection");
        assert_eq!(selection.side, DiffSide::Right);
        assert_eq!(
            model.selection_location().as_deref(),
            Some(location.as_str())
        );

        assert!(model.select_all_on_side(DiffSide::Left));
        assert_eq!(
            model.selection().expect("all").range(),
            LineRange::new(1, 24)
        );
        assert!(model.select_range(DiffSide::Right, LineRange::new(3, 5)));
        assert_eq!(
            model.selection().expect("range").range(),
            LineRange::new(3, 5)
        );
        assert!(!model.select_range(DiffSide::Right, LineRange::new(0, 5)));
    }

    #[test]
    fn unified_extend_target_keeps_selection_side_and_skips_missing_rows() {
        // 旧：a b c d；新：a c d e → Unified 中同时有删除行（仅旧侧）与新增行（仅新侧）。
        let mut model = model_for("a\nb\nc\nd\n", "a\nc\nd\ne\n");
        model.set_display_mode(DiffDisplayMode::Unified);
        let count = model.row_count(DiffListId::Unified);
        let deleted_row = (0..count)
            .find(|&row| model.row_kind_for(DiffListId::Unified, row) == Some(DiffRowKind::Deleted))
            .expect("deleted row");
        let added_row = (0..count)
            .find(|&row| model.row_kind_for(DiffListId::Unified, row) == Some(DiffRowKind::Added))
            .expect("added row");
        assert!(model.begin_selection(DiffSide::Right, 1));
        // 选区在新侧时，拖过纯删除行会被跳过（不重置选区）。
        assert_eq!(
            model.extend_target_for_row(DiffListId::Unified, deleted_row, None),
            None
        );
        // 新增行在选区侧（新侧）有行号，可继续扩展。
        let added_target = model
            .extend_target_for_row(DiffListId::Unified, added_row, None)
            .expect("added row on new side");
        assert_eq!(added_target.0, DiffSide::Right);
    }

    #[test]
    fn unified_selection_copy_skips_hidden_gap_lines() {
        let mut model = two_hunk_model();
        model.set_display_mode(DiffDisplayMode::Unified);
        assert!(model.select_range(DiffSide::Right, LineRange::new(3, 18)));
        let text = model.selected_text().expect("selected text");
        assert!(text.contains("line 3 changed"));
        assert!(text.contains("line 18 changed"));
        // 两个变更块之间未显示的未变更行不会被复制。
        assert!(!text.contains("line 10"));
        assert!(!text.contains("line 12"));
    }

    #[test]
    fn hunk_navigation_reports_wrap_around() {
        let mut model = two_hunk_model();
        assert_eq!(model.next_hunk_with_wrap(), Some((0, false)));
        assert_eq!(model.next_hunk_with_wrap(), Some((1, false)));
        // 末尾继续下一个：回到第一个，并标记 wrapped。
        assert_eq!(model.next_hunk_with_wrap(), Some((0, true)));
        // 开头继续上一个：回到最后一个，并标记 wrapped。
        assert_eq!(model.previous_hunk_with_wrap(), Some((1, true)));
        assert_eq!(model.previous_hunk_with_wrap(), Some((0, false)));
        assert_eq!(model.previous_hunk_with_wrap(), Some((1, true)));
        // 未导航时直接上一个：落到最后一个但不视为「回绕」。
        let mut fresh = two_hunk_model();
        assert_eq!(fresh.previous_hunk_with_wrap(), Some((1, false)));
    }
}
