//! 工作台根视图：顶栏、可拖动分栏的左右代码面板、输入栏与状态栏。
//!
//! 负责：
//! - 全局快捷键（`Ctrl+Q`、`Ctrl+1/2`、`F6`、光标 / 翻页、`Ctrl+G`、`Ctrl+F`、
//!   `F3` / `Shift+F3`、`Esc`、字号、`Ctrl+O`）；
//! - 后台加载编排（每个面板的 generation 丢弃过期结果）；
//! - 用户可见状态变化的 INFO 日志（焦点、光标、滚动、查找、字号、跳转行、文件加载、
//!   缩放比例变化）；
//! - 状态栏数据汇总（焦点面板、行列、编码、EOL、字号、缩放比例、GPU、最后消息）。

use std::sync::{Arc, Mutex};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    KeyBinding, ParentElement as _, Render, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, Theme, ThemeMode, h_flex};
use rw_diff_engine::{EolStyle, TextDocument};
use rw_ui_diff::{CodePane, CodePaneEvent};

use crate::cli::{APP_NAME, LaunchMode};
use crate::input_bar::{InputBar, InputMode};
use crate::loader::{self, LoadCompleted, LoadRequest};
use crate::samples::{DemoVariant, SampleKind};
use crate::status;

gpui_kit::actions!(
    workbench,
    [
        Quit,
        FocusLeft,
        FocusRight,
        ToggleFocus,
        MoveCursorUp,
        MoveCursorDown,
        MovePageUp,
        MovePageDown,
        MoveToFirstLine,
        MoveToLastLine,
        OpenGoToLine,
        OpenFind,
        FindNextMatch,
        FindPreviousMatch,
        CloseInput,
        IncreaseFont,
        DecreaseFont,
        ResetFont,
        OpenFileDialog,
    ]
);

/// 在应用启动时注册全部工作台快捷键（上下文为 `"Workbench"`）。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, Some("Workbench")),
        KeyBinding::new("ctrl-1", FocusLeft, Some("Workbench")),
        KeyBinding::new("ctrl-2", FocusRight, Some("Workbench")),
        KeyBinding::new("f6", ToggleFocus, Some("Workbench")),
        KeyBinding::new("up", MoveCursorUp, Some("Workbench")),
        KeyBinding::new("down", MoveCursorDown, Some("Workbench")),
        KeyBinding::new("pageup", MovePageUp, Some("Workbench")),
        KeyBinding::new("pagedown", MovePageDown, Some("Workbench")),
        KeyBinding::new("ctrl-home", MoveToFirstLine, Some("Workbench")),
        KeyBinding::new("ctrl-end", MoveToLastLine, Some("Workbench")),
        KeyBinding::new("ctrl-g", OpenGoToLine, Some("Workbench")),
        KeyBinding::new("ctrl-f", OpenFind, Some("Workbench")),
        KeyBinding::new("f3", FindNextMatch, Some("Workbench")),
        KeyBinding::new("shift-f3", FindPreviousMatch, Some("Workbench")),
        KeyBinding::new("escape", CloseInput, Some("Workbench")),
        KeyBinding::new("ctrl-=", IncreaseFont, Some("Workbench")),
        KeyBinding::new("ctrl-+", IncreaseFont, Some("Workbench")),
        KeyBinding::new("ctrl--", DecreaseFont, Some("Workbench")),
        KeyBinding::new("ctrl-0", ResetFont, Some("Workbench")),
        KeyBinding::new("ctrl-o", OpenFileDialog, Some("Workbench")),
    ]);
}

/// 左右面板标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneSide {
    /// 左侧面板。
    Left,
    /// 右侧面板。
    Right,
}

impl PaneSide {
    /// 日志与徽标使用的名称。
    pub fn label(self) -> &'static str {
        match self {
            PaneSide::Left => "LEFT",
            PaneSide::Right => "RIGHT",
        }
    }

    /// 另一侧。
    pub fn other(self) -> Self {
        match self {
            PaneSide::Left => PaneSide::Right,
            PaneSide::Right => PaneSide::Left,
        }
    }
}

/// 光标移动动作（用于日志 reason 字段）。
#[derive(Clone, Copy)]
enum CursorOp {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl CursorOp {
    fn reason(self) -> &'static str {
        match self {
            CursorOp::Up => "up",
            CursorOp::Down => "down",
            CursorOp::PageUp => "pageup",
            CursorOp::PageDown => "pagedown",
            CursorOp::Home => "home",
            CursorOp::End => "end",
        }
    }
}

/// 字号调整动作。
#[derive(Clone, Copy)]
enum FontOp {
    Increase,
    Decrease,
    Reset,
}

impl FontOp {
    fn reason(self) -> &'static str {
        match self {
            FontOp::Increase => "increase",
            FontOp::Decrease => "decrease",
            FontOp::Reset => "reset",
        }
    }
}

/// 工作台根视图。
pub struct Workbench {
    focus_handle: FocusHandle,
    left: Entity<CodePane>,
    right: Entity<CodePane>,
    focused: PaneSide,
    input_bar: InputBar,
    status_message: String,
    status_is_error: bool,
    left_generation: u64,
    right_generation: u64,
    gpu_name: Arc<Mutex<Option<String>>>,
    last_scale_factor: f32,
    _subscriptions: Vec<Subscription>,
}

impl Workbench {
    /// 创建工作台：初始化主题、面板、输入栏、事件订阅并启动初始加载。
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        launch: LaunchMode,
        gpu_name: Arc<Mutex<Option<String>>>,
    ) -> Self {
        window.set_window_title(APP_NAME);
        Theme::change(ThemeMode::Dark, Some(window), cx);

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let left = cx.new(|cx| CodePane::new("left", window, cx));
        let right = cx.new(|cx| CodePane::new("right", window, cx));
        let input_state =
            cx.new(|cx| InputState::new(window, cx).placeholder(InputMode::Find.placeholder()));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &left,
            &*window,
            |this, _pane, event: &CodePaneEvent, window, cx| {
                this.on_pane_event(PaneSide::Left, event, window, cx);
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &right,
            &*window,
            |this, _pane, event: &CodePaneEvent, window, cx| {
                this.on_pane_event(PaneSide::Right, event, window, cx);
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &input_state,
            &*window,
            |this, _input, event: &InputEvent, window, cx| {
                this.on_input_event(event, window, cx);
            },
        ));

        let scale = window.scale_factor();
        tracing::info!(
            target: "workbench",
            "window opened: title={:?} scale_factor={:.2}",
            APP_NAME,
            scale
        );
        tracing::info!(
            target: "workbench",
            "workbench initialized: mode={}",
            launch_description(&launch)
        );

        let mut workbench = Self {
            focus_handle,
            left,
            right,
            focused: PaneSide::Left,
            input_bar: InputBar::new(input_state),
            status_message: "就绪 · Ctrl+G 跳转行 · Ctrl+F 查找 · Ctrl+O 打开文件".to_string(),
            status_is_error: false,
            left_generation: 0,
            right_generation: 0,
            gpu_name,
            last_scale_factor: scale,
            _subscriptions: subscriptions,
        };
        workbench.apply_pane_focus(cx);
        workbench.start_initial_loads(launch, cx);
        workbench
    }

    // ---- 面板与加载 -------------------------------------------------------

    fn pane_entity(&self, side: PaneSide) -> &Entity<CodePane> {
        match side {
            PaneSide::Left => &self.left,
            PaneSide::Right => &self.right,
        }
    }

    fn generation(&self, side: PaneSide) -> u64 {
        match side {
            PaneSide::Left => self.left_generation,
            PaneSide::Right => self.right_generation,
        }
    }

    fn next_generation(&mut self, side: PaneSide) -> u64 {
        let slot = match side {
            PaneSide::Left => &mut self.left_generation,
            PaneSide::Right => &mut self.right_generation,
        };
        *slot = slot.wrapping_add(1);
        *slot
    }

    /// 启动初始加载。
    fn start_initial_loads(&mut self, launch: LaunchMode, cx: &mut Context<Self>) {
        match launch {
            LaunchMode::BuiltinSamples => {
                self.request_load(
                    PaneSide::Left,
                    LoadRequest::Sample(SampleKind::Original),
                    cx,
                );
                self.request_load(
                    PaneSide::Right,
                    LoadRequest::Sample(SampleKind::Modified),
                    cx,
                );
            }
            LaunchMode::OneFile(path) => {
                self.request_load(PaneSide::Left, LoadRequest::File(path), cx);
                let right = self.right.clone();
                right.update(cx, |pane, cx| {
                    pane.model_mut().set_empty();
                    cx.notify();
                });
                tracing::info!(target: "workbench", "pane RIGHT empty: hint=Ctrl+O 打开文件");
            }
            LaunchMode::TwoFiles(left_path, right_path) => {
                self.request_load(PaneSide::Left, LoadRequest::File(left_path), cx);
                self.request_load(PaneSide::Right, LoadRequest::File(right_path), cx);
            }
            LaunchMode::Demo { lines } => {
                self.request_load(
                    PaneSide::Left,
                    LoadRequest::Demo {
                        lines,
                        variant: DemoVariant::Original,
                    },
                    cx,
                );
                self.request_load(
                    PaneSide::Right,
                    LoadRequest::Demo {
                        lines,
                        variant: DemoVariant::Modified,
                    },
                    cx,
                );
            }
        }
    }

    /// 向指定面板发起后台加载；旧 generation 的结果在到达时会被丢弃。
    fn request_load(&mut self, side: PaneSide, request: LoadRequest, cx: &mut Context<Self>) {
        let generation = self.next_generation(side);
        let display_name = request.display_name();
        let description = request.log_description();
        let pane = self.pane_entity(side).clone();
        pane.update(cx, |pane, cx| {
            pane.model_mut().begin_loading(display_name.clone());
            cx.notify();
        });
        self.set_status(format!("正在加载 {display_name}…"), false, cx);
        tracing::info!(
            target: "workbench",
            "load started: pane={} gen={} request={} name={}",
            side.label(),
            generation,
            description,
            display_name
        );
        let task_description = description;
        cx.spawn(async move |this, cx| {
            let completed = cx
                .background_spawn(async move { loader::load(request) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_loaded(side, generation, &task_description, completed, cx);
            });
        })
        .detach();
    }

    /// 后台加载完成：校验 generation，更新面板模型、状态栏与日志。
    fn on_loaded(
        &mut self,
        side: PaneSide,
        generation: u64,
        description: &str,
        completed: LoadCompleted,
        cx: &mut Context<Self>,
    ) {
        let current = self.generation(side);
        if generation != current {
            tracing::info!(
                target: "workbench",
                "load result dropped (stale generation): pane={} gen={} current={}",
                side.label(),
                generation,
                current
            );
            return;
        }
        let display_name = completed.display_name;
        let pane = self.pane_entity(side).clone();
        match completed.outcome {
            Ok(document) => {
                let summary = document_log_summary(&document);
                let line_count = document.line_count();
                pane.update(cx, |pane, cx| {
                    pane.model_mut()
                        .set_document(document, display_name.clone());
                    cx.notify();
                });
                self.set_status(
                    format!("已加载 {display_name}（{line_count} 行）"),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "file loaded: pane={} gen={} request={} name={} {} load_ms={:.1}",
                    side.label(),
                    generation,
                    description,
                    display_name,
                    summary,
                    completed.elapsed_ms
                );
            }
            Err(failure) => {
                let message = failure.message();
                let kind = failure.kind();
                let display_name_for_log = display_name.clone();
                pane.update(cx, |pane, cx| {
                    pane.model_mut()
                        .set_error(display_name.clone(), message.clone());
                    cx.notify();
                });
                self.set_status(message.clone(), true, cx);
                tracing::warn!(
                    target: "workbench",
                    "file load failed: pane={} request={} name={} kind={} message={} load_ms={:.1}",
                    side.label(),
                    description,
                    display_name_for_log,
                    kind,
                    message,
                    completed.elapsed_ms
                );
            }
        }
    }

    // ---- 焦点 -------------------------------------------------------------

    /// 把焦点切换到指定面板（更新两个面板的焦点框、焦点标记与日志）。
    fn focus_pane(&mut self, side: PaneSide, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_bar.is_visible() {
            self.input_bar.close();
            tracing::info!(
                target: "workbench",
                "input bar closed: focus moved to pane={}",
                side.label()
            );
        }
        let changed = self.focused != side;
        self.focused = side;
        self.apply_pane_focus(cx);
        self.focus_handle.focus(window, cx);
        if changed {
            let line = self.display_line(side, cx);
            tracing::info!(
                target: "workbench",
                "focus changed: pane={} line={}",
                side.label(),
                line
            );
        }
        cx.notify();
    }

    /// 把 `focused` 同步到两个 `CodePane`（控制焦点框与标题徽标）。
    fn apply_pane_focus(&self, cx: &mut Context<Self>) {
        let left_focused = self.focused == PaneSide::Left;
        let right_focused = self.focused == PaneSide::Right;
        self.left.update(cx, |pane, cx| {
            pane.set_focused(left_focused);
            cx.notify();
        });
        self.right.update(cx, |pane, cx| {
            pane.set_focused(right_focused);
            cx.notify();
        });
    }

    // ---- 状态栏消息 -------------------------------------------------------

    fn set_status(&mut self, text: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.status_message = text.into();
        self.status_is_error = is_error;
        cx.notify();
    }

    /// 读取面板当前 1 开始显示行号。
    fn display_line(&self, side: PaneSide, cx: &App) -> usize {
        self.pane_entity(side)
            .read(cx)
            .model()
            .cursor_display_line()
            .unwrap_or(0)
    }

    fn line_count(&self, side: PaneSide, cx: &App) -> usize {
        self.pane_entity(side).read(cx).model().line_count()
    }

    // ---- 事件处理 ---------------------------------------------------------

    fn on_pane_event(
        &mut self,
        side: PaneSide,
        event: &CodePaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CodePaneEvent::RowClicked { row } => {
                self.focus_pane(side, window, cx);
                let line = row + 1;
                let count = self.line_count(side, cx);
                tracing::info!(
                    target: "workbench",
                    "cursor moved: pane={} line={} of {} reason=click",
                    side.label(),
                    line.min(count),
                    count
                );
                cx.notify();
            }
            CodePaneEvent::Scrolled {
                top_row,
                h_offset,
                horizontal,
            } => {
                tracing::info!(
                    target: "workbench",
                    "pane scrolled: pane={} top_row={} top_line={} h_offset={:.1} horizontal={}",
                    side.label(),
                    top_row,
                    top_row + 1,
                    h_offset,
                    horizontal
                );
            }
        }
    }

    fn on_input_event(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::PressEnter { .. } = event {
            self.handle_input_enter(window, cx);
        }
    }

    /// 输入栏中按下 Enter：按当前模式执行跳转行或查找。
    fn handle_input_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = self.input_bar.mode() else {
            return;
        };
        let value = self.input_bar.value(cx);
        match mode {
            InputMode::GoToLine => self.apply_go_to_line(&value, window, cx),
            InputMode::Find => {
                if value.is_empty() {
                    tracing::info!(target: "workbench", "find ignored: empty query");
                    self.set_status(status::find_missing_text(""), true, cx);
                } else {
                    self.run_find(&value, true, cx);
                }
            }
        }
    }

    /// 校验并执行跳转行；失败时在状态栏给出原因并保留输入栏。
    fn apply_go_to_line(&mut self, input: &str, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.focused;
        let pane = self.pane_entity(side).clone();
        let result = pane.update(cx, |pane, cx| {
            let outcome = pane.model_mut().go_to_line(input);
            cx.notify();
            outcome
        });
        match result {
            Ok(line) => {
                let display_line = line + 1;
                tracing::info!(
                    target: "workbench",
                    "go-to-line: pane={} line={} input={:?}",
                    side.label(),
                    display_line,
                    input
                );
                self.input_bar.close();
                self.focus_handle.focus(window, cx);
                tracing::info!(
                    target: "workbench",
                    "input bar closed: go-to-line applied; focus pane={}",
                    side.label()
                );
                self.set_status(status::go_to_line_text(display_line), false, cx);
            }
            Err(error) => {
                let message = error.message();
                tracing::info!(
                    target: "workbench",
                    "go-to-line rejected: pane={} input={:?} error={}",
                    side.label(),
                    input,
                    message
                );
                self.set_status(message, true, cx);
            }
        }
    }

    /// 在焦点面板执行查找（`forward` 为真时取下一个命中，否则上一个）。
    fn run_find(&mut self, query: &str, forward: bool, cx: &mut Context<Self>) {
        let side = self.focused;
        let pane = self.pane_entity(side).clone();
        let outcome = pane.update(cx, |pane, cx| {
            let model = pane.model_mut();
            let query_changed = model.find().query() != query;
            if query_changed {
                model.set_find_query(query);
            }
            let hit = if forward {
                model.find_next()
            } else {
                model.find_previous()
            };
            let position = model.find().position();
            let total = model.find().total();
            let cursor_line = model.cursor_line();
            cx.notify();
            (query_changed, hit, position, total, cursor_line)
        });
        let (query_changed, hit, position, total, cursor_line) = outcome;
        match (hit, position) {
            (Some(_), Some((current, total))) => {
                tracing::info!(
                    target: "workbench",
                    "find match: pane={} query={:?} position={}/{} line={} forward={} query_changed={}",
                    side.label(),
                    query,
                    current,
                    total,
                    cursor_line + 1,
                    forward,
                    query_changed
                );
                self.set_status(status::find_progress_text(query, current, total), false, cx);
            }
            _ => {
                tracing::info!(
                    target: "workbench",
                    "find no match: pane={} query={:?} total={} forward={}",
                    side.label(),
                    query,
                    total,
                    forward
                );
                self.set_status(status::find_missing_text(query), true, cx);
            }
        }
    }

    /// 读取当前查找查询：查找输入栏可见时以输入栏内容为准，否则使用面板保存的查询。
    fn current_find_query(&self, side: PaneSide, cx: &App) -> String {
        if self.input_bar.mode() == Some(InputMode::Find) {
            let typed = self.input_bar.value(cx);
            if !typed.is_empty() {
                return typed;
            }
        }
        self.pane_entity(side)
            .read(cx)
            .model()
            .find()
            .query()
            .to_string()
    }

    /// F3 / Shift+F3：在焦点面板跳转到下一个 / 上一个查找命中。
    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let side = self.focused;
        let query = self.current_find_query(side, cx);
        if query.is_empty() {
            tracing::info!(
                target: "workbench",
                "find ignored: pane={} reason=empty-query",
                side.label()
            );
            self.set_status("没有查找内容：先按 Ctrl+F 输入查询".to_string(), true, cx);
            return;
        }
        self.run_find(&query, forward, cx);
    }

    // ---- 动作处理器 -------------------------------------------------------

    fn on_quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        tracing::info!(target: "workbench", "quit requested: pane={}", self.focused.label());
        cx.quit();
    }

    fn on_focus_left(&mut self, _: &FocusLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(PaneSide::Left, window, cx);
    }

    fn on_focus_right(&mut self, _: &FocusRight, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(PaneSide::Right, window, cx);
    }

    fn on_toggle_focus(&mut self, _: &ToggleFocus, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.focused.other();
        self.focus_pane(next, window, cx);
    }

    fn move_cursor(&mut self, op: CursorOp, cx: &mut Context<Self>) {
        let side = self.focused;
        let pane = self.pane_entity(side).clone();
        let (before, after, count) = pane.update(cx, |pane, cx| {
            let model = pane.model_mut();
            let before = model.cursor_line();
            let count = model.line_count();
            match op {
                CursorOp::Up => model.move_cursor_up(),
                CursorOp::Down => model.move_cursor_down(),
                CursorOp::PageUp => model.page_up(),
                CursorOp::PageDown => model.page_down(),
                CursorOp::Home => model.move_cursor_home(),
                CursorOp::End => model.move_cursor_end(),
            }
            let after = model.cursor_line();
            cx.notify();
            (before, after, count)
        });
        let force = matches!(op, CursorOp::Home | CursorOp::End);
        if count > 0 && (before != after || force) {
            tracing::info!(
                target: "workbench",
                "cursor moved: pane={} line={} of {} reason={}",
                side.label(),
                after + 1,
                count,
                op.reason()
            );
        }
        cx.notify();
    }

    fn on_cursor_up(&mut self, _: &MoveCursorUp, _w: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(CursorOp::Up, cx);
    }

    fn on_cursor_down(&mut self, _: &MoveCursorDown, _w: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(CursorOp::Down, cx);
    }

    fn on_page_up(&mut self, _: &MovePageUp, _w: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(CursorOp::PageUp, cx);
    }

    fn on_page_down(&mut self, _: &MovePageDown, _w: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(CursorOp::PageDown, cx);
    }

    fn on_first_line(&mut self, _: &MoveToFirstLine, _w: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(CursorOp::Home, cx);
    }

    fn on_last_line(&mut self, _: &MoveToLastLine, _w: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(CursorOp::End, cx);
    }

    fn on_open_go_to_line(
        &mut self,
        _: &OpenGoToLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input_bar.open(InputMode::GoToLine, window, cx);
        tracing::info!(
            target: "workbench",
            "input bar opened: mode=go-to-line pane={} lines={}",
            self.focused.label(),
            self.line_count(self.focused, cx)
        );
        self.set_status(
            "跳转到行：输入行号后按 Enter，Esc 取消".to_string(),
            false,
            cx,
        );
    }

    fn on_open_find(&mut self, _: &OpenFind, window: &mut Window, cx: &mut Context<Self>) {
        self.input_bar.open(InputMode::Find, window, cx);
        tracing::info!(
            target: "workbench",
            "input bar opened: mode=find pane={}",
            self.focused.label()
        );
        self.set_status("查找：输入文本后按 Enter 或 F3 查找".to_string(), false, cx);
    }

    fn on_find_next(&mut self, _: &FindNextMatch, _w: &mut Window, cx: &mut Context<Self>) {
        self.find_step(true, cx);
    }

    fn on_find_previous(&mut self, _: &FindPreviousMatch, _w: &mut Window, cx: &mut Context<Self>) {
        self.find_step(false, cx);
    }

    fn on_close_input(&mut self, _: &CloseInput, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input_bar.is_visible() {
            return;
        }
        self.input_bar.close();
        self.focus_handle.focus(window, cx);
        tracing::info!(
            target: "workbench",
            "input bar closed: focus returned to pane={}",
            self.focused.label()
        );
        cx.notify();
    }

    fn change_font(&mut self, op: FontOp, cx: &mut Context<Self>) {
        let side = self.focused;
        let pane = self.pane_entity(side).clone();
        let (before, after) = pane.update(cx, |pane, cx| {
            let model = pane.model_mut();
            let before = model.font_size_px();
            let after = match op {
                FontOp::Increase => model.increase_font_size(),
                FontOp::Decrease => model.decrease_font_size(),
                FontOp::Reset => model.reset_font_size(),
            };
            model.request_scroll_to_cursor(rw_ui_diff::ScrollPolicy::Nearest);
            cx.notify();
            (before, after)
        });
        tracing::info!(
            target: "workbench",
            "font size: pane={} before={:.0} after={:.0} reason={}",
            side.label(),
            before,
            after,
            op.reason()
        );
        self.set_status(format!("字号 {:.0} px", after), false, cx);
    }

    fn on_increase_font(&mut self, _: &IncreaseFont, _w: &mut Window, cx: &mut Context<Self>) {
        self.change_font(FontOp::Increase, cx);
    }

    fn on_decrease_font(&mut self, _: &DecreaseFont, _w: &mut Window, cx: &mut Context<Self>) {
        self.change_font(FontOp::Decrease, cx);
    }

    fn on_reset_font(&mut self, _: &ResetFont, _w: &mut Window, cx: &mut Context<Self>) {
        self.change_font(FontOp::Reset, cx);
    }

    fn on_open_file_dialog(
        &mut self,
        _: &OpenFileDialog,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = self.focused;
        tracing::info!(
            target: "workbench",
            "open file dialog requested: pane={}",
            side.label()
        );
        self.set_status("正在选择文件…".to_string(), false, cx);
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_spawn(async move {
                    rfd::FileDialog::new().set_title("打开文件").pick_file()
                })
                .await;
            let _ = this.update(cx, |this, cx| match picked {
                Some(path) => {
                    tracing::info!(
                        target: "workbench",
                        "open file dialog picked: pane={} path={}",
                        side.label(),
                        path.display()
                    );
                    this.request_load(side, LoadRequest::File(path), cx);
                }
                None => {
                    tracing::info!(
                        target: "workbench",
                        "open file dialog cancelled: pane={}",
                        side.label()
                    );
                    this.set_status("已取消打开文件".to_string(), false, cx);
                }
            });
        })
        .detach();
    }

    // ---- 渲染 -------------------------------------------------------------

    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let palette = UiPalette::from_theme(cx.theme());
        let left_name = self.left.read(cx).model().display_name().to_string();
        let right_name = self.right.read(cx).model().display_name().to_string();
        h_flex()
            .h(px(44.0))
            .w_full()
            .flex_none()
            .px(px(14.0))
            .gap(px(12.0))
            .items_center()
            .bg(palette.title_bar)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .text_size(px(15.0))
                    .font_semibold()
                    .text_color(palette.foreground)
                    .child(APP_NAME),
            )
            .child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(palette.secondary)
                    .text_color(palette.muted_foreground)
                    .text_size(px(11.0))
                    .font_semibold()
                    .child("Phase 0 技术验证"),
            )
            .child(div().flex_1())
            .child(top_bar_file("LEFT", &left_name, palette))
            .child(top_bar_file("RIGHT", &right_name, palette))
    }
}

fn top_bar_file(side: &'static str, name: &str, palette: UiPalette) -> impl IntoElement + 'static {
    h_flex()
        .gap(px(5.0))
        .items_center()
        .child(
            div()
                .text_size(px(10.5))
                .font_semibold()
                .text_color(palette.blue)
                .child(side),
        )
        .child(
            div()
                .max_w(px(220.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.foreground)
                .child(name.to_string()),
        )
}

impl Render for Workbench {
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

        let top_bar = self.render_top_bar(cx);
        let left = self.left.clone();
        let right = self.right.clone();
        let panes = div().flex_1().min_h(px(0.0)).min_w(px(0.0)).w_full().child(
            h_resizable("workbench-split")
                .child(
                    resizable_panel()
                        .size(px(700.0))
                        .size_range(px(320.0)..px(2000.0))
                        .child(left),
                )
                .child(
                    resizable_panel()
                        .size_range(px(320.0)..px(2000.0))
                        .child(right),
                ),
        );
        let input_bar = self.input_bar.render(cx);
        let status_bar = self.render_status_bar(scale, cx);
        let mut root = div()
            .id("workbench-root")
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .text_color(palette.foreground)
            .key_context("Workbench")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_focus_left))
            .on_action(cx.listener(Self::on_focus_right))
            .on_action(cx.listener(Self::on_toggle_focus))
            .on_action(cx.listener(Self::on_cursor_up))
            .on_action(cx.listener(Self::on_cursor_down))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_first_line))
            .on_action(cx.listener(Self::on_last_line))
            .on_action(cx.listener(Self::on_open_go_to_line))
            .on_action(cx.listener(Self::on_open_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .on_action(cx.listener(Self::on_close_input))
            .on_action(cx.listener(Self::on_increase_font))
            .on_action(cx.listener(Self::on_decrease_font))
            .on_action(cx.listener(Self::on_reset_font))
            .on_action(cx.listener(Self::on_open_file_dialog))
            .child(top_bar)
            .child(panes);
        if let Some(input_bar) = input_bar {
            root = root.child(input_bar);
        }
        root.child(status_bar)
    }
}

impl Workbench {
    /// 构造状态栏元素（读取焦点面板模型、GPU 名称与当前缩放比例）。
    fn render_status_bar(
        &self,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::status_bar::StatusBar {
        let pane = self.pane_entity(self.focused);
        let model = pane.read(cx).model();
        let gpu_name = self.gpu_name.lock().ok().and_then(|guard| guard.clone());
        status::render_status_bar(
            model,
            self.focused.label(),
            scale,
            gpu_name.as_deref(),
            &self.status_message,
            self.status_is_error,
            cx.theme(),
        )
    }
}

/// 从 GPUI Kit 主题复制的界面颜色，供渲染时避免长期借用 `App`。
#[derive(Clone, Copy)]
struct UiPalette {
    background: Hsla,
    foreground: Hsla,
    title_bar: Hsla,
    border: Hsla,
    secondary: Hsla,
    muted_foreground: Hsla,
    blue: Hsla,
}

impl UiPalette {
    fn from_theme(theme: &Theme) -> Self {
        Self {
            background: theme.background,
            foreground: theme.foreground,
            title_bar: theme.title_bar,
            border: theme.border,
            secondary: theme.secondary,
            muted_foreground: theme.muted_foreground,
            blue: theme.blue,
        }
    }
}

/// 启动模式的简短日志描述。
fn launch_description(launch: &LaunchMode) -> String {
    match launch {
        LaunchMode::BuiltinSamples => "builtin-samples".to_string(),
        LaunchMode::OneFile(path) => format!("one-file path={}", path.display()),
        LaunchMode::TwoFiles(left, right) => {
            format!(
                "two-files left={} right={}",
                left.display(),
                right.display()
            )
        }
        LaunchMode::Demo { lines } => format!("demo lines={lines}"),
    }
}

/// 已加载文档的日志摘要（编码 / BOM / 猜测 / EOL / 行数 / 字节数）。
fn document_log_summary(document: &TextDocument) -> String {
    format!(
        "encoding={} bom={} guessed={} eol={} lines={} bytes={}",
        document.encoding().label(),
        document.has_bom(),
        document.fallback_used(),
        eol_log_label(document.eol().style),
        document.line_count(),
        document.byte_len()
    )
}

/// 日志用的 ASCII EOL 标签。
fn eol_log_label(style: EolStyle) -> &'static str {
    match style {
        EolStyle::None => "NONE",
        EolStyle::Lf => "LF",
        EolStyle::CrLf => "CRLF",
        EolStyle::Cr => "CR",
        EolStyle::Mixed => "MIXED",
    }
}
