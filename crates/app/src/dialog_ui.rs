//! 模态对话框（导出 Review 包 / 导入摘要 / Apply 预览 / Apply 历史 / 命令面板 / 帮助）
//! 共用的 GPUI 小部件与样式辅助。

use gpui::{
    AnyElement, ClickEvent, Context, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    hsla, px,
};
use gpui_kit::component::StyledExt as _;

use crate::render::UiPalette;
use crate::workbench::Workbench;

/// 全屏半透明遮罩 + 居中的对话框面板。
pub(crate) fn modal_overlay(panel: AnyElement) -> AnyElement {
    div()
        .id("modal-overlay")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(hsla(0.0, 0.0, 0.0, 0.62))
        .occlude()
        .child(panel)
        .into_any_element()
}

/// 对话框面板外壳（背景、边框、圆角与内边距）。
pub(crate) fn dialog_panel(width: f32, max_height: f32, palette: UiPalette) -> gpui::Div {
    div()
        .w(px(width))
        .max_h(px(max_height))
        .flex()
        .flex_col()
        .rounded(px(8.0))
        .border_1()
        .border_color(palette.border)
        .bg(palette.sidebar)
        .text_color(palette.foreground)
}

/// 对话框标题栏（标题、副标题与右侧关闭按钮）。
pub(crate) fn dialog_header(
    title: &str,
    subtitle: &str,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    on_close: fn(&mut Workbench, &mut Context<Workbench>),
) -> AnyElement {
    gpui_kit::component::h_flex()
        .flex_none()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .gap(px(10.0))
        .items_center()
        .bg(palette.title_bar)
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_semibold()
                        .text_color(palette.foreground)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(palette.muted_foreground)
                        .child(subtitle.to_string()),
                ),
        )
        .child(dialog_button(
            "dialog-close",
            "关闭",
            false,
            true,
            palette,
            cx,
            move |this, _window, cx| on_close(this, cx),
        ))
        .into_any_element()
}

/// 对话框按钮（比工具栏按钮更大，支持主操作高亮与禁用态）。
pub(crate) fn dialog_button<F>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
{
    let bg = if !enabled {
        palette.secondary.opacity(0.5)
    } else if primary {
        palette.blue.opacity(0.85)
    } else {
        palette.secondary
    };
    let fg = if enabled {
        palette.foreground
    } else {
        palette.muted_foreground.opacity(0.6)
    };
    let hover_bg = if primary {
        palette.blue
    } else {
        palette.list_hover
    };
    let border = palette.border;
    let weak = cx.weak_entity();
    let mut element = div()
        .id(id)
        .flex_none()
        .h(px(28.0))
        .px(px(11.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .line_height(px(28.0))
        .text_color(fg)
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(label.into());
    if enabled {
        element = element
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_click(
                move |_event: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |this, cx| handler(this, window, cx));
                },
            );
    }
    element.into_any_element()
}

/// 提示条（信息 / 警告 / 错误 / 成功）。
pub(crate) fn dialog_banner(text: &str, color: gpui::Hsla) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .bg(color.opacity(0.14))
        .border_1()
        .border_color(color.opacity(0.45))
        .text_size(px(11.0))
        .line_height(px(16.0))
        .text_color(color)
        .child(text.to_string())
        .into_any_element()
}

/// 对话框内小节标题。
pub(crate) fn dialog_section_title(text: &str, palette: UiPalette) -> AnyElement {
    div()
        .flex_none()
        .text_size(px(11.5))
        .font_semibold()
        .text_color(palette.muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

/// 键值对行（左侧标签 + 右侧可换行值）。
pub(crate) fn dialog_kv_row(key: &str, value: String, palette: UiPalette) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(8.0))
        .child(
            div()
                .flex_none()
                .w(px(88.0))
                .text_size(px(11.0))
                .text_color(palette.muted_foreground)
                .child(key.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(palette.foreground)
                .child(value),
        )
        .into_any_element()
}

/// 可滚动内容容器（固定最大高度，按行渲染子元素）。
pub(crate) fn dialog_scroll_box(
    id: &'static str,
    max_height: f32,
    children: Vec<AnyElement>,
    palette: UiPalette,
) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .max_h(px(max_height))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .overflow_y_scroll()
        .p(px(8.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(palette.border)
        .bg(palette.background)
        .children(children)
        .into_any_element()
}

/// 对话框页脚容器。
pub(crate) fn dialog_footer(palette: UiPalette) -> gpui::Div {
    gpui_kit::component::h_flex()
        .flex_none()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .gap(px(8.0))
        .items_center()
        .border_t_1()
        .border_color(palette.border)
}

/// 文本行元素（可换行，适合列表行与摘要文本）。
pub(crate) fn text_line(text: String, color: gpui::Hsla, size: f32) -> AnyElement {
    div()
        .w_full()
        .whitespace_normal()
        .text_size(px(size))
        .line_height(px(size + 5.0))
        .text_color(color)
        .child(text)
        .into_any_element()
}
