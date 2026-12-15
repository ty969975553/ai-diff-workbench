//! # rw-persistence
//!
//! AI Code Review Workbench 的持久层（不依赖 GPUI，不触碰用户仓库）：
//!
//! - [`Store`]：SQLite（rusqlite bundled）持久化，WAL、`foreign_keys=ON`、`busy_timeout`、
//!   基于 `PRAGMA user_version` 的迁移；以 `Mutex<Connection>` 单写者方式串行化访问，
//!   按聚合提供 insert / update / get / list 仓储方法（见 docs/DECISIONS.md D-009）；
//! - [`SnapshotStore`]：完全独立的私有 bare 快照对象库（无 alternates，D-008），
//!   强制通过 `write_buf` 写入私有对象，支持 tree/commit 写入、`refs/rw/<kind>/<id>` 引用、
//!   文件读取与列出、快照差异、目录物化与目录回写；
//! - 辅助记录：Agent 导入幂等键（[`AgentImportRecord`]）、Apply 历史（[`ApplyHistoryRecord`]）
//!   与审计事件投影查询（[`AuditEntry`]）。
//!
//! 版本删除时调用 [`SnapshotStore::delete_ref`] 丢弃引用；不可达对象的 GC 尚未实现（见 not_done 报告）。
//! 应用只应在后台线程调用本 crate，UI 不直接访问 SQLite 或对象库（spec §12）。

pub mod error;
mod snapshot;
mod store;

pub use error::{PersistenceError, Result};
pub use snapshot::{
    ChangeKind, MATERIALIZE_MARKER_FILE, PathChange, SnapshotChangeKind, SnapshotFile,
    SnapshotPathChange, SnapshotStore, WrittenSnapshotFile, WrittenTree, materialize_marker_path,
};
pub use store::{
    AgentImportRecord, ApplyHistoryRecord, ApplyMode, AuditEntry, SCHEMA_VERSION, Store,
    StoredApplyRecord, StoredPlan,
};
