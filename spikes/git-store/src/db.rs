//! SQLite persistence probe with rusqlite 0.44 (bundled SQLite 3.55.0):
//! open with WAL/busy_timeout/foreign_keys, PRAGMA user_version migrations, transactions.

use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const MIGRATIONS: &[&str] = &[
    // v1: core review workbench schema
    r#"
    CREATE TABLE projects (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        root_path     TEXT NOT NULL UNIQUE,
        name          TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL
    );
    CREATE TABLE review_sessions (
        id              INTEGER PRIMARY KEY AUTOINCREMENT,
        project_id      INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        title           TEXT NOT NULL,
        base_snapshot_id INTEGER,
        status          TEXT NOT NULL DEFAULT 'open',
        created_at_ms   INTEGER NOT NULL
    );
    CREATE TABLE snapshots (
        id                INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id        INTEGER NOT NULL REFERENCES review_sessions(id) ON DELETE CASCADE,
        kind              TEXT NOT NULL, -- base | version
        head_commit_oid   TEXT,
        head_tree_oid     TEXT,
        index_tree_oid    TEXT,
        worktree_tree_oid TEXT,
        untracked_tree_oid TEXT,
        base_tree_oid     TEXT,
        base_commit_oid   TEXT,
        manifest_oid      TEXT,
        created_at_ms     INTEGER NOT NULL
    );
    CREATE TABLE versions (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id    INTEGER NOT NULL REFERENCES review_sessions(id) ON DELETE CASCADE,
        snapshot_id   INTEGER NOT NULL REFERENCES snapshots(id),
        label         TEXT NOT NULL,
        parent_version_id INTEGER REFERENCES versions(id),
        commit_oid    TEXT NOT NULL,
        tree_oid      TEXT NOT NULL,
        created_by    TEXT NOT NULL, -- human | ai
        message       TEXT NOT NULL DEFAULT '',
        created_at_ms INTEGER NOT NULL
    );
    CREATE TABLE annotations (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id    INTEGER NOT NULL REFERENCES review_sessions(id) ON DELETE CASCADE,
        version_id    INTEGER REFERENCES versions(id),
        path          TEXT NOT NULL,
        anchor_json   TEXT NOT NULL,
        kind          TEXT NOT NULL,
        body          TEXT NOT NULL,
        status        TEXT NOT NULL DEFAULT 'open',
        created_at_ms INTEGER NOT NULL
    );
    CREATE TABLE ai_assessments (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        annotation_id INTEGER NOT NULL REFERENCES annotations(id) ON DELETE CASCADE,
        verdict       TEXT NOT NULL, -- accept | partial | reject | clarify
        confidence    REAL NOT NULL,
        evidence_json TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL
    );
    CREATE TABLE human_decisions (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        annotation_id INTEGER NOT NULL REFERENCES annotations(id) ON DELETE CASCADE,
        assessment_id INTEGER REFERENCES ai_assessments(id),
        decision      TEXT NOT NULL,
        note          TEXT NOT NULL DEFAULT '',
        created_at_ms INTEGER NOT NULL
    );
    CREATE TABLE apply_history (
        id              INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id      INTEGER NOT NULL REFERENCES review_sessions(id),
        version_id      INTEGER NOT NULL REFERENCES versions(id),
        mode            TEXT NOT NULL, -- entire | files | hunks
        selection_json  TEXT NOT NULL DEFAULT '[]',
        tx_id           TEXT NOT NULL,
        journal_path    TEXT NOT NULL,
        state           TEXT NOT NULL,
        created_at_ms   INTEGER NOT NULL
    );
    "#,
    // v2: lookup indexes for session switching / annotation listing
    r#"
    CREATE INDEX idx_versions_session ON versions(session_id, created_at_ms);
    CREATE INDEX idx_annotations_session_path ON annotations(session_id, path);
    CREATE INDEX idx_snapshots_session ON snapshots(session_id);
    "#,
];

pub fn open_connection(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    // journal_mode returns a row, so query it rather than pragma_update.
    let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(format!("expected WAL journal mode, got {mode}").into());
    }
    conn.execute_batch(
        "PRAGMA foreign_keys=ON;
         PRAGMA synchronous=NORMAL;
         PRAGMA temp_store=MEMORY;",
    )?;
    Ok(conn)
}

pub fn schema_version(conn: &Connection) -> Result<u32> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(v as u32)
}

/// Apply all migrations above the current `PRAGMA user_version`, each in its own transaction.
/// Returns the resulting version.
pub fn migrate(conn: &mut Connection) -> Result<u32> {
    let mut current = schema_version(conn)?;
    while (current as usize) < MIGRATIONS.len() {
        let next = current + 1;
        let tx = conn.transaction()?;
        tx.execute_batch(MIGRATIONS[current as usize])?;
        tx.pragma_update(None, "user_version", next as i64)?;
        tx.commit()?;
        current = next;
    }
    Ok(current)
}

pub fn sqlite_version(conn: &Connection) -> Result<String> {
    Ok(conn.query_row("SELECT sqlite_version()", [], |row| row.get(0))?)
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Insert a project + session + base snapshot + first version atomically.
pub struct NewVersion<'a> {
    pub project_root: &'a str,
    pub project_name: &'a str,
    pub session_title: &'a str,
    pub base_commit_oid: &'a str,
    pub base_tree_oid: &'a str,
    pub version_label: &'a str,
    pub commit_oid: &'a str,
    pub tree_oid: &'a str,
    pub message: &'a str,
}

pub struct CreatedIds {
    pub project_id: i64,
    pub session_id: i64,
    pub snapshot_id: i64,
    pub version_id: i64,
}

pub fn create_session_with_version(conn: &mut Connection, v: &NewVersion<'_>) -> Result<CreatedIds> {
    let tx = conn.transaction()?;
    let now = now_ms();
    tx.execute(
        "INSERT INTO projects(root_path, name, created_at_ms) VALUES(?1, ?2, ?3)
         ON CONFLICT(root_path) DO UPDATE SET name=excluded.name",
        params![v.project_root, v.project_name, now],
    )?;
    let project_id: i64 = tx.query_row(
        "SELECT id FROM projects WHERE root_path = ?1",
        params![v.project_root],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO review_sessions(project_id, title, status, created_at_ms) VALUES(?1, ?2, 'open', ?3)",
        params![project_id, v.session_title, now],
    )?;
    let session_id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO snapshots(session_id, kind, base_commit_oid, base_tree_oid, created_at_ms)
         VALUES(?1, 'base', ?2, ?3, ?4)",
        params![session_id, v.base_commit_oid, v.base_tree_oid, now],
    )?;
    let snapshot_id = tx.last_insert_rowid();
    tx.execute(
        "UPDATE review_sessions SET base_snapshot_id = ?1 WHERE id = ?2",
        params![snapshot_id, session_id],
    )?;
    tx.execute(
        "INSERT INTO versions(session_id, snapshot_id, label, commit_oid, tree_oid, created_by, message, created_at_ms)
         VALUES(?1, ?2, ?3, ?4, ?5, 'human', ?6, ?7)",
        params![session_id, snapshot_id, v.version_label, v.commit_oid, v.tree_oid, v.message, now],
    )?;
    let version_id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(CreatedIds { project_id, session_id, snapshot_id, version_id })
}

/// Insert an annotation inside a transaction; fails (and rolls back) if the version doesn't exist.
pub fn add_annotation(
    conn: &mut Connection,
    session_id: i64,
    version_id: i64,
    path: &str,
    kind: &str,
    body: &str,
) -> Result<i64> {
    let tx = conn.transaction()?;
    let exists: Option<i64> = tx
        .query_row(
            "SELECT id FROM versions WHERE id = ?1 AND session_id = ?2",
            params![version_id, session_id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err("version not found in session".into());
    }
    tx.execute(
        "INSERT INTO annotations(session_id, version_id, path, anchor_json, kind, body, created_at_ms)
         VALUES(?1, ?2, ?3, '{}', ?4, ?5, ?6)",
        params![session_id, version_id, path, kind, body, now_ms()],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(id)
}

pub fn count_annotations(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM annotations", [], |row| row.get(0))?)
}
