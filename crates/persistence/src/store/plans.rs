//! ModificationPlan 仓储：计划以 JSON 列保存，源/目标版本与确认人作为关系列。

use rusqlite::{OptionalExtension, params};
use rw_core::{ModificationPlan, VersionId};

use super::Store;
use super::util::{actor_json, decode, encode, ensure_updated};
use crate::error::Result;

/// 带数据库行号的已保存修改计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPlan {
    /// 数据库自增主键。
    pub id: i64,
    /// 修改计划内容（含人工确认状态）。
    pub plan: ModificationPlan,
}

impl Store {
    /// 写入修改计划，返回新行号。
    pub fn insert_plan(&self, plan: &ModificationPlan) -> Result<i64> {
        let conn = self.lock()?;
        let approved_by = plan.approved_by().map(actor_json).transpose()?;
        conn.execute(
            "INSERT INTO modification_plans(source_version_id, target_version_id, approved_by_json, plan_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                plan.source_version().to_string(),
                plan.target_version().to_string(),
                approved_by,
                encode(plan)?,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 更新已存在的计划（如人工确认后的 `approved_by`）；不存在时返回 [`crate::PersistenceError::NotFound`]。
    pub fn update_plan(&self, id: i64, plan: &ModificationPlan) -> Result<()> {
        let conn = self.lock()?;
        let approved_by = plan.approved_by().map(actor_json).transpose()?;
        let changed = conn.execute(
            "UPDATE modification_plans
             SET source_version_id = ?1, target_version_id = ?2, approved_by_json = ?3, plan_json = ?4
             WHERE id = ?5",
            params![
                plan.source_version().to_string(),
                plan.target_version().to_string(),
                approved_by,
                encode(plan)?,
                id,
            ],
        )?;
        ensure_updated(changed, "modification plan", &id)
    }

    /// 按行号读取修改计划。
    pub fn plan(&self, id: i64) -> Result<Option<StoredPlan>> {
        let conn = self.lock()?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, plan_json FROM modification_plans WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((id, json)) => Ok(Some(StoredPlan {
                id,
                plan: decode(&json)?,
            })),
        }
    }

    /// 列出目标版本相关的修改计划（按行号排序）。
    pub fn list_plans_by_target(&self, target: VersionId) -> Result<Vec<StoredPlan>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT id, plan_json FROM modification_plans WHERE target_version_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![target.to_string()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut plans = Vec::new();
        for row in rows {
            let (id, json) = row?;
            plans.push(StoredPlan {
                id,
                plan: decode(&json)?,
            });
        }
        Ok(plans)
    }

    /// 删除修改计划；返回是否删除了行。
    pub fn delete_plan(&self, id: i64) -> Result<bool> {
        let conn = self.lock()?;
        let changed = conn.execute("DELETE FROM modification_plans WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }
}
