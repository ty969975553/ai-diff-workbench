use git_store::db::*;

#[test]
fn open_migrate_transaction_and_wal() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("workbench.sqlite3");
    let mut conn = open_connection(&db_path).expect("open");
    let version = sqlite_version(&conn).unwrap();
    eprintln!("bundled SQLite version: {version}");
    assert!(version.starts_with("3.55"), "unexpected sqlite version {version}");

    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(mode.to_lowercase(), "wal");
    let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    assert_eq!(fk, 1);
    let busy: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
    assert_eq!(busy, 5000);

    assert_eq!(schema_version(&conn).unwrap(), 0);
    assert_eq!(migrate(&mut conn).unwrap(), 2);
    assert_eq!(migrate(&mut conn).unwrap(), 2, "migrations must be idempotent");
    assert_eq!(schema_version(&conn).unwrap(), 2);

    let table_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('projects','review_sessions','snapshots','versions','annotations','ai_assessments','human_decisions','apply_history')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(table_count, 8);

    let ids = create_session_with_version(
        &mut conn,
        &NewVersion {
            project_root: "E:/repo",
            project_name: "repo",
            session_title: "Session 1",
            base_commit_oid: "1111111111111111111111111111111111111111",
            base_tree_oid: "2222222222222222222222222222222222222222",
            version_label: "A",
            commit_oid: "3333333333333333333333333333333333333333",
            tree_oid: "4444444444444444444444444444444444444444",
            message: "Version A",
        },
    )
    .unwrap();
    assert!(ids.project_id > 0 && ids.session_id > 0 && ids.snapshot_id > 0 && ids.version_id > 0);

    let ann = add_annotation(&mut conn, ids.session_id, ids.version_id, "src/lib.rs", "issue", "check this").unwrap();
    assert!(ann > 0);
    assert_eq!(count_annotations(&conn).unwrap(), 1);

    // Failed transaction rolls back: wrong version/session pair must not insert.
    let err = add_annotation(&mut conn, ids.session_id, 999_999, "src/lib.rs", "issue", "should rollback").unwrap_err();
    eprintln!("expected rollback error: {err}");
    assert_eq!(count_annotations(&conn).unwrap(), 1);

    // Explicit transaction rollback via rusqlite guard.
    {
        let tx = conn.transaction().unwrap();
        tx.execute(
            "INSERT INTO projects(root_path, name, created_at_ms) VALUES('E:/other', 'other', 1)",
            [],
        )
        .unwrap();
        // dropped without commit -> rolled back
    }
    let projects: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0)).unwrap();
    assert_eq!(projects, 1);

    // Foreign key cascade: deleting the session removes its snapshot/version rows.
    conn.execute("DELETE FROM review_sessions WHERE id = ?1", [ids.session_id]).unwrap();
    let versions: i64 = conn.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0)).unwrap();
    assert_eq!(versions, 0);
    drop(conn);

    // Persistence across reopen + second connection sees committed data (WAL).
    let mut conn2 = open_connection(&db_path).unwrap();
    assert_eq!(schema_version(&conn2).unwrap(), 2);
    let ids2 = create_session_with_version(
        &mut conn2,
        &NewVersion {
            project_root: "E:/repo2",
            project_name: "repo2",
            session_title: "Session 2",
            base_commit_oid: "aaaa",
            base_tree_oid: "bbbb",
            version_label: "A",
            commit_oid: "cccc",
            tree_oid: "dddd",
            message: "v",
        },
    )
    .unwrap();
    let conn3 = open_connection(&db_path).unwrap();
    let seen: i64 = conn3
        .query_row("SELECT COUNT(*) FROM versions WHERE session_id = ?1", [ids2.session_id], |r| r.get(0))
        .unwrap();
    assert_eq!(seen, 1);
}
