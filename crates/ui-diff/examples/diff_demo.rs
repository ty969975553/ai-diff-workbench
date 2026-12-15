//! Diff Viewer 冒烟演示：打开两个文件并在双栏 Diff Viewer 中比较。
//!
//! 用法：`cargo run -p rw-ui-diff --example diff_demo -- <left> <right>`
//!
//! 演示在后台线程计算 Diff 与两侧语法高亮（`SyntaxHighlighter::highlight_document`），
//! 完成后回到 UI 线程注入 [`DiffView`]。

extern crate gpui_kit as gpui;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use gpui::{
    AppContext as _, Bounds, Context, Entity, ParentElement as _, QuitMode, Render, Styled as _,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};
use gpui_kit::TaskExt as _;
use gpui_kit::component::{Theme, ThemeMode};
use rw_diff_engine::{
    DiffOptions, FileStatus, HighlightedDocument, MAX_SYNTAX_LINE_LIMIT, SyntaxHighlighter,
    TextDocument, diff_file,
};
use rw_ui_diff::{DiffDisplayMode, DiffSide, DiffView, bind_keys};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        let _ = std::io::stderr().write_all(b"usage: diff_demo <left> <right>\n");
        std::process::exit(2);
    }
    let left_path = args[0].clone();
    let right_path = args[1].clone();
    let mode = match args.get(2).map(String::as_str) {
        Some("unified") => DiffDisplayMode::Unified,
        Some("independent") => DiffDisplayMode::Independent,
        _ => DiffDisplayMode::SideBySide,
    };
    let left_doc = match load_document(&left_path) {
        Ok(doc) => Arc::new(doc),
        Err(message) => {
            let _ = std::io::stderr().write_all(message.as_bytes());
            std::process::exit(1);
        }
    };
    let right_doc = match load_document(&right_path) {
        Ok(doc) => Arc::new(doc),
        Err(message) => {
            let _ = std::io::stderr().write_all(message.as_bytes());
            std::process::exit(1);
        }
    };

    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1400.0), px(900.0)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("DiffView Demo".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let left_title = display_name(&left_path);
            let right_title = display_name(&right_path);
            let left_for_window = left_path.clone();
            let right_for_window = right_path.clone();
            let left_for_view = left_doc.clone();
            let right_for_view = right_doc.clone();
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                Theme::change(ThemeMode::Dark, Some(window), cx);
                cx.new(|cx| {
                    DemoView::new(
                        window,
                        cx,
                        DemoInputs {
                            left_path: left_for_window.clone(),
                            right_path: right_for_window.clone(),
                            left_title: left_title.clone(),
                            right_title: right_title.clone(),
                            left: left_for_view.clone(),
                            right: right_for_view.clone(),
                            mode,
                        },
                    )
                })
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

fn load_document(path: &str) -> Result<TextDocument, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("无法读取 {path}: {error}\n"))?;
    TextDocument::from_bytes(&bytes).map_err(|error| format!("无法解码 {path}: {error}\n"))
}

fn display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| path.to_string(), str::to_string)
}

struct DemoInputs {
    left_path: String,
    right_path: String,
    left_title: String,
    right_title: String,
    left: Arc<TextDocument>,
    right: Arc<TextDocument>,
    mode: DiffDisplayMode,
}

struct DemoView {
    diff_view: Entity<DiffView>,
}

impl DemoView {
    fn new(window: &mut Window, cx: &mut Context<Self>, inputs: DemoInputs) -> Self {
        let diff_view = cx.new(|cx| DiffView::new(window, cx));
        diff_view.update(cx, |view, cx| {
            view.set_loading(cx);
            view.focus(window, cx);
        });

        let view_handle = diff_view.clone();
        let background_left = inputs.left.clone();
        let background_right = inputs.right.clone();
        let left_path = inputs.left_path.clone();
        let right_path = inputs.right_path.clone();
        let left_title = inputs.left_title.clone();
        let right_title = inputs.right_title.clone();
        cx.spawn(async move |_this, cx| {
            let computed = cx
                .background_spawn(async move {
                    compute(&left_path, &right_path, &background_left, &background_right)
                })
                .await;
            let (diff, left_syntax, right_syntax) = computed;
            let left = inputs.left;
            let right = inputs.right;
            let path = inputs.right_path.clone();
            let mode = inputs.mode;
            view_handle.update(cx, |view, cx| {
                view.set_diff(diff, left, right, left_title, right_title, path, cx);
                if mode != DiffDisplayMode::SideBySide {
                    view.set_display_mode(mode, cx);
                }
                if let Some(highlighted) = left_syntax {
                    view.set_syntax(DiffSide::Left, highlighted, cx);
                }
                if let Some(highlighted) = right_syntax {
                    view.set_syntax(DiffSide::Right, highlighted, cx);
                }
            });
        })
        .detach();

        Self { diff_view }
    }
}

type Computed = (
    rw_diff_engine::FileDiff,
    Option<HighlightedDocument>,
    Option<HighlightedDocument>,
);

fn compute(
    left_path: &str,
    right_path: &str,
    left: &TextDocument,
    right: &TextDocument,
) -> Computed {
    let options = DiffOptions::default();
    let diff = diff_file(
        right_path,
        None,
        FileStatus::Modified,
        left,
        right,
        &options,
    );
    let syntax = SyntaxHighlighter::new().ok();
    let left_syntax = syntax.as_ref().and_then(|highlighter| {
        highlighter
            .highlight_document(left_path, left, MAX_SYNTAX_LINE_LIMIT)
            .ok()
    });
    let right_syntax = syntax.as_ref().and_then(|highlighter| {
        highlighter
            .highlight_document(right_path, right, MAX_SYNTAX_LINE_LIMIT)
            .ok()
    });
    (diff, left_syntax, right_syntax)
}

impl Render for DemoView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full().child(self.diff_view.clone())
    }
}
