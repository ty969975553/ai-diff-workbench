//! 仓储层共用的 JSON / 时间 / 行读取辅助函数。

use rusqlite::{Transaction, params};
use rw_core::{Actor, AuditEvent, SessionId, Timestamp};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{PersistenceError, Result};

/// 把核心类型序列化为单列 JSON 文本。
pub(crate) fn encode<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

/// 解析聚合 JSON 列。
pub(crate) fn decode<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(serde_json::from_str(text)?)
}

/// 时间戳转 Unix 毫秒列值。
pub(crate) fn millis(at: Timestamp) -> i64 {
    at.as_unix_millis()
}

/// 操作者 JSON 列值。
pub(crate) fn actor_json(actor: &Actor) -> Result<String> {
    encode(actor)
}

/// 断言更新影响了至少一行，否则返回 [`PersistenceError::NotFound`]。
pub(crate) fn ensure_updated(
    changed: usize,
    entity: &'static str,
    id: &impl std::fmt::Display,
) -> Result<()> {
    if changed == 0 {
        Err(PersistenceError::NotFound {
            entity,
            id: id.to_string(),
        })
    } else {
        Ok(())
    }
}

/// 删除某个实体的审计投影行。
pub(crate) fn clear_audit_rows(
    tx: &Transaction<'_>,
    entity_type: &str,
    entity_id: &str,
) -> Result<()> {
    tx.execute(
        "DELETE FROM audit_events WHERE entity_type = ?1 AND entity_id = ?2",
        params![entity_type, entity_id],
    )?;
    Ok(())
}

/// 把审计事件列表写入审计投影表。
pub(crate) fn insert_audit_rows(
    tx: &Transaction<'_>,
    session_id: SessionId,
    entity_type: &str,
    entity_id: &str,
    audit: &[AuditEvent],
) -> Result<()> {
    let session = session_id.to_string();
    let mut statement = tx.prepare(
        "INSERT INTO audit_events(session_id, entity_type, entity_id, seq, at_ms, actor_json, action, details)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (seq, event) in audit.iter().enumerate() {
        let seq = i64::try_from(seq).unwrap_or(i64::MAX);
        statement.execute(params![
            session,
            entity_type,
            entity_id,
            seq,
            millis(event.at),
            actor_json(&event.actor)?,
            event.action,
            event.details,
        ])?;
    }
    Ok(())
}
