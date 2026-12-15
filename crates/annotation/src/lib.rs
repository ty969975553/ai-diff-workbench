//! # rw-annotation
//!
//! 人工批注的代码锚点（行号 + 内容哈希 + 前后文 + Blob Hash + 版本 + Diff Side）、
//! 代码变化后的重定位与 Stale 判定（spec §5.5）。禁止把批注自动绑定到错误代码。
//!
//! **状态：尚未实现**——Phase 4（批注系统）实现，见 `docs/ROADMAP.md`。
//! Phase 0 中本 crate 只用于固定工作区结构与依赖方向，不包含任何功能代码。
