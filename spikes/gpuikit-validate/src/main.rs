extern crate gpui_kit as gpui;

use std::{collections::HashMap, sync::Arc};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _, Theme, ThemeMode,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffInlineUnit, DiffMode, DiffState},
    h_flex,
    input::{Editor, EditorState, TabSize, Textarea, TextareaState},
    list::ListItem,
    resizable::{h_resizable, resizable_panel},
    status_bar::StatusBar,
    tab::{Tab, TabBar},
    tree::{TreeItem, TreeState, tree},
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window,
    WindowBounds, WindowOptions, div, prelude::FluentBuilder as _, px, size,
};
use gpui_kit::TaskExt as _;

#[derive(Clone, Copy, Debug)]
enum Badge {
    Added,
    Modified,
    Deleted,
    Renamed,
}

fn badge_letter(status: Badge) -> (&'static str, fn(&Theme) -> gpui_kit::Hsla) {
    match status {
        Badge::Added => ("A", |theme| theme.green),
        Badge::Modified => ("M", |theme| theme.yellow),
        Badge::Deleted => ("D", |theme| theme.red),
        Badge::Renamed => ("R", |theme| theme.blue),
    }
}

fn status_badge(status: Badge, theme: &Theme) -> impl IntoElement {
    let (letter, color) = badge_letter(status);
    div()
        .flex_none()
        .w(px(18.))
        .h(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(color(theme))
        .text_color(theme.background)
        .text_xs()
        .child(letter)
}

fn build_tree() -> (Vec<TreeItem>, Arc<HashMap<String, Badge>>) {
    use Badge::*;
    let spec: Vec<(&str, Vec<(&str, Badge)>)> = vec![
        (
            "crates/core/",
            vec![
                ("session.rs", Modified),
                ("version.rs", Added),
                ("snapshot.rs", Modified),
                ("annotation.rs", Added),
                ("anchor.rs", Modified),
            ],
        ),
        (
            "crates/ui/",
            vec![
                ("panes.rs", Added),
                ("diff_view.rs", Modified),
                ("review_panel.rs", Modified),
                ("theme.rs", Renamed),
            ],
        ),
        (
            "crates/diff-engine/",
            vec![
                ("line_diff.rs", Modified),
                ("word_diff.rs", Modified),
                ("char_diff.rs", Added),
                ("hunks.rs", Deleted),
            ],
        ),
        (
            "crates/git-backend/",
            vec![
                ("repository.rs", Modified),
                ("worktree.rs", Added),
                ("patch.rs", Modified),
            ],
        ),
        (
            "src/",
            vec![
                ("main.rs", Modified),
                ("app.rs", Added),
                ("review/engine.rs", Modified),
                ("review/mod.rs", Added),
                ("review/ai.rs", Renamed),
                ("review/export.rs", Added),
            ],
        ),
        (
            "src/ui/",
            vec![
                ("layout.rs", Added),
                ("tree.rs", Modified),
                ("editor.rs", Modified),
                ("palette.rs", Added),
                ("icons.rs", Renamed),
            ],
        ),
        (
            "docs/",
            vec![("architecture.md", Added), ("diff-model.md", Modified), ("review-flow.md", Added)],
        ),
        (
            "tests/",
            vec![("diff_model.rs", Added), ("anchors.rs", Modified), ("e2e_review.rs", Deleted)],
        ),
    ];

    let mut statuses = HashMap::new();
    let mut items = Vec::new();
    for (folder, files) in spec {
        let mut children = Vec::new();
        for (name, status) in files {
            let path = format!("{folder}{name}");
            statuses.insert(path.clone(), status);
            children.push(TreeItem::new(path, SharedString::from(name)));
        }
        items.push(
            TreeItem::new(folder, SharedString::from(folder.trim_end_matches('/')))
                .folder(true)
                .expanded(true)
                .children(children),
        );
    }
    (items, Arc::new(statuses))
}

struct Workbench {
    diff: Entity<DiffState>,
    editor: Entity<EditorState>,
    review_input: Entity<TextareaState>,
    tree: Entity<TreeState>,
    statuses: Arc<HashMap<String, Badge>>,
    center_tab: usize,
    last_action: SharedString,
}

#[derive(Clone, Copy, Default)]
struct StartupOptions {
    editor_tab: bool,
    unified: bool,
}

impl Workbench {
    fn new(window: &mut Window, cx: &mut Context<Self>, options: StartupOptions) -> Self {
        window.set_window_title("AI Code Review Workbench - GPUI Kit 1.0.0 Spike");
        Theme::change(ThemeMode::Dark, Some(window), cx);

        let files: Vec<DiffFile> = DiffFile::parse(include_str!("../assets/engine.diff"))
            .expect("generated patch parses")
            .into_iter()
            .map(|file| file.with_language("rust"))
            .collect();
        let mode = if options.unified { DiffMode::Unified } else { DiffMode::Split };
        let diff = cx.new(|cx| {
            DiffState::new(files, cx)
                .with_mode(mode)
                .with_context_lines(None)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });

        let code = include_str!("../assets/modified.rs");
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("rust")
                .line_number(true)
                .indent_guides(true)
                .soft_wrap(false)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .default_value(code)
        });

        let review_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .default_value("这里应该使用异步处理")
                .placeholder("写下你的批注…")
        });

        let (items, statuses) = build_tree();
        let tree = cx.new(|cx| TreeState::new(cx).items(items));

        Self {
            diff,
            editor,
            review_input,
            tree,
            statuses,
            center_tab: if options.editor_tab { 1 } else { 0 },
            last_action: SharedString::from("尚未决策"),
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let statuses = self.statuses.clone();
        let tree_view = tree(&self.tree, move |ix, entry, _selected, _window, cx| {
            let theme = cx.theme();
            let indent = 6. + entry.depth() as f32 * 14.;
            let status = statuses.get(entry.item().id.as_ref()).copied();
            let chevron = if entry.is_folder() {
                if entry.is_expanded() {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                }
            } else {
                IconName::ChevronRight
            };
            let icon_color = if entry.is_folder() {
                theme.yellow
            } else {
                theme.blue
            };
            ListItem::new(ix)
                .h(px(28.))
                .py_0()
                .px_0()
                .child(
                    h_flex()
                        .w_full()
                        .h_full()
                        .pl(px(indent))
                        .pr(px(8.))
                        .gap_1()
                        .items_center()
                        .when(entry.is_folder(), |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .size(px(14.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(theme.muted_foreground)
                                    .child(chevron),
                            )
                        })
                        .when(!entry.is_folder(), |this| this.child(div().w(px(14.)).flex_none()))
                        .child(
                            div()
                                .flex_none()
                                .size(px(14.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(icon_color)
                                .child(if entry.is_folder() {
                                    IconName::Folder
                                } else {
                                    IconName::FileText
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_family(if entry.is_folder() {
                                    theme.font_family.clone()
                                } else {
                                    theme.mono_font_family.clone()
                                })
                                .child(entry.item().label.clone()),
                        )
                        .when_some(status, |this, status| {
                            this.child(status_badge(status, theme))
                        }),
                )
        });

        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h_10()
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().text_sm().font_semibold().child("Changed Files"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} files", self.statuses.len())),
                    ),
            )
            .child(div().flex_1().min_h_0().child(tree_view))
    }

    fn render_center(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let split = self.diff.read(cx).mode() == DiffMode::Split;
        let tab_bar = TabBar::new("center-tabs")
            .underline()
            .selected_index(self.center_tab)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.center_tab = *ix;
                cx.notify();
            }))
            .child(Tab::new().label("Diff · Side-by-side"))
            .child(Tab::new().label("Editor · Read-only Code"));

        let content = if self.center_tab == 0 {
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    Diff::new(&self.diff)
                        .line_number(true)
                        .syntax_highlight(true)
                        .header_visible(true)
                        .sticky_header(true)
                        .hover_highlight(gpui_kit::component::diff::DiffHoverHighlight::Both),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    Editor::new(&self.editor)
                        .flex_1()
                        .h(gpui_kit::relative(1.))
                        .bordered(false)
                        .readonly(true),
                )
                .into_any_element()
        };

        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .h_10()
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(tab_bar)
                    .child(div().flex_1())
                    .when(self.center_tab == 0, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(if split {
                                    "Split · Word inline diff · Syntect Rust"
                                } else {
                                    "Unified · Word inline diff · Syntect Rust"
                                }),
                        )
                        .child(
                            Button::new("toggle-diff-mode")
                                .small()
                                .ghost()
                                .label(if split {
                                    "Switch to Unified"
                                } else {
                                    "Switch to Split"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let next = if this.diff.read(cx).mode() == DiffMode::Split {
                                        DiffMode::Unified
                                    } else {
                                        DiffMode::Split
                                    };
                                    this.diff.update(cx, |state, cx| state.set_mode(next, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.center_tab == 1, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("src/review/engine.rs · 5,102 lines · read-only"),
                        )
                    }),
            )
            .child(content)
    }

    fn render_review_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let decision_color = if self.last_action.as_ref() == "尚未决策" {
            cx.theme().muted_foreground
        } else {
            cx.theme().green
        };
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(cx.theme().sidebar)
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h_10()
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(IconName::Bot)
                    .child(div().text_sm().font_semibold().child("Review Panel")),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .gap_3()
                    .child(
                        div()
                            .p_3()
                            .rounded(px(6.))
                            .bg(cx.theme().group_box)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().text_sm().font_semibold().child("AI 批注"))
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(3.))
                                            .bg(cx.theme().warning)
                                            .text_color(cx.theme().background)
                                            .text_xs()
                                            .child("中等置信度"),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("src/review/engine.rs:42"),
                                    ),
                            )
                            .child(
                                div()
                                    .mt_2()
                                    .text_sm()
                                    .text_color(cx.theme().foreground)
                                    .child("这里应该使用异步处理。`run` 在 UI 线程上执行了阻塞式汇总，建议改为 async 并由后台执行器调度。"),
                            )
                            .child(
                                div()
                                    .mt_2()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("AI 技术评估：Accept · 置信度 0.82 · 依据：async_runtime_1 + render_path_3"),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_xs().font_semibold().child("批注内容（多行输入）"))
                            .child(
                                Textarea::new(&self.review_input)
                                    .h(px(112.))
                                    .aria_label("批注内容"),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                Button::new("accept-ai")
                                    .primary()
                                    .w_full()
                                    .label("接受 AI 建议")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.last_action = SharedString::from("已接受 AI 建议：改为异步处理");
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("keep-original")
                                    .outline()
                                    .w_full()
                                    .label("坚持原始批注")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.last_action = SharedString::from("坚持原始批注：保留人工判断");
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("ask-explain")
                                    .ghost()
                                    .w_full()
                                    .label("要求进一步解释")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.last_action = SharedString::from("要求进一步解释：等待 AI 回复");
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .p_2()
                            .rounded(px(6.))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .text_color(decision_color)
                            .child(format!("当前决策：{}", self.last_action)),
                    ),
            )
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("workbench")
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_flex()
                    .h(px(48.))
                    .flex_none()
                    .px_4()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .text_color(cx.theme().primary)
                            .child(IconName::Bot),
                    )
                    .child(div().text_base().font_semibold().child("AI Code Review Workbench"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("GPUI Kit 1.0.0 · Windows 11 x64 · Dark theme"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("3 panes · resizable"),
                    ),
            )
            .child(
                div().flex_1().min_h_0().min_w_0().child(
                    h_resizable("workbench-panes")
                        .child(
                            resizable_panel()
                                .size(px(290.))
                                .size_range(px(200.)..px(460.))
                                .child(self.render_sidebar(cx)),
                        )
                        .child(
                            resizable_panel()
                                .size_range(px(420.)..px(1400.))
                                .child(self.render_center(cx)),
                        )
                        .child(
                            resizable_panel()
                                .size(px(340.))
                                .size_range(px(280.)..px(560.))
                                .child(self.render_review_panel(cx)),
                        ),
                ),
            )
            .child(
                StatusBar::new()
                    .left("main · working tree")
                    .left(
                        h_flex()
                            .gap_2()
                            .child("Added 13")
                            .child("Deleted 2")
                            .child("Modified 15")
                            .child("Renamed 3"),
                    )
                    .right("Review Progress 0 / 33")
                    .right("UTF-8 · LF · Rust"),
            )
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let startup = StartupOptions {
        editor_tab: args.iter().any(|arg| arg == "--editor"),
        unified: args.iter().any(|arg| arg == "--unified"),
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workbench::new(window, cx, startup))
            })
            .detach_and_log_err(cx);
        });
}
