//! Version 聚合仓储：版本元数据、来源/父级追踪与修改记录（JSON 列往返）。

use rusqlite::{OptionalExtension, params};
use rw_core::{SessionId, Version, VersionId, VersionParent};

use super::Store;
use super::util::{actor_json, decode, encode, ensure_updated, millis};
use crate::error::Result;

impl Store {
    /// 写入一个版本。所属会话必须已存在（外键约束）。
    pub fn insert_version(&self, version: &Version) -> Result<()> {
        let conn = self.lock()?;
        let parent_version_id = match version.parent() {
            VersionParent::Base => None,
            VersionParent::Version { version_id } => Some(version_id.to_string()),
        };
        conn.execute(
            "INSERT INTO versions(
                 id, session_id, label, parent_version_id, parent_json, source_json,
                 snapshot_ref, description, created_at_ms, created_by_json, status, version_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                version.id().to_string(),
                version.session_id().to_string(),
                version.label(),
                parent_version_id,
                encode(&version.parent())?,
                encode(version.source())?,
                version.snapshot_ref(),
                version.description(),
                millis(version.created_at()),
                actor_json(version.created_by())?,
                version.status().as_str(),
                encode(version)?,
            ],
        )?;
        Ok(())
    }

    /// 更新已存在的版本（状态、说明、修改记录等）；不存在时返回 [`crate::PersistenceError::NotFound`]。
    pub fn update_version(&self, version: &Version) -> Result<()> {
        let conn = self.lock()?;
        let parent_version_id = match version.parent() {
            VersionParent::Base => None,
            VersionParent::Version { version_id } => Some(version_id.to_string()),
        };
        let changed = conn.execute(
            "UPDATE versions SET
                 label = ?1, parent_version_id = ?2, parent_json = ?3, source_json = ?4,
                 snapshot_ref = ?5, description = ?6, created_by_json = ?7, status = ?8,
                 version_json = ?9
             WHERE id = ?10",
            params![
                version.label(),
                parent_version_id,
                encode(&version.parent())?,
                encode(version.source())?,
                version.snapshot_ref(),
                version.description(),
                actor_json(version.created_by())?,
                version.status().as_str(),
                encode(version)?,
                version.id().to_string(),
            ],
        )?;
        ensure_updated(changed, "version", &version.id())
    }

    /// 按标识读取版本。
    pub fn version(&self, id: VersionId) -> Result<Option<Version>> {
        let conn = self.lock()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT version_json FROM versions WHERE id = ?1",
                params![id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|text| decode(&text)).transpose()
    }

    /// 列出会话内的全部版本（按创建时间与 ID 排序，包含 `Deleted` 状态的记录）。
    pub fn list_versions_by_session(&self, session_id: SessionId) -> Result<Vec<Version>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT version_json FROM versions WHERE session_id = ?1 ORDER BY created_at_ms, id",
        )?;
        let rows = statement.query_map(params![session_id.to_string()], |row| {
            row.get::<_, String>(0)
        })?;
        let mut versions = Vec::new();
        for row in rows {
            versions.push(decode(&row?)?);
        }
        Ok(versions)
    }
}
