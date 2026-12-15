//! # rw-ui-diff
//!
//! 基于 GPUI 的代码面板与 Diff 视图（spec §12）。
//!
//! - Phase 0：虚拟化的只读代码面板（[`code_pane`]）与与 GPUI 无关的视图模型
//!   （[`model`]），两个面板可独立滚动、各自拥有光标 / 查找 / 字号状态。
//! - Phase 1：双栏 Diff Viewer（见 `docs/ROADMAP.md`）。
//!
//! 本 crate 通过 `extern crate gpui_kit as gpui;` 使用 GPUI Kit 再导出的 GPUI 0.3.0，
//! 不直接依赖 `gpui`；逻辑全部放在 [`model`] 中以便在无 GPU 的单元测试中验证。

extern crate gpui_kit as gpui;

pub mod code_pane;
pub mod model;

pub use code_pane::{CodePane, CodePaneEvent, eol_label, header_metadata};
pub use model::{
    DEFAULT_FONT_SIZE_PX, FindMatch, FindState, GoToLineError, MAX_FONT_SIZE_PX, MIN_FONT_SIZE_PX,
    PaneModel, PaneStatus, ScrollPolicy, ScrollRequest,
};
