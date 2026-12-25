//! # rw-ui-diff
//!
//! 基于 GPUI 的代码面板与 Diff 视图（spec §12）。
//!
//! - Phase 0：虚拟化的只读代码面板（[`code_pane`]）与与 GPUI 无关的视图模型
//!   （[`model`]），两个面板可独立滚动、各自拥有光标 / 查找 / 字号状态。
//! - Phase 1：双栏 Diff Viewer（[`diff_view`] / [`diff_model`]）：双栏同步 / 独立滚动 /
//!   Unified 三种模式、行内高亮、语法高亮合并、查找、选区、悬停操作条、Hunk 导航与
//!   接受 / 拒绝 / 撤销、空白字符显示与忽略空白、稳定 Hunk ID 决策。
//!
//! 本 crate 通过 `extern crate gpui_kit as gpui;` 使用 GPUI Kit 再导出的 GPUI 0.3.0，
//! 不直接依赖 `gpui`；逻辑全部放在 GPUI 无关模块中以便在无 GPU 的单元测试中验证。

extern crate gpui_kit as gpui;

pub mod code_pane;
pub mod decisions;
pub mod diff_model;
mod diff_render;
pub mod diff_view;
mod file_view;
pub mod model;
pub mod whitespace;

pub use code_pane::{CodePane, CodePaneEvent, eol_label, header_metadata};
pub use decisions::{HunkDecision, HunkDecisionChange, HunkDecisionSet, ScopedHunkDecisionStore};
pub use diff_model::{
    DEFAULT_SPLIT_RATIO, DEFAULT_SYNTAX_PREFETCH_LINES, DEFAULT_SYNTAX_VIEWPORT_MARGIN_LINES,
    DiffDisplayMode, DiffFindMatch, DiffListId, DiffPane, DiffScrollTarget, DiffSide,
    DiffViewModel, DiffViewStatus, HORIZONTAL_STEP_CHARS, LineMarkers, LineRange, LineSelection,
    MAX_SPLIT_RATIO, MIN_PANE_WIDTH_PX, MIN_SPLIT_RATIO, SideLineInfo, format_location,
    format_markdown_link,
};
pub use diff_view::{
    ClearSelection, CopyKind, CopyLocation, CopySelection, CycleInlineMode, DiffView,
    DiffViewEvent, KEY_CONTEXT, NextHunk, PreviousHunk, RedoHunkDecision, SelectAllLines,
    SyntaxRangeRequested, ToggleIgnoreWhitespace, ToggleSyncMode, ToggleUnified,
    ToggleWhitespaceDisplay, UndoHunkDecision, bind_keys,
};
pub use file_view::{BlameRow, FileSyntaxRangeRequested, FileView, FileViewEvent};
pub use model::{
    DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE_PX, FindMatch, FindState, GoToLineError,
    MAX_FONT_SIZE_PX, MIN_FONT_SIZE_PX, PaneModel, PaneStatus, ScrollPolicy, ScrollRequest,
};
pub use whitespace::{SPACE_GLYPH, TAB_GLYPH, WhitespaceDisplay};
