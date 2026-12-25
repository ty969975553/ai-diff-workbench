//! Diff Viewer 的行渲染辅助（GPUI 元素构建）。
//!
//! 与 [`crate::diff_view::DiffView`] 分离，保持每个渲染函数短小；本模块只读取
//! [`DiffViewModel`] 的数据与几何常量，所有状态修改都通过 `WeakEntity<DiffView>`
//! 转发回视图。

use std::ops::Range;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Font, FontFallbacks, FontStyle, FontWeight,
    HighlightStyle, Hsla, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, WeakEntity, Window, div, font, px, relative, rgb,
};
use gpui_kit::component::{Theme, h_flex};
use rw_diff_engine::{InlineChange, SyntaxColor, SyntaxSpan};

use crate::decisions::HunkDecision;
use crate::diff_model::{DiffDisplayMode, DiffListId, DiffSide, DiffViewModel, LineSelection};
use crate::diff_view::DiffView;
use crate::model::row_height_px;
use crate::whitespace::WhitespaceDisplay;

/// 行号栏宽度（逻辑像素），可容纳 5 位行号与决策 / 批注标记。
const GUTTER_WIDTH_PX: f32 = 64.0;
/// Unified 模式增删标记列宽度（逻辑像素）。
const UNIFIED_MARKER_WIDTH_PX: f32 = 18.0;
/// 代码区左内边距（逻辑像素）。
const CODE_PAD_LEFT_PX: f32 = 10.0;

/// 从 GPUI Kit 主题派生出的 Diff 调色板（`Copy`，便于在行渲染闭包中捕获）。
#[derive(Clone, Copy)]
pub(crate) struct DiffTheme {
    pub background: Hsla,
    pub title_bar: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted_text: Hsla,
    pub gutter_text: Hsla,
    pub accent: Hsla,
    pub red: Hsla,
    pub green: Hsla,
    pub selection_bg: Hsla,
    pub selection_gutter: Hsla,
    pub added_bg: Hsla,
    pub deleted_bg: Hsla,
    pub modified_bg: Hsla,
    pub gutter_added_bg: Hsla,
    pub gutter_deleted_bg: Hsla,
    pub gutter_modified_bg: Hsla,
    pub added_inline_bg: Hsla,
    pub deleted_inline_bg: Hsla,
    pub modified_inline_bg: Hsla,
    pub filler_bg: Hsla,
    pub find_bg: Hsla,
    pub find_current_bg: Hsla,
    pub find_current_fg: Hsla,
    pub button_bg: Hsla,
    pub button_hover_bg: Hsla,
    pub button_active_bg: Hsla,
    pub button_active_fg: Hsla,
    pub annotation_marker: Hsla,
    pub accepted: Hsla,
    pub rejected: Hsla,
    pub glyph_text: Hsla,
}

impl DiffTheme {
    /// 由当前 GPUI Kit 主题构造调色板。
    pub(crate) fn from_theme(theme: &Theme) -> Self {
        DiffTheme {
            background: theme.background,
            title_bar: theme.title_bar,
            border: theme.border,
            text: theme.foreground,
            muted_text: theme.muted_foreground,
            gutter_text: theme.muted_foreground,
            accent: theme.blue,
            red: theme.red,
            green: theme.green,
            selection_bg: theme.blue.opacity(0.20),
            selection_gutter: theme.blue.opacity(0.32),
            added_bg: theme.green.opacity(0.15),
            deleted_bg: theme.red.opacity(0.15),
            modified_bg: theme.yellow.opacity(0.13),
            gutter_added_bg: theme.green.opacity(0.24),
            gutter_deleted_bg: theme.red.opacity(0.24),
            gutter_modified_bg: theme.yellow.opacity(0.20),
            added_inline_bg: theme.green.opacity(0.36),
            deleted_inline_bg: theme.red.opacity(0.36),
            modified_inline_bg: theme.yellow.opacity(0.30),
            filler_bg: theme.secondary.opacity(0.55),
            find_bg: theme.warning.opacity(0.35),
            find_current_bg: theme.warning,
            find_current_fg: theme.background,
            button_bg: theme.secondary.opacity(0.80),
            button_hover_bg: theme.list_hover,
            button_active_bg: theme.blue,
            button_active_fg: theme.primary_foreground,
            annotation_marker: theme.blue,
            accepted: theme.green,
            rejected: theme.red,
            glyph_text: theme.muted_foreground.opacity(0.70),
        }
    }

    fn cell_bg(&self, kind: rw_diff_engine::DiffRowKind, rejected: bool) -> Hsla {
        use rw_diff_engine::DiffRowKind;
        let color = match kind {
            DiffRowKind::Equal => self.background,
            DiffRowKind::Modified => self.modified_bg,
            DiffRowKind::Deleted => self.deleted_bg,
            DiffRowKind::Added => self.added_bg,
        };
        if rejected { dim(color, 0.45) } else { color }
    }

    fn gutter_bg(&self, kind: rw_diff_engine::DiffRowKind, rejected: bool) -> Hsla {
        use rw_diff_engine::DiffRowKind;
        let color = match kind {
            DiffRowKind::Equal => self.background,
            DiffRowKind::Modified => self.gutter_modified_bg,
            DiffRowKind::Deleted => self.gutter_deleted_bg,
            DiffRowKind::Added => self.gutter_added_bg,
        };
        if rejected { dim(color, 0.45) } else { color }
    }

    fn inline_bg(&self, kind: rw_diff_engine::DiffRowKind) -> Hsla {
        use rw_diff_engine::DiffRowKind;
        match kind {
            DiffRowKind::Equal => self.modified_inline_bg,
            DiffRowKind::Modified => self.modified_inline_bg,
            DiffRowKind::Deleted => self.deleted_inline_bg,
            DiffRowKind::Added => self.added_inline_bg,
        }
    }
}

fn dim(color: Hsla, factor: f32) -> Hsla {
    Hsla {
        a: color.a * factor,
        ..color
    }
}

/// 行渲染需要的几何参数（每帧由视图模型推导一次）。
#[derive(Clone, Copy)]
pub(crate) struct DiffLayout {
    pub row_height: f32,
    /// 是否自动换行超长行（启用时取消固定行高与水平偏移，文本在代码区内折行）。
    pub wrap: bool,
    pub font_size: f32,
    pub gutter_font_size: f32,
    pub gutter_width: f32,
    pub unified_marker_width: f32,
    pub code_pad_left: f32,
    /// 左栏 / 右栏 / 统一视图各自的水平偏移（像素），行渲染按所属窗格取值。
    pub left_h_offset_px: f32,
    /// 右侧窗格的水平偏移（像素）。
    pub right_h_offset_px: f32,
    /// Unified 窗格的水平偏移（像素）。
    pub unified_h_offset_px: f32,
    /// 双栏 / 独立模式左栏占行宽的比例（与分隔条拖动同步）。
    pub split_ratio: f32,
}

impl DiffLayout {
    /// 由当前视图模型构造布局参数。
    pub(crate) fn from_model(model: &DiffViewModel) -> Self {
        let font_size = model.font_size();
        DiffLayout {
            row_height: row_height_px(font_size),
            wrap: model.wrap_lines(),
            font_size,
            gutter_font_size: (font_size * 0.9).max(8.0),
            gutter_width: GUTTER_WIDTH_PX,
            unified_marker_width: UNIFIED_MARKER_WIDTH_PX,
            code_pad_left: CODE_PAD_LEFT_PX,
            left_h_offset_px: model.h_offset_px(crate::diff_model::DiffPane::Left),
            right_h_offset_px: model.h_offset_px(crate::diff_model::DiffPane::Right),
            unified_h_offset_px: model.h_offset_px(crate::diff_model::DiffPane::Unified),
            split_ratio: model.split_ratio(),
        }
    }
}

/// 单行渲染的共享环境（模型、主题、布局与当前悬停行）。
pub(crate) struct RowRenderEnv<'a> {
    pub model: &'a DiffViewModel,
    pub theme: &'a DiffTheme,
    pub layout: &'a DiffLayout,
    pub hovered: Option<(DiffListId, usize)>,
    /// 双栏 / 独立模式当前悬停在左 / 右哪一半行（悬停操作条按该侧复制 / 批注）。
    pub hovered_side: Option<DiffSide>,
}

/// 构造等宽字体：首选给定字体族（默认 Cascadia Mono），回退 Consolas 与微软雅黑 UI（CJK / emoji 由系统回退）。
pub(crate) fn mono_font(family: &str) -> Font {
    let mut mono = font(family);
    let mut fallbacks = vec!["Consolas".to_string(), "Microsoft YaHei UI".to_string()];
    fallbacks.retain(|name| name != family);
    mono.fallbacks = Some(FontFallbacks::from_fonts(fallbacks));
    mono
}

// ---- 行级渲染入口 ---------------------------------------------------------

/// 渲染双栏同步模式的一行：左半边 | 分隔线 | 右半边 + 悬停操作条。
pub(crate) fn render_sbs_row(
    env: &RowRenderEnv<'_>,
    row: usize,
    weak: WeakEntity<DiffView>,
) -> AnyElement {
    let theme = env.theme;
    let layout = env.layout;
    let Some(diff_row) = env.model.sbs_row(row) else {
        return render_empty_row(layout, theme);
    };
    let decision = env.model.row_decision(DiffListId::Shared, row);
    let rejected = decision == HunkDecision::Rejected;
    let hunk_start = env.model.row_is_hunk_start(DiffListId::Shared, row);

    let left_spec = HalfSpec {
        list: DiffListId::Shared,
        row,
        side: DiffSide::Left,
        pane_fraction: Some(layout.split_ratio),
        line_index: diff_row.left,
        kind: diff_row.kind,
        highlights: &diff_row.left_highlights,
        decision,
        rejected,
        hunk_start,
        selected: side_selected(env.model, DiffSide::Left, diff_row.left),
    };
    let right_spec = HalfSpec {
        list: DiffListId::Shared,
        row,
        side: DiffSide::Right,
        pane_fraction: None,
        line_index: diff_row.right,
        kind: diff_row.kind,
        highlights: &diff_row.right_highlights,
        decision,
        rejected,
        hunk_start,
        selected: side_selected(env.model, DiffSide::Right, diff_row.right),
    };
    let left = render_sbs_half(env, &left_spec, weak.clone());
    let right = render_sbs_half(env, &right_spec, weak.clone());

    let hover_weak = weak.clone();
    let mut row_el = div()
        .id(("sbs-row", row))
        .relative()
        .w_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .bg(theme.background);
    row_el = if layout.wrap {
        row_el.min_h(px(layout.row_height)).items_stretch()
    } else {
        row_el.h(px(layout.row_height)).items_center()
    };
    let mut row_el = row_el
        .on_hover(move |hovered: &bool, _window: &mut Window, cx: &mut App| {
            let hovered = *hovered;
            let _ = hover_weak.update(cx, |view, cx| {
                view.set_hovered(DiffListId::Shared, row, hovered, cx);
            });
        })
        .child(left)
        .child(div().flex_none().w(px(1.0)).h_full().bg(theme.border))
        .child(right);
    if env.hovered == Some((DiffListId::Shared, row)) {
        row_el = row_el.child(render_hover_bar(
            env,
            DiffListId::Shared,
            row,
            env.hovered_side,
            weak,
        ));
    }
    row_el.into_any_element()
}

/// 渲染独立滚动模式的一行（仅该侧整文件，无填充行）。
pub(crate) fn render_independent_row(
    env: &RowRenderEnv<'_>,
    side: DiffSide,
    row: usize,
    weak: WeakEntity<DiffView>,
) -> AnyElement {
    let list = match side {
        DiffSide::Left => DiffListId::Left,
        DiffSide::Right => DiffListId::Right,
    };
    let Some(info) = env.model.side_line_info(side, row).cloned() else {
        return render_empty_row(env.layout, env.theme);
    };
    let decision = env.model.row_decision(list, row);
    let rejected = decision == HunkDecision::Rejected;
    let hunk_start = env.model.row_is_hunk_start(list, row);
    let selected = side_selected(env.model, side, Some(row));
    let spec = HalfSpec {
        list,
        row,
        side,
        pane_fraction: None,
        line_index: Some(row),
        kind: info.kind,
        highlights: &info.highlights,
        decision,
        rejected,
        hunk_start,
        selected,
    };
    let (gutter, code, bg) = side_parts(env, &spec);

    let base = match side {
        DiffSide::Left => "ind-left-row",
        DiffSide::Right => "ind-right-row",
    };
    let hover_weak = weak.clone();
    let down_weak = weak.clone();
    let move_weak = weak.clone();
    let right_weak = weak.clone();
    let mut row_el = div()
        .id((base, row))
        .relative()
        .w_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .bg(bg);
    row_el = if env.layout.wrap {
        row_el.min_h(px(env.layout.row_height)).items_stretch()
    } else {
        row_el.h(px(env.layout.row_height)).items_center()
    };
    let mut row_el = row_el
        .on_hover(move |hovered: &bool, _window: &mut Window, cx: &mut App| {
            let hovered = *hovered;
            let _ = hover_weak.update(cx, |view, cx| view.set_hovered(list, row, hovered, cx));
        })
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let shift = event.modifiers.shift;
                let _ = down_weak.update(cx, |view, cx| {
                    view.handle_row_mouse_down(list, row, Some(side), shift, window, cx);
                });
            },
        )
        .on_mouse_down(
            MouseButton::Right,
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let _ = right_weak.update(cx, |view, cx| {
                    view.open_row_context_menu(list, row, Some(side), event, window, cx);
                });
            },
        )
        .on_mouse_move(
            move |event: &MouseMoveEvent, _window: &mut Window, cx: &mut App| {
                let _ = move_weak.update(cx, |view, cx| {
                    view.handle_row_mouse_move(list, row, Some(side), event, cx);
                });
            },
        )
        .child(gutter)
        .child(code);
    if env.hovered == Some((list, row)) {
        row_el = row_el.child(render_hover_bar(env, list, row, Some(side), weak));
    }
    row_el.into_any_element()
}

/// 渲染 Unified 模式的一行：旧行号 | 新行号 | 增删标记 | 代码 + 悬停操作条。
#[allow(clippy::too_many_lines)]
pub(crate) fn render_unified_row(
    env: &RowRenderEnv<'_>,
    row: usize,
    weak: WeakEntity<DiffView>,
) -> AnyElement {
    let theme = env.theme;
    let layout = env.layout;
    let model = env.model;
    let Some(unified) = model.unified_row(row) else {
        return render_empty_row(layout, theme);
    };
    let Some(diff_line) = model.unified_line(row) else {
        return render_empty_row(layout, theme);
    };
    let Some(descriptor) = unified_row_descriptor(unified, theme) else {
        return render_empty_row(layout, theme);
    };
    let decision = model.row_decision(DiffListId::Unified, row);
    let rejected = decision == HunkDecision::Rejected;
    let hunk_start = model.row_is_hunk_start(DiffListId::Unified, row);
    let selected = model.selection().is_some_and(|selection: LineSelection| {
        model
            .row_side_line(DiffListId::Unified, row, selection.side)
            .is_some_and(|line| selection.range().contains(line))
    });
    let bg = if selected {
        theme.selection_bg
    } else {
        theme.cell_bg(descriptor.kind, rejected)
    };
    let gutter_bg = if selected {
        theme.selection_gutter
    } else {
        theme.gutter_bg(descriptor.kind, rejected)
    };
    let (old_gutter, new_gutter) = render_unified_gutters(
        model,
        theme,
        layout,
        unified,
        UnifiedGutterState {
            hunk_start,
            decision,
            rejected,
            selected,
            gutter_bg,
        },
    );
    let marker_cell = unified_marker_cell(layout, &descriptor, bg, model.font_family());
    let code = render_code_cell(
        model,
        theme,
        layout,
        &CodeCellSpec {
            side: descriptor.side,
            doc_line: descriptor.doc_line,
            kind: descriptor.kind,
            highlights: &diff_line.highlights,
            rejected,
        },
    );

    let hover_weak = weak.clone();
    let down_weak = weak.clone();
    let move_weak = weak.clone();
    let right_weak = weak.clone();
    let row_side = descriptor.side;
    let mut row_el = div()
        .id(("unified-row", row))
        .relative()
        .w_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .bg(bg);
    row_el = if layout.wrap {
        row_el.min_h(px(layout.row_height)).items_stretch()
    } else {
        row_el.h(px(layout.row_height)).items_center()
    };
    let mut row_el = row_el
        .on_hover(move |hovered: &bool, _window: &mut Window, cx: &mut App| {
            let hovered = *hovered;
            let _ = hover_weak.update(cx, |view, cx| {
                view.set_hovered(DiffListId::Unified, row, hovered, cx);
            });
        })
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let shift = event.modifiers.shift;
                let _ = down_weak.update(cx, |view, cx| {
                    view.handle_row_mouse_down(DiffListId::Unified, row, None, shift, window, cx);
                });
            },
        )
        .on_mouse_down(
            MouseButton::Right,
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let _ = right_weak.update(cx, |view, cx| {
                    view.open_row_context_menu(
                        DiffListId::Unified,
                        row,
                        Some(row_side),
                        event,
                        window,
                        cx,
                    );
                });
            },
        )
        .on_mouse_move(
            move |event: &MouseMoveEvent, _window: &mut Window, cx: &mut App| {
                let _ = move_weak.update(cx, |view, cx| {
                    view.handle_row_mouse_move(DiffListId::Unified, row, None, event, cx);
                });
            },
        )
        .child(old_gutter)
        .child(new_gutter)
        .child(marker_cell)
        .child(code);
    if env.hovered == Some((DiffListId::Unified, row)) {
        row_el = row_el.child(render_hover_bar(
            env,
            DiffListId::Unified,
            row,
            Some(row_side),
            weak,
        ));
    }
    row_el.into_any_element()
}

struct UnifiedRowDescriptor {
    side: DiffSide,
    doc_line: usize,
    kind: rw_diff_engine::DiffRowKind,
    marker: &'static str,
    marker_color: Hsla,
}

fn unified_row_descriptor(
    unified: &rw_diff_engine::UnifiedRow,
    theme: &DiffTheme,
) -> Option<UnifiedRowDescriptor> {
    use rw_diff_engine::{DiffLineKind, DiffRowKind};
    let (side, line, kind, marker, marker_color) = match unified.kind {
        DiffLineKind::Context => (
            DiffSide::Right,
            unified.new_line,
            DiffRowKind::Equal,
            "",
            theme.muted_text,
        ),
        DiffLineKind::Deleted => (
            DiffSide::Left,
            unified.old_line,
            DiffRowKind::Deleted,
            "-",
            theme.red,
        ),
        DiffLineKind::Added => (
            DiffSide::Right,
            unified.new_line,
            DiffRowKind::Added,
            "+",
            theme.green,
        ),
    };
    let doc_line = line.and_then(|l| usize::try_from(l.saturating_sub(1)).ok())?;
    Some(UnifiedRowDescriptor {
        side,
        doc_line,
        kind,
        marker,
        marker_color,
    })
}

struct UnifiedGutterState {
    hunk_start: bool,
    decision: HunkDecision,
    rejected: bool,
    selected: bool,
    gutter_bg: Hsla,
}

fn render_unified_gutters(
    model: &DiffViewModel,
    theme: &DiffTheme,
    layout: &DiffLayout,
    unified: &rw_diff_engine::UnifiedRow,
    state: UnifiedGutterState,
) -> (AnyElement, AnyElement) {
    let current_hunk = Some(unified.hunk_index) == model.current_hunk();
    let old_count = unified
        .old_line
        .map(|line| model.marker_count(DiffSide::Left, line))
        .unwrap_or(0);
    let new_count = unified
        .new_line
        .map(|line| model.marker_count(DiffSide::Right, line))
        .unwrap_or(0);
    let old_gutter = render_gutter(
        theme,
        layout,
        model.font_family(),
        &GutterSpec {
            line_no: unified.old_line,
            bg: state.gutter_bg,
            selected: state.selected,
            hunk_start: state.hunk_start && unified.old_line.is_some(),
            decision: state.decision,
            annotation_count: old_count,
            rejected: state.rejected,
            current_hunk,
        },
    );
    let new_gutter = render_gutter(
        theme,
        layout,
        model.font_family(),
        &GutterSpec {
            line_no: unified.new_line,
            bg: state.gutter_bg,
            selected: state.selected,
            hunk_start: state.hunk_start && unified.old_line.is_none(),
            decision: state.decision,
            annotation_count: new_count,
            rejected: state.rejected,
            current_hunk,
        },
    );
    (old_gutter, new_gutter)
}

fn unified_marker_cell(
    layout: &DiffLayout,
    descriptor: &UnifiedRowDescriptor,
    bg: Hsla,
    font_family: &str,
) -> AnyElement {
    let mut cell = div()
        .flex_none()
        .w(px(layout.unified_marker_width))
        .h_full()
        .flex()
        .justify_center();
    cell = if layout.wrap {
        cell.items_start()
    } else {
        cell.items_center()
    };
    cell.font(mono_font(font_family))
        .text_size(px(layout.font_size))
        .line_height(px(layout.row_height))
        .text_color(descriptor.marker_color)
        .bg(bg)
        .child(descriptor.marker)
        .into_any_element()
}

// ---- 侧半行与代码单元格 ---------------------------------------------------

struct HalfSpec<'a> {
    list: DiffListId,
    row: usize,
    side: DiffSide,
    /// 双栏模式下左栏的宽度占行宽比例；`None` 表示按 flex 填满剩余空间。
    pane_fraction: Option<f32>,
    line_index: Option<usize>,
    kind: rw_diff_engine::DiffRowKind,
    highlights: &'a [InlineChange],
    decision: HunkDecision,
    rejected: bool,
    hunk_start: bool,
    selected: bool,
}

struct GutterSpec {
    line_no: Option<u32>,
    bg: Hsla,
    selected: bool,
    hunk_start: bool,
    decision: HunkDecision,
    annotation_count: usize,
    rejected: bool,
    current_hunk: bool,
}

struct CodeCellSpec<'a> {
    side: DiffSide,
    doc_line: usize,
    kind: rw_diff_engine::DiffRowKind,
    highlights: &'a [InlineChange],
    rejected: bool,
}

fn render_empty_row(layout: &DiffLayout, theme: &DiffTheme) -> AnyElement {
    div()
        .w_full()
        .h(px(layout.row_height))
        .bg(theme.background)
        .into_any_element()
}

fn side_selected(model: &DiffViewModel, side: DiffSide, line_index: Option<usize>) -> bool {
    let (Some(selection), Some(line_index)) = (model.selection(), line_index) else {
        return false;
    };
    if selection.side != side {
        return false;
    }
    u32::try_from(line_index.saturating_add(1))
        .ok()
        .is_some_and(|line| selection.range().contains(line))
}

fn side_parts(env: &RowRenderEnv<'_>, spec: &HalfSpec<'_>) -> (AnyElement, AnyElement, Hsla) {
    let theme = env.theme;
    let layout = env.layout;
    let model = env.model;
    let filler = spec.line_index.is_none();
    let bg = if filler {
        theme.filler_bg
    } else if spec.selected {
        theme.selection_bg
    } else {
        theme.cell_bg(spec.kind, spec.rejected)
    };
    let gutter_bg = if filler {
        theme.filler_bg
    } else if spec.selected {
        theme.selection_gutter
    } else {
        theme.gutter_bg(spec.kind, spec.rejected)
    };
    let line_no = spec
        .line_index
        .and_then(|index| u32::try_from(index.saturating_add(1)).ok());
    let annotation_count = line_no
        .map(|line| model.marker_count(spec.side, line))
        .unwrap_or(0);
    let current_hunk = model
        .row_hunk_index(spec.list, spec.row)
        .is_some_and(|hunk| Some(hunk) == model.current_hunk());
    let gutter = render_gutter(
        theme,
        layout,
        model.font_family(),
        &GutterSpec {
            line_no,
            bg: gutter_bg,
            selected: spec.selected,
            hunk_start: spec.hunk_start,
            decision: spec.decision,
            annotation_count,
            rejected: spec.rejected,
            current_hunk,
        },
    );
    let code = match spec.line_index {
        Some(doc_line) => render_code_cell(
            model,
            theme,
            layout,
            &CodeCellSpec {
                side: spec.side,
                doc_line,
                kind: spec.kind,
                highlights: spec.highlights,
                rejected: spec.rejected,
            },
        ),
        None => div()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(theme.filler_bg)
            .into_any_element(),
    };
    (gutter, code, bg)
}

fn render_sbs_half(
    env: &RowRenderEnv<'_>,
    spec: &HalfSpec<'_>,
    weak: WeakEntity<DiffView>,
) -> AnyElement {
    let (gutter, code, bg) = side_parts(env, spec);
    let base = match spec.side {
        DiffSide::Left => "sbs-half-left",
        DiffSide::Right => "sbs-half-right",
    };
    let list = spec.list;
    let row = spec.row;
    let side = spec.side;
    let hover_side_weak = weak.clone();
    let down_weak = weak.clone();
    let move_weak = weak.clone();
    let right_weak = weak;
    let mut half = div()
        .id((base, row))
        .flex_none()
        .h_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .bg(bg);
    half = if let Some(fraction) = spec.pane_fraction {
        half.w(relative(fraction))
    } else {
        half.flex_1().min_w(px(0.0))
    };
    half = if env.layout.wrap {
        half.items_start()
    } else {
        half.items_center()
    };
    half.on_hover(move |hovered: &bool, _window: &mut Window, cx: &mut App| {
        if *hovered {
            let _ = hover_side_weak.update(cx, |view, cx| view.set_hovered_side(side, cx));
        }
    })
    .on_mouse_down(
        MouseButton::Left,
        move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            let shift = event.modifiers.shift;
            let _ = down_weak.update(cx, |view, cx| {
                view.handle_row_mouse_down(list, row, Some(side), shift, window, cx);
            });
        },
    )
    .on_mouse_down(
        MouseButton::Right,
        move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            let _ = right_weak.update(cx, |view, cx| {
                view.open_row_context_menu(list, row, Some(side), event, window, cx);
            });
        },
    )
    .on_mouse_move(
        move |event: &MouseMoveEvent, _window: &mut Window, cx: &mut App| {
            let _ = move_weak.update(cx, |view, cx| {
                view.handle_row_mouse_move(list, row, Some(side), event, cx);
            });
        },
    )
    .child(gutter)
    .child(code)
    .into_any_element()
}

fn render_gutter(
    theme: &DiffTheme,
    layout: &DiffLayout,
    font_family: &str,
    spec: &GutterSpec,
) -> AnyElement {
    let mark = if spec.hunk_start {
        match spec.decision {
            HunkDecision::Accepted => Some(("✓", theme.accepted)),
            HunkDecision::Rejected => Some(("✕", theme.rejected)),
            HunkDecision::Undecided => None,
        }
    } else {
        None
    };
    let annotation = if mark.is_none() && spec.annotation_count > 0 {
        Some(("●", theme.annotation_marker))
    } else {
        None
    };
    let indicator = mark.or(annotation);
    let text_color = if spec.selected {
        theme.text
    } else if spec.rejected {
        theme.gutter_text.opacity(0.6)
    } else {
        theme.gutter_text
    };
    let mut gutter = div()
        .flex_none()
        .relative()
        .w(px(layout.gutter_width))
        .h_full()
        .flex()
        .justify_end()
        .pr(px(6.0))
        .bg(spec.bg)
        .border_r_1()
        .border_color(theme.border);
    gutter = if layout.wrap {
        gutter.items_start()
    } else {
        gutter.items_center()
    };
    let mut gutter = gutter
        .font(mono_font(font_family))
        .text_size(px(layout.gutter_font_size))
        .line_height(px(layout.row_height))
        .text_color(text_color);
    if spec.current_hunk {
        gutter = gutter.child(
            div()
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w(px(2.0))
                .h_full()
                .bg(theme.accent),
        );
    }
    if let Some((glyph, color)) = indicator {
        gutter = gutter.child(
            div()
                .absolute()
                .left(px(4.0))
                .top(px(0.0))
                .h_full()
                .flex()
                .items_center()
                .text_size(px(10.0))
                .text_color(color)
                .child(glyph),
        );
    }
    if let Some(line_no) = spec.line_no {
        gutter = gutter.child(format!("{line_no}"));
    }
    gutter.into_any_element()
}

fn render_code_cell(
    model: &DiffViewModel,
    theme: &DiffTheme,
    layout: &DiffLayout,
    spec: &CodeCellSpec<'_>,
) -> AnyElement {
    let source = model.line_text(spec.side, spec.doc_line).unwrap_or("");
    let syntax = model.syntax_spans(spec.side, spec.doc_line);
    let doc_line_u32 = u32::try_from(spec.doc_line).unwrap_or(u32::MAX);
    let raw_find = model.find_spans_on_line(spec.side, doc_line_u32);
    let current = model.find_current();
    let find: Vec<(usize, usize, bool)> = raw_find
        .iter()
        .map(|&(start, end)| {
            let is_current = current.is_some_and(|hit| {
                hit.side == spec.side
                    && hit.line == doc_line_u32
                    && hit.start_byte == start
                    && hit.end_byte == end
            });
            (start, end, is_current)
        })
        .collect();
    let default_color = if spec.rejected {
        theme.text.opacity(0.55)
    } else {
        theme.text
    };
    let (display_text, highlights) = build_line_highlights(&HighlightInput {
        source,
        syntax,
        inline: spec.highlights,
        find: &find,
        show_whitespace: model.show_whitespace(),
        rejected: spec.rejected,
        default_color,
        glyph_color: theme.glyph_text,
        inline_bg: theme.inline_bg(spec.kind),
        find_bg: theme.find_bg,
        find_current_bg: theme.find_current_bg,
        find_current_fg: theme.find_current_fg,
    });
    let mut inner = div()
        .font(mono_font(model.font_family()))
        .text_size(px(layout.font_size))
        .line_height(px(layout.row_height))
        .text_color(default_color);
    inner = if layout.wrap {
        inner.flex_1().min_w(px(0.0)).whitespace_normal()
    } else {
        let h_offset = match model.display_mode() {
            DiffDisplayMode::Unified => layout.unified_h_offset_px,
            DiffDisplayMode::SideBySide | DiffDisplayMode::Independent => match spec.side {
                DiffSide::Left => layout.left_h_offset_px,
                DiffSide::Right => layout.right_h_offset_px,
            },
        };
        inner
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .ml(px(-h_offset))
            .whitespace_nowrap()
    };
    if !display_text.is_empty() {
        let shared = SharedString::from(display_text);
        let styled = if highlights.is_empty() {
            StyledText::new(shared)
        } else {
            StyledText::new(shared).with_highlights(highlights)
        };
        inner = inner.child(styled);
    }
    let mut code = div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .overflow_hidden()
        .pl(px(layout.code_pad_left));
    code = if layout.wrap {
        code.items_start()
    } else {
        code.items_center()
    };
    code.child(inner).into_any_element()
}

// ---- 文本高亮合成 --------------------------------------------------------

pub(crate) struct HighlightInput<'a> {
    pub(crate) source: &'a str,
    pub(crate) syntax: &'a [SyntaxSpan],
    pub(crate) inline: &'a [InlineChange],
    pub(crate) find: &'a [(usize, usize, bool)],
    pub(crate) show_whitespace: bool,
    pub(crate) rejected: bool,
    pub(crate) default_color: Hsla,
    pub(crate) glyph_color: Hsla,
    pub(crate) inline_bg: Hsla,
    pub(crate) find_bg: Hsla,
    pub(crate) find_current_bg: Hsla,
    pub(crate) find_current_fg: Hsla,
}

/// 把源行文本转换为显示文本（可选空白字形），并合成语法前景、行内 / 查找背景。
pub(crate) fn build_line_highlights(
    input: &HighlightInput<'_>,
) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let display = WhitespaceDisplay::new(input.source, input.show_whitespace);
    let text = display.text().to_string();
    if text.is_empty() {
        return (text, Vec::new());
    }
    let mapped_syntax = map_syntax_spans(input.syntax, input.source, &display, &text);
    let mapped_inline = map_inline_changes(input.inline, input.source, &display, &text);
    let mapped_find = map_find_ranges(input.find, input.source, &display, &text);
    let mut boundaries = collect_boundaries(
        &text,
        &mapped_syntax,
        &mapped_inline,
        &mapped_find,
        &display,
    );
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut highlights = Vec::new();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        let style = segment_style(
            input,
            &display,
            start,
            &mapped_syntax,
            &mapped_inline,
            &mapped_find,
        );
        highlights.push((start..end, style));
    }
    (text, highlights)
}

fn map_syntax_spans(
    syntax: &[SyntaxSpan],
    source: &str,
    display: &WhitespaceDisplay,
    text: &str,
) -> Vec<(Range<usize>, SyntaxSpan)> {
    syntax
        .iter()
        .filter_map(|span| {
            let range = span.range();
            if range.start >= range.end || range.end > source.len() {
                return None;
            }
            let mapped = display.map_range(range.start, range.end);
            if mapped.start < mapped.end && mapped.end <= text.len() {
                Some((mapped, *span))
            } else {
                None
            }
        })
        .collect()
}

fn map_inline_changes(
    inline: &[InlineChange],
    source: &str,
    display: &WhitespaceDisplay,
    text: &str,
) -> Vec<Range<usize>> {
    inline
        .iter()
        .filter_map(|change| {
            let range = change.range();
            if range.start >= range.end || range.end > source.len() {
                return None;
            }
            let mapped = display.map_range(range.start, range.end);
            if mapped.start < mapped.end && mapped.end <= text.len() {
                Some(mapped)
            } else {
                None
            }
        })
        .collect()
}

fn map_find_ranges(
    find: &[(usize, usize, bool)],
    source: &str,
    display: &WhitespaceDisplay,
    text: &str,
) -> Vec<(Range<usize>, bool)> {
    find.iter()
        .filter_map(|&(start, end, current)| {
            if start >= end || end > source.len() {
                return None;
            }
            let mapped = display.map_range(start, end);
            if mapped.start < mapped.end && mapped.end <= text.len() {
                Some((mapped, current))
            } else {
                None
            }
        })
        .collect()
}

fn collect_boundaries(
    text: &str,
    syntax: &[(Range<usize>, SyntaxSpan)],
    inline: &[Range<usize>],
    find: &[(Range<usize>, bool)],
    display: &WhitespaceDisplay,
) -> Vec<usize> {
    let mut boundaries = vec![0, text.len()];
    for (range, _) in syntax {
        boundaries.push(range.start);
        boundaries.push(range.end);
    }
    for range in inline {
        boundaries.push(range.start);
        boundaries.push(range.end);
    }
    for (range, _) in find {
        boundaries.push(range.start);
        boundaries.push(range.end);
    }
    for range in display.glyph_ranges() {
        boundaries.push(range.start);
        boundaries.push(range.end);
    }
    boundaries
}

fn segment_style(
    input: &HighlightInput<'_>,
    display: &WhitespaceDisplay,
    start: usize,
    syntax: &[(Range<usize>, SyntaxSpan)],
    inline: &[Range<usize>],
    find: &[(Range<usize>, bool)],
) -> HighlightStyle {
    let is_glyph = display
        .glyph_ranges()
        .iter()
        .any(|range| range.start <= start && start < range.end);
    let syntax_hit = syntax
        .iter()
        .find(|(range, _)| range.start <= start && start < range.end)
        .map(|(_, span)| *span);
    let find_hit = find
        .iter()
        .find(|(range, _)| range.start <= start && start < range.end);
    let is_current = find_hit.is_some_and(|(_, current)| *current);
    let has_find = find_hit.is_some();
    let has_inline = inline
        .iter()
        .any(|range| range.start <= start && start < range.end);
    let background_color = if is_current {
        Some(input.find_current_bg)
    } else if has_find {
        Some(input.find_bg)
    } else if has_inline {
        Some(input.inline_bg)
    } else {
        None
    };
    let color = if is_current {
        Some(input.find_current_fg)
    } else if is_glyph {
        Some(input.glyph_color)
    } else if let Some(span) = syntax_hit {
        Some(syntax_color_to_hsla(span.foreground))
    } else {
        Some(input.default_color)
    };
    let (font_weight, font_style) = if is_glyph {
        (None, None)
    } else if let Some(span) = syntax_hit {
        (
            if span.bold {
                Some(FontWeight::BOLD)
            } else {
                None
            },
            if span.italic {
                Some(FontStyle::Italic)
            } else {
                None
            },
        )
    } else {
        (None, None)
    };
    HighlightStyle {
        color,
        font_weight,
        font_style,
        background_color,
        underline: None,
        strikethrough: None,
        fade_out: if input.rejected && !is_current {
            Some(0.55)
        } else {
            None
        },
    }
}

fn syntax_color_to_hsla(color: SyntaxColor) -> Hsla {
    let (r, g, b) = color.rgb();
    rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into()
}

// ---- 悬停操作条与工具栏按钮 -----------------------------------------------

fn row_element_id(base: &'static str, row: usize, tag: &'static str) -> ElementId {
    let row_id: ElementId = (base, row).into();
    (row_id, tag).into()
}

/// 选中按钮悬停时与前景的最低对比度（WCAG AA）。
const MIN_ACTIVE_HOVER_CONTRAST: f32 = 4.5;
/// 选中按钮悬停背景的亮度调整幅度（保持色相 / 饱和度）。
const ACTIVE_HOVER_LIGHTNESS_DELTA: f32 = 0.06;

fn srgb_to_linear(component: f32) -> f32 {
    let component = component.clamp(0.0, 1.0);
    if component <= 0.040_45 {
        component / 12.92
    } else {
        ((component + 0.055) / 1.055).powf(2.4)
    }
}

/// 把 0..=1 的 HSL 转为 sRGB 分量（0..=1）。
fn hsl_to_rgb(color: Hsla) -> (f32, f32, f32) {
    let h = color.h.rem_euclid(1.0);
    let s = color.s.clamp(0.0, 1.0);
    let l = color.l.clamp(0.0, 1.0);
    if s <= f32::EPSILON {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |offset: f32| {
        let mut t = h + offset;
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (channel(1.0 / 3.0), channel(0.0), channel(-1.0 / 3.0))
}

fn relative_luminance(color: Hsla) -> f32 {
    let (r, g, b) = hsl_to_rgb(color);
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

/// WCAG 相对对比度（1..=21）。
fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

/// 选中（active）按钮悬停时的背景色。
///
/// 绝不切换到深色普通 hover 背景，否则会与深色 active 前景形成不可读组合（UA-03）；
/// 改为在蓝色系内按前景明暗方向微调亮度，并保证对比度不降低且满足最低可读阈值，
/// 若两个方向都不满足则回退为原 active 背景（仍保有颜色，只是悬停不变色）。
fn active_hover_background(active_bg: Hsla, active_fg: Hsla) -> Hsla {
    let base_ratio = contrast_ratio(active_bg, active_fg);
    let lighten = Hsla {
        l: (active_bg.l + ACTIVE_HOVER_LIGHTNESS_DELTA).min(0.98),
        ..active_bg
    };
    let darken = Hsla {
        l: (active_bg.l - ACTIVE_HOVER_LIGHTNESS_DELTA).max(0.02),
        ..active_bg
    };
    let fg_is_darker = relative_luminance(active_fg) < relative_luminance(active_bg);
    let candidates = if fg_is_darker {
        [lighten, darken]
    } else {
        [darken, lighten]
    };
    for candidate in candidates {
        let ratio = contrast_ratio(candidate, active_fg);
        if ratio >= MIN_ACTIVE_HOVER_CONTRAST && ratio >= base_ratio {
            return candidate;
        }
    }
    active_bg
}

/// 构造工具栏 / 悬停操作条按钮：点击时不冒泡，经 `WeakEntity` 更新视图。
#[allow(clippy::too_many_arguments)]
pub(crate) fn toolbar_button(
    theme: &DiffTheme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    weak: WeakEntity<DiffView>,
    handler: impl Fn(&mut DiffView, &mut Context<DiffView>) + 'static,
) -> AnyElement {
    let bg = if active {
        theme.button_active_bg
    } else {
        theme.button_bg
    };
    let fg = if active {
        theme.button_active_fg
    } else if enabled {
        theme.muted_text
    } else {
        theme.muted_text.opacity(0.45)
    };
    let hover_bg = if active {
        active_hover_background(theme.button_active_bg, theme.button_active_fg)
    } else {
        theme.button_hover_bg
    };
    let hover_fg = if active {
        theme.button_active_fg
    } else {
        theme.text
    };
    let border = theme.border;
    let label: SharedString = label.into();
    let mut el = div()
        .id(id)
        .flex_none()
        .h(px(20.0))
        .px(px(5.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .text_size(px(10.5))
        .line_height(px(20.0))
        .text_color(fg)
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(label);
    if enabled {
        el = el
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg).text_color(hover_fg))
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_click(
                move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |view, cx| handler(view, cx));
                },
            );
    }
    el.into_any_element()
}

#[allow(clippy::too_many_lines)]
fn render_hover_bar(
    env: &RowRenderEnv<'_>,
    list: DiffListId,
    row: usize,
    side: Option<DiffSide>,
    weak: WeakEntity<DiffView>,
) -> AnyElement {
    let theme = env.theme;
    let model = env.model;
    let base = match list {
        DiffListId::Shared => "sbs-row",
        DiffListId::Unified => "unified-row",
        DiffListId::Left => "ind-left-row",
        DiffListId::Right => "ind-right-row",
    };
    let overlap = model.row_selection_overlap(list, row);
    let selected_count = overlap.map_or(0, |(_, range)| range.line_count());
    let resolved = model.row_effective_side_line(list, row, side);
    let has_code = resolved.is_some_and(|(resolved_side, _)| {
        model
            .copy_text_for_row_on_side(list, row, resolved_side)
            .is_some()
    });
    let annotation_target = model.annotation_target_for_row_on_side(list, row, side);
    let mut bar = h_flex()
        .absolute()
        .right(px(8.0))
        .top(px(2.0))
        .h(px(18.0))
        .gap(px(2.0))
        .px(px(3.0))
        .items_center()
        .rounded(px(4.0))
        .bg(theme.title_bar)
        .border_1()
        .border_color(theme.border);

    if annotation_target.is_some() {
        let label: SharedString = if overlap.is_some() {
            format!("添加批注（{selected_count} 行）").into()
        } else {
            "添加批注".into()
        };
        bar = bar.child(toolbar_button(
            theme,
            row_element_id(base, row, "add-annotation"),
            label,
            false,
            true,
            weak.clone(),
            move |view, cx| view.emit_add_annotation(list, row, side, cx),
        ));
    }
    if model.view_annotation_target_for_row(list, row).is_some() {
        bar = bar.child(toolbar_button(
            theme,
            row_element_id(base, row, "view-annotations"),
            "查看批注",
            false,
            true,
            weak.clone(),
            move |view, cx| view.emit_view_annotations(list, row, cx),
        ));
    }
    if model.row_has_changed_line(list, row) && model.row_hunk_id(list, row).is_some() {
        let decision = model.row_decision(list, row);
        let accept_id = row_element_id(base, row, "accept-hunk");
        let reject_id = row_element_id(base, row, "reject-hunk");
        bar = bar
            .child(toolbar_button(
                theme,
                accept_id,
                "接受此块",
                decision == HunkDecision::Accepted,
                true,
                weak.clone(),
                move |view, cx| {
                    view.apply_hunk_decision_for_row(list, row, HunkDecision::Accepted, cx);
                },
            ))
            .child(toolbar_button(
                theme,
                reject_id,
                "拒绝此块",
                decision == HunkDecision::Rejected,
                true,
                weak.clone(),
                move |view, cx| {
                    view.apply_hunk_decision_for_row(list, row, HunkDecision::Rejected, cx);
                },
            ));
    }
    if overlap.is_some() {
        bar = bar.child(toolbar_button(
            theme,
            row_element_id(base, row, "copy-code"),
            format!("复制选区 {selected_count} 行"),
            false,
            true,
            weak.clone(),
            |view, cx| view.copy_selection(cx),
        ));
    } else if has_code {
        let side_label = match (list, resolved.map(|(resolved_side, _)| resolved_side)) {
            (DiffListId::Unified, _) => "复制代码",
            (_, Some(DiffSide::Left)) => "复制左侧",
            (_, Some(DiffSide::Right)) => "复制右侧",
            _ => "复制代码",
        };
        bar = bar.child(toolbar_button(
            theme,
            row_element_id(base, row, "copy-code"),
            side_label,
            false,
            true,
            weak.clone(),
            move |view, cx| view.copy_row_code(list, row, side, cx),
        ));
    }
    if overlap.is_some() || has_code {
        bar = bar.child(toolbar_button(
            theme,
            row_element_id(base, row, "copy-location"),
            "复制位置",
            false,
            true,
            weak,
            move |view, cx| view.copy_row_location(list, row, side, cx),
        ));
    }
    bar.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{MIN_ACTIVE_HOVER_CONTRAST, active_hover_background, contrast_ratio};
    use gpui::Hsla;

    #[test]
    fn ua_03_active_button_hover_keeps_readable_contrast() {
        // 主题 active 蓝（RGB 96,165,250）与深色 active 前景（近 #0d1117）。
        let active_blue = Hsla {
            h: 0.592,
            s: 0.938,
            l: 0.678,
            a: 1.0,
        };
        let active_fg = Hsla {
            h: 0.583,
            s: 0.28,
            l: 0.07,
            a: 1.0,
        };
        let dark_hover = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.125,
            a: 1.0,
        };
        let base_contrast = contrast_ratio(active_blue, active_fg);
        assert!(base_contrast >= MIN_ACTIVE_HOVER_CONTRAST);
        // 旧的深色 hover 背景与深色 active 前景几乎不可读，验证测试本身能识别问题。
        assert!(contrast_ratio(dark_hover, active_fg) < MIN_ACTIVE_HOVER_CONTRAST);

        let hover = active_hover_background(active_blue, active_fg);
        assert_ne!(hover, dark_hover);
        assert_ne!(hover, active_fg);
        let hover_contrast = contrast_ratio(hover, active_fg);
        assert!(
            hover_contrast >= MIN_ACTIVE_HOVER_CONTRAST,
            "hover contrast {hover_contrast} must stay readable"
        );
        assert!(hover_contrast >= base_contrast);
        // 仍停留在蓝色系（色相保持）并给出可见的悬停反馈。
        assert!((hover.h - active_blue.h).abs() < f32::EPSILON);
        assert_ne!(hover, active_blue);
    }
}
