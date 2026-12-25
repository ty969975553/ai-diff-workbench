//! 工作台渲染：顶栏、欢迎页、左侧面板（更改 / 历史 / 比较信息）与状态栏。
//!
//! 本模块只读取 [`Workbench`] 状态并构造 GPUI 元素；所有状态修改都通过弱实体
//! 转发回 [`Workbench`] 的方法（与 `rw-ui-diff` 的渲染分离方式一致）。

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px, uniform_list,
};
use gpui_kit::component::input::Input;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, Theme, TitleBar, h_flex};

use crate::cli::APP_NAME;
use crate::repo_model::{
    ChangeTreeRow, CompareScope, FileTreeRow, LeftSelection, LeftTab, StatusFile, StatusGroup,
    badge_for_kind, build_change_tree_rows,
};
use crate::status::{self, StatusBarData};
use crate::workbench::{FileViewMode, PickSlot, RepoState, Workbench, Workspace};
use rw_service::{CommitInfo, TreeChange};

/// 从 GPUI Kit 深色主题派生的界面颜色（`Copy`，便于渲染闭包捕获）。
#[derive(Clone, Copy)]
pub(crate) struct UiPalette {
    pub(crate) background: Hsla,
    pub(crate) foreground: Hsla,
    pub(crate) title_bar: Hsla,
    pub(crate) border: Hsla,
    pub(crate) secondary: Hsla,
    pub(crate) muted_foreground: Hsla,
    pub(crate) blue: Hsla,
    pub(crate) green: Hsla,
    pub(crate) red: Hsla,
    pub(crate) yellow: Hsla,
    pub(crate) sidebar: Hsla,
    pub(crate) list_hover: Hsla,
}

impl UiPalette {
    pub(crate) fn from_theme(theme: &Theme) -> Self {
        Self {
            background: theme.background,
            foreground: theme.foreground,
            title_bar: theme.title_bar,
            border: theme.border,
            secondary: theme.secondary,
            muted_foreground: theme.muted_foreground,
            blue: theme.blue,
            green: theme.green,
            red: theme.red,
            yellow: theme.yellow,
            sidebar: theme.sidebar,
            list_hover: theme.list_hover,
        }
    }
}

/// 紧凑工具栏按钮（支持激活态与禁用态）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn toolbar_button<F>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
{
    let bg = if active {
        palette.blue.opacity(0.35)
    } else {
        palette.secondary
    };
    let fg = if enabled {
        palette.foreground
    } else {
        palette.muted_foreground.opacity(0.5)
    };
    let hover_bg = palette.list_hover;
    let border = palette.border;
    let label: SharedString = label.into();
    let mut element = div()
        .id(id)
        .flex_none()
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .line_height(px(22.0))
        .text_color(fg)
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(label);
    if enabled {
        let weak = cx.weak_entity();
        element = element
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_click(
                move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |this, cx| handler(this, cx));
                },
            );
    }
    element.into_any_element()
}

/// 需要 `Window` 的紧凑工具栏按钮（用于聚焦输入框 / 打开表单）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn toolbar_button_window<F>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
{
    let bg = if active {
        palette.blue.opacity(0.35)
    } else {
        palette.secondary
    };
    let fg = if enabled {
        palette.foreground
    } else {
        palette.muted_foreground.opacity(0.5)
    };
    let hover_bg = palette.list_hover;
    let border = palette.border;
    let label: SharedString = label.into();
    let mut element = div()
        .id(id)
        .flex_none()
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .line_height(px(22.0))
        .text_color(fg)
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(label);
    if enabled {
        let weak = cx.weak_entity();
        element = element
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_click(
                move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |this, cx| handler(this, window, cx));
                },
            );
    }
    element.into_any_element()
}

/// 左侧面板的可点击列表行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn list_row<F>(
    id: impl Into<ElementId>,
    badge: &'static str,
    badge_color: Hsla,
    text: String,
    sub: Option<String>,
    selected: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
{
    indented_list_row(
        id,
        badge,
        badge_color,
        text,
        sub,
        selected,
        0,
        palette,
        cx,
        handler,
    )
}

/// 带缩进层级（树形视图）的文件行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn indented_list_row<F>(
    id: impl Into<ElementId>,
    badge: &'static str,
    badge_color: Hsla,
    text: String,
    sub: Option<String>,
    selected: bool,
    depth: usize,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
{
    let weak: WeakEntity<Workbench> = cx.weak_entity();
    let row_bg = if selected {
        palette.blue.opacity(0.22)
    } else {
        palette.sidebar
    };
    let hover_bg = palette.list_hover;
    let indent = 10.0 + depth as f32 * 12.0;
    let mut row = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.0))
        .h(px(24.0))
        .pl(px(indent))
        .pr(px(10.0))
        .bg(row_bg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(
            move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let _ = weak.update(cx, |this, cx| handler(this, cx));
            },
        )
        .child(
            div()
                .flex_none()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(3.0))
                .bg(badge_color.opacity(0.2))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .text_color(badge_color)
                .child(badge),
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
                .child(text),
        );
    if let Some(sub) = sub {
        row = row.child(
            div()
                .flex_none()
                .max_w(px(110.0))
                .truncate()
                .text_size(px(10.0))
                .text_color(palette.muted_foreground)
                .child(sub),
        );
    }
    row.into_any_element()
}

/// 树形视图中的目录行（不可点击，仅展示层级与目录名）。
fn tree_dir_row(
    id: impl Into<ElementId>,
    name: &str,
    depth: usize,
    palette: UiPalette,
) -> AnyElement {
    let indent = 10.0 + depth as f32 * 12.0;
    h_flex()
        .id(id)
        .w_full()
        .items_center()
        .gap(px(5.0))
        .h(px(22.0))
        .pl(px(indent))
        .pr(px(10.0))
        .child(
            div()
                .flex_none()
                .text_size(px(9.0))
                .text_color(palette.muted_foreground)
                .child("▾"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(11.0))
                .text_color(palette.muted_foreground)
                .child(name.to_string()),
        )
        .into_any_element()
}

/// 分组 / 小节标题。
pub(crate) fn section_header(text: impl Into<String>, palette: UiPalette) -> AnyElement {
    div()
        .px(px(10.0))
        .pt(px(8.0))
        .pb(px(3.0))
        .text_size(px(10.5))
        .font_semibold()
        .text_color(palette.muted_foreground)
        .child(text.into())
        .into_any_element()
}

/// 列表中的提示文字（加载中 / 空状态）。
pub(crate) fn note_text(text: impl Into<String>, palette: UiPalette) -> AnyElement {
    div()
        .px(px(12.0))
        .py(px(6.0))
        .text_size(px(11.0))
        .text_color(palette.muted_foreground)
        .child(text.into())
        .into_any_element()
}

/// 顶栏徽标（模式标签）。
pub(crate) fn top_badge(label: &str, palette: UiPalette) -> AnyElement {
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(palette.secondary)
        .text_color(palette.muted_foreground)
        .text_size(px(10.5))
        .font_semibold()
        .child(label.to_string())
        .into_any_element()
}

/// 分隔竖线。
pub(crate) fn v_sep(palette: UiPalette) -> AnyElement {
    div()
        .flex_none()
        .w(px(1.0))
        .h(px(18.0))
        .bg(palette.border)
        .into_any_element()
}

/// 徽标颜色。
pub(crate) fn badge_color(badge: &str, palette: UiPalette) -> Hsla {
    match badge {
        "A" => palette.green,
        "M" => palette.yellow,
        "D" => palette.red,
        "R" => palette.blue,
        _ => palette.muted_foreground,
    }
}

impl Workbench {
    // ---- 顶栏 -------------------------------------------------------------

    fn render_top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = UiPalette::from_theme(cx.theme());
        match &self.workspace {
            Workspace::Welcome => {
                let mut bar = self.top_bar_shell(palette);
                bar = bar
                    .child(top_badge("欢迎", palette))
                    .child(div().flex_1())
                    .child(toolbar_button(
                        "top-open-repo",
                        "打开仓库",
                        false,
                        true,
                        palette,
                        cx,
                        |this, cx| this.prompt_repository(cx),
                    ))
                    .child(toolbar_button(
                        "top-open-compare",
                        "比较文件",
                        false,
                        true,
                        palette,
                        cx,
                        |this, cx| this.prompt_compare_files(cx),
                    ));
                bar.into_any_element()
            }
            Workspace::Compare(state) => {
                let mut bar = self.top_bar_shell(palette);
                bar = bar
                    .child(top_badge("比较", palette))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(520.0))
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.foreground)
                            .child(format!("{} ⇄ {}", state.left_title, state.right_title)),
                    )
                    .child(v_sep(palette))
                    .child(toolbar_button(
                        "top-open-repo",
                        "打开仓库",
                        false,
                        true,
                        palette,
                        cx,
                        |this, cx| this.prompt_repository(cx),
                    ))
                    .child(toolbar_button(
                        "top-open-compare",
                        "比较文件",
                        false,
                        true,
                        palette,
                        cx,
                        |this, cx| this.prompt_compare_files(cx),
                    ))
                    .child(toolbar_button(
                        "top-refresh",
                        "刷新 F5",
                        false,
                        true,
                        palette,
                        cx,
                        |this, cx| this.refresh(cx),
                    ))
                    .child(self.panel_toggle_button(palette, cx));
                bar.into_any_element()
            }
            Workspace::Repo(state) => self.render_repo_top_bar(state, palette, cx),
            Workspace::Session(state) => self.render_session_top_bar(state, palette, cx),
        }
    }

    pub(crate) fn top_bar_shell(&self, palette: UiPalette) -> gpui::Div {
        h_flex()
            .h(px(40.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(8.0))
            .items_center()
            .bg(palette.title_bar)
            .border_b_1()
            .border_color(palette.border)
    }

    /// 自绘标题栏（无框窗口）：应用名 + 设置按钮；拖动 / 双击 / 最小化 / 最大化 / 关闭由
    /// GPUI Kit 的 [`TitleBar`] 提供（Windows 上经 `WindowControlArea` 命中测试）。
    fn render_title_bar(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        let app_icon = div()
            .flex_none()
            .w(px(8.0))
            .h(px(8.0))
            .rounded(px(4.0))
            .bg(palette.blue);
        let title = h_flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .child(app_icon)
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.foreground)
                    .child(APP_NAME),
            );
        let feedback = Self::titlebar_button(
            "titlebar-feedback",
            "反馈",
            self.feedback_open,
            palette,
            cx,
            |this, cx| this.open_feedback(cx),
        );
        let settings = Self::titlebar_button(
            "titlebar-settings",
            "设置",
            self.settings_open,
            palette,
            cx,
            |this, cx| this.toggle_settings(cx),
        );
        let about = Self::titlebar_button(
            "titlebar-about",
            "关于",
            self.about_open,
            palette,
            cx,
            |this, cx| this.toggle_about(cx),
        );
        TitleBar::new()
            .child(title)
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .child(settings)
                    .child(feedback)
                    .child(about),
            )
            .into_any_element()
    }

    /// 标题栏内的可点击按钮。
    ///
    /// 标题栏整体是 `WindowControlArea::Drag`（Windows 命中测试返回 `HTCAPTION`，真实鼠标
    /// 点击会被系统当成拖动标题栏）；按钮**必须** `occlude()` 让命中测试在按钮处截断，平台
    /// 才会把点击当作普通客户区点击交给按钮。悬停时保留可见底色与前景色。
    fn titlebar_button<F>(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        active: bool,
        palette: UiPalette,
        cx: &mut Context<Self>,
        handler: F,
    ) -> AnyElement
    where
        F: Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
    {
        let bg = if active {
            palette.blue.opacity(0.35)
        } else {
            palette.secondary
        };
        let hover_bg = if active {
            palette.blue.opacity(0.5)
        } else {
            palette.list_hover
        };
        let weak = cx.weak_entity();
        let label: SharedString = label.into();
        div()
            .id(id)
            .occlude()
            .flex_none()
            .h(px(22.0))
            .px(px(7.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .text_size(px(11.0))
            .line_height(px(22.0))
            .text_color(palette.foreground)
            .bg(bg)
            .border_1()
            .border_color(palette.border)
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg).text_color(palette.foreground))
            .on_click(
                move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |this, cx| handler(this, cx));
                },
            )
            .child(label)
            .into_any_element()
    }

    pub(crate) fn title_text(&self, text: &str, palette: UiPalette) -> AnyElement {
        div()
            .flex_none()
            .max_w(px(240.0))
            .truncate()
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.foreground)
            .child(text.to_string())
            .into_any_element()
    }

    pub(crate) fn panel_toggle_button(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = if self.left_collapsed {
            "展开面板"
        } else {
            "收起面板"
        };
        toolbar_button(
            "top-toggle-panel",
            label,
            self.left_collapsed,
            true,
            palette,
            cx,
            |this, cx| this.toggle_left_panel(cx),
        )
    }

    fn render_repo_top_bar(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut bar = self.top_bar_shell(palette);
        bar = bar
            .child(self.title_text(&state.project_name, palette))
            .child(top_badge("仓库", palette))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(palette.muted_foreground)
                    .child(format!("HEAD: {}", self.repo_head_label())),
            )
            .child(v_sep(palette));
        for scope in state.comparison.available_scopes() {
            let active = state.comparison.scope() == scope;
            let label = if scope == CompareScope::CommitPair {
                state.comparison.scope_label()
            } else {
                scope.picker_label().to_string()
            };
            bar = bar.child(toolbar_button(
                ("scope-button", scope as u8 as usize),
                label,
                active,
                true,
                palette,
                cx,
                move |this, cx| this.choose_scope(scope, cx),
            ));
        }
        bar.child(div().flex_1())
            .child(toolbar_button(
                "top-session-picker",
                "会话 ▾",
                self.picker.open,
                true,
                palette,
                cx,
                |this, cx| this.toggle_session_picker(cx),
            ))
            .child(toolbar_button(
                "top-file-history",
                "文件历史",
                false,
                true,
                palette,
                cx,
                |this, cx| this.request_file_history(cx),
            ))
            .child(toolbar_button(
                "top-open-reader",
                "查看文件",
                false,
                true,
                palette,
                cx,
                |this, cx| this.open_reader_for_current(cx),
            ))
            .child(toolbar_button(
                "top-refresh",
                "刷新 F5",
                false,
                true,
                palette,
                cx,
                |this, cx| this.refresh(cx),
            ))
            .child(self.panel_toggle_button(palette, cx))
            .child(toolbar_button(
                "top-open-repo",
                "打开仓库",
                false,
                true,
                palette,
                cx,
                |this, cx| this.prompt_repository(cx),
            ))
            .child(toolbar_button(
                "top-open-compare",
                "比较文件",
                false,
                true,
                palette,
                cx,
                |this, cx| this.prompt_compare_files(cx),
            ))
            .into_any_element()
    }

    // ---- 左侧面板 ---------------------------------------------------------

    fn render_left_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = UiPalette::from_theme(cx.theme());
        let mut panel = div()
            .id("left-panel")
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.sidebar)
            .text_color(palette.foreground)
            .track_focus(&self.panel_focus);
        panel = match &self.workspace {
            Workspace::Welcome => {
                panel.child(note_text("打开仓库或比较文件后在此显示文件列表", palette))
            }
            Workspace::Compare(state) => panel
                .child(section_header("比较文件", palette))
                .child(self.compare_info_row("左侧", &state.left_title, palette))
                .child(self.compare_info_row("右侧", &state.right_title, palette))
                .child(note_text(
                    "Ctrl+O 重新选择 · F5 刷新 · Ctrl+B 折叠面板",
                    palette,
                )),
            Workspace::Repo(state) => {
                let tabs = self.render_repo_tabs(state, palette, cx);
                let body = match state.tab {
                    LeftTab::Changes => self.render_changes_tab(state, palette, cx),
                    LeftTab::Files => self.render_files_tab(state, palette, cx),
                    LeftTab::History => self.render_history_tab(state, palette, cx),
                };
                panel.child(tabs).child(body)
            }
            Workspace::Session(state) => {
                panel.child(self.render_session_left_panel(state, palette, cx))
            }
        };
        panel.into_any_element()
    }

    fn compare_info_row(&self, label: &'static str, value: &str, palette: UiPalette) -> AnyElement {
        h_flex()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(4.0))
            .items_center()
            .child(
                div()
                    .flex_none()
                    .w(px(36.0))
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .child(value.to_string()),
            )
            .into_any_element()
    }

    fn render_repo_tabs(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let change_count: usize = state.groups.iter().map(|group| group.files.len()).sum();
        let mut bar = h_flex()
            .h(px(34.0))
            .flex_none()
            .px(px(8.0))
            .gap(px(4.0))
            .items_center()
            .border_b_1()
            .border_color(palette.border)
            .child(toolbar_button(
                "repo-tab-changes",
                format!("{} {change_count}", LeftTab::Changes.label()),
                state.tab == LeftTab::Changes,
                true,
                palette,
                cx,
                |this, cx| this.switch_tab(LeftTab::Changes, cx),
            ))
            .child(toolbar_button(
                "repo-tab-files",
                format!("{} {}", LeftTab::Files.label(), state.file_entries.len()),
                state.tab == LeftTab::Files,
                true,
                palette,
                cx,
                |this, cx| this.switch_tab(LeftTab::Files, cx),
            ))
            .child(toolbar_button(
                "repo-tab-history",
                format!("{} {}", LeftTab::History.label(), state.log.len()),
                state.tab == LeftTab::History,
                true,
                palette,
                cx,
                |this, cx| this.switch_tab(LeftTab::History, cx),
            ));
        if state.comparison.picked_a().is_some() || state.comparison.picked_b().is_some() {
            bar = bar.child(toolbar_button(
                "repo-tab-clear-picks",
                "清除 A/B",
                false,
                true,
                palette,
                cx,
                |this, cx| this.clear_commit_picks(cx),
            ));
        }
        bar.child(div().flex_1())
            .child(toolbar_button(
                "repo-tab-tree-toggle",
                if state.changes_tree {
                    "树形"
                } else {
                    "平铺"
                },
                state.changes_tree,
                true,
                palette,
                cx,
                |this, cx| this.toggle_changes_tree(cx),
            ))
            .child(toolbar_button(
                "repo-tab-file-history",
                "文件历史",
                false,
                true,
                palette,
                cx,
                |this, cx| this.request_file_history(cx),
            ))
            .into_any_element()
    }

    fn render_changes_tab(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if state.groups.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(palette.muted_foreground)
                .child("工作区没有更改")
                .into_any_element();
        }
        let mut children: Vec<AnyElement> = Vec::new();
        let mut row_index = 0usize;
        for group in &state.groups {
            children.push(group_header(group, palette));
            if state.changes_tree {
                let paths: Vec<String> = group.files.iter().map(|file| file.path.clone()).collect();
                for row in build_change_tree_rows(&paths) {
                    match row {
                        ChangeTreeRow::Dir { name, depth, .. } => {
                            children.push(tree_dir_row(
                                ("change-dir", row_index),
                                &name,
                                depth,
                                palette,
                            ));
                        }
                        ChangeTreeRow::File { path, name, depth } => {
                            if let Some(file) = group.files.iter().find(|file| file.path == path) {
                                let selected = matches!(
                                    &state.selection,
                                    Some(LeftSelection::ChangeFile { group: selected_group, path })
                                        if *selected_group == group.group && path == &file.path
                                );
                                children.push(self.render_change_row(
                                    file, row_index, selected, &name, depth, palette, cx,
                                ));
                            }
                        }
                    }
                    row_index += 1;
                }
            } else {
                for file in &group.files {
                    let selected = matches!(
                        &state.selection,
                        Some(LeftSelection::ChangeFile { group: selected_group, path })
                            if *selected_group == group.group && path == &file.path
                    );
                    children.push(
                        self.render_change_row(
                            file, row_index, selected, &file.path, 0, palette, cx,
                        ),
                    );
                    row_index += 1;
                }
            }
        }
        div()
            .id("changes-scroll")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .py(px(2.0))
            .children(children)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_change_row(
        &self,
        file: &StatusFile,
        row_index: usize,
        selected: bool,
        name: &str,
        depth: usize,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sub = file.renamed_from.as_ref().map(|old| format!("← {old}"));
        let file_for_click = file.clone();
        indented_list_row(
            ("change-row", row_index),
            file.badge,
            badge_color(file.badge, palette),
            name.to_string(),
            sub,
            selected,
            depth,
            palette,
            cx,
            move |this, cx| this.on_change_file_clicked(file_for_click.clone(), cx),
        )
    }

    fn render_history_tab(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut children: Vec<AnyElement> = Vec::new();
        self.push_file_history_section(state, palette, cx, &mut children);
        self.push_compare_section(state, palette, cx, &mut children);
        if state.commit_detail_open && state.selected_commit.is_some() {
            self.push_commit_detail_section(state, palette, cx, &mut children);
        } else {
            self.push_commit_log_section(state, palette, cx, &mut children);
        }
        div()
            .id("history-scroll")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .py(px(2.0))
            .children(children)
            .into_any_element()
    }

    /// 提交日志列表：当前分支第一父链 / HEAD 可达全部提交、HEAD 与合并标记、本地已审阅标记。
    fn push_commit_log_section(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
        children: &mut Vec<AnyElement>,
    ) {
        let branch = self.repo_head_label();
        let commits = crate::repo_model::history_commits(
            &state.log,
            state.head.commit.as_deref(),
            state.history_first_parent,
        );
        children.push(
            h_flex()
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .gap(px(4.0))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.foreground)
                        .child(format!("提交日志 · 当前分支 {branch}（{}）", commits.len())),
                )
                .child(toolbar_button(
                    "history-scope-branch",
                    "当前分支",
                    state.history_first_parent,
                    true,
                    palette,
                    cx,
                    |this, cx| this.set_history_scope(true, cx),
                ))
                .child(toolbar_button(
                    "history-scope-all",
                    "全部",
                    !state.history_first_parent,
                    true,
                    palette,
                    cx,
                    |this, cx| this.set_history_scope(false, cx),
                ))
                .into_any_element(),
        );
        if state.log.len() >= crate::repo_job::LOG_LIMIT {
            children.push(note_text(
                format!(
                    "显示最近 {} 条（F5 刷新，更早提交可用 git log 查看）",
                    crate::repo_job::LOG_LIMIT
                ),
                palette,
            ));
        }
        if commits.is_empty() {
            let message = if state.head.unborn {
                "当前分支尚无提交"
            } else if state.history_first_parent {
                "当前分支没有可显示的提交（可切换「全部可达」）"
            } else {
                "没有提交记录"
            };
            children.push(note_text(message, palette));
            return;
        }
        for (index, commit) in commits.iter().enumerate() {
            children.push(self.render_commit_row(state, commit, index, palette, cx));
        }
    }

    fn push_file_history_section(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
        children: &mut Vec<AnyElement>,
    ) {
        let Some(history) = &state.file_history else {
            return;
        };
        children.push(section_header(
            format!("文件历史：{}", history.path),
            palette,
        ));
        if history.loading {
            children.push(note_text("正在读取文件历史…", palette));
        } else if history.commits.is_empty() {
            children.push(note_text("该文件没有提交记录", palette));
        } else {
            for (index, commit) in history.commits.iter().enumerate() {
                let selected = matches!(
                    &state.selection,
                    Some(LeftSelection::FileHistoryCommit { commit_id }) if commit_id == &commit.id
                );
                let commit_for_click = commit.clone();
                let path_for_click = history.path.clone();
                children.push(list_row(
                    ("file-history-row", index),
                    "H",
                    palette.blue,
                    commit.summary.clone(),
                    Some(commit.short_id.clone()),
                    selected,
                    palette,
                    cx,
                    move |this, cx| {
                        this.open_file_history_commit(
                            commit_for_click.clone(),
                            path_for_click.clone(),
                            cx,
                        );
                    },
                ));
            }
        }
        children.push(section_divider(palette));
    }

    fn push_compare_section(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
        children: &mut Vec<AnyElement>,
    ) {
        if state.comparison.scope() != CompareScope::CommitPair {
            return;
        }
        let Some((a, b)) = state.comparison.commit_pair() else {
            return;
        };
        let (a, b) = (a.clone(), b.clone());
        children.push(section_header(
            format!("提交 {} ↔ 提交 {} 的变更", a.short_id, b.short_id),
            palette,
        ));
        if state.compare_changes_loading {
            children.push(note_text("正在比较提交…", palette));
        } else if state.compare_changes.is_empty() {
            children.push(note_text("两个提交之间没有文件变更", palette));
        } else if state.changes_tree {
            let paths: Vec<String> = state
                .compare_changes
                .iter()
                .map(|change| change.path.clone())
                .collect();
            for (index, row) in build_change_tree_rows(&paths).into_iter().enumerate() {
                match row {
                    ChangeTreeRow::Dir { name, depth, .. } => {
                        children.push(tree_dir_row(("compare-dir", index), &name, depth, palette));
                    }
                    ChangeTreeRow::File { path, name, depth } => {
                        if let Some(change) = state
                            .compare_changes
                            .iter()
                            .find(|change| change.path == path)
                        {
                            let selected = matches!(
                                &state.selection,
                                Some(LeftSelection::CompareFile { path }) if path == &change.path
                            );
                            let change_for_click = change.clone();
                            let a_for_click = a.clone();
                            let b_for_click = b.clone();
                            children.push(indented_list_row(
                                ("compare-file-row", index),
                                badge_for_kind(change.kind),
                                badge_color(badge_for_kind(change.kind), palette),
                                name,
                                change.old_path.clone(),
                                selected,
                                depth,
                                palette,
                                cx,
                                move |this, cx| {
                                    this.open_compare_file(
                                        &a_for_click,
                                        &b_for_click,
                                        &change_for_click,
                                        cx,
                                    );
                                },
                            ));
                        }
                    }
                }
            }
        } else {
            for (index, change) in state.compare_changes.iter().enumerate() {
                let selected = matches!(
                    &state.selection,
                    Some(LeftSelection::CompareFile { path }) if path == &change.path
                );
                let change_for_click = change.clone();
                let a_for_click = a.clone();
                let b_for_click = b.clone();
                children.push(list_row(
                    ("compare-file-row", index),
                    badge_for_kind(change.kind),
                    badge_color(badge_for_kind(change.kind), palette),
                    change.path.clone(),
                    change.old_path.clone(),
                    selected,
                    palette,
                    cx,
                    move |this, cx| {
                        this.open_compare_file(&a_for_click, &b_for_click, &change_for_click, cx);
                    },
                ));
            }
        }
        children.push(section_divider(palette));
    }

    #[allow(clippy::too_many_lines)]
    fn push_commit_detail_section(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
        children: &mut Vec<AnyElement>,
    ) {
        let Some(commit) = &state.selected_commit else {
            return;
        };
        let reviewed = self.commit_reviewed(&commit.id);
        let total = state.commit_changes.len();
        let paths: Vec<String> = state
            .commit_changes
            .iter()
            .map(|change| change.path.clone())
            .collect();
        let viewed = self.commit_viewed_count(&commit.id, &paths);
        let commit_for_toggle = commit.clone();
        let parents = if commit.parent_ids.is_empty() {
            "根提交".to_string()
        } else {
            let short_ids: Vec<String> = commit
                .parent_ids
                .iter()
                .map(|id| short_commit_id(id))
                .collect();
            if commit.parent_ids.len() > 1 {
                format!(
                    "合并提交（{} 个父提交）：{}",
                    commit.parent_ids.len(),
                    short_ids.join("、")
                )
            } else {
                short_ids.join("、")
            }
        };
        let summary = if commit.summary.is_empty() {
            "（无提交说明）".to_string()
        } else {
            commit.summary.clone()
        };
        children.push(
            h_flex()
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .gap(px(4.0))
                .items_center()
                .child(toolbar_button(
                    "commit-detail-back",
                    "← 提交日志",
                    false,
                    true,
                    palette,
                    cx,
                    |this, cx| this.close_commit_detail(cx),
                ))
                .child(div().flex_1())
                .child(toolbar_button(
                    "commit-detail-review",
                    if reviewed {
                        "✓ 已审阅"
                    } else {
                        "标记已审阅"
                    },
                    reviewed,
                    true,
                    palette,
                    cx,
                    move |this, cx| this.toggle_commit_reviewed(commit_for_toggle.clone(), cx),
                ))
                .into_any_element(),
        );
        children.push(section_header(format!("提交 {}", commit.short_id), palette));
        children.push(note_text(summary, palette));
        children.push(note_text(
            format!(
                "作者：{} <{}> · 日期：{} UTC",
                commit.author_name,
                commit.author_email,
                crate::updater::utc_date_from_unix_seconds(commit.time)
            ),
            palette,
        ));
        children.push(note_text(format!("父提交：{parents}"), palette));
        if total > 0 {
            children.push(note_text(
                format!(
                    "变更文件：{total} · 已打开 {viewed}/{total}{}",
                    if reviewed { " · 已审阅" } else { "" }
                ),
                palette,
            ));
        }
        if state.commit_changes_loading {
            children.push(note_text("正在读取提交变更…", palette));
        } else if state.commit_changes.is_empty() {
            children.push(note_text("该提交没有文件变更", palette));
        } else if state.changes_tree {
            let paths: Vec<String> = state
                .commit_changes
                .iter()
                .map(|change| change.path.clone())
                .collect();
            for (index, row) in build_change_tree_rows(&paths).into_iter().enumerate() {
                match row {
                    ChangeTreeRow::Dir { name, depth, .. } => {
                        children.push(tree_dir_row(("commit-dir", index), &name, depth, palette));
                    }
                    ChangeTreeRow::File { path, name, depth } => {
                        if let Some(change) = state
                            .commit_changes
                            .iter()
                            .find(|change| change.path == path)
                        {
                            let selected = matches!(
                                &state.selection,
                                Some(LeftSelection::CommitFile { commit_id, path })
                                    if commit_id == &commit.id && path == &change.path
                            );
                            let commit_for_click = commit.clone();
                            let viewed = self.commit_file_viewed(&commit.id, &change.path);
                            children.push(self.render_commit_file_row(
                                commit_for_click,
                                change,
                                index,
                                selected,
                                &name,
                                depth,
                                viewed,
                                palette,
                                cx,
                            ));
                        }
                    }
                }
            }
        } else {
            for (index, change) in state.commit_changes.iter().enumerate() {
                let selected = matches!(
                    &state.selection,
                    Some(LeftSelection::CommitFile { commit_id, path })
                        if commit_id == &commit.id && path == &change.path
                );
                let commit_for_click = commit.clone();
                let viewed = self.commit_file_viewed(&commit.id, &change.path);
                children.push(self.render_commit_file_row(
                    commit_for_click,
                    change,
                    index,
                    selected,
                    &change.path,
                    0,
                    viewed,
                    palette,
                    cx,
                ));
            }
        }
        children.push(section_divider(palette));
    }

    #[allow(clippy::too_many_arguments)]
    fn render_commit_file_row(
        &self,
        commit: CommitInfo,
        change: &TreeChange,
        index: usize,
        selected: bool,
        name: &str,
        depth: usize,
        viewed: bool,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let badge = badge_for_kind(change.kind);
        let change_for_click = change.clone();
        let commit_for_click = commit;
        let display_name = if viewed {
            format!("{name} ✓")
        } else {
            name.to_string()
        };
        indented_list_row(
            ("commit-file-row", index),
            badge,
            badge_color(badge, palette),
            display_name,
            change.old_path.clone(),
            selected,
            depth,
            palette,
            cx,
            move |this, cx| {
                this.open_commit_file(&commit_for_click, &change_for_click, cx);
            },
        )
    }

    #[allow(clippy::too_many_lines)]
    fn render_commit_row(
        &self,
        state: &RepoState,
        commit: &CommitInfo,
        index: usize,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = state
            .selected_commit
            .as_ref()
            .is_some_and(|selected| selected.id == commit.id);
        let picked_a = state
            .comparison
            .picked_a()
            .is_some_and(|picked| picked.id == commit.id);
        let picked_b = state
            .comparison
            .picked_b()
            .is_some_and(|picked| picked.id == commit.id);
        let is_head = state.head.commit.as_deref() == Some(commit.id.as_str());
        let is_merge = commit.parent_ids.len() > 1;
        let reviewed = self.commit_reviewed(&commit.id);
        let weak = cx.weak_entity();
        let commit_for_click = commit.clone();
        let row_bg = if selected {
            palette.blue.opacity(0.18)
        } else {
            palette.sidebar
        };
        let hover_bg = palette.list_hover;
        let mut first_line = h_flex().gap(px(5.0)).items_center().child(
            div()
                .flex_none()
                .text_size(px(10.5))
                .text_color(palette.blue)
                .child(commit.short_id.clone()),
        );
        if is_head {
            first_line = first_line.child(commit_badge("HEAD", palette.blue));
        }
        if is_merge {
            first_line = first_line.child(commit_badge("合并", palette.yellow));
        }
        if reviewed {
            first_line = first_line.child(commit_badge("✓ 已审阅", palette.green));
        }
        first_line = first_line.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(11.5))
                .text_color(palette.foreground)
                .child(commit.summary.clone()),
        );
        let second_line = format!(
            "{} · {}",
            commit.author_name,
            crate::updater::utc_date_from_unix_seconds(commit.time)
        );
        let body = div()
            .id(("commit-row", index))
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .py(px(3.0))
            .cursor_pointer()
            .on_click(
                move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |this, cx| {
                        this.select_commit_from_log(commit_for_click.clone(), cx);
                    });
                },
            )
            .child(first_line)
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(palette.muted_foreground)
                    .truncate()
                    .child(second_line),
            );
        let commit_for_a = commit.clone();
        let commit_for_b = commit.clone();
        div()
            .id(("commit-row-wrap", index))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .bg(row_bg)
            .hover(move |style| style.bg(hover_bg))
            .child(body)
            .child(toolbar_button(
                ("pick-a", index),
                "A",
                picked_a,
                true,
                palette,
                cx,
                move |this, cx| this.on_pick_commit(commit_for_a.clone(), PickSlot::A, cx),
            ))
            .child(toolbar_button(
                ("pick-b", index),
                "B",
                picked_b,
                true,
                palette,
                cx,
                move |this, cx| this.on_pick_commit(commit_for_b.clone(), PickSlot::B, cx),
            ))
            .into_any_element()
    }

    // ---- 欢迎页与中间区域 -------------------------------------------------

    fn render_welcome(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .bg(palette.background)
            .child(
                div()
                    .text_size(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.foreground)
                    .child(APP_NAME),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(palette.muted_foreground)
                    .child("打开 Git 仓库浏览更改与历史，或选择两个文件进行比较"),
            )
            .child(
                h_flex()
                    .gap(px(10.0))
                    .child(welcome_button(
                        "welcome-repo",
                        "打开仓库",
                        "Ctrl+Shift+O",
                        true,
                        palette,
                        cx,
                        |this, cx| this.prompt_repository(cx),
                    ))
                    .child(welcome_button(
                        "welcome-compare",
                        "比较两个文件",
                        "Ctrl+O",
                        false,
                        palette,
                        cx,
                        |this, cx| this.prompt_compare_files(cx),
                    ))
                    .child(welcome_button(
                        "welcome-samples",
                        "打开示例",
                        "内置示例对",
                        false,
                        palette,
                        cx,
                        |this, cx| this.open_samples(cx),
                    )),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.muted_foreground)
                    .child("命令行：review-workbench.exe <目录> 或 review-workbench.exe <left> <right>"),
            )
            .into_any_element()
    }

    // ---- 状态栏 -----------------------------------------------------------

    fn render_status_bar(&self, scale: f32, cx: &mut Context<Self>) -> StatusBar {
        let gpu_name = self.gpu_name.lock().ok().and_then(|guard| guard.clone());
        let reader_info = if self.reader_active() {
            let view = self.file_view.read(cx);
            view.document().map(|doc| {
                let meta = status::side_meta_text(false, doc);
                (
                    view.path().to_string(),
                    format!("{} 行", doc.line_count()),
                    meta,
                    if view.show_blame() { "Blame" } else { "阅读" }.to_string(),
                )
            })
        } else {
            None
        };
        let (file, stats, left_meta, right_meta) =
            if let Some((path, lines, meta, mode)) = reader_info {
                (path, lines, meta, mode)
            } else {
                match &self.current {
                    Some(current) => {
                        let stats = self
                            .diff_view
                            .read(cx)
                            .model()
                            .diff()
                            .map(|diff| status::stats_text(&diff.stats))
                            .unwrap_or_else(|| "—".to_string());
                        (
                            current.path.clone(),
                            stats,
                            status::side_meta_text(current.binary, &current.left),
                            status::side_meta_text(current.binary, &current.right),
                        )
                    }
                    None => (
                        "—".to_string(),
                        "—".to_string(),
                        "—".to_string(),
                        "—".to_string(),
                    ),
                }
            };
        let eol_note = if self.reader_active() {
            None
        } else {
            self.current
                .as_ref()
                .and_then(|current| current.eol_note.as_ref())
                .map(|_| "EOL: 已忽略")
        };
        let data = StatusBarData {
            file: &file,
            stats: &stats,
            left_meta: &left_meta,
            right_meta: &right_meta,
            scale,
            gpu_name: gpu_name.as_deref(),
            task: &self.task_state,
            message: &self.status_message,
            message_is_error: self.status_is_error,
            eol_note,
            recovery: self.app.recovery_badge.as_deref(),
        };
        status::render_status_bar(data, cx.theme())
    }

    fn render_center(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        match &self.workspace {
            Workspace::Welcome => self.render_welcome(palette, cx),
            Workspace::Repo(state) if state.tab == LeftTab::Files && state.open_file.is_some() => {
                self.render_file_reader(state, palette, cx)
            }
            Workspace::Compare(_) | Workspace::Repo(_) | Workspace::Session(_) => {
                if self.current.is_some() {
                    crate::frame_stats::note_diff_rendered();
                }
                let mut column = div()
                    .size_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .flex()
                    .flex_col();
                if let Some(bar) = self.render_commit_review_bar(palette, cx) {
                    column = column.child(bar);
                }
                column
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .w_full()
                            .child(self.diff_view.clone()),
                    )
                    .into_any_element()
            }
        }
    }

    /// 提交后本地审核条：显示当前正在审阅的提交、文件进度与上下文件 / 已审阅切换。
    #[allow(clippy::too_many_lines)]
    fn render_commit_review_bar(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Workspace::Repo(state) = &self.workspace else {
            return None;
        };
        let commit = state.selected_commit.as_ref()?;
        let Some(LeftSelection::CommitFile { commit_id, path }) = &state.selection else {
            return None;
        };
        if commit_id != &commit.id {
            return None;
        }
        let total = state.commit_changes.len();
        let index = state.commit_changes.iter().position(|change| {
            change.path == *path || change.old_path.as_deref() == Some(path.as_str())
        })?;
        let paths: Vec<String> = state
            .commit_changes
            .iter()
            .map(|change| change.path.clone())
            .collect();
        let viewed = self.commit_viewed_count(&commit.id, &paths);
        let reviewed = self.commit_reviewed(&commit.id);
        let summary = if commit.summary.is_empty() {
            "（无提交说明）".to_string()
        } else {
            commit.summary.clone()
        };
        let short = commit.short_id.clone();
        let commit_for_toggle = commit.clone();
        let has_prev = index > 0;
        let has_next = index + 1 < total;
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .h(px(32.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .bg(palette.title_bar)
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.foreground)
                        .child(format!("审阅提交 {short}")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(palette.muted_foreground)
                        .child(summary),
                )
                .child(toolbar_button(
                    "commit-review-prev",
                    "上一文件",
                    false,
                    has_prev,
                    palette,
                    cx,
                    |this, cx| this.review_step_file(-1, cx),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .text_color(palette.muted_foreground)
                        .child(format!("文件 {}/{}", index + 1, total)),
                )
                .child(toolbar_button(
                    "commit-review-next",
                    "下一文件",
                    false,
                    has_next,
                    palette,
                    cx,
                    |this, cx| this.review_step_file(1, cx),
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .text_color(palette.muted_foreground)
                        .child(format!("已打开 {viewed}/{total}")),
                )
                .child(toolbar_button(
                    "commit-review-toggle",
                    if reviewed {
                        "✓ 已审阅"
                    } else {
                        "标记已审阅"
                    },
                    reviewed,
                    true,
                    palette,
                    cx,
                    move |this, cx| this.toggle_commit_reviewed(commit_for_toggle.clone(), cx),
                ))
                .child(toolbar_button(
                    "commit-review-detail",
                    "提交详情",
                    false,
                    true,
                    palette,
                    cx,
                    |this, cx| this.open_commit_detail(cx),
                ))
                .into_any_element(),
        )
    }
}

/// 分组标题（带计数）。
/// 提交行内的小徽标（HEAD / 合并 / 已审阅）。
fn commit_badge(label: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .h(px(14.0))
        .px(px(4.0))
        .rounded(px(3.0))
        .bg(color.opacity(0.18))
        .flex()
        .items_center()
        .text_size(px(9.0))
        .line_height(px(14.0))
        .text_color(color)
        .child(label.into())
        .into_any_element()
}

/// 提交 ID 的前 7 位短写（父提交等仅保存完整哈希的位置使用）。
fn short_commit_id(id: &str) -> String {
    id.chars().take(7).collect()
}

fn group_header(group: &StatusGroup, palette: UiPalette) -> AnyElement {
    section_header(format!("{}（{}）", group.label, group.files.len()), palette)
}

/// 小节分隔线。
fn section_divider(palette: UiPalette) -> AnyElement {
    div()
        .mx(px(8.0))
        .my(px(4.0))
        .h(px(1.0))
        .bg(palette.border)
        .into_any_element()
}

/// 欢迎页大按钮。
#[allow(clippy::too_many_arguments)]
fn welcome_button<F>(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    primary: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
{
    let bg = if primary {
        palette.blue.opacity(0.85)
    } else {
        palette.secondary
    };
    let hover_bg = palette.list_hover;
    let weak = cx.weak_entity();
    div()
        .id(id)
        .w(px(190.0))
        .h(px(54.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(palette.border)
        .bg(bg)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(
            move |_event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let _ = weak.update(cx, |this, cx| handler(this, cx));
            },
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.foreground)
                .child(label),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(palette.muted_foreground)
                .child(hint),
        )
        .into_any_element()
}

impl Render for Workbench {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        if (scale - self.last_scale_factor).abs() > 0.001 {
            tracing::info!(
                target: "workbench",
                "scale factor changed: {:.2} -> {:.2}",
                self.last_scale_factor,
                scale
            );
            self.last_scale_factor = scale;
        }
        let palette = UiPalette::from_theme(cx.theme());
        // 打开新仓库：清空上次仓库残留的文件筛选输入框（set_value 不触发 Change，需手动同步状态）。
        if self.file_filter_reset_pending {
            self.file_filter_reset_pending = false;
            let input = self.file_filter_input.clone();
            input.update(cx, |state, cx| {
                if !state.value().is_empty() {
                    state.set_value("", window, cx);
                }
            });
        }
        if self.feedback_reset_pending {
            self.feedback_reset_pending = false;
            let body = self.feedback_body.clone();
            body.update(cx, |state, cx| {
                if !state.value().is_empty() {
                    state.set_value("", window, cx);
                }
            });
        }
        let title_bar = self.render_title_bar(palette, cx);
        let top_bar = self.render_top_bar(cx);
        let picker_panel = self.render_session_picker_panel(palette, cx);
        let center = self.render_center(palette, cx);
        let body = if matches!(self.workspace, Workspace::Welcome) {
            div()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .child(center)
        } else {
            let left_panel = self.render_left_panel(cx);
            let left_visible = !self.left_collapsed;
            let right_visible = self.review_panel_visible;
            // 右侧 Review 面板只在会话模式存在；比较 / 仓库模式让 Diff / 阅读区占满宽度。
            let split = h_resizable("workbench-main-split")
                .with_state(&self.split_state)
                .child(
                    resizable_panel()
                        .size(px(300.0))
                        .size_range(px(220.0)..px(640.0))
                        .fixed()
                        .visible(left_visible)
                        .child(left_panel),
                )
                .child(
                    resizable_panel()
                        .size_range(px(320.0)..px(10_000.0))
                        .child(center),
                );
            let split = match &self.workspace {
                Workspace::Session(state) => {
                    let right_panel = self.render_review_column(state, palette, cx);
                    split.child(
                        resizable_panel()
                            .size(px(440.0))
                            .size_range(px(360.0)..px(760.0))
                            .fixed()
                            .visible(right_visible)
                            .child(right_panel),
                    )
                }
                _ => split,
            };
            div()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .child(split)
        };
        let input_bar = self.input_bar.render(cx);
        let status_bar = self.render_status_bar(scale, cx);
        let overlay = self.render_top_overlay(palette, window, cx);
        let weak = cx.weak_entity();
        let mut root = div()
            .id("workbench-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .text_color(palette.foreground)
            .key_context("Workbench")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_open_compare))
            .on_action(cx.listener(Self::on_open_repository))
            .on_action(cx.listener(Self::on_open_samples))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_toggle_left_panel))
            .on_action(cx.listener(Self::on_focus_panel))
            .on_action(cx.listener(Self::on_focus_diff))
            .on_action(cx.listener(Self::on_open_go_to_line))
            .on_action(cx.listener(Self::on_open_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .on_action(cx.listener(Self::on_close_input))
            .on_action(cx.listener(Self::on_increase_font))
            .on_action(cx.listener(Self::on_decrease_font))
            .on_action(cx.listener(Self::on_reset_font))
            .on_action(cx.listener(Self::on_toggle_review_panel))
            .on_action(cx.listener(Self::on_open_palette_shortcut))
            .on_action(cx.listener(Self::on_open_help_shortcut))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_quick_open))
            .capture_key_down(
                move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |this, cx| this.on_root_key_down(event, window, cx));
                },
            )
            .child(title_bar)
            .child(top_bar);
        if let Some(picker_panel) = picker_panel {
            root = root.child(picker_panel);
        }
        root = root.child(body);
        if let Some(input_bar) = input_bar {
            root = root.child(input_bar);
        }
        root = root.child(status_bar);
        if let Some(overlay) = overlay {
            root = root.child(overlay);
        }
        if let Some(toast) = self.render_toast(palette) {
            root = root.child(toast);
        }
        root
    }
}

impl Workbench {
    /// 轻量 Toast：悬浮在状态栏上方居中的提示胶囊，自动消失。
    fn render_toast(&self, palette: UiPalette) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(52.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("workbench-toast")
                        .px(px(14.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .bg(palette.title_bar)
                        .border_1()
                        .border_color(palette.blue.opacity(0.70))
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(palette.foreground)
                        .child(toast.text.clone()),
                )
                .into_any_element(),
        )
    }

    /// 当前最上层覆盖层（命令面板 > 设置 > 帮助 > Apply > 导出 / 导入 > Blame 提交右键菜单），仅渲染一个。
    fn render_top_overlay(
        &self,
        palette: UiPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(element) = self.render_palette_overlay(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_settings_overlay(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_about_overlay(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_help_overlay(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_feedback_overlay(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_apply_overlay(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_export_dialog(palette, cx) {
            return Some(element);
        }
        if let Some(element) = self.render_import_result_dialog(palette, cx) {
            return Some(element);
        }
        self.render_blame_commit_menu(palette, window, cx)
    }

    /// Blame 列右键菜单：查看提交历史与变更、查看本文件在该提交中的 Diff、复制完整提交 ID。
    #[allow(clippy::too_many_lines)]
    fn render_blame_commit_menu(
        &self,
        palette: UiPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.blame_commit_menu.as_ref()?;
        let viewport = window.viewport_size();
        let width = 300.0_f32;
        let x = menu.x.min(viewport.width.as_f32() - width - 8.0).max(8.0);
        let y = (menu.y).min(viewport.height.as_f32() - 184.0).max(8.0);
        let summary = if menu.summary.is_empty() {
            "（无提交说明）".to_string()
        } else {
            menu.summary.clone()
        };
        let panel = div()
            .id("blame-commit-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .flex()
            .flex_col()
            .bg(palette.title_bar)
            .border_1()
            .border_color(palette.border)
            .rounded(px(6.0))
            .py(px(4.0))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.blue)
                                    .child(format!("提交 {}", menu.short_commit)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(palette.muted_foreground)
                                    .child(format!("作者：{}", menu.author)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(palette.foreground.opacity(0.85))
                            .child(summary),
                    ),
            )
            .child(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(palette.border))
            .child(blame_menu_item(
                "blame-menu-commit",
                "查看提交记录与变更（历史）",
                palette,
                cx,
                |this, window, cx| this.activate_blame_commit_menu(false, window, cx),
            ))
            .child(blame_menu_item(
                "blame-menu-file-diff",
                "查看本文件在该提交中的 Diff",
                palette,
                cx,
                |this, window, cx| this.activate_blame_commit_menu(true, window, cx),
            ))
            .child(blame_menu_item(
                "blame-menu-copy-id",
                "复制完整提交 ID",
                palette,
                cx,
                |this, window, cx| this.copy_blame_commit_id(window, cx),
            ));
        Some(
            div()
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .child(
                    div()
                        .id("blame-menu-backdrop")
                        .absolute()
                        .left_0()
                        .top_0()
                        .size_full()
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.close_blame_commit_menu_with_focus(window, cx);
                        })),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}

impl Workbench {
    // ---- Files 标签页（仓库文件树 + 阅读 / Blame） ----------------------------

    fn render_files_tab(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.visible_file_rows();
        let mut column = div()
            .id("files-tab")
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col();
        column = column.child(
            div().flex_none().px(px(8.0)).py(px(6.0)).child(
                h_flex()
                    .w_full()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(Input::new(&self.file_filter_input).w_full().h(px(26.0))),
                    )
                    .child(toolbar_button(
                        "files-changed-only",
                        format!("仅改动 {}", state.changed_file_count),
                        state.changed_only,
                        true,
                        palette,
                        cx,
                        |this, cx| this.toggle_changed_only_filter(cx),
                    )),
            ),
        );
        if state.file_entries.is_empty() {
            return column
                .child(note_text("仓库中没有可列出的文件", palette))
                .into_any_element();
        }
        if rows.is_empty() {
            let message = if !state.file_filter.trim().is_empty() {
                format!("没有匹配「{}」的文件", state.file_filter.trim())
            } else if state.changed_only {
                "当前没有改动的文件".to_string()
            } else {
                "没有匹配的文件".to_string()
            };
            return column.child(note_text(message, palette)).into_any_element();
        }
        let row_count = rows.len();
        let processor = cx.processor(
            move |this: &mut Self,
                  range: std::ops::Range<usize>,
                  _window: &mut Window,
                  cx: &mut Context<Self>| {
                let (open_path, cursor) = match &this.workspace {
                    Workspace::Repo(state) => (
                        state.open_file.as_ref().map(|open| open.path.clone()),
                        state.tree_cursor,
                    ),
                    _ => (None, None),
                };
                range
                    .map(|index| {
                        let row = &rows[index];
                        this.render_file_tree_row(
                            row,
                            index,
                            open_path.as_deref(),
                            cursor == Some(index),
                            palette,
                            cx,
                        )
                    })
                    .collect::<Vec<_>>()
            },
        );
        column
            .child(
                uniform_list("file-tree-list", row_count, processor)
                    .track_scroll(&self.file_tree_scroll)
                    .flex_1()
                    .min_h(px(0.0)),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)]
    fn render_file_tree_row(
        &self,
        row: &FileTreeRow,
        row_index: usize,
        open_path: Option<&str>,
        cursor: bool,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            FileTreeRow::Dir {
                path,
                name,
                depth,
                collapsed,
                badge,
            } => {
                let path_for_click = path.clone();
                let chevron = if *collapsed { "▸" } else { "▾" };
                let bg = if cursor {
                    palette.blue.opacity(0.14)
                } else {
                    palette.sidebar
                };
                let mut el = div()
                    .id(("file-tree-dir", row_index))
                    .w_full()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(8.0 + *depth as f32 * 12.0))
                    .pr(px(10.0))
                    .bg(bg)
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.list_hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.panel_focus.focus(window, cx);
                        this.set_tree_cursor(Some(row_index), cx);
                        this.on_file_tree_dir_clicked(path_for_click.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .w(px(10.0))
                            .text_size(px(10.0))
                            .text_color(palette.muted_foreground)
                            .child(chevron),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.foreground)
                            .child(name.clone()),
                    );
                if let Some(badge) = badge {
                    el = el.child(tree_badge(badge, palette));
                }
                el.into_any_element()
            }
            FileTreeRow::File {
                path,
                name,
                depth,
                badge,
            } => {
                let path_for_click = path.clone();
                let selected = open_path == Some(path.as_str());
                let bg = if selected {
                    palette.blue.opacity(0.22)
                } else if cursor {
                    palette.blue.opacity(0.14)
                } else {
                    palette.sidebar
                };
                let hover_bg = if selected {
                    palette.blue.opacity(0.34)
                } else {
                    palette.list_hover
                };
                let name_color = palette.foreground.opacity(0.86);
                let mut el = div()
                    .id(("file-tree-file", row_index))
                    .w_full()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(8.0 + *depth as f32 * 12.0 + 14.0))
                    .pr(px(10.0))
                    .bg(bg)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.panel_focus.focus(window, cx);
                        this.set_tree_cursor(Some(row_index), cx);
                        this.on_file_tree_file_clicked(path_for_click.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(name_color)
                            .child(name.clone()),
                    );
                if let Some(badge) = badge {
                    el = el.child(tree_badge(badge, palette));
                }
                el.into_any_element()
            }
            FileTreeRow::SearchFile {
                path,
                name,
                parent,
                badge,
            } => {
                let path_for_click = path.clone();
                let selected = open_path == Some(path.as_str());
                let bg = if selected {
                    palette.blue.opacity(0.22)
                } else if cursor {
                    palette.blue.opacity(0.14)
                } else {
                    palette.sidebar
                };
                let hover_bg = if selected {
                    palette.blue.opacity(0.34)
                } else {
                    palette.list_hover
                };
                let mut el = div()
                    .id(("file-tree-search", row_index))
                    .w_full()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(12.0))
                    .pr(px(10.0))
                    .bg(bg)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.panel_focus.focus(window, cx);
                        this.set_tree_cursor(Some(row_index), cx);
                        this.on_file_tree_file_clicked(path_for_click.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(180.0))
                            .truncate()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground.opacity(0.9))
                            .child(name.clone()),
                    );
                if !parent.is_empty() {
                    el = el.child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(palette.muted_foreground)
                            .child(parent.clone()),
                    );
                } else {
                    el = el.child(div().flex_1());
                }
                if let Some(badge) = badge {
                    el = el.child(tree_badge(badge, palette));
                }
                el.into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_file_reader(
        &self,
        state: &RepoState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(open) = state.open_file.as_ref() else {
            return div().size_full().into_any_element();
        };
        let doc_meta = self
            .file_view
            .read(cx)
            .document()
            .map(|doc| {
                format!(
                    "{} · {} 行",
                    status::side_meta_text(false, doc),
                    doc.line_count()
                )
            })
            .unwrap_or_default();
        let badge = state.file_badge(&open.path);
        let mut header = h_flex()
            .h(px(36.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(8.0))
            .items_center()
            .bg(palette.title_bar)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_none()
                    .max_w(px(430.0))
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.foreground)
                    .child(open.path.clone()),
            );
        if let Some(badge) = badge {
            header = header.child(tree_badge(badge, palette));
        }
        if !doc_meta.is_empty() {
            header = header.child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child(doc_meta),
            );
        }
        if open.from_head {
            header = header.child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.yellow)
                    .child("工作区已删除，显示 HEAD 版本"),
            );
        }
        header = header
            .child(div().flex_1())
            .child(toolbar_button(
                "file-mode-read",
                FileViewMode::Read.label(),
                open.mode == FileViewMode::Read,
                true,
                palette,
                cx,
                |this, cx| this.set_open_file_mode(FileViewMode::Read, cx),
            ))
            .child(toolbar_button(
                "file-mode-blame",
                FileViewMode::Blame.label(),
                open.mode == FileViewMode::Blame,
                true,
                palette,
                cx,
                |this, cx| this.set_open_file_mode(FileViewMode::Blame, cx),
            ));
        // 重命名的旧路径等只有文件树徽标、没有状态条目：不显示「查看差异」避免点击后报错。
        if badge.is_some()
            && crate::repo_files::find_status_file(&state.groups, &open.path).is_some()
        {
            header = header.child(toolbar_button(
                "file-open-diff",
                "查看差异",
                false,
                true,
                palette,
                cx,
                |this, cx| this.open_diff_for_open_file(cx),
            ));
        }
        header = header.child(toolbar_button(
            "file-open-history",
            "历史",
            false,
            true,
            palette,
            cx,
            |this, cx| this.open_file_history_for_reader(cx),
        ));
        header = header.child(toolbar_button(
            "file-copy-path",
            "复制路径",
            false,
            true,
            palette,
            cx,
            |this, cx| this.copy_open_file_path(cx),
        ));
        header = header.child(toolbar_button(
            "file-close",
            "关闭",
            false,
            true,
            palette,
            cx,
            |this, cx| this.close_open_file(cx),
        ));
        div()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(header.into_any_element())
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .child(self.file_view.clone()),
            )
            .into_any_element()
    }
}

/// Blame 提交右键菜单中的一行操作项。
fn blame_menu_item<F>(
    id: &'static str,
    label: &'static str,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: F,
) -> AnyElement
where
    F: Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
{
    div()
        .id(id)
        .w_full()
        .h(px(28.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(palette.foreground)
        .hover(move |style| style.bg(palette.list_hover))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            handler(this, window, cx);
        }))
        .child(label)
        .into_any_element()
}

/// 文件树变更徽标（`A` 绿 / `M` 黄 / `D` 红 / `R` 蓝 / `U` 红 / `?` 蓝）。
fn tree_badge(badge: &'static str, palette: UiPalette) -> AnyElement {
    let color = match badge {
        "A" => palette.green,
        "M" => palette.yellow,
        "D" | "U" => palette.red,
        "R" | "?" => palette.blue,
        _ => palette.muted_foreground,
    };
    div()
        .flex_none()
        .w(px(14.0))
        .flex()
        .justify_end()
        .text_size(px(10.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(badge.to_string())
        .into_any_element()
}
