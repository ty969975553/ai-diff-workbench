//! 单文件阅读视图（[`FileView`]）：行号、语法高亮（视口懒加载）、查找 / 跳转行与可选 Blame 列。
//!
//! 与 [`crate::diff_view::DiffView`] 一样，本模块不做文件 IO / 语法计算：宿主注入文档，
//! 响应 [`FileSyntaxRangeRequested`] 在后台计算区间 span 后调用 [`FileView::set_syntax_spans`]；
//! Blame 数据也由宿主从 `rw-service` 取得后通过 [`FileView::set_blame`] 注入。

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Overflow,
    ParentElement as _, Pixels, Render, ScrollEvent, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, UniformListScrollHandle, WeakEntity,
    Window, canvas, div, px, uniform_list,
};
use gpui_kit::component::ActiveTheme as _;
use rw_diff_engine::{SyntaxSpan, TextDocument};

use crate::diff_model::DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES;
use crate::diff_render::{DiffTheme, HighlightInput, build_line_highlights, mono_font};
use crate::model::{
    DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE_PX, FONT_SIZE_STEP_PX, FindMatch, FindState,
    MAX_FONT_SIZE_PX, MIN_FONT_SIZE_PX, char_width_px, row_height_px,
};

/// 视口之外上下额外预取的语法行数。
const SYNTAX_PREFETCH_LINES: usize = 128;
/// 阅读视图的键盘上下文名称。
pub const KEY_CONTEXT: &str = "FileView";

gpui_kit::actions!(
    file_view,
    [
        /// 复制当前选中的代码行（Ctrl+C）。
        CopyFileSelection,
        /// 关闭阅读视图（Esc）。
        CloseFileView,
        /// 向上滚动一行（↑）。
        ScrollLineUp,
        /// 向下滚动一行（↓）。
        ScrollLineDown,
        /// 向上翻页（PageUp / Shift+Space）。
        ScrollPageUp,
        /// 向下翻页（PageDown / Space）。
        ScrollPageDown,
        /// 跳到文件顶部（Home）。
        ScrollToTop,
        /// 跳到文件底部（End）。
        ScrollToBottom,
    ]
);
/// Blame 列宽度（逻辑像素）。
const BLAME_COLUMN_WIDTH: f32 = 268.0;
/// Blame 列中提交短 ID 宽度。
const BLAME_COMMIT_WIDTH: f32 = 56.0;
/// Blame 列中日期宽度。
const BLAME_DATE_WIDTH: f32 = 70.0;
/// 代码区左内边距。
const CODE_PAD_LEFT: f32 = 12.0;

/// `FileView` 向宿主发出的视口懒语法高亮请求（`[start_line, end_line)`，0 开始）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSyntaxRangeRequested {
    /// 起始行下标（0 开始，包含）。
    pub start_line: usize,
    /// 结束行下标（0 开始，不包含）。
    pub end_line: usize,
}

/// `FileView` 向宿主发出的事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileViewEvent {
    /// 已复制选中的行到剪贴板。
    Copied {
        /// 复制的行数。
        lines: usize,
    },
    /// 请求关闭阅读视图（Esc）。
    CloseRequested,
    /// Blame 模式下点击某行：该行的提交归属信息（供宿主在状态栏显示）。
    BlameLineSelected {
        /// 缩写提交 ID。
        short_commit: String,
        /// 作者名。
        author: String,
        /// 提交摘要。
        summary: String,
        /// 是否为未提交的本地改动。
        uncommitted: bool,
    },
    /// Blame 模式下右键某行：请求宿主在鼠标位置打开提交操作菜单。
    BlameCommitMenuRequested {
        /// 完整提交 ID（未提交为空）。
        commit_id: String,
        /// 缩写提交 ID。
        short_commit: String,
        /// 作者名。
        author: String,
        /// 提交摘要。
        summary: String,
        /// 鼠标窗口坐标 X（逻辑像素，已取整）。
        x: i32,
        /// 鼠标窗口坐标 Y（逻辑像素，已取整）。
        y: i32,
    },
}

/// 单行 blame 的显示信息（数组下标即 0 起始行号）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameRow {
    /// 完整提交 ID（未提交为空）。
    pub commit_id: String,
    /// 缩写提交 ID（未提交为空）。
    pub short_commit: String,
    /// 作者名。
    pub author: String,
    /// 作者时间（Unix 秒）。
    pub author_time: i64,
    /// 提交摘要（当前未直接显示，供后续悬浮提示使用）。
    pub summary: String,
    /// 是否为未提交的本地改动。
    pub uncommitted: bool,
}

/// 每行的 Blame 分组信息（是否一组之首、组奇偶性用于交替底色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlameCell {
    is_start: bool,
    parity: u8,
}

/// 计算每行的 Blame 分组信息：连续且同一提交（或同为未提交）的行属于同一组。
fn compute_blame_runs(rows: &[BlameRow]) -> Vec<BlameCell> {
    let mut out = Vec::with_capacity(rows.len());
    let mut group: i64 = -1;
    let mut previous: Option<(bool, &str)> = None;
    for row in rows {
        let key = (
            row.uncommitted,
            if row.commit_id.is_empty() {
                row.short_commit.as_str()
            } else {
                row.commit_id.as_str()
            },
        );
        let is_start = previous != Some(key);
        if is_start {
            group += 1;
        }
        out.push(BlameCell {
            is_start,
            parity: (group.max(0) as u8) % 2,
        });
        previous = Some(key);
    }
    out
}

/// 把 Unix 秒格式化为 UTC 日期 `YYYY-MM-DD`（无时间库依赖）。
fn format_blame_date(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return "—".to_string();
    }
    let (year, month, day) = civil_from_days(unix_secs.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

/// 自 1970-01-01 起的天数转换为 `(年, 月, 日)`（Howard Hinnant 算法，UTC）。
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day)
}

/// 按字符数截断并追加 `…`（中文按字符而非字节）。
fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Blame 数据状态。
#[derive(Clone, Debug)]
enum BlameState {
    /// 尚未请求 blame。
    None,
    /// 正在后台加载。
    Loading,
    /// 已加载（与文档行一一对应，长度可能小于文档行数）。
    Ready(Arc<Vec<BlameRow>>),
    /// 加载失败（例如未跟踪文件没有 blame）。
    Error(String),
}

/// 单文件阅读视图（GPUI Entity）。
pub struct FileView {
    focus_handle: FocusHandle,
    document: Option<Arc<TextDocument>>,
    path: String,
    title: String,
    error: Option<String>,
    find: FindState,
    font_size: f32,
    font_family: String,
    syntax: BTreeMap<usize, Vec<SyntaxSpan>>,
    syntax_coverage: Option<Range<usize>>,
    pending_syntax_requests: Vec<(usize, usize)>,
    blame_state: BlameState,
    blame_runs: Option<Arc<Vec<BlameCell>>>,
    show_blame: bool,
    h_offset_px: f32,
    max_line_chars: usize,
    scroll: UniformListScrollHandle,
    measured_width: f32,
    measured_height: f32,
    pending_scroll: Option<(usize, ScrollStrategy)>,
    /// 行选区（0 起始闭区间；拖动 / Shift+点击扩展）。
    selection: Option<LineSelection>,
    /// 当前悬停行（0 起始）。
    hovered_row: Option<usize>,
}

/// 阅读视图的行选区（0 起始、闭区间，方向无关）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LineSelection {
    anchor: usize,
    focus: usize,
}

impl LineSelection {
    fn range(self) -> Range<usize> {
        let (start, end) = if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        };
        start..end + 1
    }

    fn contains(self, line: usize) -> bool {
        self.range().contains(&line)
    }
}

impl FileView {
    /// 创建空的阅读视图。
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            document: None,
            path: String::new(),
            title: String::new(),
            error: None,
            find: FindState::default(),
            font_size: DEFAULT_FONT_SIZE_PX,
            font_family: DEFAULT_FONT_FAMILY.to_string(),
            syntax: BTreeMap::new(),
            syntax_coverage: None,
            pending_syntax_requests: Vec::new(),
            blame_state: BlameState::None,
            blame_runs: None,
            show_blame: false,
            h_offset_px: 0.0,
            max_line_chars: 0,
            scroll: UniformListScrollHandle::new(),
            measured_width: 0.0,
            measured_height: 0.0,
            pending_scroll: None,
            selection: None,
            hovered_row: None,
        }
    }

    // ---- 状态访问 ---------------------------------------------------------

    /// 当前文档（未打开时为 `None`）。
    pub fn document(&self) -> Option<&Arc<TextDocument>> {
        self.document.as_ref()
    }

    /// 当前文件路径（仓库相对或标题用路径）。
    pub fn path(&self) -> &str {
        &self.path
    }

    /// 当前文件标题。
    pub fn title(&self) -> &str {
        &self.title
    }

    /// 是否已加载文档。
    pub fn is_ready(&self) -> bool {
        self.document.is_some()
    }

    /// 文档行数（未加载时为 0）。
    pub fn line_count(&self) -> usize {
        self.document.as_ref().map_or(0, |doc| doc.line_count())
    }

    /// 当前字号（逻辑像素）。
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// 当前代码字体族。
    pub fn font_family(&self) -> &str {
        &self.font_family
    }

    /// 当前查找状态。
    pub fn find(&self) -> &FindState {
        &self.find
    }

    /// 当前查找文本。
    pub fn find_query(&self) -> &str {
        self.find.query()
    }

    /// 是否处于 Blame 列显示模式。
    pub fn show_blame(&self) -> bool {
        self.show_blame
    }

    /// 当前文件是否已加载 Blame 数据。
    pub fn has_blame(&self) -> bool {
        matches!(self.blame_state, BlameState::Ready(_))
    }

    /// 聚焦本视图。
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    // ---- 内容装载 ---------------------------------------------------------

    /// 装载一份文档：清空查找、语法缓存、Blame 与水平偏移，并滚动到文件顶部。
    pub fn set_file(
        &mut self,
        document: Arc<TextDocument>,
        path: impl Into<String>,
        title: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.max_line_chars = document.max_line_chars();
        self.document = Some(document);
        self.path = path.into();
        self.title = title.into();
        self.error = None;
        self.find = FindState::default();
        self.syntax.clear();
        self.syntax_coverage = None;
        self.pending_syntax_requests.clear();
        self.blame_state = BlameState::None;
        self.blame_runs = None;
        self.h_offset_px = 0.0;
        self.pending_scroll = Some((0, ScrollStrategy::Top));
        self.selection = None;
        self.hovered_row = None;
        cx.notify();
    }

    /// 显示错误态（例如读取失败 / 二进制文件提示）。
    pub fn set_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.document = None;
        self.error = Some(message.into());
        self.syntax.clear();
        self.syntax_coverage = None;
        self.pending_syntax_requests.clear();
        self.blame_state = BlameState::None;
        self.blame_runs = None;
        cx.notify();
    }

    /// 关闭当前文件（回到空态）。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.document = None;
        self.path.clear();
        self.title.clear();
        self.error = None;
        self.find = FindState::default();
        self.syntax.clear();
        self.syntax_coverage = None;
        self.pending_syntax_requests.clear();
        self.blame_state = BlameState::None;
        self.blame_runs = None;
        self.show_blame = false;
        self.h_offset_px = 0.0;
        self.max_line_chars = 0;
        self.selection = None;
        self.hovered_row = None;
        cx.notify();
    }

    // ---- 字号与字体 -------------------------------------------------------

    /// 设置字号（钳制到 9..=32），返回实际生效的字号。
    pub fn set_font_size(&mut self, size_px: f32, cx: &mut Context<Self>) -> f32 {
        if size_px.is_finite() {
            self.font_size = size_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX);
            self.clamp_h_offset();
        }
        cx.notify();
        self.font_size
    }

    /// 设置代码字体族（空白回退默认），返回实际生效的字体族名。
    pub fn set_font_family(&mut self, family: &str, cx: &mut Context<Self>) -> String {
        let trimmed = family.trim();
        self.font_family = if trimmed.is_empty() {
            DEFAULT_FONT_FAMILY.to_string()
        } else {
            trimmed.chars().take(64).collect()
        };
        cx.notify();
        self.font_family.clone()
    }

    /// 增大一级字号。
    pub fn increase_font_size(&mut self, cx: &mut Context<Self>) -> f32 {
        self.set_font_size(self.font_size + FONT_SIZE_STEP_PX, cx)
    }

    /// 减小一级字号。
    pub fn decrease_font_size(&mut self, cx: &mut Context<Self>) -> f32 {
        self.set_font_size(self.font_size - FONT_SIZE_STEP_PX, cx)
    }

    /// 恢复默认字号。
    pub fn reset_font_size(&mut self, cx: &mut Context<Self>) -> f32 {
        self.set_font_size(DEFAULT_FONT_SIZE_PX, cx)
    }

    // ---- 语法高亮（视口懒加载） --------------------------------------------

    /// 注入一段连续行的语法 span（响应 [`FileSyntaxRangeRequested`]）。
    pub fn set_syntax_spans(
        &mut self,
        start_line: usize,
        spans: Vec<Vec<SyntaxSpan>>,
        cx: &mut Context<Self>,
    ) {
        let total = self.line_count();
        for (offset, line_spans) in spans.into_iter().enumerate() {
            let line = start_line.saturating_add(offset);
            if line >= total {
                break;
            }
            self.syntax.insert(line, line_spans);
        }
        cx.notify();
    }

    /// 清空语法缓存与请求覆盖（主题切换 / 字体变化后重新请求）。
    pub fn clear_syntax(&mut self, cx: &mut Context<Self>) {
        self.syntax.clear();
        self.syntax_coverage = None;
        self.pending_syntax_requests.clear();
        cx.notify();
    }

    /// 根据当前可见行范围规划语法请求并排队（视口上下各扩展边距与预取）。
    fn collect_syntax_requests(&mut self, rows: Range<usize>) {
        let total = self.line_count();
        if total == 0 || rows.start >= rows.end {
            return;
        }
        let needed_start = rows
            .start
            .saturating_sub(DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES);
        let needed_end = rows
            .end
            .min(total)
            .saturating_add(DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES)
            .min(total);
        if needed_start >= needed_end {
            return;
        }
        if let Some(coverage) = &self.syntax_coverage
            && coverage.start <= needed_start
            && needed_end <= coverage.end
        {
            return;
        }
        let start = needed_start.saturating_sub(SYNTAX_PREFETCH_LINES);
        let end = needed_end.saturating_add(SYNTAX_PREFETCH_LINES).min(total);
        self.syntax_coverage = Some(match self.syntax_coverage.take() {
            Some(coverage) => coverage.start.min(start)..coverage.end.max(end),
            None => start..end,
        });
        let entry = (start, end);
        if !self.pending_syntax_requests.contains(&entry) {
            self.pending_syntax_requests.push(entry);
        }
    }

    /// 在当前帧结束后发出排队的语法区间请求。
    fn flush_syntax_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_syntax_requests.is_empty() {
            return;
        }
        let requests = std::mem::take(&mut self.pending_syntax_requests);
        cx.defer_in(window, move |_view, _window, cx| {
            for (start_line, end_line) in requests {
                cx.emit(FileSyntaxRangeRequested {
                    start_line,
                    end_line,
                });
            }
        });
    }

    // ---- Blame ------------------------------------------------------------

    /// 设置或取消 Blame 列显示。
    pub fn set_show_blame(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_blame != show {
            self.show_blame = show;
            cx.notify();
        }
    }

    /// 标记 Blame 正在加载（在 Blame 列显示占位文本）。
    pub fn set_blame_loading(&mut self, cx: &mut Context<Self>) {
        self.blame_state = BlameState::Loading;
        self.blame_runs = None;
        cx.notify();
    }

    /// 注入 Blame 结果（数组下标为 0 起始行号）。
    pub fn set_blame(&mut self, rows: Vec<BlameRow>, cx: &mut Context<Self>) {
        self.set_blame_shared(Arc::new(rows), cx);
    }

    /// 注入共享的 Blame 结果（宿主按文件缓存后复用，避免重复解析）。
    pub fn set_blame_shared(&mut self, rows: Arc<Vec<BlameRow>>, cx: &mut Context<Self>) {
        self.blame_runs = Some(Arc::new(compute_blame_runs(&rows)));
        self.blame_state = BlameState::Ready(rows);
        cx.notify();
    }

    /// 设置 Blame 加载失败信息（在 Blame 列首行显示）。
    pub fn set_blame_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.blame_runs = None;
        self.blame_state = BlameState::Error(message.into());
        cx.notify();
    }

    /// 清除 Blame 状态（切换文件 / 主题时）。
    pub fn clear_blame(&mut self, cx: &mut Context<Self>) {
        self.blame_state = BlameState::None;
        self.blame_runs = None;
        cx.notify();
    }

    // ---- 查找与跳转 -------------------------------------------------------

    /// 设置查找文本并重新扫描文档。
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.find.set_query(query, self.document.as_deref());
        cx.notify();
    }

    /// 跳到下一个命中并把该行滚动到视口内。
    pub fn find_next(&mut self, cx: &mut Context<Self>) -> Option<FindMatch> {
        let hit = self.find.select_next();
        if let Some(hit) = hit {
            self.pending_scroll = Some((hit.line, ScrollStrategy::Nearest));
            cx.notify();
        }
        hit
    }

    /// 跳到上一个命中并把该行滚动到视口内。
    pub fn find_previous(&mut self, cx: &mut Context<Self>) -> Option<FindMatch> {
        let hit = self.find.select_previous();
        if let Some(hit) = hit {
            self.pending_scroll = Some((hit.line, ScrollStrategy::Nearest));
            cx.notify();
        }
        hit
    }

    /// 滚动到指定行（1 开始）；行号越界或未加载时返回 `false`。
    pub fn scroll_to_line(&mut self, line: u32, cx: &mut Context<Self>) -> bool {
        if self.document.is_none() || line == 0 {
            return false;
        }
        let index = (line as usize - 1).min(self.line_count().saturating_sub(1));
        self.pending_scroll = Some((index, ScrollStrategy::Top));
        cx.notify();
        true
    }

    /// 当前视口顶部对应的 0 起始行号（用于静默重载后恢复阅读位置）。
    pub fn top_line(&self) -> usize {
        let row_height = row_height_px(self.font_size);
        let base = self.scroll.0.borrow().base_handle.clone();
        let top = crate::model::top_row_for_offset(base.offset().y.as_f32(), row_height);
        top.min(self.line_count().saturating_sub(1))
    }

    /// 当前视口可容纳的完整行数（至少 1）。
    fn visible_rows(&self) -> usize {
        let row_height = row_height_px(self.font_size).max(1.0);
        ((self.measured_height / row_height).floor() as usize).max(1)
    }

    /// 最大可用顶部行号：底部对齐时视口第一行的最大索引（考虑非整数行高视口）。
    fn max_top_line(&self, total: usize) -> usize {
        if total == 0 {
            return 0;
        }
        let row_height = row_height_px(self.font_size).max(1.0);
        let viewport_rows = ((self.measured_height / row_height).ceil() as usize).max(1);
        total.saturating_sub(viewport_rows)
    }

    /// 以当前视口顶部为基准滚动 `delta` 行（负数向上）。
    ///
    /// 若上一帧的滚动请求尚未渲染，则以该目标行作为基准，避免连续按键在帧间丢失。
    fn scroll_by_lines(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.line_count();
        if total == 0 {
            return;
        }
        let max_top = self.max_top_line(total);
        let base = match self.pending_scroll {
            Some((row, ScrollStrategy::Top)) => row.min(max_top),
            Some((_, ScrollStrategy::Bottom)) => max_top,
            Some((row, ScrollStrategy::Center)) => {
                row.saturating_sub(self.visible_rows() / 2).min(max_top)
            }
            _ => self.top_line().min(max_top),
        };
        let target = (base as isize + delta).clamp(0, max_top as isize) as usize;
        self.pending_scroll = Some((target, ScrollStrategy::Top));
        cx.notify();
    }

    fn on_scroll_line_up(
        &mut self,
        _: &ScrollLineUp,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_by_lines(-1, cx);
    }

    fn on_scroll_line_down(
        &mut self,
        _: &ScrollLineDown,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_by_lines(1, cx);
    }

    fn on_scroll_page_up(
        &mut self,
        _: &ScrollPageUp,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = self.visible_rows().saturating_sub(1).max(1) as isize;
        self.scroll_by_lines(-step, cx);
    }

    fn on_scroll_page_down(
        &mut self,
        _: &ScrollPageDown,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = self.visible_rows().saturating_sub(1).max(1) as isize;
        self.scroll_by_lines(step, cx);
    }

    fn on_scroll_to_top(&mut self, _: &ScrollToTop, _window: &mut Window, cx: &mut Context<Self>) {
        if self.line_count() == 0 {
            return;
        }
        self.pending_scroll = Some((0, ScrollStrategy::Top));
        cx.notify();
    }

    fn on_scroll_to_bottom(
        &mut self,
        _: &ScrollToBottom,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total = self.line_count();
        if total == 0 {
            return;
        }
        self.pending_scroll = Some((total - 1, ScrollStrategy::Bottom));
        cx.notify();
    }

    // ---- 行选区与复制 -------------------------------------------------------

    /// 当前选中的行范围（0 起始、闭区间），没有选区时为 `None`。
    pub fn selected_range(&self) -> Option<Range<usize>> {
        self.selection.map(LineSelection::range)
    }

    /// 选中某一行（`extend` 为真时从原选区锚点扩展）。
    pub fn select_line(&mut self, line: usize, extend: bool, cx: &mut Context<Self>) {
        let line = line.min(self.line_count().saturating_sub(1));
        let anchor = if extend {
            self.selection.map_or(line, |selection| selection.anchor)
        } else {
            line
        };
        let next = Some(LineSelection {
            anchor,
            focus: line,
        });
        if self.selection != next {
            self.selection = next;
            cx.notify();
        }
    }

    /// 记录当前悬停行（用于行悬停高亮）。
    pub fn set_hovered_row(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered_row != line {
            self.hovered_row = line;
            cx.notify();
        }
    }

    /// 清除行选区。
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.take().is_some() {
            cx.notify();
        }
    }

    /// 选区文本（选中行以 `\n` 连接）；没有选区或文档未加载时为 `None`。
    pub fn selection_text(&self) -> Option<String> {
        let document = self.document.as_ref()?;
        let range = self.selection?.range();
        lines_text(document, range).map(|(text, _)| text)
    }

    fn on_row_mouse_down(
        &mut self,
        line: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        self.select_line(line, event.modifiers.shift, cx);
        if self.show_blame
            && let BlameState::Ready(rows) = &self.blame_state
            && let Some(row) = rows.get(line)
        {
            cx.emit(FileViewEvent::BlameLineSelected {
                short_commit: row.short_commit.clone(),
                author: row.author.clone(),
                summary: row.summary.clone(),
                uncommitted: row.uncommitted,
            });
        }
    }

    fn on_row_mouse_move(&mut self, line: usize, cx: &mut Context<Self>) {
        let line = line.min(self.line_count().saturating_sub(1));
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        if selection.focus != line {
            selection.focus = line;
            cx.notify();
        }
    }

    /// Blame 列右键：把该行的提交信息与鼠标窗口坐标发给宿主打开操作菜单。
    fn on_blame_commit_right_click(
        &mut self,
        line: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        if !self.show_blame {
            return;
        }
        let Some(row) = (match &self.blame_state {
            BlameState::Ready(rows) => rows.get(line),
            _ => None,
        }) else {
            return;
        };
        if row.uncommitted || row.commit_id.is_empty() {
            return;
        }
        cx.emit(FileViewEvent::BlameCommitMenuRequested {
            commit_id: row.commit_id.clone(),
            short_commit: row.short_commit.clone(),
            author: row.author.clone(),
            summary: row.summary.clone(),
            x: event.position.x.as_f32().round() as i32,
            y: event.position.y.as_f32().round() as i32,
        });
    }

    /// `Esc`：请求宿主关闭阅读视图。
    fn on_close_request(
        &mut self,
        _: &CloseFileView,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(FileViewEvent::CloseRequested);
    }

    /// `Ctrl+C`：复制选中的行到剪贴板。
    fn on_copy_selection(
        &mut self,
        _: &CopyFileSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((text, lines)) = self
            .document
            .as_ref()
            .zip(self.selection.map(LineSelection::range))
            .and_then(|(document, range)| lines_text(document, range))
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(FileViewEvent::Copied { lines });
    }

    // ---- 滚动与几何 -------------------------------------------------------

    /// 应用延迟滚动请求；返回是否向列表提交了新目标（偏移要等列表布局后才更新）。
    fn apply_pending_scroll(&mut self) -> bool {
        let Some((line, strategy)) = self.pending_scroll.take() else {
            return false;
        };
        if self.line_count() == 0 {
            return false;
        }
        let line = line.min(self.line_count() - 1);
        self.scroll.scroll_to_item_strict(line, strategy);
        true
    }

    /// 把 `uniform_list` 写入的水平偏移清零（水平位移由行内负 margin 完成）。
    fn reset_list_x_offset(&mut self) {
        let base = self.scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        if offset.x != px(0.0) {
            base.set_offset(gpui::point(px(0.0), offset.y));
        }
    }

    /// 处理列表滚动：水平增量调整 `h_offset`，Shift+滚轮视为水平滚动。
    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(row_height_px(self.font_size)));
        let horizontal_px = if event.modifiers.shift {
            delta.x.as_f32() + delta.y.as_f32()
        } else {
            delta.x.as_f32()
        };
        if horizontal_px.abs() > 0.01 {
            self.h_offset_px =
                (self.h_offset_px - horizontal_px).clamp(0.0, self.max_h_offset_px());
        }
        if event.modifiers.shift && delta.y != px(0.0) {
            // Windows 平台会把 Shift+滚轮转换为 delta.x；撤销内置监听器刚施加的垂直滚动。
            let base = self.scroll.0.borrow().base_handle.clone();
            let current = base.offset();
            base.set_offset(gpui::point(px(0.0), current.y - delta.y));
        }
        cx.notify();
    }

    fn clamp_h_offset(&mut self) {
        let max = self.max_h_offset_px();
        if !self.h_offset_px.is_finite() {
            self.h_offset_px = 0.0;
        } else {
            self.h_offset_px = self.h_offset_px.clamp(0.0, max);
        }
    }

    /// 估算最大水平偏移（最长行的像素宽度 + 边距 - 视口宽度）。
    fn max_h_offset_px(&self) -> f32 {
        let gutter = self.gutter_width();
        let blame = if self.show_blame {
            BLAME_COLUMN_WIDTH
        } else {
            0.0
        };
        let content_px =
            self.max_line_chars as f32 * char_width_px(self.font_size) + CODE_PAD_LEFT + 32.0;
        (gutter + blame + content_px - self.measured_width).max(0.0)
    }

    fn gutter_width(&self) -> f32 {
        let digits = self.line_count().max(1).to_string().len();
        (digits as f32 * char_width_px(self.font_size).max(6.0) + 26.0).max(46.0)
    }

    fn on_body_bounds(&mut self, width: f32, height: f32, cx: &mut Context<Self>) {
        if (width - self.measured_width).abs() <= 0.5
            && (height - self.measured_height).abs() <= 0.5
        {
            return;
        }
        self.measured_width = width;
        self.measured_height = height;
        self.clamp_h_offset();
        cx.notify();
    }

    // ---- 渲染 -------------------------------------------------------------

    fn row_env(&self, theme: &DiffTheme) -> RowEnv {
        RowEnv {
            theme: *theme,
            row_height: row_height_px(self.font_size),
            font_size: self.font_size,
            gutter_width: self.gutter_width(),
            h_offset: self.h_offset_px,
            show_blame: self.show_blame,
            hovered: self.hovered_row,
        }
    }

    /// 右侧细滚动指示条：长文件滚动时提示当前位置与可见比例（内容未超出视口时不显示）。
    fn render_scroll_indicator(&self, theme: &DiffTheme) -> Option<AnyElement> {
        let total = self.line_count();
        if total == 0 || self.measured_height <= 0.0 {
            return None;
        }
        let row_height = row_height_px(self.font_size);
        let content_height = total as f32 * row_height;
        if content_height <= self.measured_height + 1.0 {
            return None;
        }
        let track_height = self.measured_height;
        let thumb_height = (track_height * (track_height / content_height).clamp(0.03, 1.0))
            .max(24.0)
            .min(track_height);
        // 直接用实际像素偏移计算比例，非整数行高视口滚到底部时滑块也能贴底。
        let offset_y = self.scroll.0.borrow().base_handle.offset().y.as_f32();
        let max_offset = (content_height - track_height).max(1.0);
        let ratio = (-offset_y / max_offset).clamp(0.0, 1.0);
        let thumb_top = ratio * (track_height - thumb_height).max(0.0);
        Some(
            div()
                .absolute()
                .top(px(thumb_top))
                .right(px(6.0))
                .w(px(4.0))
                .h(px(thumb_height))
                .rounded(px(2.0))
                .bg(theme.muted_text.opacity(0.35))
                .into_any_element(),
        )
    }

    fn render_body(&mut self, theme: &DiffTheme, cx: &mut Context<Self>) -> AnyElement {
        let Some(document) = self.document.clone() else {
            let message = self
                .error
                .clone()
                .unwrap_or_else(|| "未打开文件".to_string());
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .text_color(theme.muted_text)
                .child(message)
                .into_any_element();
        };
        let count = document.line_count();
        let theme = *theme;
        let processor = cx.processor(
            move |this: &mut Self,
                  range: Range<usize>,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                this.collect_syntax_requests(range.clone());
                this.flush_syntax_requests(window, cx);
                let env = this.row_env(&theme);
                let weak = cx.weak_entity();
                range
                    .map(|idx| render_file_row(idx, this, &env, weak.clone()))
                    .collect::<Vec<_>>()
            },
        );
        let mut list = uniform_list("file-view-list", count, processor)
            .track_scroll(&self.scroll)
            .size_full();
        list.style().overflow.x = Some(Overflow::Scroll);
        list.on_scroll(cx.listener(Self::on_scroll))
            .into_any_element()
    }
}

/// 渲染行的共享环境（`Copy`，可在渲染闭包中捕获）。
#[derive(Clone, Copy)]
struct RowEnv {
    theme: DiffTheme,
    row_height: f32,
    font_size: f32,
    gutter_width: f32,
    h_offset: f32,
    show_blame: bool,
    hovered: Option<usize>,
}

/// 渲染单行：行号栏 + 可选 Blame 列 + 代码文本（语法 / 查找高亮）+ 行选区。
#[allow(clippy::too_many_lines)]
fn render_file_row(
    idx: usize,
    view: &FileView,
    env: &RowEnv,
    weak: WeakEntity<FileView>,
) -> AnyElement {
    let theme = &env.theme;
    let mono = mono_font(&view.font_family);
    let selected = view
        .selection
        .is_some_and(|selection| selection.contains(idx));
    let hovered = env.hovered == Some(idx);
    let row_bg = if selected {
        theme.selection_bg
    } else if hovered {
        theme.filler_bg
    } else {
        theme.background
    };
    let gutter_bg = if selected {
        theme.selection_gutter
    } else if hovered {
        theme.filler_bg
    } else {
        theme.background
    };
    let gutter = div()
        .flex_none()
        .h_full()
        .w(px(env.gutter_width))
        .flex()
        .items_center()
        .justify_end()
        .pr(px(8.0))
        .bg(gutter_bg)
        .border_r_1()
        .border_color(theme.border)
        .font(mono.clone())
        .text_size(px((env.font_size * 0.9).max(8.0)))
        .line_height(px(env.row_height))
        .text_color(if selected {
            theme.text
        } else {
            theme.gutter_text
        })
        .child(format!("{}", idx + 1));

    let mut row = div()
        .id(("file-row", idx))
        .w_full()
        .h(px(env.row_height))
        .flex()
        .flex_row()
        .items_center()
        .overflow_hidden()
        .bg(row_bg)
        .child(gutter);

    if env.show_blame {
        row = row.child(render_blame_cell(idx, view, env, weak.clone()));
    }

    let source = view
        .document
        .as_ref()
        .and_then(|document| document.line(idx))
        .unwrap_or("");
    let syntax = view.syntax.get(&idx).map(Vec::as_slice).unwrap_or(&[]);
    let current = view.find.current();
    let find: Vec<(usize, usize, bool)> = view
        .find
        .matches_on_line(idx)
        .iter()
        .map(|hit| {
            let is_current = current.is_some_and(|current| {
                current.line == hit.line
                    && current.start_byte == hit.start_byte
                    && current.end_byte == hit.end_byte
            });
            (hit.start_byte, hit.end_byte, is_current)
        })
        .collect();
    let (display_text, highlights) = build_line_highlights(&HighlightInput {
        source,
        syntax,
        inline: &[],
        find: &find,
        show_whitespace: false,
        rejected: false,
        default_color: theme.text,
        glyph_color: theme.glyph_text,
        inline_bg: theme.find_bg,
        find_bg: theme.find_bg,
        find_current_bg: theme.find_current_bg,
        find_current_fg: theme.find_current_fg,
    });

    let mut inner = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .ml(px(-env.h_offset))
        .whitespace_nowrap()
        .font(mono)
        .text_size(px(env.font_size))
        .line_height(px(env.row_height))
        .text_color(theme.text);
    if !display_text.is_empty() {
        let shared = SharedString::from(display_text);
        let styled = if highlights.is_empty() {
            StyledText::new(shared)
        } else {
            StyledText::new(shared).with_highlights(highlights)
        };
        inner = inner.child(styled);
    }
    let code = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .overflow_hidden()
        .pl(px(CODE_PAD_LEFT))
        .child(inner);

    let down_weak = weak.clone();
    let move_weak = weak.clone();
    let hover_weak = weak;
    row.child(code)
        .on_hover(move |hovered: &bool, _window: &mut Window, cx: &mut App| {
            let hovered = *hovered;
            let _ = hover_weak.update(cx, |view, cx| {
                if hovered {
                    view.set_hovered_row(Some(idx), cx);
                } else if view.hovered_row == Some(idx) {
                    view.set_hovered_row(None, cx);
                }
            });
        })
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let _ = down_weak.update(cx, |view, cx| {
                    view.on_row_mouse_down(idx, event, window, cx);
                });
            },
        )
        .on_mouse_move(
            move |event: &MouseMoveEvent, _window: &mut Window, cx: &mut App| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let _ = move_weak.update(cx, |view, cx| view.on_row_mouse_move(idx, cx));
            },
        )
        .into_any_element()
}

/// 选中行的文本（以 `\n` 连接）与行数；文档未加载 / 空范围为 `None`。
fn lines_text(document: &TextDocument, range: Range<usize>) -> Option<(String, usize)> {
    let start = range.start.min(document.line_count());
    let end = range.end.min(document.line_count());
    if start >= end {
        return None;
    }
    let lines: Vec<&str> = (start..end)
        .map(|line| document.line(line).unwrap_or(""))
        .collect();
    Some((lines.join("\n"), end - start))
}

/// 渲染单行的 Blame 列（提交短 ID / 作者 / 日期，连续同一提交只在首行显示并交替底色）。
#[allow(clippy::too_many_lines)]
fn render_blame_cell(
    idx: usize,
    view: &FileView,
    env: &RowEnv,
    weak: WeakEntity<FileView>,
) -> AnyElement {
    let theme = &env.theme;
    let mut cell = div()
        .id(("blame-cell", idx))
        .flex_none()
        .w(px(BLAME_COLUMN_WIDTH))
        .h_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .overflow_hidden()
        .border_r_1()
        .border_color(theme.border);
    match &view.blame_state {
        BlameState::None | BlameState::Loading => {
            if idx == 0 {
                let label = if matches!(view.blame_state, BlameState::Loading) {
                    "正在加载 Blame…"
                } else {
                    ""
                };
                if !label.is_empty() {
                    cell = cell.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_text)
                            .child(label.to_string()),
                    );
                }
            }
        }
        BlameState::Error(message) => {
            if idx == 0 {
                cell = cell.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.0))
                        .text_color(theme.red)
                        .child(message.clone()),
                );
            }
        }
        BlameState::Ready(rows) => {
            if let (Some(row), Some(run)) = (
                rows.get(idx),
                view.blame_runs.as_ref().and_then(|runs| runs.get(idx)),
            ) {
                let background = if row.uncommitted {
                    theme.red.opacity(0.16)
                } else if run.parity == 0 {
                    theme.accent.opacity(0.06)
                } else {
                    theme.accent.opacity(0.13)
                };
                cell = cell.bg(background);
                if run.is_start {
                    let (commit_label, commit_color) = if row.uncommitted {
                        ("未提交".to_string(), theme.red)
                    } else {
                        (row.short_commit.clone(), theme.accent)
                    };
                    cell = cell
                        .child(
                            div()
                                .flex_none()
                                .w(px(BLAME_COMMIT_WIDTH))
                                .truncate()
                                .font(mono_font(&view.font_family))
                                .text_size(px((env.font_size * 0.85).max(8.5)))
                                .text_color(commit_color)
                                .child(commit_label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(theme.text.opacity(0.88))
                                .child(truncate_chars(&row.author, 10)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(BLAME_DATE_WIDTH))
                                .truncate()
                                .text_size(px(9.5))
                                .text_color(theme.muted_text)
                                .child(if row.uncommitted {
                                    String::new()
                                } else {
                                    format_blame_date(row.author_time)
                                }),
                        );
                }
                if !row.uncommitted && !row.commit_id.is_empty() {
                    let right_weak = weak;
                    cell = cell.on_mouse_down(
                        MouseButton::Right,
                        move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                            let _ = right_weak.update(cx, |view, cx| {
                                view.on_blame_commit_right_click(idx, event, window, cx);
                            });
                        },
                    );
                }
            }
        }
    }
    cell.into_any_element()
}

impl EventEmitter<FileSyntaxRangeRequested> for FileView {}

impl EventEmitter<FileViewEvent> for FileView {}

impl Focusable for FileView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.apply_pending_scroll() {
            // 列表在布局后才会更新偏移；再排一帧让滚动指示条读取新位置。
            cx.notify();
        }
        self.reset_list_x_offset();
        let theme = DiffTheme::from_theme(cx.theme());
        let weak = cx.weak_entity();
        let measure = canvas(
            move |bounds: Bounds<Pixels>, _window: &mut Window, cx: &mut App| {
                let width = bounds.size.width.as_f32();
                let height = bounds.size.height.as_f32();
                let _ = weak.update(cx, |view, cx| view.on_body_bounds(width, height, cx));
            },
            |_bounds, (), _window, _cx| {},
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();
        let body = self.render_body(&theme, cx);
        let scroll_indicator = self.render_scroll_indicator(&theme);
        div()
            .id("file-view-root")
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_copy_selection))
            .on_action(cx.listener(Self::on_close_request))
            .on_action(cx.listener(Self::on_scroll_line_up))
            .on_action(cx.listener(Self::on_scroll_line_down))
            .on_action(cx.listener(Self::on_scroll_page_up))
            .on_action(cx.listener(Self::on_scroll_page_down))
            .on_action(cx.listener(Self::on_scroll_to_top))
            .on_action(cx.listener(Self::on_scroll_to_bottom))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .w_full()
                    .overflow_hidden()
                    .child(measure)
                    .child(body)
                    .children(scroll_indicator),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(short: &str, uncommitted: bool) -> BlameRow {
        BlameRow {
            commit_id: String::new(),
            short_commit: short.to_string(),
            author: "a".to_string(),
            author_time: 1_700_000_000,
            summary: String::new(),
            uncommitted,
        }
    }

    #[test]
    fn blame_runs_mark_group_starts_and_alternate_parity() {
        let rows = vec![
            row("aaaa", false),
            row("aaaa", false),
            row("bbbb", false),
            row("", true),
            row("", true),
            row("cccc", false),
            row("aaaa", false),
        ];
        let runs = compute_blame_runs(&rows);
        assert!(runs[0].is_start && !runs[1].is_start);
        assert!(runs[2].is_start);
        assert!(runs[3].is_start && !runs[4].is_start);
        assert!(runs[5].is_start);
        assert!(runs[6].is_start);
        assert_eq!(runs[0].parity, 0);
        assert_eq!(runs[2].parity, 1);
        assert_eq!(runs[3].parity, 0);
        assert_eq!(runs[5].parity, 1);
        assert_eq!(runs[6].parity, 0);
    }

    #[test]
    fn blame_dates_format_utc_calendar_dates() {
        assert_eq!(format_blame_date(0), "—");
        assert_eq!(format_blame_date(1_700_000_000), "2023-11-14");
        assert_eq!(format_blame_date(946_684_800), "2000-01-01");
        assert_eq!(format_blame_date(1_709_164_800), "2024-02-29");
    }

    #[test]
    fn lines_text_joins_selected_lines_and_clamps_range() {
        let document = TextDocument::from_text("alpha\nbeta\n\ngamma\n");
        let (text, lines) = lines_text(&document, 1..3).expect("selection");
        assert_eq!(text, "beta\n");
        assert_eq!(lines, 2);
        let (text, lines) = lines_text(&document, 0..4).expect("selection");
        assert_eq!(text, "alpha\nbeta\n\ngamma");
        assert_eq!(lines, 4);
        assert!(lines_text(&document, 3..3).is_none());
    }

    #[test]
    fn truncate_chars_handles_multibyte_names() {
        assert_eq!(truncate_chars("张伟", 10), "张伟");
        assert_eq!(truncate_chars("abcdefghijklm", 5), "abcd…");
        assert_eq!(truncate_chars("", 5), "");
    }
}
