//! Spike library for gix 0.91 / snapshot store / SQLite / Windows file transaction probes.
//!
//! Feature flags (default = all):
//! - `gix`: `git_probe`, `snapshot_store`
//! - `sqlite`: `db` (rusqlite 0.44 bundled)
//! - `fs-tx`: `fs_tx` (uses gix's SHA-1 hasher)

#[cfg(feature = "sqlite")]
pub mod db;
#[cfg(feature = "fs-tx")]
pub mod fs_tx;
#[cfg(feature = "gix")]
pub mod git_probe;
#[cfg(feature = "gix")]
pub mod snapshot_store;
