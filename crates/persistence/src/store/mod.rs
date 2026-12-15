//! SQLite 持久层：单写者 [`Store`]，按聚合划分为多个仓储方法模块。
//!
//! 连接以 `Mutex<Connection>` 串行化访问，应用只在后台线程调用；每次多表写入都在一个事务内完成，
//! 任何失败自动回滚，[`Store`] 与 [`crate::SnapshotStore`] 一样不触碰用户仓库。

mod annotations;
mod migrations;
mod plans;
mod records;
mod sessions;
mod util;
mod versions;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::Connection;
use rw_core::SessionId;

use crate::error::{PersistenceError, Result};

pub use migrations::SCHEMA_VERSION;
pub use plans::StoredPlan;
pub use records::{
    AgentImportRecord, ApplyHistoryRecord, ApplyMode, AuditEntry, StoredApplyRecord,
};

/// BUSY 等待上限（毫秒）。
const BUSY_TIMEOUT_MS: u64 = 5_000;

/// SQLite 持久化入口：持有单个连接并以互斥锁串行化读写。
///
/// 打开时启用 WAL、`foreign_keys=ON`、`busy_timeout=5000`、`synchronous=NORMAL`，
/// 并按 `PRAGMA user_version` 自动迁移到最新 schema。
pub struct Store {
    conn: Mutex<Connection>,
    path: Option<std::path::PathBuf>,
}

impl Store {
    /// 打开（或创建）位于 `path` 的数据库文件并执行迁移。
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        configure_connection(&conn, true)?;
        let mut store = Self {
            conn: Mutex::new(conn),
            path: Some(path.to_path_buf()),
        };
        store.migrate()?;
        tracing::debug!(path = %path.display(), schema_version = SCHEMA_VERSION, "opened persistence store");
        Ok(store)
    }

    /// 在内存数据库中打开一个已迁移的 [`Store`]（用于测试与临时计算）。
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        let mut store = Self {
            conn: Mutex::new(conn),
            path: None,
        };
        store.migrate()?;
        Ok(store)
    }

    /// 当前 `PRAGMA user_version`。
    pub fn schema_version(&self) -> Result<u32> {
        let conn = self.lock()?;
        schema_version(&conn)
    }

    /// 数据库文件路径；内存库返回 `None`。
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// 删除会话；外键级联删除版本、批注、审批、审计与 Apply 记录。返回是否删除了行。
    pub fn delete_session(&self, id: SessionId) -> Result<bool> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM sessions WHERE id = ?1", [id.to_string()])?;
        Ok(changed > 0)
    }

    /// 获取连接锁。
    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| PersistenceError::LockPoisoned)
    }

    /// 把所有高于当前版本的迁移依次应用到 `user_version`。
    fn migrate(&mut self) -> Result<u32> {
        let conn = self
            .conn
            .get_mut()
            .map_err(|_| PersistenceError::LockPoisoned)?;
        migrate(conn)
    }
}

/// 配置连接 PRAGMA；`require_wal` 为真时校验 WAL 生效。
fn configure_connection(conn: &Connection, require_wal: bool) -> Result<()> {
    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
    let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if require_wal && !mode.eq_ignore_ascii_case("wal") {
        return Err(PersistenceError::InvalidDatabase(format!(
            "expected WAL journal mode, got {mode}"
        )));
    }
    conn.execute_batch(
        "PRAGMA foreign_keys=ON;
         PRAGMA synchronous=NORMAL;
         PRAGMA temp_store=MEMORY;",
    )?;
    Ok(())
}

/// 读取 `PRAGMA user_version`。
fn schema_version(conn: &Connection) -> Result<u32> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    u32::try_from(version)
        .map_err(|_| PersistenceError::InvalidDatabase(format!("negative user_version {version}")))
}

/// 应用迁移；幂等，返回最终版本。
fn migrate(conn: &mut Connection) -> Result<u32> {
    let mut current = schema_version(conn)?;
    while (current as usize) < migrations::MIGRATIONS.len() {
        let next = current + 1;
        let tx = conn.transaction()?;
        tx.execute_batch(migrations::MIGRATIONS[current as usize])?;
        tx.pragma_update(None, "user_version", i64::from(next))?;
        tx.commit()?;
        current = next;
    }
    Ok(current)
}
