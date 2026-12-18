//! 命令面板（`Ctrl+Shift+P`）与帮助覆盖层（`F1`）的渲染。

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, Context, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::h_flex;
use gpui_kit::component::input::Input;

use crate::dialog_ui::{
    dialog_button, dialog_footer, dialog_header, dialog_panel, dialog_section_title, modal_overlay,
    text_line,
};
use crate::palette_model::{HELP_SECTIONS, PaletteEntry, WORKFLOW_STEPS};
use crate::render::UiPalette;
use crate::workbench::Workbench;

impl Workbench {
    /// 渲染命令面板覆盖层（未展开时返回 `None`）。
    pub(crate) fn render_palette_overlay(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.palette.open {
            return None;
        }
        let entries = self.filtered_palette_entries(cx);
        let total = crate::palette_model::build_palette_entries(&self.palette_context()).len();
        let selected = if entries.is_empty() {
            0
        } else {
            self.palette.selected.min(entries.len() - 1)
        };
        let panel = dialog_panel(720.0, 620.0, palette);
        let header = render_palette_header(&self.palette_input, entries.len(), total, palette);
        let body = if entries.is_empty() {
            div()
                .w_full()
                .px(px(16.0))
                .py(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.muted_foreground)
                        .child("没有匹配的命令：请修改关键词（支持中文与英文，例如 导出 / apply / 字号）"),
                )
                .into_any_element()
        } else {
            render_palette_rows(entries, selected, palette, cx)
        };
        let footer = h_flex()
            .flex_none()
            .w_full()
            .px(px(14.0))
            .py(px(7.0))
            .gap(px(10.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border)
            .child(text_line(
                "↑↓ 选择 · Enter 执行 · Esc 关闭 · 点击行可直接执行".to_string(),
                palette.muted_foreground,
                10.5,
            ));
        Some(modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer.into_any_element())
                .into_any_element(),
        ))
    }

    /// 渲染帮助覆盖层（未展开时返回 `None`）。
    pub(crate) fn render_help_overlay(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.help_open {
            return None;
        }
        let panel = dialog_panel(800.0, 820.0, palette);
        let header = dialog_header(
            "帮助：键位与完整工作流程",
            "当前实际生效的快捷键表与端到端 Review 循环（F1 打开 / 关闭，Esc 关闭）",
            palette,
            cx,
            Workbench::close_help,
        );
        let mut body = div()
            .id("help-body")
            .w_full()
            .max_h(px(660.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(12.0));
        body = body.child(render_help_workflow(palette));
        body = body.child(render_help_keybindings(palette));
        let footer = dialog_footer(palette)
            .child(text_line(
                "Esc 关闭 · Ctrl+Shift+P 打开命令面板可执行所有动作".to_string(),
                palette.muted_foreground,
                10.5,
            ))
            .child(div().flex_1())
            .child(dialog_button(
                "help-close",
                "关闭",
                true,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_help(cx),
            ));
        Some(modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer.into_any_element())
                .into_any_element(),
        ))
    }
}

/// 帮助覆盖层：完整工作流程步骤。
fn render_help_workflow(palette: UiPalette) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap(px(8.0));
    column = column.child(dialog_section_title("完整 Review 循环", palette));
    for (index, step) in WORKFLOW_STEPS.iter().enumerate() {
        column = column.child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(20.0))
                        .h(px(18.0))
                        .rounded(px(9.0))
                        .bg(palette.blue.opacity(0.25))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .text_color(palette.blue)
                        .child(format!("{}", index + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(palette.foreground)
                        .child((*step).to_string()),
                ),
        );
    }
    column.into_any_element()
}

/// 帮助覆盖层：分组快捷键表。
pub(crate) fn render_help_keybindings(palette: UiPalette) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap(px(10.0));
    for section in HELP_SECTIONS {
        column = column.child(dialog_section_title(section.title, palette));
        let mut block = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .p(px(8.0))
            .rounded(px(5.0))
            .bg(palette.background)
            .border_1()
            .border_color(palette.border);
        for (key, description) in section.rows {
            block = block.child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_none()
                            .w(px(178.0))
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .bg(palette.secondary)
                            .text_size(px(10.5))
                            .text_color(palette.blue)
                            .child((*key).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(palette.foreground)
                            .child((*description).to_string()),
                    ),
            );
        }
        column = column.child(block);
    }
    column.into_any_element()
}

/// 命令面板标题栏（标题 + 计数 + 搜索输入框）。
fn render_palette_header(
    input: &gpui::Entity<gpui_kit::component::input::InputState>,
    matched: usize,
    total: usize,
    palette: UiPalette,
) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(10.0))
        .bg(palette.title_bar)
        .border_b_1()
        .border_color(palette.border)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_semibold()
                        .text_color(palette.foreground)
                        .child("命令面板"),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(palette.secondary)
                        .text_size(px(10.0))
                        .text_color(palette.muted_foreground)
                        .child("Ctrl+Shift+P"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(10.5))
                        .text_color(palette.muted_foreground)
                        .child(format!(
                            "匹配 {matched} / {total} 条命令 · 模糊过滤中文与英文关键词"
                        )),
                ),
        )
        .child(div().w_full().child(Input::new(input).w_full().h(px(32.0))))
        .into_any_element()
}

/// 命令结果列表（可滚动；点击或 Enter 执行）。
fn render_palette_rows(
    entries: Vec<PaletteEntry>,
    selected: usize,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let rows: Vec<AnyElement> = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| render_palette_row(index, entry, index == selected, palette, cx))
        .collect();
    div()
        .id("palette-results")
        .w_full()
        .max_h(px(430.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .py(px(4.0))
        .children(rows)
        .into_any_element()
}

/// 单条命令行。
fn render_palette_row(
    index: usize,
    entry: PaletteEntry,
    selected: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let bg = if selected {
        palette.blue.opacity(0.26)
    } else {
        palette.sidebar
    };
    let hover_bg = palette.list_hover;
    let command = entry.command.clone();
    let row = div()
        .id(ElementId::from(("palette-row", index)))
        .w_full()
        .h(px(30.0))
        .flex_none()
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .bg(bg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            this.activate_palette_entry(command.clone(), window, cx);
        }))
        .child(
            div()
                .flex_none()
                .w(px(82.0))
                .truncate()
                .text_size(px(10.0))
                .text_color(palette.muted_foreground)
                .child(entry.category),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(if selected {
                    palette.foreground
                } else {
                    palette.foreground.opacity(0.9)
                })
                .when(selected, |this| this.font_semibold())
                .child(entry.label.clone()),
        );
    let key = entry.key;
    let row = if key.is_empty() {
        row
    } else {
        row.child(
            div()
                .flex_none()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(palette.secondary)
                .text_size(px(10.0))
                .text_color(palette.muted_foreground)
                .child(key.to_string()),
        )
    };
    row.into_any_element()
}
