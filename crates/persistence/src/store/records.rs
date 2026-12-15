//! 辅助记录仓储：Agent 导入幂等键、Apply 历史（记录 JSON 列）与审计事件查询。

use rusqlite::{OptionalExtension, params};
use rw_core::{Actor, AuditEvent, SessionId, Timestamp, VersionId};
use serde::{Deserialize, Serialize};

use super::Store;
use super::util::{actor_json, decode, millis};
use crate::error::Result;

/// Agent Result 导入记录：以 `(package_id, result_hash)` 为幂等键（AGENT-PROTOCOL §9.6）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentImportRecord {
    /// Review Package 标识。
    pub package_id: String,
    /// Agent Result 规范化 JSON 的 SHA-256 摘要。
    pub result_hash: String,
    /// 关联的 Review Session（如有）。
    #[serde(default)]
    pub session_id: Option<SessionId>,
    /// 本次导入创建或关联的 Version（如有）。
    #[serde(default)]
    pub version_id: Option<VersionId>,
    /// 提交结果的 Agent 来源信息（如有）。
    #[serde(default)]
    pub agent: Option<Actor>,
    /// 校验是否通过（被拒绝的导入同样记录，便于审计）。
    pub accepted: bool,
    /// 校验失败时的结构化错误列表；成功时为空。
    #[serde(default)]
    pub errors: Vec<String>,
    /// 导入时间（UTC）。
    pub imported_at: Timestamp,
    /// Agent 结果中规范化测试记录的 JSON 文本（空字符串表示无记录）。
    #[serde(default)]
    pub test_records_json: String,
}

/// Apply 写入范围模式（spec §11）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    /// 整个版本。
    Entire,
    /// 选定文件集合。
    Files,
    /// 选定 Hunk 集合。
    Hunks,
}

impl ApplyMode {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Entire => "entire",
            Self::Files => "files",
            Self::Hunks => "hunks",
        }
    }

    /// 从字符串解析；非法值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "entire" => Some(Self::Entire),
            "files" => Some(Self::Files),
            "hunks" => Some(Self::Hunks),
            _ => None,
        }
    }
}

/// 一次 Apply 的历史记录；选择范围、测试结果等细节保存在 `details_json`（JSON 文本）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyHistoryRecord {
    /// 所属会话。
    pub session_id: SessionId,
    /// 被应用的版本。
    pub version_id: VersionId,
    /// 应用模式。
    pub mode: ApplyMode,
    /// 事务标识（对应 rw-apply 的 journal 事务）。
    pub tx_id: String,
    /// journal 路径。
    pub journal_path: String,
    /// 当前状态（如 `committed`、`rolled_back`、`undone`）。
    pub state: String,
    /// 创建时间（UTC）。
    pub created_at: Timestamp,
    /// 附加记录（选择范围、Diff 摘要、测试记录等）的 JSON 文本。
    #[serde(default)]
    pub details_json: String,
}

/// 带数据库行号的 Apply 历史记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredApplyRecord {
    /// 数据库自增主键。
    pub id: i64,
    /// 历史记录内容。
    pub record: ApplyHistoryRecord,
}

/// 审计投影表中的一条事件，附带所属实体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    /// 实体类型（`approval` 或 `annotation`）。
    pub entity_type: String,
    /// 实体标识（会话 ID 或批注 ID）。
    pub entity_id: String,
    /// 审计事件本身。
    pub event: AuditEvent,
}

impl Store {
    /// 写入一条 Agent 导入记录；同一 `(package_id, result_hash)` 已存在时不重复写入并返回 `false`。
    pub fn insert_agent_import(&self, record: &AgentImportRecord) -> Result<bool> {
        let conn = self.lock()?;
        let agent = record.agent.as_ref().map(actor_json).transpose()?;
        let changed = conn.execute(
            "INSERT INTO agent_imports(
                 package_id, result_hash, session_id, version_id, agent_json,
                 accepted, errors_json, imported_at_ms, record_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(package_id, result_hash) DO NOTHING",
            params![
                record.package_id,
                record.result_hash,
                record.session_id.map(|id| id.to_string()),
                record.version_id.map(|id| id.to_string()),
                agent,
                i64::from(record.accepted),
                super::util::encode(&record.errors)?,
                millis(record.imported_at),
                super::util::encode(record)?,
            ],
        )?;
        Ok(changed > 0)
    }

    /// 按幂等键查询 Agent 导入记录。
    pub fn agent_import(
        &self,
        package_id: &str,
        result_hash: &str,
    ) -> Result<Option<AgentImportRecord>> {
        let conn = self.lock()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT record_json FROM agent_imports WHERE package_id = ?1 AND result_hash = ?2",
                params![package_id, result_hash],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|text| decode(&text)).transpose()
    }

    /// 列出会话关联的 Agent 导入记录（按导入顺序）。
    pub fn list_agent_imports_by_session(
        &self,
        session_id: SessionId,
    ) -> Result<Vec<AgentImportRecord>> {
        let conn = self.lock()?;
        let mut statement = conn
            .prepare("SELECT record_json FROM agent_imports WHERE session_id = ?1 ORDER BY id")?;
        let rows = statement.query_map(params![session_id.to_string()], |row| {
            row.get::<_, String>(0)
        })?;
        let mut records = Vec::new();
        for row in rows {
            records.push(decode(&row?)?);
        }
        Ok(records)
    }

    /// 写入一条 Apply 历史记录，返回新行号。
    pub fn record_apply(&self, record: &ApplyHistoryRecord) -> Result<i64> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO apply_history(
                 session_id, version_id, mode, tx_id, journal_path, state, created_at_ms, record_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                record.session_id.to_string(),
                record.version_id.to_string(),
                record.mode.as_str(),
                record.tx_id,
                record.journal_path,
                record.state,
                millis(record.created_at),
                super::util::encode(record)?,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 更新已存在的 Apply 历史记录（状态、细节等）；不存在时返回 [`PersistenceError::NotFound`]。
    pub fn update_apply_record(&self, id: i64, record: &ApplyHistoryRecord) -> Result<()> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE apply_history SET
                 session_id = ?1, version_id = ?2, mode = ?3, tx_id = ?4,
                 journal_path = ?5, state = ?6, record_json = ?7
             WHERE id = ?8",
            params![
                record.session_id.to_string(),
                record.version_id.to_string(),
                record.mode.as_str(),
                record.tx_id,
                record.journal_path,
                record.state,
                super::util::encode(record)?,
                id,
            ],
        )?;
        super::util::ensure_updated(changed, "apply history", &id)
    }

    /// 按行号读取 Apply 历史记录。
    pub fn apply_record(&self, id: i64) -> Result<Option<StoredApplyRecord>> {
        let conn = self.lock()?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, record_json FROM apply_history WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((id, json)) => Ok(Some(StoredApplyRecord {
                id,
                record: decode(&json)?,
            })),
        }
    }

    /// 列出会话的 Apply 历史（按创建时间与行号排序）。
    pub fn list_apply_history(&self, session_id: SessionId) -> Result<Vec<StoredApplyRecord>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, record_json FROM apply_history WHERE session_id = ?1 ORDER BY created_at_ms, id",
        )?;
        let rows = statement.query_map(params![session_id.to_string()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, json) = row?;
            records.push(StoredApplyRecord {
                id,
                record: decode(&json)?,
            });
        }
        Ok(records)
    }

    /// 列出会话的审计事件投影（按写入顺序）。
    pub fn list_audit_events(&self, session_id: SessionId) -> Result<Vec<AuditEntry>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT entity_type, entity_id, at_ms, actor_json, action, details
             FROM audit_events WHERE session_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![session_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (entity_type, entity_id, at, actor_json, action, details) = row?;
            let event = AuditEvent::new(
                Timestamp::from_unix_millis(at),
                &decode(&actor_json)?,
                action,
                details,
            );
            entries.push(AuditEntry {
                entity_type,
                entity_id,
                event,
            });
        }
        Ok(entries)
    }
}
