//! 虚拟化代码面板的 GPUI 视图（[`CodePane`]）。
//!
//! 视图只负责渲染与把原始输入转发给 [`PaneModel`]：
//! - 使用 `uniform_list` 按行虚拟化，只构建可见行；
//! - 右侧对齐的行号栏在水平滚动时保持固定（代码文本通过负 margin 平移）；
//! - 垂直滚动由 `UniformListScrollHandle` 管理，水平滚动由 [`PaneModel::h_offset_px`] 管理；
//! - 光标行高亮、悬停行高亮、焦点框、查找命中高亮（当前命中更强）；
//! - 空 / 加载中 / 错误状态视图；
//! - 点击行、滚动、面板尺寸测量通过 [`CodePaneEvent`] 通知宿主。
//!
//! 面板之间**不**共享滚动句柄或偏移：Phase 0 的两个面板完全独立滚动（同步滚动属于 Phase 1）。

use std::ops::Range;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, EventEmitter, Font, FontFallbacks, HighlightStyle,
    Hsla, InteractiveElement as _, IntoElement, Overflow, ParentElement as _, Pixels, Render,
    ScrollEvent, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, UniformListScrollHandle, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
    uniform_list,
};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, Theme, h_flex, v_flex};

use crate::model::{
    DEFAULT_FONT_SIZE_PX, PaneModel, PaneStatus, ScrollPolicy, ScrollRequest, top_row_for_offset,
};
use rw_diff_engine::EolStyle;

/// 面板顶部栏高度（逻辑像素）。
const PANE_HEADER_HEIGHT: f32 = 32.0;
/// 面板估算用的顶栏高度（与工作台实际高度保持一致，仅用于首帧视口估算）。
const ESTIMATED_TOP_BAR_HEIGHT: f32 = 44.0;
/// 面板估算用的状态栏高度。
const ESTIMATED_STATUS_BAR_HEIGHT: f32 = 30.0;

/// 代码面板向宿主（工作台）发出的事件。
#[derive(Clone, Debug, PartialEq)]
pub enum CodePaneEvent {
    /// 用户点击了某一行（0 开始）；面板已把光标移到该行，宿主应聚焦面板并记录日志。
    RowClicked {
        /// 被点击的行（0 开始）。
        row: usize,
    },
    /// 面板发生了滚动；携带新的视口顶部行与水平偏移，供宿主记录日志。
    Scrolled {
        /// 滚动后视口顶部行（0 开始）。
        top_row: usize,
        /// 当前水平滚动偏移（像素）。
        h_offset: f32,
        /// 本次滚动是否改变了水平偏移。
        horizontal: bool,
    },
}

/// 可独立滚动、拥有独立光标 / 查找 / 字号状态的虚拟化代码面板。
pub struct CodePane {
    id: &'static str,
    model: PaneModel,
    scroll: UniformListScrollHandle,
    hovered_row: Option<usize>,
    focused: bool,
    measured_width: f32,
    measured_height: f32,
}

impl CodePane {
    /// 创建面板。`id` 必须在本窗口内唯一（工作台使用 `"left"` / `"right"`）。
    ///
    /// 会根据窗口初始尺寸估算一个视口大小，首帧后由绘制边界精确修正。
    pub fn new(id: &'static str, window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let viewport = window.viewport_size();
        let est_width = (viewport.width.as_f32() / 2.0 - 8.0).max(120.0);
        let est_height = (viewport.height.as_f32()
            - ESTIMATED_TOP_BAR_HEIGHT
            - PANE_HEADER_HEIGHT
            - ESTIMATED_STATUS_BAR_HEIGHT
            - 4.0)
            .max(80.0);
        let mut model = PaneModel::new();
        model.set_font_size_px(DEFAULT_FONT_SIZE_PX);
        let _ = model.set_viewport_size(est_width, est_height);
        Self {
            id,
            model,
            scroll: UniformListScrollHandle::new(),
            hovered_row: None,
            focused: false,
            measured_width: 0.0,
            measured_height: 0.0,
        }
    }

    /// 面板的唯一标识（`"left"` / `"right"`）。
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// 只读访问视图模型。
    pub fn model(&self) -> &PaneModel {
        &self.model
    }

    /// 可变访问视图模型；调用方负责在修改后通知重绘。
    pub fn model_mut(&mut self) -> &mut PaneModel {
        &mut self.model
    }

    /// 设置焦点状态（控制焦点框与标题徽标）；调用方负责通知重绘。
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// 是否拥有焦点。
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// 记录当前悬停行（供悬停高亮）。
    pub fn set_hovered_row(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered_row != row {
            self.hovered_row = row;
            cx.notify();
        }
    }

    /// 点击某一行：把光标移到该行并通知宿主聚焦面板。
    fn on_row_clicked(&mut self, row: usize, cx: &mut Context<Self>) {
        self.model.set_cursor_line(row, ScrollPolicy::None);
        cx.emit(CodePaneEvent::RowClicked { row });
        cx.notify();
    }

    /// 处理由 canvas 测得的代码区域实际尺寸；仅在尺寸变化时更新模型并请求重绘。
    fn on_body_bounds(&mut self, width: f32, height: f32, cx: &mut Context<Self>) {
        if (width - self.measured_width).abs() <= 0.5
            && (height - self.measured_height).abs() <= 0.5
        {
            return;
        }
        self.measured_width = width;
        self.measured_height = height;
        let _ = self.model.set_viewport_size(width, height);
        cx.notify();
    }

    /// 取出模型中的滚动请求并交给 `UniformListScrollHandle`。
    fn apply_pending_scroll(&mut self) {
        let Some(request) = self.model.take_scroll_target() else {
            return;
        };
        self.apply_scroll_request(request);
    }

    /// 把模型的滚动请求映射为 `UniformList` 的滚动策略。
    fn apply_scroll_request(&mut self, request: ScrollRequest) {
        let line_count = self.model.line_count();
        if line_count == 0 || request.policy == ScrollPolicy::None {
            return;
        }
        let line = request.line.min(line_count - 1);
        let strategy = match request.policy {
            ScrollPolicy::None => return,
            ScrollPolicy::Nearest => ScrollStrategy::Nearest,
            ScrollPolicy::Top => ScrollStrategy::Top,
            ScrollPolicy::Center => ScrollStrategy::Center,
            ScrollPolicy::Bottom => ScrollStrategy::Bottom,
        };
        self.scroll.scroll_to_item_strict(line, strategy);
    }

    /// 把 `uniform_list` 自身被 GPUI 内置滚动监听器写入的水平偏移清零。
    ///
    /// 列表声明 `overflow.x = Scroll` 以避免 GPUI 把水平滚动增量重映射为垂直滚动；
    /// 水平位移由 [`PaneModel::h_offset_px`] 在行内通过负 margin 完成。
    fn reset_list_x_offset(&mut self) {
        let base = self.scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        if offset.x != px(0.0) {
            base.set_offset(gpui::point(px(0.0), offset.y));
        }
    }

    /// 监听列表滚动：水平增量调整 `h_offset`，并读取（内置滚动处理后的）垂直偏移。
    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let row_height = self.model.row_height_px();
        let delta = event.delta.pixel_delta(px(row_height));
        let horizontal_delta_px = if event.modifiers.shift {
            delta.x.as_f32() + delta.y.as_f32()
        } else {
            delta.x.as_f32()
        };
        let mut horizontal = false;
        if horizontal_delta_px.abs() > 0.01 {
            let before = self.model.h_offset_px();
            let after = self.model.scroll_horizontal_by(-horizontal_delta_px);
            horizontal = (after - before).abs() > 0.01;
        }
        if event.modifiers.shift && delta.y != px(0.0) {
            // Windows 平台会把 Shift+滚轮转换为 delta.x；其他平台若保留 delta.y，
            // 这里撤销 GPUI 内置监听器刚刚施加的垂直滚动，把它当作纯水平手势。
            let base = self.scroll.0.borrow().base_handle.clone();
            let current = base.offset();
            base.set_offset(gpui::point(px(0.0), current.y - delta.y));
        }
        let base = self.scroll.0.borrow().base_handle.clone();
        let top_row = top_row_for_offset(base.offset().y.as_f32(), row_height);
        self.hovered_row = None;
        cx.emit(CodePaneEvent::Scrolled {
            top_row,
            h_offset: self.model.h_offset_px(),
            horizontal,
        });
        cx.notify();
    }

    // ---- 渲染 -------------------------------------------------------------

    /// 渲染面板标题栏：面板标识、文件名、编码 / BOM / EOL / 行数与“猜测编码”徽标。
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let theme = cx.theme();
        let side_color = if self.focused {
            theme.blue
        } else {
            theme.muted
        };
        let side_text_color = if self.focused {
            theme.primary_foreground
        } else {
            theme.muted_foreground
        };
        let guessed = matches!(self.model.status(), PaneStatus::Ready)
            && self
                .model
                .document()
                .is_some_and(rw_diff_engine::TextDocument::fallback_used);
        let meta = header_metadata(&self.model);
        h_flex()
            .h(px(PANE_HEADER_HEIGHT))
            .w_full()
            .flex_none()
            .px(px(10.0))
            .gap(px(8.0))
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_none()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(side_color)
                    .text_color(side_text_color)
                    .text_size(px(11.0))
                    .font_semibold()
                    .child(self.id.to_uppercase()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(13.0))
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child(self.model.display_name().to_string()),
            )
            .when(guessed, |this| {
                this.child(
                    div()
                        .flex_none()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(theme.warning)
                        .text_color(theme.background)
                        .text_size(px(11.0))
                        .font_semibold()
                        .child("猜测编码"),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(theme.muted_foreground)
                    .child(meta),
            )
    }

    /// 渲染空 / 加载中 / 错误状态视图（居中提示）。
    fn render_state_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (title, subtitle, title_color) = match self.model.status() {
            PaneStatus::Empty => (
                "Ctrl+O 打开文件".to_string(),
                "当前面板未加载文件：点击面板后按 Ctrl+O 选择文件".to_string(),
                theme.foreground,
            ),
            PaneStatus::Loading => (
                "加载中…".to_string(),
                format!("正在读取并解码 {}", self.model.display_name()),
                theme.muted_foreground,
            ),
            PaneStatus::Error(message) => (
                format!("无法打开 {}", self.model.display_name()),
                message.clone(),
                theme.red,
            ),
            PaneStatus::Ready => (
                "空文件".to_string(),
                "该文件没有可显示的行".to_string(),
                theme.muted_foreground,
            ),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(24.0))
            .bg(theme.background)
            .child(
                div()
                    .text_size(px(18.0))
                    .font_semibold()
                    .text_color(title_color)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme.muted_foreground)
                    .child(subtitle),
            )
            .into_any_element()
    }

    /// 渲染虚拟化行列表。
    fn render_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let line_count = self.model.line_count();
        let row_theme = RowTheme::from_theme(cx.theme());
        let id = self.id;
        let list_id = if id == "left" {
            "left-list"
        } else {
            "right-list"
        };

        let processor = cx.processor(
            move |this: &mut Self,
                  range: Range<usize>,
                  _window: &mut Window,
                  cx: &mut Context<Self>| {
                let weak = cx.weak_entity();
                let view = RowView {
                    theme: row_theme,
                    row_height: this.model.row_height_px(),
                    font_size: this.model.font_size_px(),
                    gutter_width: this.model.gutter_width_px(),
                    h_offset: this.model.h_offset_px(),
                    cursor_line: this.model.cursor_line(),
                    hovered_row: this.hovered_row,
                };
                let mono = mono_font();
                range
                    .map(|idx| Self::render_row(id, idx, &this.model, &view, &mono, weak.clone()))
                    .collect::<Vec<_>>()
            },
        );

        let mut list = uniform_list(list_id, line_count, processor)
            .track_scroll(&self.scroll)
            .size_full();
        list.style().overflow.x = Some(Overflow::Scroll);
        let list = list.on_scroll(cx.listener(Self::on_scroll));
        list.into_any_element()
    }

    /// 渲染行内容（不含事件回调构建以外的状态修改）。
    fn render_row(
        id: &'static str,
        idx: usize,
        model: &PaneModel,
        view: &RowView,
        mono: &Font,
        weak: WeakEntity<CodePane>,
    ) -> AnyElement {
        let is_cursor = idx == view.cursor_line;
        let is_hovered = view.hovered_row == Some(idx);
        let background = if is_cursor {
            view.theme.cursor_line
        } else if is_hovered {
            view.theme.hover
        } else {
            view.theme.background
        };
        let text_color = if is_cursor {
            view.theme.cursor_text
        } else {
            view.theme.text
        };
        let gutter_text_color = if is_cursor {
            view.theme.cursor_gutter_text
        } else {
            view.theme.gutter_text
        };

        let gutter = div()
            .flex_none()
            .h_full()
            .w(px(view.gutter_width))
            .flex()
            .items_center()
            .justify_end()
            .pr(px(8.0))
            .border_r_1()
            .border_color(view.theme.border)
            .font(mono.clone())
            .text_size(px((view.font_size * 0.9).max(8.0)))
            .line_height(px(view.row_height))
            .text_color(gutter_text_color)
            .child(format!("{}", idx + 1));

        let code = render_code_cell(idx, model, view, mono, text_color);

        let hover_weak = weak.clone();
        let click_weak = weak;
        div()
            .id((id, idx))
            .w_full()
            .h(px(view.row_height))
            .flex()
            .flex_row()
            .items_center()
            .overflow_hidden()
            .bg(background)
            .on_hover(
                move |hovered: &bool, _window: &mut Window, cx: &mut gpui::App| {
                    let row = *hovered;
                    let _ = hover_weak.update(cx, |pane, cx| {
                        pane.set_hovered_row(if row { Some(idx) } else { None }, cx);
                    });
                },
            )
            .on_click(
                move |_event: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                    let _ = click_weak.update(cx, |pane, cx| pane.on_row_clicked(idx, cx));
                },
            )
            .child(gutter)
            .child(code)
            .into_any_element()
    }
}

impl EventEmitter<CodePaneEvent> for CodePane {}

impl Render for CodePane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_pending_scroll();
        self.reset_list_x_offset();

        let background = cx.theme().background;
        let focus_color = if self.focused {
            cx.theme().blue
        } else {
            cx.theme().border
        };

        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds: Bounds<Pixels>, _window: &mut Window, cx: &mut gpui::App| {
                let width = bounds.size.width.as_f32();
                let height = bounds.size.height.as_f32();
                let _ = weak.update(cx, |pane, cx| pane.on_body_bounds(width, height, cx));
            },
            |_bounds, (), _window, _cx| {},
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();

        let header = self.render_header(cx);
        let body_content = match self.model.status() {
            PaneStatus::Ready if self.model.line_count() > 0 => self.render_list(cx),
            _ => self.render_state_view(cx),
        };

        div()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .bg(background)
            .border_1()
            .border_color(focus_color)
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_hidden()
                    .child(measure)
                    .child(body_content),
            )
    }
}

/// 行渲染使用的主题颜色（从 GPUI Kit 主题复制，避免在闭包中持有借用）。
#[derive(Clone, Copy)]
struct RowTheme {
    background: Hsla,
    hover: Hsla,
    cursor_line: Hsla,
    border: Hsla,
    text: Hsla,
    cursor_text: Hsla,
    gutter_text: Hsla,
    cursor_gutter_text: Hsla,
    find_bg: Hsla,
    find_current_bg: Hsla,
    find_current_fg: Hsla,
}

impl RowTheme {
    fn from_theme(theme: &Theme) -> Self {
        Self {
            background: theme.background,
            hover: theme.secondary.opacity(0.45),
            cursor_line: theme.list_active,
            border: theme.border,
            text: theme.foreground,
            cursor_text: theme.foreground,
            gutter_text: theme.muted_foreground,
            cursor_gutter_text: theme.foreground,
            find_bg: theme.warning.opacity(0.30),
            find_current_bg: theme.warning,
            find_current_fg: theme.background,
        }
    }
}

/// 当前渲染帧中所有行共享的几何与状态信息。
struct RowView {
    theme: RowTheme,
    row_height: f32,
    font_size: f32,
    gutter_width: f32,
    h_offset: f32,
    cursor_line: usize,
    hovered_row: Option<usize>,
}

/// 渲染代码文本区：外层裁剪，内层按水平偏移左移，行号栏不在其中因而保持固定。
fn render_code_cell(
    idx: usize,
    model: &PaneModel,
    view: &RowView,
    mono: &Font,
    text_color: Hsla,
) -> impl IntoElement + 'static {
    let text = model.line_text(idx).unwrap_or("");
    let highlights = build_highlights(idx, model, &view.theme);
    let mut inner = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .ml(px(-view.h_offset))
        .whitespace_nowrap()
        .font(mono.clone())
        .text_size(px(view.font_size))
        .line_height(px(view.row_height))
        .text_color(text_color);
    if !text.is_empty() {
        let shared = SharedString::from(text.to_owned());
        let styled = if highlights.is_empty() {
            StyledText::new(shared)
        } else {
            StyledText::new(shared).with_highlights(highlights)
        };
        inner = inner.child(styled);
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .overflow_hidden()
        .pl(px(12.0))
        .child(inner)
}

/// 为一行构造查找高亮范围（按字节升序、互不重叠；当前命中使用更强配色）。
fn build_highlights(
    idx: usize,
    model: &PaneModel,
    theme: &RowTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let matches = model.find_matches_on_line(idx);
    if matches.is_empty() {
        return Vec::new();
    }
    let current = model.find().current();
    matches
        .iter()
        .map(|hit| {
            let style = if current == Some(*hit) {
                HighlightStyle {
                    background_color: Some(theme.find_current_bg),
                    color: Some(theme.find_current_fg),
                    ..Default::default()
                }
            } else {
                HighlightStyle {
                    background_color: Some(theme.find_bg),
                    ..Default::default()
                }
            };
            (hit.byte_range(), style)
        })
        .collect()
}

/// 构造等宽字体：首选 Cascadia Mono，回退 Consolas（CJK / emoji 由 DirectWrite 系统回退）。
fn mono_font() -> Font {
    let mut font = gpui::font("Cascadia Mono");
    font.fallbacks = Some(FontFallbacks::from_fonts(vec![
        "Consolas".to_string(),
        "Microsoft YaHei UI".to_string(),
    ]));
    font
}

/// 构造面板标题栏的元数据文本：编码 [· BOM] · EOL · 行数。
pub fn header_metadata(model: &PaneModel) -> String {
    match model.status() {
        PaneStatus::Ready => match model.document() {
            Some(doc) => {
                let mut parts = vec![doc.encoding().label().to_string()];
                if doc.has_bom() {
                    parts.push("BOM".to_string());
                }
                parts.push(eol_label(doc.eol().style).to_string());
                parts.push(format!("{} 行", doc.line_count()));
                parts.join(" · ")
            }
            None => "—".to_string(),
        },
        PaneStatus::Loading => "加载中…".to_string(),
        PaneStatus::Error(_) => "读取失败".to_string(),
        PaneStatus::Empty => "未加载".to_string(),
    }
}

/// 换行符风格的显示标签。
pub fn eol_label(style: EolStyle) -> &'static str {
    match style {
        EolStyle::None => "无换行",
        EolStyle::Lf => "LF",
        EolStyle::CrLf => "CRLF",
        EolStyle::Cr => "CR",
        EolStyle::Mixed => "混合",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_diff_engine::TextDocument;

    #[test]
    fn header_metadata_reflects_document_state() {
        let mut model = PaneModel::new();
        assert_eq!(header_metadata(&model), "未加载");
        model.begin_loading("x.txt");
        assert_eq!(header_metadata(&model), "加载中…");
        model.set_error("x.txt", "err");
        assert_eq!(header_metadata(&model), "读取失败");
        model.set_document(TextDocument::from_text("a\nb\n"), "x.txt");
        assert_eq!(header_metadata(&model), "UTF-8 · LF · 2 行");
    }

    #[test]
    fn eol_labels_are_distinct() {
        assert_eq!(eol_label(EolStyle::None), "无换行");
        assert_eq!(eol_label(EolStyle::Lf), "LF");
        assert_eq!(eol_label(EolStyle::CrLf), "CRLF");
        assert_eq!(eol_label(EolStyle::Cr), "CR");
        assert_eq!(eol_label(EolStyle::Mixed), "混合");
    }

    #[test]
    fn mono_font_prefers_cascadia_with_consolas_fallback() {
        let font = mono_font();
        assert_eq!(font.family.as_ref(), "Cascadia Mono");
        let fallbacks = font.fallbacks.expect("fallbacks configured");
        assert_eq!(fallbacks.0.first().map(String::as_str), Some("Consolas"));
    }
}
