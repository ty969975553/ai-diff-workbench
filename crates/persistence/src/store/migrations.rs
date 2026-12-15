//! SQLite 连接、PRAGMA 设置与基于 `PRAGMA user_version` 的迁移。
//!
//! v1 schema 将标识、外键、索引与锚点保持关系列，把聚合内嵌套结构以 JSON 文本列存储，
//! 同时将回复、AI 评估、人工决策、修改记录、审批与审计事件写入关系子表以便查询。

/// 当前期望的 schema 版本（`PRAGMA user_version`）。
pub const SCHEMA_VERSION: u32 = 1;

/// 按版本顺序排列的迁移脚本；索引 `n` 对应 `user_version` 从 `n` 到 `n+1`。
pub(crate) const MIGRATIONS: &[&str] = &[V1_SCHEMA];

const V1_SCHEMA: &str = r#"
CREATE TABLE base_snapshots (
    id                    TEXT PRIMARY KEY,
    captured_at_ms        INTEGER NOT NULL,
    head_commit           TEXT,
    head_branch           TEXT,
    layer_head            TEXT,
    layer_index           TEXT,
    layer_working_tree    TEXT NOT NULL,
    untracked_paths_json  TEXT NOT NULL,
    snapshot_json         TEXT NOT NULL
);

CREATE TABLE base_snapshot_files (
    snapshot_id   TEXT NOT NULL REFERENCES base_snapshots(id) ON DELETE CASCADE,
    ordinal       INTEGER NOT NULL,
    path          TEXT NOT NULL,
    executable    INTEGER NOT NULL,
    size          INTEGER NOT NULL,
    encoding      TEXT NOT NULL,
    eol_style     TEXT NOT NULL,
    blob_id       TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, path)
);
CREATE INDEX idx_base_files_snapshot ON base_snapshot_files(snapshot_id, ordinal);

CREATE TABLE sessions (
    id                TEXT PRIMARY KEY,
    title             TEXT NOT NULL,
    repo_root         TEXT NOT NULL,
    created_at_ms     INTEGER NOT NULL,
    status            TEXT NOT NULL,
    base_snapshot_id  TEXT NOT NULL REFERENCES base_snapshots(id),
    session_json      TEXT NOT NULL
);
CREATE INDEX idx_sessions_created ON sessions(created_at_ms);

CREATE TABLE approvals (
    session_id           TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    state_name           TEXT NOT NULL,
    state_json           TEXT NOT NULL,
    approved_version_id  TEXT,
    approved_by_json     TEXT,
    approved_at_ms       INTEGER,
    approval_json        TEXT NOT NULL
);

CREATE TABLE versions (
    id                 TEXT PRIMARY KEY,
    session_id         TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    label              TEXT NOT NULL,
    parent_version_id  TEXT,
    parent_json        TEXT NOT NULL,
    source_json        TEXT NOT NULL,
    snapshot_ref       TEXT NOT NULL,
    description        TEXT NOT NULL,
    created_at_ms      INTEGER NOT NULL,
    created_by_json    TEXT NOT NULL,
    status             TEXT NOT NULL,
    version_json       TEXT NOT NULL
);
CREATE INDEX idx_versions_session ON versions(session_id, created_at_ms, id);

CREATE TABLE annotations (
    id                      TEXT PRIMARY KEY,
    session_id              TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    version_id              TEXT NOT NULL REFERENCES versions(id) ON DELETE CASCADE,
    target_type             TEXT NOT NULL,
    file_path               TEXT,
    anchor_side             TEXT,
    anchor_start_line       INTEGER,
    anchor_end_line         INTEGER,
    anchor_json             TEXT,
    body                    TEXT NOT NULL,
    author_json             TEXT NOT NULL,
    created_at_ms           INTEGER NOT NULL,
    edited_at_ms            INTEGER,
    status                  TEXT NOT NULL,
    stale                   INTEGER NOT NULL,
    implementation_status   TEXT NOT NULL,
    annotation_json         TEXT NOT NULL
);
CREATE INDEX idx_annotations_session ON annotations(session_id, created_at_ms, id);
CREATE INDEX idx_annotations_version ON annotations(version_id, created_at_ms, id);
CREATE INDEX idx_annotations_file ON annotations(session_id, file_path);

CREATE TABLE replies (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    annotation_id TEXT NOT NULL REFERENCES annotations(id) ON DELETE CASCADE,
    seq           INTEGER NOT NULL,
    author_json   TEXT NOT NULL,
    body          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_replies_annotation ON replies(annotation_id, seq);

CREATE TABLE ai_assessments (
    id                     INTEGER PRIMARY KEY AUTOINCREMENT,
    annotation_id          TEXT NOT NULL REFERENCES annotations(id) ON DELETE CASCADE,
    seq                    INTEGER NOT NULL,
    verdict                TEXT NOT NULL,
    confidence             REAL NOT NULL,
    intent                 TEXT NOT NULL,
    reasoning_summary      TEXT NOT NULL,
    evidence_json          TEXT NOT NULL,
    risks_json             TEXT NOT NULL,
    alternative            TEXT,
    questions_json         TEXT NOT NULL,
    requires_human_decision INTEGER NOT NULL,
    assessed_at_ms         INTEGER NOT NULL,
    assessor_json          TEXT NOT NULL
);
CREATE INDEX idx_assessments_annotation ON ai_assessments(annotation_id, seq);

CREATE TABLE human_decisions (
    annotation_id     TEXT PRIMARY KEY REFERENCES annotations(id) ON DELETE CASCADE,
    decision_type     TEXT NOT NULL,
    decision_json     TEXT NOT NULL,
    decided_by_json   TEXT NOT NULL,
    decided_at_ms     INTEGER NOT NULL,
    note              TEXT,
    assessment_index  INTEGER
);

CREATE TABLE implementation_records (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    annotation_id TEXT NOT NULL REFERENCES annotations(id) ON DELETE CASCADE,
    seq           INTEGER NOT NULL,
    at_ms         INTEGER NOT NULL,
    actor_json    TEXT NOT NULL,
    version_id    TEXT,
    summary       TEXT NOT NULL,
    files_json    TEXT NOT NULL
);
CREATE INDEX idx_impl_records_annotation ON implementation_records(annotation_id, seq);

CREATE TABLE audit_events (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id   TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    entity_type  TEXT NOT NULL,
    entity_id    TEXT NOT NULL,
    seq          INTEGER NOT NULL,
    at_ms        INTEGER NOT NULL,
    actor_json   TEXT NOT NULL,
    action       TEXT NOT NULL,
    details      TEXT NOT NULL
);
CREATE INDEX idx_audit_session ON audit_events(session_id, id);
CREATE INDEX idx_audit_entity ON audit_events(entity_type, entity_id, seq);

CREATE TABLE modification_plans (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    source_version_id  TEXT NOT NULL,
    target_version_id  TEXT NOT NULL,
    approved_by_json   TEXT,
    plan_json          TEXT NOT NULL
);
CREATE INDEX idx_plans_target ON modification_plans(target_version_id);

CREATE TABLE agent_imports (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    package_id     TEXT NOT NULL,
    result_hash    TEXT NOT NULL,
    session_id     TEXT REFERENCES sessions(id) ON DELETE CASCADE,
    version_id     TEXT,
    agent_json     TEXT,
    accepted       INTEGER NOT NULL,
    errors_json    TEXT NOT NULL,
    imported_at_ms INTEGER NOT NULL,
    record_json    TEXT NOT NULL,
    UNIQUE(package_id, result_hash)
);
CREATE INDEX idx_agent_imports_session ON agent_imports(session_id);

CREATE TABLE apply_history (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id    TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    version_id    TEXT NOT NULL,
    mode          TEXT NOT NULL,
    tx_id         TEXT NOT NULL,
    journal_path  TEXT NOT NULL,
    state         TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    record_json   TEXT NOT NULL
);
CREATE INDEX idx_apply_history_session ON apply_history(session_id, created_at_ms, id);
"#;
