//! gpui-validate: Phase-0 technical validation spike for GPUI 0.3.0 on Windows 11.
//!
//! Exercises what the "AI Code Review Workbench" dual-pane diff viewer needs:
//!  - gpui =0.3.0 + gpui_platform =0.3.0 (exact versions pinned by gpui-kit 1.0.0)
//!  - dark 1400x900 window, quit on close, ctrl-q action
//!  - two side-by-side virtualized uniform_list panes, 100,000 rows each
//!  - Cascadia Mono, line-number gutter, per-row diff colours, inline highlight ranges
//!  - CJK + emoji text via DirectWrite system font fallback
//!  - synchronized vertical scrolling (div-independent toggle ctrl-alt-s)
//!  - long-line (~3000 chars) horizontal scrolling via shared h_offset
//!  - row hover highlight, hover "+" gutter button, row click, drag range selection
//!  - alt-up / alt-down hunk navigation
//!  - background executor heavy task (sum 50M) + timer ticks delivered to the view
//!  - scale factor and first-frame timing printed to stdout
//!  - --selftest: programmatic keystroke / mouse / scroll event injection + assertions
//!  - --stress:   programmatic scroll stress (100 rows/frame for 5 s) + frame stats

use std::{
    io::Write,
    ops::Range,
    sync::OnceLock,
    time::{Duration, Instant},
};

use gpui::prelude::*;
use gpui::{
    actions, div, point, px, rgb, size, uniform_list, AnyElement, App, Bounds, ClickEvent, Context,
    FocusHandle, FontWeight, HighlightStyle, KeyBinding, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Overflow, PlatformInput, QuitMode, ScrollDelta,
    ScrollEvent,
    ScrollSource, ScrollStrategy, SharedString, StyledText, TitlebarOptions, TouchPhase,
    UniformListScrollHandle, WeakEntity, Window, WindowBounds, WindowOptions,
};

actions!(workbench, [Quit, ToggleSyncMode, NextHunk, PrevHunk]);

const ROW_HEIGHT: f32 = 22.0;
const ROW_COUNT: usize = 100_000;
const HEADER_HEIGHT: f32 = 36.0;
const PANE_HEADER_HEIGHT: f32 = 28.0;
const GUTTER_WIDTH: f32 = 60.0;
const FONT_FAMILY: &str = "Cascadia Mono";
const FONT_SIZE: f32 = 13.0;
const MAX_H_OFFSET: f32 = 24_000.0;
const LONG_ROW: usize = 5_000;
const HUNK_ROWS: [usize; 9] = [2, 9, 23, 48, 120, 500, 5_000, 12_345, 99_500];

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

fn flush() {
    let _ = std::io::stdout().flush();
}

fn elapsed_ms() -> f64 {
    PROCESS_START
        .get()
        .map(|t| t.elapsed().as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Left => "Left",
            Side::Right => "Right",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    Context,
    Added,
    Deleted,
    Modified,
    Empty,
}

#[derive(Clone)]
struct RowData {
    line_no: usize,
    kind: RowKind,
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    side: Side,
    anchor: usize,
    end: usize,
}

#[derive(Clone, Copy, Debug)]
struct CliOptions {
    selftest: bool,
    stress: bool,
    scroll_row: usize,
    hscroll: f32,
}

impl CliOptions {
    fn parse(args: &[String]) -> Self {
        let mut opts = CliOptions {
            selftest: false,
            stress: false,
            scroll_row: 0,
            hscroll: 0.0,
        };
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--selftest" => opts.selftest = true,
                "--stress" => opts.stress = true,
                "--scroll-row" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                        opts.scroll_row = v;
                        i += 1;
                    }
                }
                "--hscroll" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                        opts.hscroll = v;
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        opts
    }
}

fn hl_bg(hex: u32) -> HighlightStyle {
    HighlightStyle {
        background_color: Some(rgb(hex).into()),
        ..Default::default()
    }
}

fn make_row(
    line_no: usize,
    kind: RowKind,
    text: impl Into<String>,
    mut highlights: Vec<(Range<usize>, HighlightStyle)>,
) -> RowData {
    let text: String = text.into();
    highlights.retain(|(r, _)| {
        r.start <= r.end && r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
    });
    RowData {
        line_no,
        kind,
        text: text.into(),
        highlights,
    }
}

fn range_of(text: &str, needle: &str) -> Range<usize> {
    let start = text.find(needle).unwrap_or(0);
    start..start + needle.len()
}

fn build_rows() -> (Vec<RowData>, Vec<RowData>) {
    let mut left = Vec::with_capacity(ROW_COUNT);
    let mut right = Vec::with_capacity(ROW_COUNT);

    for i in 0..ROW_COUNT {
        let line_no = i + 1;

        // ~3060-char single line with a highlight token placed around char offset 1200.
        if i == LONG_ROW {
            let mut s = String::from("let long_line_5000 = \"");
            s.push_str(&"abcdefghij".repeat(120));
            let tok = range_of(&s, "TOKEN");
            // Push token manually so we know its exact byte range.
            let token_start = s.len();
            s.push_str("TOKEN_NEAR_OFFSET_1200");
            let token_range = token_start..token_start + "TOKEN_NEAR_OFFSET_1200".len();
            let _ = tok;
            s.push_str(&"abcdefghij".repeat(180));
            s.push_str("\"; // end of ~3060 char single line");
            let hl = vec![(token_range, hl_bg(0x6b5a1e))];
            left.push(make_row(line_no, RowKind::Modified, s.clone(), hl.clone()));
            right.push(make_row(line_no, RowKind::Modified, s, hl));
            continue;
        }

        // Mixed CJK + emoji rows used to validate DirectWrite fallback and UTF-8 ranges.
        if i == 1 {
            let l = "这里应该使用异步处理 ✅";
            let r = "这里已经使用异步处理 ✅ 🚀";
            let lhl = vec![(range_of(l, "应该"), hl_bg(0x6b5a1e))];
            let rhl = vec![(range_of(r, "已经"), hl_bg(0x1f6b44))];
            left.push(make_row(line_no, RowKind::Modified, l, lhl));
            right.push(make_row(line_no, RowKind::Modified, r, rhl));
            continue;
        }
        if i == 4 {
            let t = "// 中文注释：读取配置文件并校验 ✅";
            left.push(make_row(line_no, RowKind::Context, t, vec![]));
            right.push(make_row(line_no, RowKind::Context, t, vec![]));
            continue;
        }
        if i == 7 {
            let t = "let 状态 = 就绪; // 🚀 emoji in a context row";
            left.push(make_row(line_no, RowKind::Context, t, vec![]));
            right.push(make_row(line_no, RowKind::Context, t, vec![]));
            continue;
        }
        if i == 5020 {
            let t = "// 长行附近的中文注释：接近 3000 字符行 ✅";
            left.push(make_row(line_no, RowKind::Context, t, vec![]));
            right.push(make_row(line_no, RowKind::Context, t, vec![]));
            continue;
        }
        // ~160 char medium-long line, should be clipped at the pane edge.
        if i == 10 {
            let l = format!(
                "let message_{i} = \"{}\"; // medium-length line clipped by the pane edge",
                "abcdefghij".repeat(14)
            );
            let r = format!(
                "let message_{i} = \"{}\"; // medium-length line CHANGED here",
                "abcdefghij".repeat(14)
            );
            let lhl = vec![(range_of(&l, "medium"), hl_bg(0x6b5a1e))];
            let rhl = vec![(range_of(&r, "CHANGED"), hl_bg(0x6b5a1e))];
            left.push(make_row(line_no, RowKind::Modified, l, lhl));
            right.push(make_row(line_no, RowKind::Modified, r, rhl));
            continue;
        }

        match i % 23 {
            2 => {
                let l = format!("    let value = compute(value, {i});");
                let r = format!("    let value = compute_async(value, {i}).await;");
                let lhl = vec![(range_of(&l, "compute"), hl_bg(0x6b5a1e))];
                let rhl = vec![(range_of(&r, "compute_async"), hl_bg(0x6b5a1e))];
                left.push(make_row(line_no, RowKind::Modified, l, lhl));
                right.push(make_row(line_no, RowKind::Modified, r, rhl));
            }
            5 | 6 => {
                let r = format!("    let added_{i} = fetch_remote(config).await?; // new");
                let rhl = vec![(range_of(&r, "fetch_remote"), hl_bg(0x1f6b44))];
                left.push(make_row(line_no, RowKind::Empty, "", vec![]));
                right.push(make_row(line_no, RowKind::Added, r, rhl));
            }
            9 => {
                let l = format!("    let old_{i} = legacy_call(config)?; // removed");
                let lhl = vec![(range_of(&l, "legacy_call"), hl_bg(0x7d2b32))];
                left.push(make_row(line_no, RowKind::Deleted, l, lhl));
                right.push(make_row(line_no, RowKind::Empty, "", vec![]));
            }
            _ => {
                let t = format!("    let result_{i} = process_item(input, {i});");
                left.push(make_row(line_no, RowKind::Context, t.clone(), vec![]));
                right.push(make_row(line_no, RowKind::Context, t, vec![]));
            }
        }
    }

    (left, right)
}

fn row_bg(kind: RowKind, hovered: bool, selected: bool) -> gpui::Rgba {
    if selected {
        return rgb(0x2d4466);
    }
    if hovered {
        return match kind {
            RowKind::Added => rgb(0x1a3a29),
            RowKind::Deleted => rgb(0x3a1e23),
            RowKind::Modified => rgb(0x3a3220),
            _ => rgb(0x232a36),
        };
    }
    match kind {
        RowKind::Context => rgb(0x14161b),
        RowKind::Empty => rgb(0x101216),
        RowKind::Added => rgb(0x11261a),
        RowKind::Deleted => rgb(0x2a1519),
        RowKind::Modified => rgb(0x292317),
    }
}

fn row_text_color(kind: RowKind) -> gpui::Rgba {
    match kind {
        RowKind::Context => rgb(0xd2d6dc),
        RowKind::Added => rgb(0xbfe8c9),
        RowKind::Deleted => rgb(0xf2bfc3),
        RowKind::Modified => rgb(0xe8d9a8),
        RowKind::Empty => rgb(0x555b66),
    }
}

struct WorkbenchView {
    focus_handle: FocusHandle,
    left_rows: Vec<RowData>,
    right_rows: Vec<RowData>,
    left_scroll: UniformListScrollHandle,
    right_scroll: UniformListScrollHandle,
    synced: bool,
    pending_sync_from: Option<Side>,
    hovered: Option<(Side, usize)>,
    sel: Option<Selection>,
    selecting: bool,
    h_offset: f32,
    bg_done: bool,
    bg_status: String,
    timer_ticks: u32,
    hunk_cursor: Option<usize>,
    first_render_logged: bool,
}

impl WorkbenchView {
    fn new(cx: &mut Context<Self>, window: &mut Window, opts: CliOptions) -> Self {
        let (left_rows, right_rows) = build_rows();
        let left_scroll = UniformListScrollHandle::new();
        let right_scroll = UniformListScrollHandle::new();
        if opts.scroll_row > 0 {
            let row = opts.scroll_row.min(ROW_COUNT - 1);
            left_scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
            right_scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
        }
        let h_offset = opts.hscroll.clamp(0.0, MAX_H_OFFSET);
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let mut view = WorkbenchView {
            focus_handle,
            left_rows,
            right_rows,
            left_scroll,
            right_scroll,
            synced: true,
            pending_sync_from: None,
            hovered: None,
            sel: None,
            selecting: false,
            h_offset,
            bg_done: false,
            bg_status: "bg task: running…".to_string(),
            timer_ticks: 0,
            hunk_cursor: None,
            first_render_logged: false,
        };
        view.spawn_background_tasks(cx);
        view
    }

    fn spawn_background_tasks(&mut self, cx: &mut Context<Self>) {
        // Heavy compute on the background executor; result is delivered back to the entity.
        cx.spawn(async move |this, cx| {
            println!("[bg] heavy task spawned (50M sum) at +{:.1}ms", elapsed_ms());
            flush();
            let started = Instant::now();
            let (sum, compute_elapsed) = cx
                .background_spawn(async move {
                    let t0 = Instant::now();
                    let mut sum: u64 = 0;
                    for i in 1..=50_000_000u64 {
                        sum = sum.wrapping_add(std::hint::black_box(i ^ (i << 3)));
                    }
                    (sum, t0.elapsed())
                })
                .await;
            let total = started.elapsed();
            println!(
                "[bg] heavy task done: sum={sum} compute={:.1}ms total={:.1}ms reached UI at +{:.1}ms",
                compute_elapsed.as_secs_f64() * 1000.0,
                total.as_secs_f64() * 1000.0,
                elapsed_ms()
            );
            flush();
            let _ = this.update(cx, |this, cx| {
                this.bg_done = true;
                this.bg_status = format!(
                    "bg 50M sum = {sum} in {:.0} ms",
                    compute_elapsed.as_secs_f64() * 1000.0
                );
                cx.notify();
            });
        })
        .detach();

        // Timer proof: 5 ticks of 150 ms, updating the view each tick.
        cx.spawn(async move |this, cx| {
            for tick in 1..=5u32 {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                println!("[timer] tick {tick} fired at +{:.1}ms", elapsed_ms());
                flush();
                if this
                    .update(cx, |this, cx| {
                        this.timer_ticks = tick;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- actions ---------------------------------------------------------

    fn on_quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        println!("[action] Quit at +{:.1}ms", elapsed_ms());
        flush();
        cx.quit();
    }

    fn on_toggle_sync(&mut self, _: &ToggleSyncMode, _window: &mut Window, cx: &mut Context<Self>) {
        self.synced = !self.synced;
        if self.synced {
            self.pending_sync_from = Some(Side::Left);
        } else {
            self.pending_sync_from = None;
        }
        println!("[action] ToggleSyncMode -> synced={}", self.synced);
        flush();
        cx.notify();
    }

    fn jump_to_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        let row = HUNK_ROWS[index];
        self.hunk_cursor = Some(index);
        self.left_scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
        self.right_scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
        println!(
            "[action] hunk index={index} row={row} (cursor={:?})",
            self.hunk_cursor
        );
        flush();
        cx.notify();
    }

    fn on_next_hunk(&mut self, _: &NextHunk, _window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.hunk_cursor {
            None => 0,
            Some(i) => (i + 1).min(HUNK_ROWS.len() - 1),
        };
        self.jump_to_hunk(next, cx);
    }

    fn on_prev_hunk(&mut self, _: &PrevHunk, _window: &mut Window, cx: &mut Context<Self>) {
        let prev = match self.hunk_cursor {
            None => 0,
            Some(i) => i.saturating_sub(1),
        };
        self.jump_to_hunk(prev, cx);
    }

    // ---- scroll ----------------------------------------------------------

    fn on_left_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.handle_scroll(Side::Left, event, cx);
    }

    fn on_right_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.handle_scroll(Side::Right, event, cx);
    }

    fn handle_scroll(&mut self, side: Side, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(ROW_HEIGHT));
        // Horizontal wheel / trackpad delta.x scrolls long lines; Shift+wheel maps vertical wheel to horizontal.
        let dx = if event.modifiers.shift {
            delta.x + delta.y
        } else {
            delta.x
        };
        if dx != px(0.) {
            let next = (self.h_offset - dx.as_f32()).clamp(0.0, MAX_H_OFFSET);
            if (next - self.h_offset).abs() > 0.01 {
                self.h_offset = next;
                println!(
                    "[ui] hscroll side={} h_offset={:.1}",
                    side.name(),
                    self.h_offset
                );
                flush();
            }
        }
        if event.modifiers.shift && delta.y != px(0.) {
            // Shift+wheel is a horizontal gesture for us. GPUI's built-in scroll listener
            // (registered after our on_scroll listener, so it runs first during bubble)
            // still applied delta.y to the vertical offset because overflow.y is Scroll.
            // Undo that vertical movement on the source handle; the destination is synced
            // from this corrected offset in the next render.
            let base = match side {
                Side::Left => self.left_scroll.0.borrow().base_handle.clone(),
                Side::Right => self.right_scroll.0.borrow().base_handle.clone(),
            };
            let current = base.offset();
            base.set_offset(point(px(0.), current.y - delta.y));
        }
        if self.synced {
            // Sync is applied at the start of the next render (after the list's built-in
            // scroll handler has updated the source offset).
            self.pending_sync_from = Some(side);
        }
        if self.hovered.is_some() {
            self.hovered = None;
        }
        cx.notify();
    }

    fn apply_sync(&mut self) {
        if !self.synced {
            return;
        }
        let Some(src_side) = self.pending_sync_from.take() else {
            return;
        };
        let offset = match src_side {
            Side::Left => self.left_scroll.0.borrow().base_handle.offset(),
            Side::Right => self.right_scroll.0.borrow().base_handle.offset(),
        };
        let dst = match src_side {
            Side::Left => self.right_scroll.0.borrow().base_handle.clone(),
            Side::Right => self.left_scroll.0.borrow().base_handle.clone(),
        };
        dst.set_offset(point(offset.x, offset.y));
    }

    // ---- row interactions ------------------------------------------------

    fn selection(&self) -> Option<Selection> {
        self.sel
    }

    fn on_row_hover(&mut self, side: Side, idx: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            if self.hovered != Some((side, idx)) {
                self.hovered = Some((side, idx));
                println!("[ui] hover side={} row={idx}", side.name());
                flush();
                cx.notify();
            }
        } else if self.hovered == Some((side, idx)) {
            self.hovered = None;
            cx.notify();
        }
    }

    fn on_row_mouse_down(&mut self, side: Side, idx: usize, cx: &mut Context<Self>) {
        self.selecting = true;
        self.sel = Some(Selection {
            side,
            anchor: idx,
            end: idx,
        });
        self.hovered = Some((side, idx));
        println!("[ui] mouse-down side={} row={idx}", side.name());
        flush();
        cx.notify();
    }

    fn on_row_mouse_move(&mut self, side: Side, idx: usize, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let changed = match &mut self.sel {
            Some(sel) if sel.side == side && sel.end != idx => {
                sel.end = idx;
                true
            }
            _ => false,
        };
        if changed {
            println!("[ui] drag to side={} row={idx}", side.name());
            flush();
            cx.notify();
        }
    }

    fn on_row_mouse_up(&mut self, side: Side, _idx: usize, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        self.selecting = false;
        if let Some(sel) = self.sel {
            let lo = sel.anchor.min(sel.end);
            let hi = sel.anchor.max(sel.end);
            println!(
                "[ui] selection range: side={} rows {}..={} (count={})",
                sel.side.name(),
                lo,
                hi,
                hi - lo + 1
            );
        } else {
            println!("[ui] mouse-up side={} (no selection)", side.name());
        }
        flush();
        cx.notify();
    }

    fn render_row(
        side: Side,
        idx: usize,
        row: &RowData,
        hovered: Option<(Side, usize)>,
        selection: Option<Selection>,
        h_offset: f32,
        weak: WeakEntity<WorkbenchView>,
    ) -> AnyElement {
        let is_hovered = hovered == Some((side, idx));
        let is_selected = selection.is_some_and(|sel| {
            let lo = sel.anchor.min(sel.end);
            let hi = sel.anchor.max(sel.end);
            sel.side == side && idx >= lo && idx <= hi
        });
        let bg = row_bg(row.kind, is_hovered, is_selected);
        let text_color = row_text_color(row.kind);
        let row_id: (&'static str, usize) = match side {
            Side::Left => ("left-row", idx),
            Side::Right => ("right-row", idx),
        };
        let plus_id: (&'static str, usize) = match side {
            Side::Left => ("left-plus", idx),
            Side::Right => ("right-plus", idx),
        };

        // Hover listener
        let weak_hover = weak.clone();
        let on_hover = move |is_hovered: &bool, _window: &mut Window, cx: &mut App| {
            let is_hovered = *is_hovered;
            let _ = weak_hover.update(cx, |this, cx| {
                this.on_row_hover(side, idx, is_hovered, cx);
            });
        };

        // Click listener
        let on_click = move |_ev: &ClickEvent, _window: &mut Window, _cx: &mut App| {
            println!("[ui] row clicked side={} row={idx}", side.name());
            flush();
        };

        // Mouse down / move / up for drag range selection
        let weak_down = weak.clone();
        let on_down = move |ev: &MouseDownEvent, _window: &mut Window, cx: &mut App| {
            if ev.button == MouseButton::Left {
                let _ = weak_down.update(cx, |this, cx| this.on_row_mouse_down(side, idx, cx));
            }
        };
        let weak_move = weak.clone();
        let on_move = move |ev: &MouseMoveEvent, _window: &mut Window, cx: &mut App| {
            if ev.dragging() {
                let _ = weak_move.update(cx, |this, cx| this.on_row_mouse_move(side, idx, cx));
            }
        };
        let weak_up = weak.clone();
        let on_up = move |ev: &MouseUpEvent, _window: &mut Window, cx: &mut App| {
            if ev.button == MouseButton::Left {
                let _ = weak_up.update(cx, |this, cx| this.on_row_mouse_up(side, idx, cx));
            }
        };

        let number_text = match row.kind {
            RowKind::Empty => "·".to_string(),
            _ => row.line_no.to_string(),
        };
        let number_color = match row.kind {
            RowKind::Empty => rgb(0x3c424d),
            RowKind::Added => rgb(0x6fbf8a),
            RowKind::Deleted => rgb(0xd98a90),
            RowKind::Modified => rgb(0xd8b86a),
            RowKind::Context => rgb(0x6b7280),
        };

        // Gutter: fixed horizontally, shows "+" button in the left slot on hover.
        let mut plus_slot = div()
            .w(px(18.))
            .h(px(ROW_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        if is_hovered {
            let on_plus = move |_ev: &ClickEvent, _window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                println!("[ui] gutter + clicked side={} row={idx}", side.name());
                flush();
            };
            plus_slot = plus_slot.child(
                div()
                    .id(plus_id)
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(rgb(0x3b82f6))
                    .hover(|s| s.bg(rgb(0x60a5fa)))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(rgb(0xffffff))
                    .child("+")
                    .on_click(on_plus),
            );
        }

        let gutter = div()
            .h(px(ROW_HEIGHT))
            .w(px(GUTTER_WIDTH))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .bg(rgb(0x191c23))
            .child(plus_slot)
            .child(
                div()
                    .w(px(GUTTER_WIDTH - 18.))
                    .flex()
                    .justify_end()
                    .pr(px(8.))
                    .font_family(FONT_FAMILY)
                    .text_size(px(11.5))
                    .text_color(number_color)
                    .child(number_text),
            );

        // Code text area: clipped, shifted left by the shared horizontal offset.
        let mut code_inner = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .ml(px(-h_offset))
            .whitespace_nowrap()
            .font_family(FONT_FAMILY)
            .text_size(px(FONT_SIZE))
            .line_height(px(ROW_HEIGHT))
            .text_color(text_color);
        if !row.text.is_empty() {
            let styled = if row.highlights.is_empty() {
                StyledText::new(row.text.clone())
            } else {
                StyledText::new(row.text.clone()).with_highlights(row.highlights.clone())
            };
            code_inner = code_inner.child(styled);
        }

        let code_area = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_1()
            .min_w(px(0.))
            .h(px(ROW_HEIGHT))
            .overflow_hidden()
            .pl(px(10.))
            .child(code_inner);

        div()
            .id(row_id)
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .overflow_hidden()
            .bg(bg)
            .on_hover(on_hover)
            .on_click(on_click)
            .on_mouse_down(MouseButton::Left, on_down)
            .on_mouse_move(on_move)
            .on_mouse_up(MouseButton::Left, on_up)
            .child(gutter)
            .child(code_area)
            .into_any_element()
    }
}

impl Render for WorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.first_render_logged {
            self.first_render_logged = true;
            println!(
                "[info] first render() at +{:.1}ms (scale_factor={})",
                elapsed_ms(),
                window.scale_factor()
            );
            flush();
        }

        // The list is vertical-only, but we declare overflow-x: scroll so GPUI's
        // built-in scroll handler does not remap horizontal wheel deltas into
        // vertical scrolling. That handler writes delta.x into the shared scroll
        // offset; reset x every frame and render horizontal scrolling ourselves
        // via `h_offset`.
        for handle in [&self.left_scroll, &self.right_scroll] {
            let base = handle.0.borrow().base_handle.clone();
            let off = base.offset();
            if off.x != px(0.) {
                base.set_offset(point(px(0.), off.y));
            }
        }
        self.apply_sync();

        let scale = window.scale_factor();
        let top_offset_y = self.left_scroll.0.borrow().base_handle.offset().y.as_f32();
        let top_row = (-top_offset_y / ROW_HEIGHT).round().max(0.0) as usize;
        let sync_label = if self.synced {
            "SYNC: ON"
        } else {
            "SYNC: OFF (independent)"
        };
        let bg_label = if self.bg_done {
            self.bg_status.clone()
        } else {
            self.bg_status.clone()
        };
        let hunk_label = match self.hunk_cursor {
            Some(i) => format!("hunk {}/{} @ row {}", i + 1, HUNK_ROWS.len(), HUNK_ROWS[i]),
            None => format!("hunk -/{}", HUNK_ROWS.len()),
        };
        let weak = cx.weak_entity();

        let proc_left = cx.processor({
            move |this: &mut Self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>| {
                let weak = cx.weak_entity();
                let hovered = this.hovered;
                let selection = this.selection();
                let h_offset = this.h_offset;
                range
                    .map(|idx| {
                        Self::render_row(
                            Side::Left,
                            idx,
                            &this.left_rows[idx],
                            hovered,
                            selection,
                            h_offset,
                            weak.clone(),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        });
        let proc_right = cx.processor({
            move |this: &mut Self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>| {
                let weak = cx.weak_entity();
                let hovered = this.hovered;
                let selection = this.selection();
                let h_offset = this.h_offset;
                range
                    .map(|idx| {
                        Self::render_row(
                            Side::Right,
                            idx,
                            &this.right_rows[idx],
                            hovered,
                            selection,
                            h_offset,
                            weak.clone(),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        });
        let _ = weak;

        // `overflow_x_scroll()` is only on StatefulInteractiveElement; UniformList
        // implements Styled, so set the same style field through `style()`.
        // Declaring overflow.x = Scroll stops GPUI's built-in scroll handler from
        // remapping horizontal wheel deltas into vertical scrolling; we reset the
        // list's x offset each render and drive h_offset ourselves.
        let mut left_list = uniform_list("left-list", ROW_COUNT, proc_left)
            .track_scroll(&self.left_scroll)
            .size_full();
        left_list.style().overflow.x = Some(Overflow::Scroll);
        let left_list = left_list.on_scroll(cx.listener(Self::on_left_scroll));
        let mut right_list = uniform_list("right-list", ROW_COUNT, proc_right)
            .track_scroll(&self.right_scroll)
            .size_full();
        right_list.style().overflow.x = Some(Overflow::Scroll);
        let right_list = right_list.on_scroll(cx.listener(Self::on_right_scroll));

        let frac = (self.h_offset / MAX_H_OFFSET).clamp(0.0, 1.0);
        let hbar = |frac: f32| {
            div()
                .h(px(7.))
                .w_full()
                .flex_none()
                .bg(rgb(0x1b2029))
                .flex()
                .items_center()
                .child(
                    div()
                        .h(px(5.))
                        .w(px(120.))
                        .ml(px(frac * 560.0))
                        .rounded_md()
                        .bg(rgb(0x4f8cff)),
                )
        };

        let header = div()
            .h(px(HEADER_HEIGHT))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(18.))
            .px(px(12.))
            .bg(rgb(0x1b1f27))
            .border_b_1()
            .border_color(rgb(0x2a2f3a))
            .font_family("Segoe UI")
            .text_size(px(12.5))
            .text_color(rgb(0xdfe3ea))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0xffffff))
                    .child("gpui-validate · AI Diff Workbench spike"),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_md()
                    .bg(if self.synced {
                        rgb(0x1f4d7a)
                    } else {
                        rgb(0x6b4a1e)
                    })
                    .text_color(rgb(0xffffff))
                    .child(sync_label),
            )
            .child(format!("scale={scale:.2}"))
            .child(format!("h_offset={:.0}", self.h_offset))
            .child(format!("top_row={top_row}"))
            .child(hunk_label)
            .child(format!("timers={}/5", self.timer_ticks))
            .child(
                div()
                    .text_color(if self.bg_done {
                        rgb(0x8fe3a8)
                    } else {
                        rgb(0xe8c36a)
                    })
                    .child(bg_label),
            );

        let pane_header = |title: &'static str| {
            div()
                .h(px(PANE_HEADER_HEIGHT))
                .w_full()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(12.))
                .bg(rgb(0x191d25))
                .border_b_1()
                .border_color(rgb(0x262b36))
                .font_family("Segoe UI")
                .text_size(px(12.))
                .text_color(rgb(0x9aa4b2))
                .child(title)
                .child("100,000 rows · Cascadia Mono 13px")
        };

        let panes = div()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .flex()
            .flex_row()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(rgb(0x262b36))
                    .child(pane_header("Original  ·  left"))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            .overflow_hidden()
                            .child(left_list),
                    )
                    .child(hbar(frac)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(pane_header("Version A  ·  right"))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            .overflow_hidden()
                            .child(right_list),
                    )
                    .child(hbar(frac)),
            );

        let status = div()
            .h(px(26.))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .px(px(12.))
            .bg(rgb(0x14171d))
            .border_t_1()
            .border_color(rgb(0x262b36))
            .font_family("Segoe UI")
            .text_size(px(11.5))
            .text_color(rgb(0x7d8796))
            .child(
                "Ctrl-Q quit · Ctrl-Alt-S sync toggle · Alt-↑/↓ hunk nav · Shift+wheel / horizontal wheel scrolls long lines · click row / drag range / hover +",
            );

        div()
            .id("root")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0d0f13))
            .text_color(rgb(0xe6e8ee))
            .key_context("Workbench")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_toggle_sync))
            .on_action(cx.listener(Self::on_next_hunk))
            .on_action(cx.listener(Self::on_prev_hunk))
            .child(header)
            .child(panes)
            .child(status)
    }
}

// ---- stress mode ---------------------------------------------------------

#[derive(Clone)]
struct StressState {
    samples: Vec<f64>,
    last: Instant,
    start: Instant,
    row: usize,
}

fn start_stress(weak: WeakEntity<WorkbenchView>, window: &mut Window, cx: &mut App) {
    println!("[stress] begin: 100 rows/frame for 5.0 s");
    flush();
    let state = StressState {
        samples: Vec::new(),
        last: Instant::now(),
        start: Instant::now(),
        row: 0,
    };
    stress_step(weak, window, cx, state, false);
}

fn stress_step(
    weak: WeakEntity<WorkbenchView>,
    window: &mut Window,
    cx: &mut App,
    mut st: StressState,
    record_sample: bool,
) {
    let now = Instant::now();
    if record_sample {
        st.samples.push(now.duration_since(st.last).as_secs_f64() * 1000.0);
    }
    st.last = now;

    st.row = if st.row + 100 >= ROW_COUNT {
        0
    } else {
        st.row + 100
    };
    let y = -(st.row as f32 * ROW_HEIGHT);
    let _ = weak.update(cx, |this, cx| {
        this.left_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(y)));
        this.right_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(y)));
        cx.notify();
    });

    if st.start.elapsed() >= Duration::from_secs(5) {
        let mut sorted = st.samples.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let n = sorted.len();
        let sum: f64 = sorted.iter().sum();
        let mean = sum / n as f64;
        let pct = |p: f64| sorted[((n as f64 - 1.0) * p).round() as usize];
        let elapsed = st.start.elapsed().as_secs_f64();
        println!(
            "[stress] frames={n} duration={elapsed:.3}s avg_fps={:.1} mean_ms={mean:.2} p50_ms={:.2} p95_ms={:.2} p99_ms={:.2} min_ms={:.2} max_ms={:.2}",
            n as f64 / elapsed,
            pct(0.50),
            pct(0.95),
            pct(0.99),
            sorted.first().copied().unwrap_or(0.0),
            sorted.last().copied().unwrap_or(0.0),
        );
        flush();
        println!("[stress] done, quitting");
        flush();
        cx.quit();
        return;
    }
    window.on_next_frame(move |window, cx| stress_step(weak, window, cx, st, true));
}

// ---- selftest mode -------------------------------------------------------

fn row_center_y(row: usize) -> f32 {
    HEADER_HEIGHT + PANE_HEADER_HEIGHT + row as f32 * ROW_HEIGHT + ROW_HEIGHT * 0.5
}

fn selftest_stage0(weak: WeakEntity<WorkbenchView>, window: &mut Window, cx: &mut App) {
    println!("[selftest] stage 0: injecting keys / mouse / scroll");
    for key in [
        "alt-down",
        "alt-down",
        "alt-up",
        "ctrl-alt-s",
        "ctrl-alt-s",
    ] {
        let keystroke = Keystroke::parse(key).expect("valid keystroke");
        let handled = window.dispatch_keystroke(keystroke, cx);
        println!("[selftest] keystroke `{key}` handled={handled}");
    }
    let _ = weak.read_with(cx, |view, _| {
        println!(
            "[selftest] after keys: synced={} hunk_cursor={:?}",
            view.synced, view.hunk_cursor
        );
    });
    flush();

    // Hover row 10 in the left pane.
    let pos10 = point(px(300.), px(row_center_y(10)));
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: pos10,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    let _ = weak.read_with(cx, |view, _| {
        println!("[selftest] hovered after MouseMove: {:?}", view.hovered);
    });

    // Drag-select rows 12..=14 in left pane (displayed rows 14..=16 because the
    // earlier alt-up hunk jump scrolled to row 2 = -44 px).
    let pos12 = point(px(300.), px(row_center_y(12)));
    let pos14 = point(px(300.), px(row_center_y(14)));
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: pos12,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: pos14,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: pos14,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
        cx,
    );

    // Vertical scroll over left pane: wheel down 220 px.
    let scroll_pos = point(px(300.), px(row_center_y(11)));
    let _ = window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position: scroll_pos,
            delta: ScrollDelta::Pixels(point(px(0.), px(-220.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }),
        cx,
    );
    // Horizontal wheel delta over left pane.
    let _ = window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position: scroll_pos,
            delta: ScrollDelta::Pixels(point(px(-150.), px(0.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }),
        cx,
    );

    // Shift+vertical wheel: maps to horizontal scrolling only; must not move vertically.
    let _ = window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position: scroll_pos,
            delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
            modifiers: Modifiers {
                shift: true,
                ..Default::default()
            },
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }),
        cx,
    );

    window.on_next_frame(move |window, cx| selftest_stage1(weak, window, cx));
}

fn selftest_stage1(weak: WeakEntity<WorkbenchView>, window: &mut Window, cx: &mut App) {
    println!("[selftest] stage 1: checking state after one rendered frame");
    let _ = weak.read_with(cx, |view, _| {
        let left = view.left_scroll.0.borrow().base_handle.offset();
        let right = view.right_scroll.0.borrow().base_handle.offset();
        println!(
            "[selftest] left_offset=({:.2},{:.2}) right_offset=({:.2},{:.2}) h_offset={:.2} sel={:?} hovered={:?}",
            left.x.as_f32(),
            left.y.as_f32(),
            right.x.as_f32(),
            right.y.as_f32(),
            view.h_offset,
            view.sel,
            view.hovered
        );
        let sync_ok = (left.y.as_f32() - right.y.as_f32()).abs() < 0.5
            && left.y.as_f32() < -100.0;
        println!(
            "[selftest] sync check: {} (left.y={:.1}, right.y={:.1})",
            if sync_ok { "PASS" } else { "FAIL" },
            left.y.as_f32(),
            right.y.as_f32()
        );
        let vertical_ok = (left.y.as_f32() + 264.0).abs() < 1.0
            && (right.y.as_f32() + 264.0).abs() < 1.0;
        println!(
            "[selftest] vertical-only scroll check: {} (expected -264.0 after hunk -44 + wheel -220; got left={:.1} right={:.1})",
            if vertical_ok { "PASS" } else { "FAIL" },
            left.y.as_f32(),
            right.y.as_f32()
        );
        let hscroll_ok = view.h_offset > 100.0;
        println!(
            "[selftest] hscroll check: {} (h_offset={:.1})",
            if hscroll_ok { "PASS" } else { "FAIL" },
            view.h_offset
        );
        let sel_ok = view.sel.is_some_and(|s| s.anchor == 14 && s.end == 16);
        println!(
            "[selftest] selection check: {} (sel={:?}; expected displayed rows 14..=16 after hunk-row-2 offset)",
            if sel_ok { "PASS" } else { "FAIL" },
            view.sel
        );
        println!(
            "[selftest] left.x={:.2} right.x={:.2} (must be 0; we render horizontal offset ourselves)",
            left.x.as_f32(),
            right.x.as_f32()
        );
    });
    flush();

    // Move the pointer onto a visible row (code area), then wait one frame so the
    // hover "+" button is part of the rendered hit-test tree before clicking it.
    let (top_scroll, _row_idx, row_y) = weak
        .read_with(cx, |view, _| {
            let off = view.left_scroll.0.borrow().base_handle.offset();
            let top = -off.y.as_f32();
            let idx = (top / ROW_HEIGHT).round() as usize + 6;
            let y = HEADER_HEIGHT + PANE_HEADER_HEIGHT + idx as f32 * ROW_HEIGHT - top + ROW_HEIGHT * 0.5;
            (top, idx, y)
        })
        .unwrap();
    let pos = point(px(300.), px(row_y));
    let _ = window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: pos,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    println!("[selftest] stage 1 -> scheduling stage 2 (hover plus click, scroll_top={top_scroll:.1})");
    flush();
    window.on_next_frame(move |window, cx| selftest_stage2(weak, window, cx, row_y));
}

fn selftest_stage2(weak: WeakEntity<WorkbenchView>, window: &mut Window, cx: &mut App, row_y: f32) {
    let hovered = weak
        .read_with(cx, |view, _| view.hovered)
        .unwrap_or(None);
    println!("[selftest] stage 2: clicking hover '+' button; hovered={hovered:?} at y={row_y:.1}");
    flush();
    let plus_pos = point(px(9.), px(row_y));
    let _ = window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: plus_pos,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    let _ = window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: plus_pos,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
        cx,
    );
    flush();

    // Quit through the key binding/action path.
    let handled =
        window.dispatch_keystroke(Keystroke::parse("ctrl-q").expect("valid keystroke"), cx);
    println!("[selftest] keystroke `ctrl-q` handled={handled}");
    println!("[selftest] done");
    flush();
    if !handled {
        cx.quit();
    }
}

fn run(opts: CliOptions) {
    let start = *PROCESS_START.get_or_init(Instant::now);
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            let names = cx.text_system().all_font_names();
            let interesting: Vec<String> = names
                .iter()
                .filter(|n| {
                    ["Cascadia", "Consolas", "Segoe UI", "YaHei", "SimSun", "Emoji"]
                        .iter()
                        .any(|k| n.contains(k))
                })
                .cloned()
                .collect();
            println!(
                "[info] DirectWrite font families: {} total; interesting: {:?}",
                names.len(),
                interesting
            );

            cx.bind_keys([
                KeyBinding::new("ctrl-q", Quit, Some("Workbench")),
                KeyBinding::new("ctrl-alt-s", ToggleSyncMode, Some("Workbench")),
                KeyBinding::new("alt-down", NextHunk, Some("Workbench")),
                KeyBinding::new("alt-up", PrevHunk, Some("Workbench")),
            ]);

            let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("gpui-validate".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    println!(
                        "[info] open_window: scale_factor={} bounds={:?} at +{:.1}ms",
                        window.scale_factor(),
                        window.bounds(),
                        elapsed_ms()
                    );
                    flush();
                    let view = cx.new(|cx| WorkbenchView::new(cx, window, opts));
                    let weak = view.downgrade();
                    window.on_next_frame(move |window, cx| {
                        println!(
                            "[first-frame] callback after frame #1: elapsed={:.1}ms from process start, scale_factor={}",
                            start.elapsed().as_secs_f64() * 1000.0,
                            window.scale_factor()
                        );
                        flush();
                        if opts.selftest {
                            selftest_stage0(weak.clone(), window, cx);
                        } else if opts.stress {
                            start_stress(weak.clone(), window, cx);
                        }
                    });
                    view
                },
            );
            opening.detach_and_log_err(cx);
            cx.activate(true);
        });
}

fn main() {
    PROCESS_START.get_or_init(Instant::now);
    let args: Vec<String> = std::env::args().collect();
    let opts = CliOptions::parse(&args);
    println!(
        "[info] gpui-validate starting: pid={} opts={:?} at +{:.1}ms",
        std::process::id(),
        opts,
        elapsed_ms()
    );
    flush();
    run(opts);
}
