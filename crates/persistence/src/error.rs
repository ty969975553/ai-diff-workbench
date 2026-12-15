//! 持久层统一错误类型。

use std::path::PathBuf;

use rw_core::DomainError;

/// `rw-persistence` 的错误类型：SQLite、快照对象库、JSON 往返与 IO 错误。
#[derive(Debug, thiserror::Error)]
pub enum PersistenceError {
    /// SQLite 操作失败（含约束/外键/事务错误）。
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// JSON 序列化或反序列化失败。
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// 文件系统 IO 失败。
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// 私有快照对象库的 gix 操作失败。
    #[error("git object store error: {0}")]
    Git(#[from] gix::Error),

    /// `rw-core` 领域错误（标识解析、状态机等）。
    #[error(transparent)]
    Domain(#[from] DomainError),

    /// 互斥锁被毒化（某个持锁线程发生 panic）。
    #[error("store lock poisoned")]
    LockPoisoned,

    /// 目标记录不存在（更新操作要求记录已存在）。
    #[error("{entity} not found: {id}")]
    NotFound {
        /// 实体类型名。
        entity: &'static str,
        /// 实体标识字符串。
        id: String,
    },

    /// 对象库中的对象 ID 不是 40 位十六进制 SHA-1。
    #[error("invalid object id: {0}")]
    InvalidObjectId(String),

    /// 路径不合法（绝对路径、遍历、保留分隔符或保留文件名等）。
    #[error("invalid snapshot path: {0}")]
    InvalidPath(String),

    /// 引用名称（kind 或 id）不合法。
    #[error("invalid ref name: {0}")]
    InvalidRef(String),

    /// 物化目标目录非空，且没有指向同一版本的标记文件。
    #[error("destination directory is not empty and has no matching marker: {}", .0.display())]
    DestinationNotEmpty(PathBuf),

    /// 物化标记文件内容非法或版本不匹配。
    #[error("invalid materialize marker: {0}")]
    InvalidMarker(String),

    /// 私有快照库存在 alternates 文件（D-008 要求完全独立）。
    #[error("snapshot store must not use alternates: {}", .0.display())]
    AlternatesNotAllowed(PathBuf),

    /// 存储目录非空但不是合法的 bare 仓库。
    #[error("snapshot store directory is not a bare repository: {}", .0.display())]
    InvalidStoreDirectory(PathBuf),

    /// 数据库配置或版本状态异常。
    #[error("invalid database state: {0}")]
    InvalidDatabase(String),
}

/// 本 crate 的 `Result` 别名。
pub type Result<T> = std::result::Result<T, PersistenceError>;
