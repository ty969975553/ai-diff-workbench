//! # rw-core
//!
//! 业务领域模型（不依赖 GPUI）：ReviewSession、BaseSnapshot、Version、Annotation，
//! 以及四条互相独立的状态轴：AI Assessment、Human Decision、Implementation Status、Review Approval（spec §4、§5.3、§10）。
//!
//! **状态：尚未实现**——Phase 3（Review Session / Version）起实现，Phase 4–5 扩展批注与评估状态，见 `docs/ROADMAP.md`。
//! Phase 0 中本 crate 只用于固定工作区结构与依赖方向，不包含任何功能代码。
