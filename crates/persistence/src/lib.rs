//! # rw-persistence
//!
//! SQLite 持久化与迁移；独立私有快照对象库 SnapshotStore（不使用 alternates，不写入用户 .git，见 docs/DECISIONS.md D-008/D-009）。
//!
//! **状态：尚未实现**——Phase 3（快照）与 Phase 4（批注持久化）实现，见 `docs/ROADMAP.md`。
//! Phase 0 中本 crate 只用于固定工作区结构与依赖方向，不包含任何功能代码。
