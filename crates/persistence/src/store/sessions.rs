//! Session 聚合仓储：会话、不可变 BaseSnapshot（含文件元数据）与 ReviewApproval。

use rusqlite::{OptionalExtension, Transaction, params};
use rw_core::{
    ApprovalState, BaseSnapshot, BaseSnapshotId, ReviewApproval, ReviewSession, SessionId,
};

use super::Store;
use super::util::{
    actor_json, clear_audit_rows, decode, encode, ensure_updated, insert_audit_rows, millis,
};
use crate::error::Result;

impl Store {
    /// 写入会话聚合（BaseSnapshot + 文件元数据 + 会话 + 审批），在单个事务内完成。
    pub fn insert_session(&self, session: &ReviewSession) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        write_base_snapshot(&tx, session.base())?;
        let session_json = encode(session)?;
        tx.execute(
            "INSERT INTO sessions(id, title, repo_root, created_at_ms, status, base_snapshot_id, session_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session.id().to_string(),
                session.title(),
                session.repo_root(),
                millis(session.created_at()),
                session.status().as_str(),
                session.base().id().to_string(),
                session_json,
            ],
        )?;
        write_approval(&tx, session.id(), session.approval())?;
        tx.commit()?;
        Ok(())
    }

    /// 更新已存在的会话聚合（标题、状态、审批与版本登记）；不存在时返回 [`PersistenceError::NotFound`]。
    pub fn update_session(&self, session: &ReviewSession) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        upsert_base_snapshot(&tx, session.base())?;
        let session_json = encode(session)?;
        let changed = tx.execute(
            "UPDATE sessions
             SET title = ?1, repo_root = ?2, status = ?3, base_snapshot_id = ?4, session_json = ?5
             WHERE id = ?6",
            params![
                session.title(),
                session.repo_root(),
                session.status().as_str(),
                session.base().id().to_string(),
                session_json,
                session.id().to_string(),
            ],
        )?;
        ensure_updated(changed, "session", &session.id())?;
        write_approval(&tx, session.id(), session.approval())?;
        tx.commit()?;
        Ok(())
    }

    /// 读取会话聚合；不存在返回 `None`。
    pub fn session(&self, id: SessionId) -> Result<Option<ReviewSession>> {
        let conn = self.lock()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT session_json FROM sessions WHERE id = ?1",
                params![id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|text| decode(&text)).transpose()
    }

    /// 列出全部会话（按创建时间与 ID 排序）。
    pub fn list_sessions(&self) -> Result<Vec<ReviewSession>> {
        let conn = self.lock()?;
        let mut statement =
            conn.prepare("SELECT session_json FROM sessions ORDER BY created_at_ms, id")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(decode(&row?)?);
        }
        Ok(sessions)
    }

    /// 按标识读取不可变 BaseSnapshot。
    pub fn base_snapshot(&self, id: BaseSnapshotId) -> Result<Option<BaseSnapshot>> {
        let conn = self.lock()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT snapshot_json FROM base_snapshots WHERE id = ?1",
                params![id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|text| decode(&text)).transpose()
    }

    /// 读取会话当前的审批状态轴。
    pub fn approval(&self, session_id: SessionId) -> Result<Option<ReviewApproval>> {
        let conn = self.lock()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT approval_json FROM approvals WHERE session_id = ?1",
                params![session_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|text| decode(&text)).transpose()
    }
}

/// 写入 BaseSnapshot 主行与文件元数据行。
fn write_base_snapshot(tx: &Transaction<'_>, base: &BaseSnapshot) -> Result<()> {
    let snapshot_json = encode(base)?;
    let (head_commit, head_branch) = match base.head() {
        Some(head) => (Some(head.commit.clone()), head.branch.clone()),
        None => (None, None),
    };
    let layers = base.layers();
    tx.execute(
        "INSERT INTO base_snapshots(
             id, captured_at_ms, head_commit, head_branch, layer_head, layer_index,
             layer_working_tree, untracked_paths_json, snapshot_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            base.id().to_string(),
            millis(base.captured_at()),
            head_commit,
            head_branch,
            layers.head,
            layers.index,
            layers.working_tree,
            encode(&base.untracked_paths().to_vec())?,
            snapshot_json,
        ],
    )?;
    write_base_files(tx, base)
}

/// 写入或刷新 BaseSnapshot（内容不可变，仅保证文件元数据投影存在）。
fn upsert_base_snapshot(tx: &Transaction<'_>, base: &BaseSnapshot) -> Result<()> {
    let snapshot_id = base.id().to_string();
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM base_snapshots WHERE id = ?1",
            params![snapshot_id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return write_base_snapshot(tx, base);
    }
    tx.execute(
        "DELETE FROM base_snapshot_files WHERE snapshot_id = ?1",
        params![snapshot_id],
    )?;
    write_base_files(tx, base)
}

/// 写入文件元数据投影行。
fn write_base_files(tx: &Transaction<'_>, base: &BaseSnapshot) -> Result<()> {
    let snapshot_id = base.id().to_string();
    let mut statement = tx.prepare(
        "INSERT INTO base_snapshot_files(snapshot_id, ordinal, path, executable, size, encoding, eol_style, blob_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (ordinal, file) in base.files().iter().enumerate() {
        let ordinal = i64::try_from(ordinal).unwrap_or(i64::MAX);
        let size = i64::try_from(file.size).unwrap_or(i64::MAX);
        statement.execute(params![
            snapshot_id,
            ordinal,
            file.path,
            i64::from(file.executable),
            size,
            file.encoding,
            file.eol_style.as_str(),
            file.blob_id,
        ])?;
    }
    Ok(())
}

/// 写入审批行与审批审计投影。
fn write_approval(
    tx: &Transaction<'_>,
    session_id: SessionId,
    approval: &ReviewApproval,
) -> Result<()> {
    let session = session_id.to_string();
    let state = approval.state();
    let approved_version = approval.approved_version().map(|id| id.to_string());
    let approved_by = approval.approved_by().map(actor_json).transpose()?;
    let approved_at = match state {
        ApprovalState::Approved { at, .. } => Some(millis(*at)),
        _ => None,
    };
    tx.execute(
        "INSERT INTO approvals(session_id, state_name, state_json, approved_version_id, approved_by_json, approved_at_ms, approval_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(session_id) DO UPDATE SET
             state_name = excluded.state_name,
             state_json = excluded.state_json,
             approved_version_id = excluded.approved_version_id,
             approved_by_json = excluded.approved_by_json,
             approved_at_ms = excluded.approved_at_ms,
             approval_json = excluded.approval_json",
        params![
            session,
            state.as_str(),
            encode(state)?,
            approved_version,
            approved_by,
            approved_at,
            encode(approval)?,
        ],
    )?;
    clear_audit_rows(tx, "approval", &session)?;
    insert_audit_rows(tx, session_id, "approval", &session, approval.audit())
}
