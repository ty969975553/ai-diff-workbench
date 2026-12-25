//! 双栏 Diff Viewer 的 GPUI 视图（[`DiffView`]）。
//!
//! 视图只负责渲染与把输入转发给 GPUI 无关的 [`DiffViewModel`]：
//! - 双栏同步模式：单个 `uniform_list`，左右对齐行（含填充行）同一行渲染，
//!   垂直滚动天然同步；行号栏固定，代码区共享水平偏移；
//! - 独立滚动模式：两个 `uniform_list`，各自显示完整文件，互不联动；
//! - Unified 模式：单个 `uniform_list`，显示旧 / 新行号与增删标记；
//! - 语法高亮（宿主提供 span）、行内高亮、查找、选区、悬停操作条、Hunk 决策与导航；
//! - 键盘动作在 [`bind_keys`] 注册，上下文为 [`KEY_CONTEXT`]。
//!
//! 本模块不进行文件 IO 或 Diff 计算；宿主在后台计算后通过 `set_diff` 与 `set_syntax`
//! 注入结果。

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, CursorStyle, Element, ElementId,
    EventEmitter, FocusHandle, Focusable, FontWeight, GlobalElementId, InspectorElementId,
    InteractiveElement as _, IntoElement, KeyBinding, LayoutId, ListAlignment, ListOffset,
    ListScrollEvent, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Overflow, ParentElement as _, Pixels, Render, ScrollEvent, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Style, Styled as _, UniformListScrollHandle, WeakEntity,
    Window, canvas, div, list, point, px, relative, uniform_list,
};
use gpui_kit::component::ActiveTheme as _;
use rw_diff_engine::{
    DiffOptions, FileDiff, FileStatus, HighlightedDocument, InlineMode, SyntaxSpan, TextDocument,
};

use crate::decisions::{HunkDecision, HunkDecisionChange};
use crate::diff_model::{
    DEFAULT_SYNTAX_PREFETCH_LINES, DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES, DiffDisplayMode,
    DiffListId, DiffPane, DiffSide, DiffViewModel, DiffViewStatus, LineRange, LineSelection,
    format_location,
};
use crate::diff_render::{self, DiffLayout, DiffTheme, RowRenderEnv};
use crate::model::{row_height_px, top_row_for_offset};

/// 水平滚动条所在行高度（逻辑像素）；独立占位，不遮挡最后一行代码。
const SCROLLBAR_ROW_HEIGHT: f32 = 16.0;
/// 水平滚动条左右箭头按钮宽度（逻辑像素）。
const SCROLLBAR_ARROW_WIDTH: f32 = 16.0;
/// 水平滚动条滑块的最小像素宽度。
const SCROLLBAR_MIN_THUMB_PX: f32 = 32.0;
/// 双栏 / 独立模式分隔条的交互热区宽度（逻辑像素）。
const SPLITTER_HANDLE_WIDTH: f32 = 10.0;

fn pane_index(pane: DiffPane) -> usize {
    match pane {
        DiffPane::Left => 0,
        DiffPane::Right => 1,
        DiffPane::Unified => 2,
    }
}

fn pane_for_side(side: DiffSide) -> DiffPane {
    match side {
        DiffSide::Left => DiffPane::Left,
        DiffSide::Right => DiffPane::Right,
    }
}

/// 当前进行中的鼠标拖动（滑块拖动或分隔条拖动）。
#[derive(Clone, Copy, Debug)]
enum DragState {
    /// 拖动某个窗格的滚动条滑块：按指针位移 1:1 映射到水平偏移。
    Thumb {
        pane: DiffPane,
        start_mouse_x: f32,
        start_offset: f32,
        max_offset: f32,
        travel_px: f32,
    },
    /// 拖动左右分隔条：按指针位移与视口宽度计算新的分栏比例。
    Splitter {
        start_mouse_x: f32,
        start_ratio: f32,
    },
}

gpui_kit::actions!(
    diff_view,
    [
        /// 跳到下一个变更块（Alt+Down / F7）。
        NextHunk,
        /// 跳到上一个变更块（Alt+Up / Shift+F7）。
        PreviousHunk,
        /// 在双栏与 Unified 视图之间切换（Ctrl+Alt+U）。
        ToggleUnified,
        /// 在同步滚动与独立滚动之间切换（Ctrl+Alt+S）。
        ToggleSyncMode,
        /// 切换空白字符显示（Ctrl+Alt+W）。
        ToggleWhitespaceDisplay,
        /// 循环切换行内高亮模式 Word / Char / Off（Ctrl+Alt+I）。
        CycleInlineMode,
        /// 切换忽略空白（Ctrl+Alt+E）。
        ToggleIgnoreWhitespace,
        /// 撤销最近一次 Hunk 决策（Ctrl+Z）。
        UndoHunkDecision,
        /// 重做最近一次被撤销的 Hunk 决策（Ctrl+Y）。
        RedoHunkDecision,
        /// 复制当前选区（Ctrl+C）。
        CopySelection,
        /// 复制当前选区或悬停行的位置标记（Ctrl+Shift+C）。
        CopyLocation,
        /// 选中当前侧的全部行（Ctrl+A）。
        SelectAllLines,
        /// 清除选区并关闭右键菜单（Esc）。
        ClearSelection,
        /// 向左横向滚动（←）。
        ScrollLeft,
        /// 向右横向滚动（→）。
        ScrollRight,
        /// 向上滚动一行（↑）。
        ScrollUp,
        /// 向下滚动一行（↓）。
        ScrollDown,
        /// 光标上移一行（↑）。
        CursorUp,
        /// 光标下移一行（↓）。
        CursorDown,
        /// 扩展选区焦点上移一行（Shift+↑）。
        ExtendSelectionUp,
        /// 扩展选区焦点下移一行（Shift+↓）。
        ExtendSelectionDown,
    ]
);

/// 视图的键盘上下文名称；宿主绑定快捷键与菜单复用动作时使用同一字符串。
pub const KEY_CONTEXT: &str = "DiffView";

/// 在应用启动时注册全部 Diff Viewer 快捷键（上下文为 [`KEY_CONTEXT`]）。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-down", NextHunk, Some(KEY_CONTEXT)),
        KeyBinding::new("f7", NextHunk, Some(KEY_CONTEXT)),
        KeyBinding::new("alt-up", PreviousHunk, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-f7", PreviousHunk, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-alt-u", ToggleUnified, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-alt-s", ToggleSyncMode, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-alt-w", ToggleWhitespaceDisplay, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-alt-i", CycleInlineMode, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-alt-e", ToggleIgnoreWhitespace, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-z", UndoHunkDecision, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-y", RedoHunkDecision, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-c", CopySelection, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-c", CopyLocation, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-a", SelectAllLines, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", ClearSelection, Some(KEY_CONTEXT)),
        KeyBinding::new(
            "ctrl-c",
            crate::file_view::CopyFileSelection,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "escape",
            crate::file_view::CloseFileView,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "up",
            crate::file_view::ScrollLineUp,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "down",
            crate::file_view::ScrollLineDown,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "pageup",
            crate::file_view::ScrollPageUp,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "pagedown",
            crate::file_view::ScrollPageDown,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "shift-space",
            crate::file_view::ScrollPageUp,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "space",
            crate::file_view::ScrollPageDown,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "home",
            crate::file_view::ScrollToTop,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new(
            "end",
            crate::file_view::ScrollToBottom,
            Some(crate::file_view::KEY_CONTEXT),
        ),
        KeyBinding::new("left", ScrollLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("right", ScrollRight, Some(KEY_CONTEXT)),
        KeyBinding::new("up", CursorUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", CursorDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", ExtendSelectionUp, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", ExtendSelectionDown, Some(KEY_CONTEXT)),
        KeyBinding::new("pageup", ScrollUp, Some(KEY_CONTEXT)),
        KeyBinding::new("pagedown", ScrollDown, Some(KEY_CONTEXT)),
    ]);
}

/// Diff Viewer 向宿主发出的事件。
#[derive(Clone, Debug, PartialEq)]
pub enum DiffViewEvent {
    /// 行内模式或忽略空白发生变化，请宿主按新 [`DiffOptions`] 重新计算 Diff。
    RecomputeRequested {
        /// 新的完整 Diff 选项（宿主计算完成后通过 `set_diff` 回传）。
        options: DiffOptions,
    },
    /// 请求添加批注（1 开始闭区间行范围，位于指定侧）。
    AddAnnotation {
        /// 批注所在侧。
        side: DiffSide,
        /// 行范围（1 开始闭区间；有选区时为选区范围）。
        line_range: LineRange,
    },
    /// 请求查看指定行附近的批注。
    ViewAnnotations {
        /// 批注所在侧。
        side: DiffSide,
        /// 行范围（1 开始闭区间）。
        line_range: LineRange,
    },
    /// 选区发生变化（清除后 `selection` 为 `None`）。
    SelectionChanged {
        /// 当前选区。
        selection: Option<LineSelection>,
    },
    /// Hunk 决策发生变化（接受 / 拒绝 / 撤销 / 重做）。
    HunkDecisionChanged {
        /// 被修改 hunk 的稳定 ID。
        hunk_id: String,
        /// 变更后的决策状态。
        decision: HunkDecision,
        /// 该变更块在当前 Diff 中的 0 开始下标（找不到时为 `None`）。
        index: Option<usize>,
        /// 当前 Diff 的变更块总数。
        total: usize,
        /// 可读位置标记（`path:start-end`，优先新侧）。
        location: String,
    },
    /// 复制操作完成（宿主在状态栏给出反馈）。
    Copied {
        /// 复制内容类别。
        kind: CopyKind,
        /// 复制的代码行数（位置 / 链接为 1）。
        lines: usize,
        /// 可读位置或链接文本（代码复制时为 `path:start-end`）。
        detail: String,
    },
    /// 请求在外部编辑器（VS Code）中打开指定文件并定位到行。
    OpenInEditor {
        /// 仓库相对路径（宿主负责解析为绝对路径）。
        path: String,
        /// 1 开始行号。
        line: u32,
    },
    /// 变更块导航在首尾循环回绕（宿主可显示 Toast 提示）。
    HunkNavigationWrapped {
        /// `true`：下一个从最后一个回到第一个；`false`：上一个从第一个回到最后一个。
        wrapped_to_first: bool,
        /// 回绕后选中的变更块下标（0 开始）。
        index: usize,
        /// 变更块总数。
        total: usize,
    },
}

/// [`DiffViewEvent::Copied`] 的复制类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKind {
    /// 代码行（单行或选区）。
    Code,
    /// 位置标记 `path:line` / `path:start-end`。
    Location,
    /// Markdown 可点击链接 `[file:line](path#Lline)`。
    MarkdownLink,
}

/// DiffView 向宿主发出的视口懒语法高亮请求（独立事件类型，保持既有 [`DiffViewEvent`] 兼容）。
///
/// 宿主收到后应在后台用 `rw_diff_engine::IncrementalHighlighter` 计算指定侧
/// `[start_line, end_line)` 的逐行 span，并调用 [`DiffView::set_syntax_spans`] 回传。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxRangeRequested {
    /// 需要高亮的代码侧。
    pub side: DiffSide,
    /// 起始行下标（0 开始，包含）。
    pub start_line: usize,
    /// 结束行下标（0 开始，不包含）。
    pub end_line: usize,
}

/// 行右键菜单状态（相对 Diff 主体区域的坐标）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowContextMenu {
    /// 命中的列表。
    list: DiffListId,
    /// 命中的列表行。
    row: usize,
    /// 命中的侧（双栏半行 / 独立窗格 / Unified 行所属侧）。
    side: Option<DiffSide>,
    /// 相对代码主体区域左上角的 X（逻辑像素）。
    x: f32,
    /// 相对代码主体区域左上角的 Y（逻辑像素）。
    y: f32,
}

/// 双栏 / 独立 / Unified Diff Viewer 视图（GPUI Entity）。
pub struct DiffView {
    focus_handle: FocusHandle,
    model: DiffViewModel,
    side_scroll: UniformListScrollHandle,
    left_scroll: UniformListScrollHandle,
    right_scroll: UniformListScrollHandle,
    unified_scroll: UniformListScrollHandle,
    /// 自动换行模式下的可变高度列表状态。
    sbs_wrap: ListState,
    left_wrap: ListState,
    right_wrap: ListState,
    unified_wrap: ListState,
    /// 最近一次记录的视口宽度（宽度变化时重置换行列表的行高缓存）。
    wrap_width: f32,
    hovered: Option<(DiffListId, usize)>,
    /// 双栏模式下当前悬停在左 / 右哪一半行（复制 / 批注按该侧生效）。
    hovered_side: Option<DiffSide>,
    /// 行右键菜单（打开时显示在代码主体上方）。
    context_menu: Option<RowContextMenu>,
    measured_width: f32,
    measured_height: f32,
    pending_syntax_requests: Vec<(DiffSide, usize, usize)>,
    /// 键盘左右键 / 焦点样式当前作用的窗格侧。
    active_side: DiffSide,
    /// 进行中的滑块 / 分隔条拖动。
    drag: Option<DragState>,
    /// 代码列表区域在窗口坐标中的边界（用于把滚轮位置映射到窗格）。
    body_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// 三个窗格水平滚动条轨道的实际边界（用于滑块拖动与轨道翻页）。
    scrollbar_track_bounds: [Rc<Cell<Bounds<Pixels>>>; 3],
}

impl DiffView {
    /// 创建空的 Diff Viewer（默认 SideBySide、默认 DiffOptions）。
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 默认不自动换行：超长行按内容区宽度显示水平滚动条（工具栏「换行」可开启自动换行）。
        let model = DiffViewModel::new();
        Self {
            focus_handle: cx.focus_handle(),
            model,
            side_scroll: UniformListScrollHandle::new(),
            left_scroll: UniformListScrollHandle::new(),
            right_scroll: UniformListScrollHandle::new(),
            unified_scroll: UniformListScrollHandle::new(),
            sbs_wrap: ListState::new(0, ListAlignment::Top, px(300.0)),
            left_wrap: ListState::new(0, ListAlignment::Top, px(300.0)),
            right_wrap: ListState::new(0, ListAlignment::Top, px(300.0)),
            unified_wrap: ListState::new(0, ListAlignment::Top, px(300.0)),
            wrap_width: 0.0,
            hovered: None,
            hovered_side: None,
            context_menu: None,
            measured_width: 0.0,
            measured_height: 0.0,
            pending_syntax_requests: Vec::new(),
            active_side: DiffSide::Right,
            drag: None,
            body_bounds: Rc::new(Cell::new(Bounds::default())),
            scrollbar_track_bounds: std::array::from_fn(|_| Rc::new(Cell::new(Bounds::default()))),
        }
    }

    /// 只读访问视图模型。
    pub fn model(&self) -> &DiffViewModel {
        &self.model
    }

    /// 可变访问视图模型；调用方负责在修改后调用 `cx.notify()`。
    pub fn model_mut(&mut self) -> &mut DiffViewModel {
        &mut self.model
    }

    /// 设置完整 Diff 与两侧文档（见 [`DiffViewModel::set_diff`]）。
    // 宿主 API 固定携带 Diff、两侧文档、两个标题、路径与组件上下文，参数数量超过默认阈值。
    #[allow(clippy::too_many_arguments)]
    pub fn set_diff(
        &mut self,
        diff: FileDiff,
        left: Arc<TextDocument>,
        right: Arc<TextDocument>,
        left_title: impl Into<String>,
        right_title: impl Into<String>,
        file_path: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.model
            .set_diff(diff, left, right, left_title, right_title, file_path);
        self.hovered = None;
        self.hovered_side = None;
        self.context_menu = None;
        self.pending_syntax_requests.clear();
        self.drag = None;
        self.reset_wrap_states();
        cx.notify();
    }

    /// 设置完整 Diff 与两侧文档，并指定 hunk 决策作用域键（见 [`DiffViewModel::set_diff_scoped`]）。
    ///
    /// 作用域键变化时即使路径相同也会清空旧决策，避免版本 / 对比间的 hunk 决策泄漏。
    #[allow(clippy::too_many_arguments)]
    pub fn set_diff_scoped(
        &mut self,
        diff: FileDiff,
        left: Arc<TextDocument>,
        right: Arc<TextDocument>,
        left_title: impl Into<String>,
        right_title: impl Into<String>,
        file_path: impl Into<String>,
        scope: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.model
            .set_diff_scoped(diff, left, right, left_title, right_title, file_path, scope);
        self.hovered = None;
        self.hovered_side = None;
        self.context_menu = None;
        self.pending_syntax_requests.clear();
        self.drag = None;
        self.reset_wrap_states();
        cx.notify();
    }

    /// 清空内容并回到空状态。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.model.clear();
        self.hovered = None;
        self.hovered_side = None;
        self.context_menu = None;
        self.pending_syntax_requests.clear();
        self.drag = None;
        self.reset_wrap_states();
        cx.notify();
    }

    /// 进入加载状态。
    pub fn set_loading(&mut self, cx: &mut Context<Self>) {
        self.model.set_loading();
        self.hovered = None;
        self.hovered_side = None;
        self.context_menu = None;
        self.pending_syntax_requests.clear();
        self.drag = None;
        self.reset_wrap_states();
        cx.notify();
    }

    /// 进入错误状态。
    pub fn set_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.model.set_error(message);
        self.hovered = None;
        self.hovered_side = None;
        self.context_menu = None;
        self.pending_syntax_requests.clear();
        cx.notify();
    }

    /// 注入某一侧的语法高亮结果（后台计算完成后调用）。
    pub fn set_syntax(
        &mut self,
        side: DiffSide,
        highlighted: HighlightedDocument,
        cx: &mut Context<Self>,
    ) {
        self.model.set_syntax(side, highlighted);
        self.pending_syntax_requests
            .retain(|(pending_side, _, _)| *pending_side != side);
        cx.notify();
    }

    /// 注入某一侧一段连续行的增量语法 span（响应 [`SyntaxRangeRequested`] 事件）。
    ///
    /// `start_line` 为 0 开始的行下标，`spans[i]` 对应 `start_line + i` 行。
    pub fn set_syntax_spans(
        &mut self,
        side: DiffSide,
        start_line: usize,
        spans: Vec<Vec<SyntaxSpan>>,
        cx: &mut Context<Self>,
    ) {
        self.model.set_syntax_spans(side, start_line, spans);
        cx.notify();
    }

    /// 设置宿主提供的行级批注标记表。
    pub fn set_line_markers(
        &mut self,
        markers: crate::diff_model::LineMarkers,
        cx: &mut Context<Self>,
    ) {
        self.model.set_line_markers(markers);
        cx.notify();
    }

    /// 设置 [`DiffOptions`]（不触发重新计算；宿主自行安排）。
    pub fn set_options(&mut self, options: DiffOptions, cx: &mut Context<Self>) {
        self.model.set_options(options);
        cx.notify();
    }

    /// 设置显示模式。
    pub fn set_display_mode(&mut self, mode: DiffDisplayMode, cx: &mut Context<Self>) {
        self.model.set_display_mode(mode);
        self.hovered = None;
        cx.notify();
    }

    /// 设置是否显示空白字符。
    pub fn set_show_whitespace(&mut self, show: bool, cx: &mut Context<Self>) {
        self.model.set_show_whitespace(show);
        cx.notify();
    }

    /// 设置查找查询文本（宿主拥有输入框，更新后转发到这里）。
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.model.set_query(query);
        cx.notify();
    }

    /// 跳到下一个查找命中。
    pub fn find_next(&mut self, cx: &mut Context<Self>) {
        self.model.find_next();
        cx.notify();
    }

    /// 跳到上一个查找命中。
    pub fn find_previous(&mut self, cx: &mut Context<Self>) {
        self.model.find_previous();
        cx.notify();
    }

    /// 当前字号（逻辑像素）。
    pub fn font_size(&self) -> f32 {
        self.model.font_size()
    }

    /// 设置字号（钳制到允许范围），返回实际生效的字号。
    pub fn set_font_size(&mut self, size_px: f32, cx: &mut Context<Self>) -> f32 {
        self.wrap_width = 0.0;
        let size = self.model.set_font_size(size_px);
        self.hovered = None;
        cx.notify();
        size
    }

    /// 增大一级字号（1 px），返回实际生效的字号。
    pub fn increase_font_size(&mut self, cx: &mut Context<Self>) -> f32 {
        let size = self.model.increase_font_size();
        self.hovered = None;
        cx.notify();
        size
    }

    /// 减小一级字号（1 px），返回实际生效的字号。
    pub fn decrease_font_size(&mut self, cx: &mut Context<Self>) -> f32 {
        let size = self.model.decrease_font_size();
        self.hovered = None;
        cx.notify();
        size
    }

    /// 恢复默认字号，返回实际生效的字号。
    pub fn reset_font_size(&mut self, cx: &mut Context<Self>) -> f32 {
        let size = self.model.reset_font_size();
        self.hovered = None;
        cx.notify();
        size
    }

    /// 当前代码字体族名。
    pub fn font_family(&self) -> &str {
        self.model.font_family()
    }

    /// 设置代码字体族（空白回退默认），返回实际生效的字体族名。
    pub fn set_font_family(&mut self, family: &str, cx: &mut Context<Self>) -> String {
        self.wrap_width = 0.0;
        let applied = self.model.set_font_family(family);
        self.hovered = None;
        cx.notify();
        applied
    }

    /// 滚动到指定一侧的指定文档行（行号 1 开始），成功返回 `true`。
    ///
    /// 滚动目标排队给当前显示模式的 `uniform_list`，在下一帧渲染前应用
    /// （`Ctrl+G` 与证据导航共用此入口）。
    pub fn scroll_to_line(&mut self, side: DiffSide, line: u32, cx: &mut Context<Self>) -> bool {
        let moved = self.model.scroll_to_line(side, line);
        if moved {
            self.active_side = side;
            self.hovered = None;
            cx.notify();
        }
        moved
    }

    /// 滚动并选中指定侧的一段行范围（证据 / 位置标记点击跳转）。
    ///
    /// 即使滚动未命中（例如目标行在当前模式下不可见），仍会尝试建立选区。返回是否至少
    /// 滚动或选中成功。
    pub fn reveal_range(
        &mut self,
        side: DiffSide,
        range: LineRange,
        cx: &mut Context<Self>,
    ) -> bool {
        let moved = self.model.scroll_to_line(side, range.start);
        let before = self.model.selection();
        let selected = self.model.select_range(side, range);
        if selected {
            let selection = self.model.selection();
            if selection != before {
                cx.emit(DiffViewEvent::SelectionChanged { selection });
            }
        }
        if moved || selected {
            self.active_side = side;
            self.hovered = None;
            self.hovered_side = None;
            self.context_menu = None;
            self.model
                .sync_current_hunk_for_side_line(side, range.start);
            cx.notify();
        }
        moved || selected
    }

    /// 聚焦本视图（使其接收 [`KEY_CONTEXT`] 下的快捷键）。
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    // ---- 供宿主（命令面板）调用的公开动作入口 -----------------------------

    /// 切换双栏 / 独立 / Unified 显示模式（命令面板入口）。
    pub fn toggle_unified(&mut self, cx: &mut Context<Self>) {
        self.toggle_unified_view(cx);
    }

    /// 切换同步滚动与独立滚动（命令面板入口）。
    pub fn toggle_sync_mode(&mut self, cx: &mut Context<Self>) {
        self.toggle_sync_view(cx);
    }

    /// 切换空白字符显示（命令面板入口）。
    pub fn toggle_whitespace_display(&mut self, cx: &mut Context<Self>) {
        self.toggle_whitespace_view(cx);
    }

    /// 循环行内高亮模式 Word / Char / Off 并请求宿主重算（命令面板入口）。
    pub fn cycle_inline_mode(&mut self, cx: &mut Context<Self>) {
        self.cycle_inline_and_emit(cx);
    }

    /// 切换忽略空白并请求宿主重算（命令面板入口）。
    pub fn toggle_ignore_whitespace(&mut self, cx: &mut Context<Self>) {
        self.toggle_ignore_ws_and_emit(cx);
    }

    /// 跳到第一个 Hunk 并滚动到其开始行（打开文件时自动定位首个差异）。
    pub fn jump_to_first_hunk(&mut self, cx: &mut Context<Self>) -> bool {
        if self.model.hunk_count() == 0 {
            return false;
        }
        let moved = self.model.select_hunk(0).is_some();
        self.hovered = None;
        cx.notify();
        moved
    }

    /// 跳到下一个 Hunk（命令面板入口）。
    pub fn next_hunk(&mut self, cx: &mut Context<Self>) {
        self.goto_next_hunk(cx);
    }

    /// 跳到上一个 Hunk（命令面板入口）。
    pub fn previous_hunk(&mut self, cx: &mut Context<Self>) {
        self.goto_prev_hunk(cx);
    }

    /// 撤销最近一次 Hunk 决策（命令面板入口）。
    pub fn undo_hunk_decision(&mut self, cx: &mut Context<Self>) {
        self.undo_decision(cx);
    }

    /// 重做最近一次被撤销的 Hunk 决策（命令面板入口）。
    pub fn redo_hunk_decision(&mut self, cx: &mut Context<Self>) {
        self.redo_decision(cx);
    }

    // ---- 动作与按钮处理（pub(crate)，供渲染辅助调用） ----------------------

    pub(crate) fn goto_next_hunk(&mut self, cx: &mut Context<Self>) {
        if let Some((index, wrapped)) = self.model.next_hunk_with_wrap()
            && wrapped
        {
            let total = self.model.hunk_count();
            cx.emit(DiffViewEvent::HunkNavigationWrapped {
                wrapped_to_first: true,
                index,
                total,
            });
        }
        self.hovered = None;
        cx.notify();
    }

    pub(crate) fn goto_prev_hunk(&mut self, cx: &mut Context<Self>) {
        if let Some((index, wrapped)) = self.model.previous_hunk_with_wrap()
            && wrapped
        {
            let total = self.model.hunk_count();
            cx.emit(DiffViewEvent::HunkNavigationWrapped {
                wrapped_to_first: false,
                index,
                total,
            });
        }
        self.hovered = None;
        cx.notify();
    }

    pub(crate) fn apply_display_mode(&mut self, mode: DiffDisplayMode, cx: &mut Context<Self>) {
        self.model.set_display_mode(mode);
        self.hovered = None;
        cx.notify();
    }

    pub(crate) fn toggle_unified_view(&mut self, cx: &mut Context<Self>) {
        self.model.toggle_unified();
        self.hovered = None;
        cx.notify();
    }

    pub(crate) fn toggle_sync_view(&mut self, cx: &mut Context<Self>) {
        self.model.toggle_sync_mode();
        self.hovered = None;
        cx.notify();
    }

    pub(crate) fn toggle_whitespace_view(&mut self, cx: &mut Context<Self>) {
        self.model.toggle_whitespace_display();
        cx.notify();
    }

    pub(crate) fn cycle_inline_and_emit(&mut self, cx: &mut Context<Self>) {
        let options = self.model.cycle_inline_mode();
        cx.emit(DiffViewEvent::RecomputeRequested { options });
        cx.notify();
    }

    pub(crate) fn toggle_ignore_ws_and_emit(&mut self, cx: &mut Context<Self>) {
        let options = self.model.toggle_ignore_whitespace();
        cx.emit(DiffViewEvent::RecomputeRequested { options });
        cx.notify();
    }

    pub(crate) fn accept_current_hunk(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.model.accept_current_hunk() {
            self.emit_hunk_change(change, cx);
        }
        cx.notify();
    }

    pub(crate) fn reject_current_hunk(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.model.reject_current_hunk() {
            self.emit_hunk_change(change, cx);
        }
        cx.notify();
    }

    pub(crate) fn undo_decision(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.model.undo_hunk_decision() {
            self.emit_hunk_change(change, cx);
        }
        cx.notify();
    }

    pub(crate) fn redo_decision(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.model.redo_hunk_decision() {
            self.emit_hunk_change(change, cx);
        }
        cx.notify();
    }

    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.model.selected_text() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let lines = self
            .model
            .selection()
            .map_or(0, |selection| selection.range().line_count() as usize);
        let detail = self.model.selection_location().unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(DiffViewEvent::Copied {
            kind: CopyKind::Code,
            lines,
            detail,
        });
        self.context_menu = None;
        cx.notify();
    }

    pub(crate) fn copy_selection_location(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = self.model.selection_location() {
            cx.write_to_clipboard(ClipboardItem::new_string(detail.clone()));
            cx.emit(DiffViewEvent::Copied {
                kind: CopyKind::Location,
                lines: 1,
                detail,
            });
        }
        self.context_menu = None;
        cx.notify();
    }

    fn emit_hunk_change(&mut self, change: HunkDecisionChange, cx: &mut Context<Self>) {
        let index = self.model.hunk_index_by_id(&change.hunk_id);
        let total = self.model.hunk_count();
        let location = index
            .and_then(|hunk| self.model.hunk_location_label(hunk))
            .unwrap_or_else(|| self.model.path().to_string());
        cx.emit(DiffViewEvent::HunkDecisionChanged {
            hunk_id: change.hunk_id,
            decision: change.decision,
            index,
            total,
            location,
        });
    }

    pub(crate) fn set_hovered(
        &mut self,
        list: DiffListId,
        row: usize,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            if self.hovered != Some((list, row)) {
                self.hovered = Some((list, row));
                cx.notify();
            }
        } else if self.hovered == Some((list, row)) {
            self.hovered = None;
            self.hovered_side = None;
            cx.notify();
        }
    }

    /// 记录双栏模式下当前悬停在左 / 右半行（用于按侧复制 / 批注）。
    pub(crate) fn set_hovered_side(&mut self, side: DiffSide, cx: &mut Context<Self>) {
        if self.hovered_side != Some(side) {
            self.hovered_side = Some(side);
            cx.notify();
        }
    }

    pub(crate) fn handle_row_mouse_down(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        self.context_menu = None;
        let Some((side, line)) = self.selection_target_line(list, row, side, shift) else {
            return;
        };
        self.active_side = side;
        let before = self.model.selection();
        let changed = if shift {
            self.model.extend_selection(side, line)
        } else {
            self.model.begin_selection(side, line)
        };
        if changed {
            let selection = self.model.selection();
            if selection != before {
                cx.emit(DiffViewEvent::SelectionChanged { selection });
            }
        }
        self.model.sync_current_hunk_for_row(list, row);
        cx.notify();
    }

    pub(crate) fn handle_row_mouse_move(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((side, line)) = self.selection_target_line(list, row, side, true) else {
            return;
        };
        self.active_side = side;
        if self
            .model
            .selection()
            .is_some_and(|selection| selection.side == side && selection.focus == line)
        {
            return;
        }
        if self.model.extend_selection(side, line) {
            let selection = self.model.selection();
            cx.emit(DiffViewEvent::SelectionChanged { selection });
            self.model.sync_current_hunk_for_row(list, row);
            cx.notify();
        }
    }

    pub(crate) fn emit_add_annotation(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) {
        if let Some((side, line_range)) = self
            .model
            .annotation_target_for_row_on_side(list, row, side)
        {
            cx.emit(DiffViewEvent::AddAnnotation { side, line_range });
        }
        self.context_menu = None;
        cx.notify();
    }

    pub(crate) fn emit_view_annotations(
        &mut self,
        list: DiffListId,
        row: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some((side, line_range)) = self.model.view_annotation_target_for_row(list, row) {
            cx.emit(DiffViewEvent::ViewAnnotations { side, line_range });
        }
    }

    pub(crate) fn apply_hunk_decision_for_row(
        &mut self,
        list: DiffListId,
        row: usize,
        decision: HunkDecision,
        cx: &mut Context<Self>,
    ) {
        let Some(hunk_id) = self.model.row_hunk_id(list, row).map(str::to_string) else {
            return;
        };
        if let Some(change) = self.model.set_hunk_decision(&hunk_id, decision) {
            self.emit_hunk_change(change, cx);
        }
        self.context_menu = None;
        cx.notify();
    }

    pub(crate) fn copy_row_code(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) {
        if self.model.row_selection_overlap(list, row).is_some() {
            self.copy_selection(cx);
            return;
        }
        let Some((side, line)) = self.model.row_effective_side_line(list, row, side) else {
            return;
        };
        let Some(text) = self.model.copy_text_for_row_on_side(list, row, side) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let detail = format_location(self.model.path_for_side(side), LineRange::single(line));
        cx.emit(DiffViewEvent::Copied {
            kind: CopyKind::Code,
            lines: 1,
            detail,
        });
        self.context_menu = None;
        cx.notify();
    }

    pub(crate) fn copy_row_location(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) {
        let location = if self.model.row_selection_overlap(list, row).is_some() {
            self.model.selection_location()
        } else {
            self.model
                .row_effective_side_line(list, row, side)
                .map(|(side, line)| {
                    format_location(self.model.path_for_side(side), LineRange::single(line))
                })
        };
        if let Some(detail) = location {
            cx.write_to_clipboard(ClipboardItem::new_string(detail.clone()));
            cx.emit(DiffViewEvent::Copied {
                kind: CopyKind::Location,
                lines: 1,
                detail,
            });
        }
        self.context_menu = None;
        cx.notify();
    }

    pub(crate) fn copy_row_markdown_link(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) {
        let link = if self.model.row_selection_overlap(list, row).is_some() {
            self.model.selection_markdown_link()
        } else {
            self.model.markdown_link_for_row_on_side(list, row, side)
        };
        if let Some(detail) = link {
            cx.write_to_clipboard(ClipboardItem::new_string(detail.clone()));
            cx.emit(DiffViewEvent::Copied {
                kind: CopyKind::MarkdownLink,
                lines: 1,
                detail,
            });
        }
        self.context_menu = None;
        cx.notify();
    }

    /// 在外部编辑器（VS Code）中打开该行所属侧的文件并定位到行。
    pub(crate) fn open_row_in_editor(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        cx: &mut Context<Self>,
    ) {
        if let Some((side, line)) = self.model.row_effective_side_line(list, row, side) {
            let path = self.model.path_for_side(side).to_string();
            cx.emit(DiffViewEvent::OpenInEditor { path, line });
        }
        self.context_menu = None;
        cx.notify();
    }

    /// 选中该行所属的整个变更块（不滚动）。
    pub(crate) fn select_hunk_for_row(
        &mut self,
        list: DiffListId,
        row: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.model.row_hunk_index(list, row) else {
            return;
        };
        let before = self.model.selection();
        if self.model.select_hunk_range(index) {
            let selection = self.model.selection();
            if selection != before {
                cx.emit(DiffViewEvent::SelectionChanged { selection });
            }
        }
        self.context_menu = None;
        cx.notify();
    }

    /// 右键某行：打开行上下文菜单。
    ///
    /// 右键落在选区外时先把选区改为该行（标准编辑器行为）；落在选区内时保留整块选区，
    /// 菜单中的「复制选区」即复制整块。
    pub(crate) fn open_row_context_menu(
        &mut self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window, cx);
        let Some((resolved_side, line)) = self.model.row_effective_side_line(list, row, side)
        else {
            return;
        };
        if self.model.row_selection_overlap(list, row).is_none() {
            let before = self.model.selection();
            if self.model.begin_selection(resolved_side, line) {
                let selection = self.model.selection();
                if selection != before {
                    cx.emit(DiffViewEvent::SelectionChanged { selection });
                }
            }
        }
        self.model.sync_current_hunk_for_row(list, row);
        let bounds = self.body_bounds.get();
        let x = event.position.x.as_f32() - bounds.origin.x.as_f32();
        let y = event.position.y.as_f32() - bounds.origin.y.as_f32();
        self.context_menu = Some(RowContextMenu {
            list,
            row,
            side: Some(resolved_side),
            x,
            y,
        });
        cx.notify();
    }

    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    fn selection_target_line(
        &self,
        list: DiffListId,
        row: usize,
        side: Option<DiffSide>,
        extend: bool,
    ) -> Option<(DiffSide, u32)> {
        match side {
            Some(side) => {
                let line = self.model.row_side_line(list, row, side)?;
                Some((side, line))
            }
            None if extend => self.model.extend_target_for_row(list, row, None),
            None => self.model.row_primary_side(list, row),
        }
    }

    // ---- 键盘动作监听 -----------------------------------------------------

    fn on_next_hunk(&mut self, _: &NextHunk, _window: &mut Window, cx: &mut Context<Self>) {
        self.goto_next_hunk(cx);
    }

    fn on_previous_hunk(&mut self, _: &PreviousHunk, _window: &mut Window, cx: &mut Context<Self>) {
        self.goto_prev_hunk(cx);
    }

    fn on_toggle_unified(
        &mut self,
        _: &ToggleUnified,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_unified_view(cx);
    }

    fn on_toggle_sync_mode(
        &mut self,
        _: &ToggleSyncMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sync_view(cx);
    }

    fn on_toggle_whitespace(
        &mut self,
        _: &ToggleWhitespaceDisplay,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_whitespace_view(cx);
    }

    fn on_cycle_inline(
        &mut self,
        _: &CycleInlineMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cycle_inline_and_emit(cx);
    }

    fn on_toggle_ignore_ws(
        &mut self,
        _: &ToggleIgnoreWhitespace,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_ignore_ws_and_emit(cx);
    }

    fn on_undo_decision(
        &mut self,
        _: &UndoHunkDecision,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.undo_decision(cx);
    }

    fn on_redo_decision(
        &mut self,
        _: &RedoHunkDecision,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.redo_decision(cx);
    }

    fn on_copy_selection(
        &mut self,
        _: &CopySelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_selection(cx);
    }

    fn on_copy_location(&mut self, _: &CopyLocation, _window: &mut Window, cx: &mut Context<Self>) {
        if self.model.selection().is_some() {
            self.copy_selection_location(cx);
        } else if let Some((list, row)) = self.hovered {
            self.copy_row_location(list, row, self.hovered_side, cx);
        }
    }

    fn on_select_all_lines(
        &mut self,
        _: &SelectAllLines,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = self
            .model
            .selection()
            .map(|selection| selection.side)
            .unwrap_or(self.active_side);
        self.active_side = side;
        let before = self.model.selection();
        if self.model.select_all_on_side(side) {
            let selection = self.model.selection();
            if selection != before {
                cx.emit(DiffViewEvent::SelectionChanged { selection });
            }
            cx.notify();
        }
    }

    fn on_clear_selection(
        &mut self,
        _: &ClearSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_menu = self.context_menu.take().is_some();
        let had_selection = self.model.selection().is_some();
        if had_selection {
            self.model.clear_selection();
            cx.emit(DiffViewEvent::SelectionChanged { selection: None });
        }
        if had_menu || had_selection {
            self.hovered = None;
            self.hovered_side = None;
            cx.notify();
        }
    }

    // ---- 滚动 -------------------------------------------------------------

    fn scroll_handle(&self, list: DiffListId) -> &UniformListScrollHandle {
        match list {
            DiffListId::Shared => &self.side_scroll,
            DiffListId::Unified => &self.unified_scroll,
            DiffListId::Left => &self.left_scroll,
            DiffListId::Right => &self.right_scroll,
        }
    }

    fn wrap_state(&self, list: DiffListId) -> &ListState {
        match list {
            DiffListId::Shared => &self.sbs_wrap,
            DiffListId::Unified => &self.unified_wrap,
            DiffListId::Left => &self.left_wrap,
            DiffListId::Right => &self.right_wrap,
        }
    }

    /// 重置自动换行列表的行高缓存（数据 / 字体 / 宽度变化后调用）。
    fn reset_wrap_states(&mut self) {
        for list in [
            DiffListId::Shared,
            DiffListId::Unified,
            DiffListId::Left,
            DiffListId::Right,
        ] {
            let count = self.model.row_count(list);
            self.wrap_state(list).reset(count);
        }
    }

    /// 切换超长行自动换行（开启时禁用水平滚动，长行在代码区内折行）。
    pub(crate) fn toggle_wrap_view(&mut self, cx: &mut Context<Self>) {
        let wrap = !self.model.wrap_lines();
        self.model.set_wrap_lines(wrap);
        tracing::info!(
            target: "workbench",
            "diff wrap toggled: wrap={} viewport_width={:.1} split_ratio={:.2} left_max_h={:.1} right_max_h={:.1} unified_max_h={:.1} left_cols={} right_cols={}",
            wrap,
            self.model.viewport_width_px(),
            self.model.split_ratio(),
            self.model.max_h_offset_px(DiffPane::Left),
            self.model.max_h_offset_px(DiffPane::Right),
            self.model.max_h_offset_px(DiffPane::Unified),
            self.model.max_line_cols_for(DiffPane::Left),
            self.model.max_line_cols_for(DiffPane::Right),
        );
        self.drag = None;
        self.reset_wrap_states();
        self.model.request_scroll_to_top();
        self.hovered = None;
        cx.notify();
    }

    /// 键盘左右键当前控制的窗格：当前激活窗格；若它没有溢出则尝试另一栏。
    fn horizontal_target_pane(&self) -> DiffPane {
        match self.model.display_mode() {
            DiffDisplayMode::Unified => DiffPane::Unified,
            DiffDisplayMode::SideBySide | DiffDisplayMode::Independent => {
                let preferred = pane_for_side(self.active_side);
                if self.model.max_h_offset_px(preferred) > 0.0 {
                    preferred
                } else {
                    let other_side = match self.active_side {
                        DiffSide::Left => DiffSide::Right,
                        DiffSide::Right => DiffSide::Left,
                    };
                    let other = pane_for_side(other_side);
                    if self.model.max_h_offset_px(other) > 0.0 {
                        other
                    } else {
                        preferred
                    }
                }
            }
        }
    }

    fn set_active_side_for_pane(&mut self, pane: DiffPane) {
        match pane {
            DiffPane::Left => self.active_side = DiffSide::Left,
            DiffPane::Right => self.active_side = DiffSide::Right,
            DiffPane::Unified => {}
        }
    }

    /// 按统一小步进（4 列）水平滚动一个窗格；键盘与滚动条箭头按钮共用。
    pub(crate) fn scroll_horizontal_step_view(
        &mut self,
        pane: DiffPane,
        direction: f32,
        cx: &mut Context<Self>,
    ) {
        if self.model.wrap_lines() {
            return;
        }
        self.model.scroll_horizontal_step(pane, direction);
        self.set_active_side_for_pane(pane);
        self.hovered = None;
        cx.notify();
    }

    /// 点击轨道空白处按可见宽度翻页。
    fn scroll_horizontal_page_view(
        &mut self,
        pane: DiffPane,
        direction: f32,
        cx: &mut Context<Self>,
    ) {
        if self.model.wrap_lines() {
            return;
        }
        self.model.scroll_horizontal_page(pane, direction);
        self.set_active_side_for_pane(pane);
        self.hovered = None;
        cx.notify();
    }

    /// 按行相对滚动（键盘上下方向键）。
    pub(crate) fn scroll_vertical_rows(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.model.scroll_rows_by(delta);
        self.apply_pending_scrolls();
        self.hovered = None;
        cx.notify();
    }

    fn on_scroll_left(&mut self, _: &ScrollLeft, _window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.horizontal_target_pane();
        self.scroll_horizontal_step_view(pane, -1.0, cx);
    }

    fn on_scroll_right(&mut self, _: &ScrollRight, _window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.horizontal_target_pane();
        self.scroll_horizontal_step_view(pane, 1.0, cx);
    }

    fn on_scroll_up(&mut self, _: &ScrollUp, _window: &mut Window, cx: &mut Context<Self>) {
        self.scroll_vertical_rows(-20, cx);
    }

    fn on_scroll_down(&mut self, _: &ScrollDown, _window: &mut Window, cx: &mut Context<Self>) {
        self.scroll_vertical_rows(20, cx);
    }

    fn on_cursor_up(&mut self, _: &CursorUp, _window: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor_line(-1, false, cx);
    }

    fn on_cursor_down(&mut self, _: &CursorDown, _window: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor_line(1, false, cx);
    }

    fn on_extend_up(
        &mut self,
        _: &ExtendSelectionUp,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_cursor_line(-1, true, cx);
    }

    fn on_extend_down(
        &mut self,
        _: &ExtendSelectionDown,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_cursor_line(1, true, cx);
    }

    /// 键盘光标：在当前选区侧上下移动（`extend=false` 重置单行光标，`true` 保持锚点扩展选区），
    /// 并把光标行滚动到可见位置。
    fn move_cursor_line(&mut self, delta: i32, extend: bool, cx: &mut Context<Self>) {
        let current = match self.model.selection() {
            Some(selection) => {
                let line_count = self.model.side_line_count(selection.side) as i64;
                let focus = selection.focus as i64 + delta as i64;
                let clamped = focus.clamp(1, line_count.max(1)) as u32;
                (selection.side, clamped)
            }
            None => {
                // 无选区：从当前视口顶部行开始建立光标。
                let list = match self.model.display_mode() {
                    DiffDisplayMode::SideBySide => DiffListId::Shared,
                    DiffDisplayMode::Independent => DiffListId::Left,
                    DiffDisplayMode::Unified => DiffListId::Unified,
                };
                let top = self.model.scroll_top_for(list);
                let Some((side, line)) = self.model.row_primary_side(list, top) else {
                    return;
                };
                let line_count = self.model.side_line_count(side) as i64;
                let line = (line as i64).clamp(1, line_count.max(1));
                (side, line as u32)
            }
        };
        let (side, line) = current;
        self.active_side = side;
        let before = self.model.selection();
        let changed = if extend {
            self.model.extend_selection(side, line)
        } else {
            self.model.begin_selection(side, line) || before.is_none()
        };
        if changed {
            let selection = self.model.selection();
            cx.emit(DiffViewEvent::SelectionChanged { selection });
        }
        self.model.sync_current_hunk_for_side_line(side, line);
        self.context_menu = None;
        // 光标行在视口外时才滚动（队列目标在下一帧渲染前应用）。
        let list = match self.model.display_mode() {
            DiffDisplayMode::SideBySide => DiffListId::Shared,
            DiffDisplayMode::Independent => match side {
                DiffSide::Left => DiffListId::Left,
                DiffSide::Right => DiffListId::Right,
            },
            DiffDisplayMode::Unified => DiffListId::Unified,
        };
        let top = self.model.scroll_top_for(list);
        let row_height = row_height_px(self.model.font_size()).max(1.0);
        let visible_rows = ((self.measured_height / row_height).floor() as usize).max(1);
        let target_row = self.model.row_for_side_line(side, line);
        let out_of_view = target_row.is_none_or(|row| row < top || row >= top + visible_rows);
        if out_of_view {
            self.model.scroll_to_line(side, line);
        }
        self.hovered = None;
        cx.notify();
    }

    fn on_wrap_scroll(&mut self, list: DiffListId, top_row: usize, cx: &mut Context<Self>) {
        self.model.set_scroll_top(list, top_row);
        if self.hovered.is_some() {
            self.hovered = None;
        }
        cx.notify();
    }

    fn on_shared_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_scroll(DiffListId::Shared, event, cx);
    }

    fn on_left_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_scroll(DiffListId::Left, event, cx);
    }

    fn on_right_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_scroll(DiffListId::Right, event, cx);
    }

    fn on_unified_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_scroll(DiffListId::Unified, event, cx);
    }

    fn handle_scroll(&mut self, list: DiffListId, event: &ScrollEvent, cx: &mut Context<Self>) {
        let row_height = row_height_px(self.model.font_size());
        let delta = event.delta.pixel_delta(px(row_height));
        let horizontal_delta_px = if event.modifiers.shift {
            delta.x.as_f32() + delta.y.as_f32()
        } else {
            delta.x.as_f32()
        };
        if horizontal_delta_px.abs() > 0.01 {
            let pane = self.hscroll_pane_for_list(list, event.position.x.as_f32());
            self.model.scroll_horizontal_by(pane, -horizontal_delta_px);
        }
        let handle = self.scroll_handle(list).clone();
        if event.modifiers.shift && delta.y != px(0.0) {
            let base = handle.0.borrow().base_handle.clone();
            let current = base.offset();
            base.set_offset(point(px(0.0), current.y - delta.y));
        }
        let base = handle.0.borrow().base_handle.clone();
        let current = base.offset();
        base.set_offset(point(px(0.0), current.y));
        let top_row = top_row_for_offset(current.y.as_f32(), row_height);
        self.model.set_scroll_top(list, top_row);
        if self.hovered.is_some() {
            self.hovered = None;
        }
        cx.notify();
    }

    /// 滚轮事件所属的水平滚动窗格：独立模式按列表、双栏模式按指针相对分栏的位置。
    fn hscroll_pane_for_list(&self, list: DiffListId, window_x: f32) -> DiffPane {
        match list {
            DiffListId::Left => DiffPane::Left,
            DiffListId::Right => DiffPane::Right,
            DiffListId::Unified => DiffPane::Unified,
            DiffListId::Shared => self.hscroll_pane_at_x(window_x),
        }
    }

    fn hscroll_pane_at_x(&self, window_x: f32) -> DiffPane {
        if self.model.display_mode() == DiffDisplayMode::Unified {
            return DiffPane::Unified;
        }
        let origin_x = self.body_bounds.get().origin.x.as_f32();
        let split_x = origin_x + self.model.viewport_width_px() * self.model.split_ratio();
        if window_x < split_x {
            DiffPane::Left
        } else {
            DiffPane::Right
        }
    }

    fn apply_pending_scrolls(&mut self) {
        let targets = self.model.take_scroll_targets();
        for target in targets {
            let count = self.model.row_count(target.list);
            if count == 0 {
                continue;
            }
            let row = target.row.min(count - 1);
            if self.model.wrap_lines() {
                let state = self.wrap_state(target.list).clone();
                if state.item_count() != count {
                    state.reset(count);
                }
                state.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.0),
                });
            } else {
                let handle = self.scroll_handle(target.list).clone();
                handle.scroll_to_item_strict(row, ScrollStrategy::Top);
            }
        }
    }

    /// 根据虚拟列表当前渲染的行范围规划视口懒语法高亮请求并排队。
    fn collect_syntax_requests(&mut self, list: DiffListId, rows: Range<usize>) {
        let requests = self.model.plan_syntax_requests(
            list,
            rows,
            DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES,
            DEFAULT_SYNTAX_PREFETCH_LINES,
        );
        for (side, range) in requests {
            let entry = (side, range.start, range.end);
            if !self.pending_syntax_requests.contains(&entry) {
                self.pending_syntax_requests.push(entry);
            }
        }
    }

    /// 在当前帧结束后发出排队的语法区间请求，避免在渲染过程中同步回调宿主。
    fn flush_syntax_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_syntax_requests.is_empty() {
            return;
        }
        let requests = std::mem::take(&mut self.pending_syntax_requests);
        cx.defer_in(window, move |_view, _window, cx| {
            for (side, start_line, end_line) in requests {
                cx.emit(SyntaxRangeRequested {
                    side,
                    start_line,
                    end_line,
                });
            }
        });
    }

    fn reset_horizontal_offsets(&mut self) {
        let handles = [
            &self.side_scroll,
            &self.left_scroll,
            &self.right_scroll,
            &self.unified_scroll,
        ];
        for handle in handles {
            let base = handle.0.borrow().base_handle.clone();
            let offset = base.offset();
            if offset.x != px(0.0) {
                base.set_offset(point(px(0.0), offset.y));
            }
        }
    }

    fn on_body_bounds(&mut self, width: f32, height: f32, cx: &mut Context<Self>) {
        if (width - self.measured_width).abs() <= 0.5
            && (height - self.measured_height).abs() <= 0.5
        {
            return;
        }
        self.measured_width = width;
        self.measured_height = height;
        self.model.set_viewport_width_px(width);
        if self.model.wrap_lines() && (self.wrap_width - width).abs() > 0.5 {
            self.wrap_width = width;
            self.reset_wrap_states();
            self.model.request_scroll_to_top();
        }
        cx.notify();
    }

    // ---- 鼠标拖动：滑块 / 分隔条 -------------------------------------------

    /// 滚动条轨道上按实际像素宽度换算后的 `(滑块左边界比例, 滑块宽度比例)`；
    /// 滑块至少 `SCROLLBAR_MIN_THUMB_PX` 宽。
    fn thumb_geometry_for_track(&self, pane: DiffPane, track_width: f32) -> Option<(f32, f32)> {
        let (fraction, thumb_fraction) = self.model.horizontal_scroll_metrics(pane)?;
        if track_width <= 0.0 {
            return None;
        }
        let min_thumb = (SCROLLBAR_MIN_THUMB_PX / track_width).min(1.0);
        let thumb = thumb_fraction.clamp(min_thumb, 1.0);
        let left = fraction * (1.0 - thumb);
        Some((left, thumb))
    }

    fn track_bounds(&self, pane: DiffPane) -> Bounds<Pixels> {
        self.scrollbar_track_bounds[pane_index(pane)].get()
    }

    /// 按下滑块：记录抓取起点，后续由窗口级鼠标监听 1:1 拖动。
    fn begin_thumb_drag(&mut self, pane: DiffPane, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let track_width = self.track_bounds(pane).size.width.as_f32();
        let max_offset = self.model.max_h_offset_px(pane);
        if track_width <= 0.0 || max_offset <= 0.0 {
            return;
        }
        let Some((_, thumb_fraction)) = self.thumb_geometry_for_track(pane, track_width) else {
            return;
        };
        let travel_px = (track_width * (1.0 - thumb_fraction)).max(1.0);
        self.drag = Some(DragState::Thumb {
            pane,
            start_mouse_x: event.position.x.as_f32(),
            start_offset: self.model.h_offset_px(pane),
            max_offset,
            travel_px,
        });
        self.set_active_side_for_pane(pane);
        self.hovered = None;
        cx.notify();
    }

    /// 点击轨道空白处：按点击位置在滑块左侧 / 右侧翻页。
    fn on_scrollbar_track_mouse_down(
        &mut self,
        pane: DiffPane,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.track_bounds(pane);
        let track_width = bounds.size.width.as_f32();
        if track_width <= 0.0 {
            return;
        }
        let Some((thumb_left, thumb_fraction)) = self.thumb_geometry_for_track(pane, track_width)
        else {
            return;
        };
        let click_x = (event.position.x - bounds.origin.x).as_f32();
        let fraction = (click_x / track_width).clamp(0.0, 1.0);
        if fraction < thumb_left {
            self.scroll_horizontal_page_view(pane, -1.0, cx);
        } else if fraction > thumb_left + thumb_fraction {
            self.scroll_horizontal_page_view(pane, 1.0, cx);
        }
    }

    /// 按下分隔条：开始拖动；双击复位为 50/50。
    fn begin_splitter_drag(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if event.click_count >= 2 {
            self.drag = None;
            self.set_split_ratio_view(0.5, cx);
            return;
        }
        self.drag = Some(DragState::Splitter {
            start_mouse_x: event.position.x.as_f32(),
            start_ratio: self.model.split_ratio(),
        });
        self.hovered = None;
        cx.notify();
    }

    fn set_split_ratio_view(&mut self, ratio: f32, cx: &mut Context<Self>) {
        let before = self.model.split_ratio();
        self.model.set_split_ratio(ratio);
        if (self.model.split_ratio() - before).abs() > 0.0001 {
            if self.model.wrap_lines() {
                self.reset_wrap_states();
            }
            cx.notify();
        }
    }

    /// 窗口级鼠标移动（仅在拖动进行中由 [`DiffDragTracker`] 注册）。
    fn on_drag_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        match drag {
            DragState::Thumb {
                pane,
                start_mouse_x,
                start_offset,
                max_offset,
                travel_px,
            } => {
                let delta_x = event.position.x.as_f32() - start_mouse_x;
                let target = (start_offset + delta_x * max_offset / travel_px.max(1.0))
                    .clamp(0.0, max_offset);
                let before = self.model.h_offset_px(pane);
                let after = self.model.set_h_offset_px(pane, target);
                if (after - before).abs() > 0.01 {
                    self.hovered = None;
                    cx.notify();
                }
            }
            DragState::Splitter {
                start_mouse_x,
                start_ratio,
            } => {
                let viewport = self.model.viewport_width_px().max(1.0);
                let delta = (event.position.x.as_f32() - start_mouse_x) / viewport;
                self.set_split_ratio_view(start_ratio + delta, cx);
            }
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    // ---- 渲染：标题栏 -----------------------------------------------------

    fn render_header(&self, theme: &DiffTheme, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .h(px(34.0))
                    .px(px(10.0))
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(self.render_header_title(theme))
                    .child(header_sep(theme))
                    .child(self.render_header_hunk_nav(theme, weak.clone())),
            )
            .child({
                let mut controls = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .w_full()
                    .min_h(px(32.0))
                    .py(px(2.0))
                    .px(px(10.0))
                    .gap(px(6.0))
                    .child(self.render_header_modes(theme, weak.clone()))
                    .child(header_sep(theme))
                    .child(self.render_header_options(theme, weak.clone()))
                    .child(header_sep(theme))
                    .child(self.render_header_decisions(theme, weak.clone()));
                if let Some(chip) = self.render_header_selection(theme, weak) {
                    controls = controls.child(header_sep(theme)).child(chip);
                }
                controls
            })
            .into_any_element()
    }

    /// 有选区时在标题栏显示选区摘要与「复制 / 复制位置」入口。
    fn render_header_selection(
        &self,
        theme: &DiffTheme,
        weak: WeakEntity<Self>,
    ) -> Option<AnyElement> {
        let selection = self.model.selection()?;
        let range = selection.range();
        let side_label = match selection.side {
            DiffSide::Left => "左侧",
            DiffSide::Right => "右侧",
        };
        let count = range.line_count();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .flex_none()
                .child(
                    div()
                        .px(px(3.0))
                        .text_size(px(11.0))
                        .text_color(theme.accent)
                        .child(format!(
                            "已选 {count} 行 · {side_label} L{}",
                            range.compact()
                        )),
                )
                .child(diff_render::toolbar_button(
                    theme,
                    "diff-copy-selection",
                    format!("复制 {count} 行"),
                    false,
                    true,
                    weak.clone(),
                    |view, cx| view.copy_selection(cx),
                ))
                .child(diff_render::toolbar_button(
                    theme,
                    "diff-copy-selection-location",
                    "复制位置",
                    false,
                    true,
                    weak,
                    |view, cx| view.copy_selection_location(cx),
                ))
                .into_any_element(),
        )
    }

    fn render_header_title(&self, theme: &DiffTheme) -> AnyElement {
        let path = self.model.path();
        let left_title = self.model.left_title();
        let right_title = self.model.right_title();
        let title = if !left_title.is_empty() || !right_title.is_empty() {
            format!("{left_title}  ⇄  {right_title}")
        } else if !path.is_empty() {
            path.to_string()
        } else {
            "Diff Viewer".to_string()
        };
        let stats = self
            .model
            .diff()
            .map(|diff| {
                format!(
                    "+{} -{} ~{}",
                    diff.stats.added, diff.stats.deleted, diff.stats.modified
                )
            })
            .unwrap_or_default();
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(title),
            );
        if !stats.is_empty() {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(theme.muted_text)
                    .child(stats),
            );
        }
        row.into_any_element()
    }

    fn render_header_hunk_nav(&self, theme: &DiffTheme, weak: WeakEntity<Self>) -> AnyElement {
        let enabled = self.model.is_ready() && self.model.hunk_count() > 0;
        let label = self.model.current_hunk_label();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .flex_none()
            .child(diff_render::toolbar_button(
                theme,
                "diff-prev-hunk",
                "上一块",
                false,
                enabled,
                weak.clone(),
                |view, cx| view.goto_prev_hunk(cx),
            ))
            .child(
                div()
                    .px(px(3.0))
                    .text_size(px(11.0))
                    .text_color(theme.muted_text)
                    .child(label),
            )
            .child(diff_render::toolbar_button(
                theme,
                "diff-next-hunk",
                "下一块",
                false,
                enabled,
                weak,
                |view, cx| view.goto_next_hunk(cx),
            ))
            .into_any_element()
    }

    fn render_header_modes(&self, theme: &DiffTheme, weak: WeakEntity<Self>) -> AnyElement {
        let enabled = self.model.is_ready();
        let mode = self.model.display_mode();
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .flex_none();
        for (index, (label, target)) in [
            ("双栏", DiffDisplayMode::SideBySide),
            ("独立", DiffDisplayMode::Independent),
            ("统一", DiffDisplayMode::Unified),
        ]
        .into_iter()
        .enumerate()
        {
            let id = match index {
                0 => "diff-mode-sbs",
                1 => "diff-mode-ind",
                _ => "diff-mode-unified",
            };
            row = row.child(diff_render::toolbar_button(
                theme,
                id,
                label,
                mode == target,
                enabled,
                weak.clone(),
                move |view, cx| view.apply_display_mode(target, cx),
            ));
        }
        row.into_any_element()
    }

    fn render_header_options(&self, theme: &DiffTheme, weak: WeakEntity<Self>) -> AnyElement {
        let enabled = self.model.is_ready();
        let show_ws = self.model.show_whitespace();
        let options = self.model.options();
        let ignore = options.ignore_whitespace;
        let inline = inline_mode_label(options.inline.mode);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .flex_none()
            .child(diff_render::toolbar_button(
                theme,
                "diff-toggle-wrap",
                "换行",
                self.model.wrap_lines(),
                enabled,
                weak.clone(),
                |view, cx| view.toggle_wrap_view(cx),
            ))
            .child(diff_render::toolbar_button(
                theme,
                "diff-toggle-whitespace",
                "显示空白",
                show_ws,
                enabled,
                weak.clone(),
                |view, cx| view.toggle_whitespace_view(cx),
            ))
            .child(diff_render::toolbar_button(
                theme,
                "diff-toggle-ignore-ws",
                "忽略空白",
                ignore,
                enabled,
                weak.clone(),
                |view, cx| view.toggle_ignore_ws_and_emit(cx),
            ))
            .child(diff_render::toolbar_button(
                theme,
                "diff-cycle-inline",
                format!("行内:{inline}"),
                options.inline.mode != InlineMode::Off,
                enabled,
                weak,
                |view, cx| view.cycle_inline_and_emit(cx),
            ))
            .into_any_element()
    }

    fn render_header_decisions(&self, theme: &DiffTheme, weak: WeakEntity<Self>) -> AnyElement {
        let current = self.model.current_hunk();
        let has_current = current.is_some();
        let decision = current
            .map(|index| self.model.hunk_decision(index))
            .unwrap_or(HunkDecision::Undecided);
        let can_undo = self.model.decisions().can_undo();
        let can_redo = self.model.decisions().can_redo();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .flex_none()
            .child(diff_render::toolbar_button(
                theme,
                "diff-accept-hunk",
                "接受此块",
                decision == HunkDecision::Accepted,
                has_current,
                weak.clone(),
                |view, cx| view.accept_current_hunk(cx),
            ))
            .child(diff_render::toolbar_button(
                theme,
                "diff-reject-hunk",
                "拒绝此块",
                decision == HunkDecision::Rejected,
                has_current,
                weak.clone(),
                |view, cx| view.reject_current_hunk(cx),
            ))
            .child(diff_render::toolbar_button(
                theme,
                "diff-undo-decision",
                "撤销",
                false,
                can_undo,
                weak.clone(),
                |view, cx| view.undo_decision(cx),
            ))
            .child(diff_render::toolbar_button(
                theme,
                "diff-redo-decision",
                "重做",
                false,
                can_redo,
                weak,
                |view, cx| view.redo_decision(cx),
            ))
            .into_any_element()
    }

    // ---- 渲染：主体 -------------------------------------------------------

    fn shows_diff_body(&self) -> bool {
        let pure_rename_identical = self.model.is_identical()
            && self
                .model
                .diff()
                .is_some_and(|diff| diff.status == FileStatus::Renamed);
        self.model.is_ready()
            && !self.model.is_binary()
            && (!self.model.is_identical() || pure_rename_identical)
    }

    fn is_pane_active(&self, pane: DiffPane) -> bool {
        match pane {
            DiffPane::Unified => true,
            DiffPane::Left => self.active_side == DiffSide::Left,
            DiffPane::Right => self.active_side == DiffSide::Right,
        }
    }

    /// 滚动条左右箭头按钮：与键盘 ←/→ 使用同一小步进（4 列）；到边界禁用。
    fn scrollbar_arrow(
        theme: &DiffTheme,
        pane: DiffPane,
        direction: f32,
        enabled: bool,
        weak: WeakEntity<Self>,
        focus_handle: FocusHandle,
    ) -> AnyElement {
        let glyph = if direction < 0.0 { "◀" } else { "▶" };
        let fg = if enabled {
            theme.muted_text
        } else {
            theme.muted_text.opacity(0.28)
        };
        let hover_bg = theme.button_hover_bg;
        let hover_fg = theme.text;
        let id_index = pane_index(pane) * 2 + if direction > 0.0 { 1 } else { 0 };
        let mut button = div()
            .id(("diff-hscroll-arrow", id_index))
            .flex_none()
            .w(px(SCROLLBAR_ARROW_WIDTH))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(8.0))
            .text_color(fg)
            .child(glyph);
        if enabled {
            button = button
                .cursor_pointer()
                .hover(move |style| style.bg(hover_bg).text_color(hover_fg))
                .on_click(move |_event, window, cx| {
                    cx.stop_propagation();
                    focus_handle.focus(window, cx);
                    let _ = weak.update(cx, |view, cx| {
                        view.scroll_horizontal_step_view(pane, direction, cx);
                    });
                });
        }
        button.into_any_element()
    }

    /// 滚动条轨道与可拖拽滑块（含轨道点击翻页与窗口级拖动起点）。
    fn render_scrollbar_track(
        &self,
        pane: DiffPane,
        theme: &DiffTheme,
        weak: WeakEntity<Self>,
        focus_handle: &FocusHandle,
    ) -> AnyElement {
        let Some((fraction, thumb_fraction)) = self.model.horizontal_scroll_metrics(pane) else {
            return div().into_any_element();
        };
        let measured_track = self.track_bounds(pane).size.width.as_f32();
        let track_width = if measured_track > 0.0 {
            measured_track
        } else {
            (self.model.pane_width_px(pane) - 2.0 * SCROLLBAR_ARROW_WIDTH - 10.0).max(1.0)
        };
        let min_thumb = (SCROLLBAR_MIN_THUMB_PX / track_width).min(1.0);
        let thumb_width_fraction = thumb_fraction.clamp(min_thumb, 1.0);
        let thumb_left = fraction * (1.0 - thumb_width_fraction);
        let dragging = matches!(self.drag, Some(DragState::Thumb { pane: p, .. }) if p == pane);
        let track_bg = theme.muted_text.opacity(0.18);
        let thumb_bg = if dragging || self.is_pane_active(pane) {
            theme.accent
        } else {
            theme.muted_text.opacity(0.55)
        };
        let hover_thumb_bg = theme.accent;
        let thumb_cursor = if dragging {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };

        let track_cell = self.scrollbar_track_bounds[pane_index(pane)].clone();
        let track_measure = canvas(
            move |bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut App| {
                track_cell.set(bounds);
            },
            |_bounds, (), _window, _cx| {},
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();

        let thumb_weak = weak.clone();
        let thumb_focus = focus_handle.clone();
        let thumb = div()
            .id(("diff-hscroll-thumb", pane_index(pane)))
            .absolute()
            .top(px(2.0))
            .h(px(12.0))
            .left(relative(thumb_left))
            .w(relative(thumb_width_fraction))
            .rounded(px(6.0))
            .bg(thumb_bg)
            .cursor(thumb_cursor)
            .hover(move |style| style.bg(hover_thumb_bg))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                thumb_focus.focus(window, cx);
                let _ = thumb_weak.update(cx, |view, cx| view.begin_thumb_drag(pane, event, cx));
            });

        let track_weak = weak.clone();
        let track_focus = focus_handle.clone();
        div()
            .id(("diff-hscroll-track", pane_index(pane)))
            .relative()
            .flex_1()
            .min_w(px(24.0))
            .h_full()
            .child(track_measure)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(5.0))
                    .h(px(6.0))
                    .rounded(px(3.0))
                    .bg(track_bg),
            )
            .child(thumb)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                track_focus.focus(window, cx);
                let _ = track_weak.update(cx, |view, cx| {
                    view.on_scrollbar_track_mouse_down(pane, event, cx);
                });
            })
            .into_any_element()
    }

    /// 单个窗格的水平滚动条：◀ / 可拖拽滑块轨道 / ▶。
    fn render_pane_scrollbar(
        &self,
        pane: DiffPane,
        theme: &DiffTheme,
        weak: WeakEntity<Self>,
        focus_handle: &FocusHandle,
    ) -> AnyElement {
        if self.model.horizontal_scroll_metrics(pane).is_none() {
            return div().w_full().h_full().into_any_element();
        }
        let offset = self.model.h_offset_px(pane);
        let max = self.model.max_h_offset_px(pane);
        let can_left = offset > 0.5;
        let can_right = offset < max - 0.5;
        let track = self.render_scrollbar_track(pane, theme, weak.clone(), focus_handle);
        let left_arrow = Self::scrollbar_arrow(
            theme,
            pane,
            -1.0,
            can_left,
            weak.clone(),
            focus_handle.clone(),
        );
        let right_arrow =
            Self::scrollbar_arrow(theme, pane, 1.0, can_right, weak, focus_handle.clone());

        div()
            .w_full()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .px(px(4.0))
            .gap(px(2.0))
            .child(left_arrow)
            .child(track)
            .child(right_arrow)
            .into_any_element()
    }

    /// 每个窗格底部独立的水平滚动条行；仅在非换行模式且有窗格溢出时显示。
    fn render_horizontal_scrollbar_row(
        &self,
        theme: &DiffTheme,
        weak: WeakEntity<Self>,
        focus_handle: &FocusHandle,
    ) -> Option<AnyElement> {
        if self.model.wrap_lines() || !self.shows_diff_body() {
            return None;
        }
        let mode = self.model.display_mode();
        let visible = match mode {
            DiffDisplayMode::Unified => self
                .model
                .horizontal_scroll_metrics(DiffPane::Unified)
                .is_some(),
            DiffDisplayMode::SideBySide | DiffDisplayMode::Independent => {
                self.model
                    .horizontal_scroll_metrics(DiffPane::Left)
                    .is_some()
                    || self
                        .model
                        .horizontal_scroll_metrics(DiffPane::Right)
                        .is_some()
            }
        };
        if !visible {
            return None;
        }
        let mut row = div()
            .flex()
            .flex_row()
            .flex_none()
            .w_full()
            .h(px(SCROLLBAR_ROW_HEIGHT))
            .bg(theme.background)
            .border_t_1()
            .border_color(theme.border);
        match mode {
            DiffDisplayMode::Unified => {
                row = row.child(self.render_pane_scrollbar(
                    DiffPane::Unified,
                    theme,
                    weak,
                    focus_handle,
                ));
            }
            DiffDisplayMode::SideBySide | DiffDisplayMode::Independent => {
                let ratio = self.model.split_ratio();
                row = row
                    .child(div().flex_none().w(relative(ratio)).h_full().child(
                        self.render_pane_scrollbar(
                            DiffPane::Left,
                            theme,
                            weak.clone(),
                            focus_handle,
                        ),
                    ))
                    .child(div().flex_none().w(px(1.0)).h_full().bg(theme.border))
                    .child(div().flex_1().min_w(px(0.0)).h_full().child(
                        self.render_pane_scrollbar(DiffPane::Right, theme, weak, focus_handle),
                    ));
            }
        }
        Some(row.into_any_element())
    }

    /// 双栏 / 独立模式中间的窗格分隔条：拖拽改变比例，双击复位 50/50。
    fn render_splitter(
        &self,
        theme: &DiffTheme,
        weak: WeakEntity<Self>,
        focus_handle: FocusHandle,
    ) -> Option<AnyElement> {
        if self.model.display_mode() == DiffDisplayMode::Unified || !self.model.is_ready() {
            return None;
        }
        let width = self.model.viewport_width_px();
        if width <= 1.0 {
            return None;
        }
        let left = width * self.model.split_ratio();
        let dragging = matches!(self.drag, Some(DragState::Splitter { .. }));
        let accent = theme.accent;
        let mut handle = div()
            .id("diff-splitter")
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(SPLITTER_HANDLE_WIDTH))
            .left(px(left - SPLITTER_HANDLE_WIDTH / 2.0))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                focus_handle.focus(window, cx);
                let _ = weak.update(cx, |view, cx| view.begin_splitter_drag(event, cx));
            });
        handle = if dragging {
            handle.bg(accent.opacity(0.30))
        } else {
            handle.hover(move |style| style.bg(accent.opacity(0.28)))
        };
        Some(handle.into_any_element())
    }

    fn render_body(&mut self, theme: &DiffTheme, cx: &mut Context<Self>) -> AnyElement {
        if !self.shows_diff_body() {
            return self.render_state(theme);
        }
        match self.model.display_mode() {
            DiffDisplayMode::SideBySide => self.render_sbs_list(theme, cx),
            DiffDisplayMode::Independent => self.render_independent_lists(theme, cx),
            DiffDisplayMode::Unified => self.render_unified_list(theme, cx),
        }
    }

    fn render_state(&self, theme: &DiffTheme) -> AnyElement {
        let (title, subtitle, color) = match self.model.status() {
            DiffViewStatus::Empty => (
                "Diff Viewer".to_string(),
                "尚未加载文件差异".to_string(),
                theme.text,
            ),
            DiffViewStatus::Loading => (
                "正在计算 Diff…".to_string(),
                "请稍候".to_string(),
                theme.muted_text,
            ),
            DiffViewStatus::Error(message) => {
                ("无法显示 Diff".to_string(), message.clone(), theme.red)
            }
            DiffViewStatus::Ready => {
                if self.model.is_binary() {
                    (
                        "二进制文件".to_string(),
                        "该文件为二进制内容，不显示行级差异".to_string(),
                        theme.text,
                    )
                } else {
                    (
                        "内容相同".to_string(),
                        "两侧文件没有任何差异".to_string(),
                        theme.muted_text,
                    )
                }
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(24.0))
            .bg(theme.background)
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme.muted_text)
                    .child(subtitle),
            )
            .into_any_element()
    }

    /// 自动换行模式下的可变高度虚拟列表（每行按实际折行高度测量）。
    fn render_wrapped_list(
        &mut self,
        list_id: DiffListId,
        theme: &DiffTheme,
        cx: &mut Context<Self>,
        kind: WrapRenderKind,
    ) -> AnyElement {
        let count = self.model.row_count(list_id);
        let state = self.wrap_state(list_id).clone();
        if state.item_count() != count {
            state.reset(count);
        }
        let scroll_weak = cx.weak_entity();
        state.set_scroll_handler(move |event: &ListScrollEvent, _window, cx| {
            let _ = scroll_weak.update(cx, |this, cx| {
                this.on_wrap_scroll(list_id, event.visible_range.start, cx);
            });
        });
        let theme = *theme;
        let processor = cx.processor(
            move |this: &mut Self, row: usize, window: &mut Window, cx: &mut Context<Self>| {
                this.collect_syntax_requests(list_id, row..row + 1);
                this.flush_syntax_requests(window, cx);
                let layout = DiffLayout::from_model(&this.model);
                let env = RowRenderEnv {
                    model: &this.model,
                    theme: &theme,
                    layout: &layout,
                    hovered: this.hovered,
                    hovered_side: this.hovered_side,
                };
                let weak = cx.weak_entity();
                match kind {
                    WrapRenderKind::Shared => diff_render::render_sbs_row(&env, row, weak),
                    WrapRenderKind::Independent(side) => {
                        diff_render::render_independent_row(&env, side, row, weak)
                    }
                    WrapRenderKind::Unified => diff_render::render_unified_row(&env, row, weak),
                }
            },
        );
        div()
            .size_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .child(list(state, processor).flex_1().min_w(px(0.0)))
            .into_any_element()
    }

    fn render_sbs_list(&mut self, theme: &DiffTheme, cx: &mut Context<Self>) -> AnyElement {
        if self.model.wrap_lines() {
            return self.render_wrapped_list(DiffListId::Shared, theme, cx, WrapRenderKind::Shared);
        }
        let count = self.model.row_count(DiffListId::Shared);
        let theme = *theme;
        let processor = cx.processor(
            move |this: &mut Self,
                  range: Range<usize>,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                this.collect_syntax_requests(DiffListId::Shared, range.clone());
                this.flush_syntax_requests(window, cx);
                let layout = DiffLayout::from_model(&this.model);
                let env = RowRenderEnv {
                    model: &this.model,
                    theme: &theme,
                    layout: &layout,
                    hovered: this.hovered,
                    hovered_side: this.hovered_side,
                };
                let weak = cx.weak_entity();
                range
                    .map(|row| diff_render::render_sbs_row(&env, row, weak.clone()))
                    .collect::<Vec<_>>()
            },
        );
        let mut list = uniform_list("diff-sbs-list", count, processor)
            .track_scroll(&self.side_scroll)
            .size_full();
        list.style().overflow.x = Some(Overflow::Scroll);
        list.on_scroll(cx.listener(Self::on_shared_scroll))
            .into_any_element()
    }

    fn render_independent_lists(
        &mut self,
        theme: &DiffTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let left = self.render_independent_list(theme, DiffSide::Left, cx);
        let right = self.render_independent_list(theme, DiffSide::Right, cx);
        let ratio = self.model.split_ratio();
        div()
            .size_full()
            .flex()
            .flex_row()
            .child(
                div()
                    .flex_none()
                    .w(relative(ratio))
                    .h_full()
                    .overflow_hidden()
                    .child(left),
            )
            .child(div().flex_none().w(px(1.0)).h_full().bg(theme.border))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_hidden()
                    .child(right),
            )
            .into_any_element()
    }

    fn render_independent_list(
        &mut self,
        theme: &DiffTheme,
        side: DiffSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list_id = match side {
            DiffSide::Left => DiffListId::Left,
            DiffSide::Right => DiffListId::Right,
        };
        if self.model.wrap_lines() {
            return self.render_wrapped_list(list_id, theme, cx, WrapRenderKind::Independent(side));
        }
        let count = self.model.row_count(list_id);
        let theme = *theme;
        let processor = cx.processor(
            move |this: &mut Self,
                  range: Range<usize>,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                this.collect_syntax_requests(list_id, range.clone());
                this.flush_syntax_requests(window, cx);
                let layout = DiffLayout::from_model(&this.model);
                let env = RowRenderEnv {
                    model: &this.model,
                    theme: &theme,
                    layout: &layout,
                    hovered: this.hovered,
                    hovered_side: this.hovered_side,
                };
                let weak = cx.weak_entity();
                range
                    .map(|row| diff_render::render_independent_row(&env, side, row, weak.clone()))
                    .collect::<Vec<_>>()
            },
        );
        match side {
            DiffSide::Left => {
                let mut list = uniform_list("diff-left-list", count, processor)
                    .track_scroll(&self.left_scroll)
                    .size_full();
                list.style().overflow.x = Some(Overflow::Scroll);
                list.on_scroll(cx.listener(Self::on_left_scroll))
                    .into_any_element()
            }
            DiffSide::Right => {
                let mut list = uniform_list("diff-right-list", count, processor)
                    .track_scroll(&self.right_scroll)
                    .size_full();
                list.style().overflow.x = Some(Overflow::Scroll);
                list.on_scroll(cx.listener(Self::on_right_scroll))
                    .into_any_element()
            }
        }
    }

    fn render_unified_list(&mut self, theme: &DiffTheme, cx: &mut Context<Self>) -> AnyElement {
        if self.model.wrap_lines() {
            return self.render_wrapped_list(
                DiffListId::Unified,
                theme,
                cx,
                WrapRenderKind::Unified,
            );
        }
        let count = self.model.row_count(DiffListId::Unified);
        let theme = *theme;
        let processor = cx.processor(
            move |this: &mut Self,
                  range: Range<usize>,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                this.collect_syntax_requests(DiffListId::Unified, range.clone());
                this.flush_syntax_requests(window, cx);
                let layout = DiffLayout::from_model(&this.model);
                let env = RowRenderEnv {
                    model: &this.model,
                    theme: &theme,
                    layout: &layout,
                    hovered: this.hovered,
                    hovered_side: this.hovered_side,
                };
                let weak = cx.weak_entity();
                range
                    .map(|row| diff_render::render_unified_row(&env, row, weak.clone()))
                    .collect::<Vec<_>>()
            },
        );
        let mut list = uniform_list("diff-unified-list", count, processor)
            .track_scroll(&self.unified_scroll)
            .size_full();
        list.style().overflow.x = Some(Overflow::Scroll);
        list.on_scroll(cx.listener(Self::on_unified_scroll))
            .into_any_element()
    }

    /// 渲染行右键菜单与点击外部关闭的透明遮罩。
    #[allow(clippy::too_many_lines)]
    fn render_row_context_menu(
        &self,
        theme: &DiffTheme,
        weak: WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.context_menu?;
        let model = &self.model;
        let list = menu.list;
        let row = menu.row;
        let side = menu.side;
        let overlap = model.row_selection_overlap(list, row);
        let selected_lines = overlap.map_or(0, |(_, range)| range.line_count());
        let location = if overlap.is_some() {
            model.selection_location().unwrap_or_default()
        } else {
            model
                .row_effective_side_line(list, row, side)
                .map(|(resolved, line)| {
                    format_location(model.path_for_side(resolved), LineRange::single(line))
                })
                .unwrap_or_default()
        };
        let copy_label = if overlap.is_some() {
            format!("复制选中 {selected_lines} 行代码")
        } else {
            "复制此行代码".to_string()
        };
        let has_hunk = model.row_hunk_index(list, row).is_some();
        let has_annotation = model
            .annotation_target_for_row_on_side(list, row, side)
            .is_some();

        let mut items: Vec<AnyElement> = vec![
            context_menu_item(
                "diff-menu-copy-code",
                copy_label,
                theme,
                weak.clone(),
                move |view, cx| view.copy_row_code(list, row, side, cx),
            ),
            context_menu_item(
                "diff-menu-copy-location",
                "复制位置（path:line）",
                theme,
                weak.clone(),
                move |view, cx| view.copy_row_location(list, row, side, cx),
            ),
            context_menu_item(
                "diff-menu-copy-vscode",
                "复制 Markdown 链接（可在 VS Code 中跳转）",
                theme,
                weak.clone(),
                move |view, cx| view.copy_row_markdown_link(list, row, side, cx),
            ),
            context_menu_item(
                "diff-menu-open-vscode",
                "在 VS Code 中打开",
                theme,
                weak.clone(),
                move |view, cx| view.open_row_in_editor(list, row, side, cx),
            ),
        ];
        if has_hunk {
            items.push(context_menu_separator(theme));
            items.push(context_menu_item(
                "diff-menu-select-hunk",
                "选中整个变更块",
                theme,
                weak.clone(),
                move |view, cx| view.select_hunk_for_row(list, row, cx),
            ));
            items.push(context_menu_item(
                "diff-menu-accept-hunk",
                "接受此变更块",
                theme,
                weak.clone(),
                move |view, cx| {
                    view.apply_hunk_decision_for_row(list, row, HunkDecision::Accepted, cx);
                },
            ));
            items.push(context_menu_item(
                "diff-menu-reject-hunk",
                "拒绝此变更块",
                theme,
                weak.clone(),
                move |view, cx| {
                    view.apply_hunk_decision_for_row(list, row, HunkDecision::Rejected, cx);
                },
            ));
        }
        if has_annotation {
            items.push(context_menu_separator(theme));
            items.push(context_menu_item(
                "diff-menu-add-annotation",
                "添加批注…",
                theme,
                weak,
                move |view, cx| view.emit_add_annotation(list, row, side, cx),
            ));
        }

        let menu_width = 300.0_f32;
        let slots = 4 + if has_hunk { 4 } else { 0 } + if has_annotation { 2 } else { 0 };
        let menu_height = 48.0 + slots as f32 * 26.0;
        let max_x = (self.measured_width - menu_width - 4.0).max(4.0);
        let max_y = (self.measured_height - menu_height - 4.0).max(4.0);
        let x = menu.x.clamp(4.0, max_x);
        let y = menu.y.clamp(4.0, max_y);
        let subtitle = if overlap.is_some() {
            format!("已选 {selected_lines} 行 · 右键菜单")
        } else {
            "当前行".to_string()
        };
        let mut panel = div()
            .id("diff-row-context-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(menu_width))
            .flex()
            .flex_col()
            .bg(theme.title_bar)
            .border_1()
            .border_color(theme.border)
            .rounded(px(6.0))
            .py(px(4.0))
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(location),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.muted_text)
                            .child(subtitle),
                    ),
            );
        for item in items {
            panel = panel.child(item);
        }
        let backdrop = div()
            .id("diff-row-context-menu-backdrop")
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                cx.stop_propagation();
                this.close_context_menu(cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.close_context_menu(cx);
                }),
            );
        Some(
            div()
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .child(backdrop)
                .child(panel)
                .into_any_element(),
        )
    }
}

/// 行右键菜单中的一行操作项。
fn context_menu_item<F>(
    id: &'static str,
    label: impl Into<SharedString>,
    theme: &DiffTheme,
    weak: WeakEntity<DiffView>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut DiffView, &mut Context<DiffView>) + 'static,
{
    let hover = theme.button_hover_bg;
    div()
        .id(id)
        .w_full()
        .h(px(26.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(theme.text)
        .hover(move |style| style.bg(hover))
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            cx.stop_propagation();
        })
        .on_click(move |_: &ClickEvent, _window, cx| {
            cx.stop_propagation();
            let _ = weak.update(cx, |view, cx| handler(view, cx));
        })
        .child(label.into())
        .into_any_element()
}

/// 行右键菜单分隔线。
fn context_menu_separator(theme: &DiffTheme) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .my(px(4.0))
        .bg(theme.border)
        .into_any_element()
}

/// 自动换行列表的行渲染种类。
#[derive(Clone, Copy)]
enum WrapRenderKind {
    Shared,
    Independent(DiffSide),
    Unified,
}

fn header_sep(theme: &DiffTheme) -> AnyElement {
    div()
        .flex_none()
        .w(px(1.0))
        .h(px(18.0))
        .bg(theme.border)
        .into_any_element()
}

fn inline_mode_label(mode: InlineMode) -> &'static str {
    match mode {
        InlineMode::Word => "Word",
        InlineMode::Char => "Char",
        InlineMode::Grapheme => "Grapheme",
        InlineMode::Off => "Off",
    }
}

/// 拖动期间注册窗口级鼠标监听：指针离开滑块 / 分隔条或窗口后仍继续拖动，松开结束。
///
/// 仅在 `drag.is_some()` 时渲染；每帧渲染时由 `Window::on_mouse_event` 重新注册监听。
struct DiffDragTracker {
    weak: WeakEntity<DiffView>,
}

impl Element for DiffDragTracker {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (window.request_layout(Style::default(), None, cx), ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let weak = self.weak.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
            if phase.bubble() {
                let _ = weak.update(cx, |view, cx| view.on_drag_mouse_move(event, cx));
            }
        });
        let weak = self.weak.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
            if phase.bubble() {
                let _ = weak.update(cx, |view, cx| view.end_drag(cx));
            }
        });
    }
}

impl Focusable for DiffView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DiffViewEvent> for DiffView {}

impl EventEmitter<SyntaxRangeRequested> for DiffView {}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_pending_scrolls();
        self.reset_horizontal_offsets();
        let theme = DiffTheme::from_theme(cx.theme());
        let weak = cx.weak_entity();
        let focus_handle = self.focus_handle.clone();
        let body_bounds_cell = self.body_bounds.clone();
        let measure_weak = weak.clone();
        let measure = canvas(
            move |bounds: Bounds<Pixels>, _window: &mut Window, cx: &mut App| {
                body_bounds_cell.set(bounds);
                let width = bounds.size.width.as_f32();
                let height = bounds.size.height.as_f32();
                let _ = measure_weak.update(cx, |view, cx| view.on_body_bounds(width, height, cx));
            },
            |_bounds, (), _window, _cx| {},
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();
        let header = self.render_header(&theme, cx);
        let body = self.render_body(&theme, cx);
        let splitter = self.render_splitter(&theme, weak.clone(), focus_handle.clone());
        let drag_tracker = self
            .drag
            .is_some()
            .then(|| DiffDragTracker { weak: weak.clone() });
        let scrollbar_row =
            self.render_horizontal_scrollbar_row(&theme, weak.clone(), &focus_handle);
        let mut list_area = div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .w_full()
            .overflow_hidden()
            .child(body);
        if let Some(splitter) = splitter {
            list_area = list_area.child(splitter);
        }
        if let Some(tracker) = drag_tracker {
            list_area = list_area.child(tracker);
        }
        let mut body_area = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .w_full()
            .overflow_hidden()
            .child(measure)
            .child(list_area);
        if let Some(row) = scrollbar_row {
            body_area = body_area.child(row);
        }
        if let Some(menu) = self.render_row_context_menu(&theme, weak.clone(), cx) {
            body_area = body_area.child(menu);
        }
        div()
            .id("diff-view-root")
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_next_hunk))
            .on_action(cx.listener(Self::on_previous_hunk))
            .on_action(cx.listener(Self::on_toggle_unified))
            .on_action(cx.listener(Self::on_toggle_sync_mode))
            .on_action(cx.listener(Self::on_toggle_whitespace))
            .on_action(cx.listener(Self::on_cycle_inline))
            .on_action(cx.listener(Self::on_toggle_ignore_ws))
            .on_action(cx.listener(Self::on_undo_decision))
            .on_action(cx.listener(Self::on_redo_decision))
            .on_action(cx.listener(Self::on_copy_selection))
            .on_action(cx.listener(Self::on_copy_location))
            .on_action(cx.listener(Self::on_select_all_lines))
            .on_action(cx.listener(Self::on_clear_selection))
            .on_action(cx.listener(Self::on_scroll_left))
            .on_action(cx.listener(Self::on_scroll_right))
            .on_action(cx.listener(Self::on_scroll_up))
            .on_action(cx.listener(Self::on_scroll_down))
            .on_action(cx.listener(Self::on_cursor_up))
            .on_action(cx.listener(Self::on_cursor_down))
            .on_action(cx.listener(Self::on_extend_up))
            .on_action(cx.listener(Self::on_extend_down))
            .child(header)
            .child(body_area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_mode_labels_cover_all_modes() {
        assert_eq!(inline_mode_label(InlineMode::Word), "Word");
        assert_eq!(inline_mode_label(InlineMode::Char), "Char");
        assert_eq!(inline_mode_label(InlineMode::Grapheme), "Grapheme");
        assert_eq!(inline_mode_label(InlineMode::Off), "Off");
    }
}
