//! 输入栏：`Ctrl+G` 跳转行与 `Ctrl+F` 查找共用的单行输入框（GPUI Kit `Input`）。
//!
//! 输入栏默认隐藏；打开时显示在代码面板与状态栏之间，焦点交给输入框，支持中文与 emoji
//! （`SendInput` 的 Unicode 文本与真实输入法组合输入都由 `InputState` 处理）。
//! `Enter` 通过 `InputEvent::PressEnter` 通知工作台，`Esc` 由工作台的 key binding 关闭输入栏
//! 并把焦点还给面板。

use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex};

/// 输入栏工作模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    /// 跳转到行（只接受数字，`Enter` 确认）。
    GoToLine,
    /// 查找文本（任意文本，含中文与 emoji）。
    Find,
}

impl InputMode {
    /// 输入栏左侧的模式标签。
    pub fn label(self) -> &'static str {
        match self {
            InputMode::GoToLine => "跳转到行",
            InputMode::Find => "查找",
        }
    }

    /// 输入框占位提示。
    pub fn placeholder(self) -> &'static str {
        match self {
            InputMode::GoToLine => "输入行号（数字），Enter 确认，Esc 取消",
            InputMode::Find => "输入要查找的文本（支持中文与 emoji）",
        }
    }

    /// 输入栏右侧的快捷键提示。
    pub fn hint(self) -> &'static str {
        match self {
            InputMode::GoToLine => "Enter 跳转 · Esc 关闭",
            InputMode::Find => "Enter / F3 下一个 · Shift+F3 上一个 · Esc 关闭",
        }
    }
}

/// 输入栏状态：底层 `InputState` 实体与当前模式。
pub struct InputBar {
    state: Entity<InputState>,
    mode: Option<InputMode>,
}

impl InputBar {
    /// 以已创建的输入框实体构造输入栏（初始隐藏）。
    pub fn new(state: Entity<InputState>) -> Self {
        Self { state, mode: None }
    }

    /// 当前模式；`None` 表示输入栏隐藏。
    pub fn mode(&self) -> Option<InputMode> {
        self.mode
    }

    /// 输入栏是否可见。
    pub fn is_visible(&self) -> bool {
        self.mode.is_some()
    }

    /// 打开输入栏：切换占位提示、清空旧内容并把焦点移到输入框。
    pub fn open(&mut self, mode: InputMode, window: &mut Window, cx: &mut App) {
        self.open_with_value(mode, "", window, cx);
    }

    /// 打开输入栏并预填内容（非空时全选，方便直接输入新查询覆盖）。
    pub fn open_with_value(
        &mut self,
        mode: InputMode,
        value: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.mode = Some(mode);
        self.state.update(cx, |state, cx| {
            state.set_placeholder(mode.placeholder(), window, cx);
            state.set_value(value, window, cx);
            if !value.is_empty() {
                state.select_all(window, cx);
            }
            state.focus(window, cx);
        });
    }

    /// 关闭输入栏（不改变焦点；由调用方把焦点还给面板）。
    pub fn close(&mut self) {
        self.mode = None;
    }

    /// 读取当前输入文本。
    pub fn value(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    /// 渲染输入栏；隐藏时返回 `None`。
    pub fn render(&self, cx: &mut App) -> Option<AnyElement> {
        let mode = self.mode?;
        let theme = cx.theme();
        let background = theme.title_bar;
        let border = theme.border;
        let muted = theme.muted_foreground;
        let accent = theme.blue;
        let element = h_flex()
            .h(px(44.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(10.0))
            .items_center()
            .bg(background)
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .flex_none()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(accent)
                    .text_color(theme.primary_foreground)
                    .text_size(px(11.0))
                    .font_semibold()
                    .child(mode.label()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(Input::new(&self.state).w_full().h(px(30.0))),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(muted)
                    .child(mode.hint()),
            )
            .into_any_element();
        Some(element)
    }
}
