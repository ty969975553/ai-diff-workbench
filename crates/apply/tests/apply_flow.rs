//! rw-apply 关键路径测试：Apply / 回滚 / Undo、预检拒绝、崩溃恢复与 compose_partial。
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::permissions_set_readonly_false
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rw_apply::{
    ApplyPlan, ApplyRecord, ExpectedState, FileChange, FileTimesRecord, FileVerdict, JournalState,
    LineEdit, PreflightReport, RecoveryOutcome, UndoReport, compose_partial, execute, load_record,
    preflight, recover_incomplete, set_file_times, sha256_hex, undo,
};
use rw_diff_engine::text::TextDocument;

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    let journal = tmp.path().join("journal");
    fs::create_dir_all(&ws).expect("create workspace");
    (tmp, ws, journal)
}

fn sha(bytes: &[u8]) -> ExpectedState {
    ExpectedState::Sha256(sha256_hex(bytes))
}

fn read(path: &Path) -> Vec<u8> {
    fs::read(path).expect("read file")
}

fn no_temp_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if entry.file_name().to_string_lossy().starts_with(".rwb-") {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn verdict<'a>(report: &'a PreflightReport, rel_path: &str) -> &'a FileVerdict {
    report.verdict_for(rel_path).expect("verdict for path")
}

#[test]
fn apply_undo_roundtrip_preserves_bytes_and_metadata() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("a.txt"), b"a0").expect("write a");
    fs::write(ws.join("del.txt"), b"d0").expect("write del");
    let original_time = FileTimesRecord {
        accessed_ns: Some(1_577_934_245_000_000_000),
        modified_ns: Some(1_577_934_245_000_000_000),
    };
    set_file_times(&ws.join("a.txt"), &original_time).expect("set times");
    let bom_crlf = b"\xEF\xBB\xBFhello\r\nworld\r\n".to_vec();
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1\r\n".to_vec()),
            FileChange::write(
                "nested/deep/new.txt",
                ExpectedState::Absent,
                bom_crlf.clone(),
            ),
            FileChange::write("del.txt", sha(b"d0"), b"d1").with_executable(true),
            FileChange::delete("del.txt", sha(b"d0")),
        ],
    )
    .with_source(Some("session-1".to_owned()), Some("version-2".to_owned()));
    // 重复的 del.txt 是计划内大小写/路径重复，应被拒绝；换一个合法计划。
    let bad_report = preflight(&plan);
    assert!(
        !bad_report.is_ok(),
        "duplicate change must not pass preflight"
    );
    assert!(matches!(
        verdict(&bad_report, "del.txt"),
        FileVerdict::CaseCollision
    ));
    assert!(execute(&plan, &journal).is_err());
    assert!(
        !journal.exists(),
        "preflight failure must not create journal dir"
    );

    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1\r\n".to_vec()),
            FileChange::write(
                "nested/deep/new.txt",
                ExpectedState::Absent,
                bom_crlf.clone(),
            ),
            FileChange::write("added.txt", ExpectedState::Absent, b"new".to_vec())
                .with_executable(true),
            FileChange::delete("del.txt", sha(b"d0")),
        ],
    )
    .with_source(Some("session-1".to_owned()), Some("version-2".to_owned()));
    let report = preflight(&plan);
    assert!(report.is_ok(), "report: {report:?}");
    let record: ApplyRecord = execute(&plan, &journal).expect("execute");
    assert_eq!(record.state, JournalState::Committed);
    assert_eq!(record.session_id.as_deref(), Some("session-1"));
    assert_eq!(record.version_id.as_deref(), Some("version-2"));
    assert_eq!(record.files.len(), 4);
    assert_eq!(record.files[0].before_sha256, Some(sha256_hex(b"a0")));
    assert_eq!(record.files[0].after_sha256, Some(sha256_hex(b"a1\r\n")));
    assert!(record.files[0].backup_path.is_some());
    assert!(record.completed_at_unix_ms.is_some());

    assert_eq!(read(&ws.join("a.txt")), b"a1\r\n");
    assert_eq!(read(&ws.join("nested/deep/new.txt")), bom_crlf);
    assert_eq!(read(&ws.join("added.txt")), b"new");
    assert!(!ws.join("del.txt").exists());
    assert!(no_temp_files(&ws).is_empty());
    let modified = fs::metadata(ws.join("a.txt"))
        .expect("metadata")
        .modified()
        .expect("modified");
    let expected_time = UNIX_EPOCH + Duration::from_secs(1_577_934_245);
    assert_eq!(modified, expected_time, "mtime preserved across apply");

    let loaded = load_record(&journal)
        .expect("load")
        .expect("journal exists");
    assert_eq!(loaded, record);
    // serde round trip as the app's Apply History would store it.
    let json = serde_json::to_string(&record).expect("serialize");
    let parsed: ApplyRecord = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(parsed, record);

    assert_eq!(
        recover_incomplete(&journal).expect("recover committed"),
        RecoveryOutcome::AlreadyComplete {
            id: record.id.clone(),
            state: JournalState::Committed,
        }
    );

    let undone: UndoReport = undo(&record, &journal).expect("undo");
    assert_eq!(undone.id, record.id);
    assert_eq!(undone.state, JournalState::Undone);
    assert_eq!(undone.restored_files.len(), 4);
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("del.txt")), b"d0");
    assert!(!ws.join("nested/deep/new.txt").exists());
    assert!(
        !ws.join("nested").exists(),
        "created dirs removed when empty"
    );
    assert!(!ws.join("added.txt").exists());
    assert!(no_temp_files(&ws).is_empty());
    let restored_time = fs::metadata(ws.join("a.txt"))
        .expect("metadata")
        .modified()
        .expect("modified");
    assert_eq!(restored_time, expected_time, "mtime restored by undo");
    assert_eq!(
        load_record(&journal).expect("load").expect("journal").state,
        JournalState::Undone
    );
    assert!(matches!(
        undo(&record, &journal),
        Err(rw_apply::ApplyError::InvalidState(_))
    ));
    assert_eq!(
        recover_incomplete(&journal).expect("recover undone"),
        RecoveryOutcome::AlreadyComplete {
            id: record.id,
            state: JournalState::Undone,
        }
    );
}

#[test]
fn undo_refuses_when_file_changed_since_apply() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("a.txt"), b"a0").expect("write a");
    fs::write(ws.join("del.txt"), b"d0").expect("write del");
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1".to_vec()),
            FileChange::write("added.txt", ExpectedState::Absent, b"new".to_vec()),
            FileChange::delete("del.txt", sha(b"d0")),
        ],
    );
    let record = execute(&plan, &journal).expect("execute");
    // External modification after apply.
    fs::write(ws.join("a.txt"), b"external").expect("external edit");
    let err = undo(&record, &journal).expect_err("must refuse");
    let rw_apply::ApplyError::UndoConflict { files } = err else {
        panic!("expected UndoConflict, got {err:?}");
    };
    assert_eq!(files, vec!["a.txt".to_owned()]);
    // Nothing changed: added file still there, deleted file still absent.
    assert_eq!(read(&ws.join("a.txt")), b"external");
    assert_eq!(read(&ws.join("added.txt")), b"new");
    assert!(!ws.join("del.txt").exists());

    // Deleted file recreated externally is also a conflict.
    fs::write(ws.join("a.txt"), b"a1").expect("restore applied content");
    fs::write(ws.join("del.txt"), b"user-recreated").expect("recreate deleted");
    let err = undo(&record, &journal).expect_err("must refuse");
    let rw_apply::ApplyError::UndoConflict { files } = err else {
        panic!("expected UndoConflict, got {err:?}");
    };
    assert_eq!(files, vec!["del.txt".to_owned()]);
    assert_eq!(read(&ws.join("a.txt")), b"a1");

    // Once both match after state again, undo succeeds.
    fs::remove_file(ws.join("del.txt")).expect("remove recreated");
    undo(&record, &journal).expect("undo succeeds");
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("del.txt")), b"d0");
    assert!(!ws.join("added.txt").exists());
}

#[test]
fn preflight_detects_external_modification() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("a.txt"), b"a0").expect("write a");
    fs::write(ws.join("exists.txt"), b"x").expect("write exists");
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"stale"), b"a1".to_vec()),
            FileChange::write("exists.txt", ExpectedState::Absent, b"y".to_vec()),
            FileChange::write("missing.txt", sha(b"gone"), b"z".to_vec()),
        ],
    );
    let report = preflight(&plan);
    assert!(!report.is_ok());
    assert_eq!(report.blocking_count(), 3);
    match verdict(&report, "a.txt") {
        FileVerdict::ExternalModification { expected, actual } => {
            assert_eq!(expected, &sha(b"stale"));
            assert_eq!(actual.as_deref(), Some(sha256_hex(b"a0").as_str()));
        }
        other => panic!("unexpected verdict {other:?}"),
    }
    match verdict(&report, "exists.txt") {
        FileVerdict::ExternalModification { expected, actual } => {
            assert_eq!(expected, &ExpectedState::Absent);
            assert_eq!(actual.as_deref(), Some(sha256_hex(b"x").as_str()));
        }
        other => panic!("unexpected verdict {other:?}"),
    }
    match verdict(&report, "missing.txt") {
        FileVerdict::ExternalModification { expected, actual } => {
            assert_eq!(expected, &sha(b"gone"));
            assert_eq!(actual, &None);
        }
        other => panic!("unexpected verdict {other:?}"),
    }
    let err = execute(&plan, &journal).expect_err("execute refuses");
    assert!(matches!(err, rw_apply::ApplyError::PreflightFailed { .. }));
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("exists.txt")), b"x");
    assert!(!ws.join("missing.txt").exists());
    assert!(
        !journal.exists(),
        "preflight failure must not create journal"
    );
}

#[test]
fn preflight_rejects_case_collision_invalid_paths_and_parent_file() {
    let (_tmp, ws, _journal) = setup();
    // Case-insensitive collision.
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("Foo.txt", ExpectedState::Absent, b"1".to_vec()),
            FileChange::write("foo.txt", ExpectedState::Absent, b"2".to_vec()),
        ],
    );
    let report = preflight(&plan);
    assert!(matches!(
        verdict(&report, "Foo.txt"),
        FileVerdict::CaseCollision
    ));
    assert!(matches!(
        verdict(&report, "foo.txt"),
        FileVerdict::CaseCollision
    ));

    // File / directory prefix collision.
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("plain", ExpectedState::Absent, b"1".to_vec()),
            FileChange::write("dir", ExpectedState::Absent, b"1".to_vec()),
            FileChange::write("dir/child.txt", ExpectedState::Absent, b"2".to_vec()),
        ],
    );
    let report = preflight(&plan);
    assert!(matches!(verdict(&report, "plain"), FileVerdict::Ok));
    assert!(matches!(
        verdict(&report, "dir"),
        FileVerdict::InvalidPath { .. }
    ));
    assert!(matches!(
        verdict(&report, "dir/child.txt"),
        FileVerdict::InvalidPath { .. }
    ));

    // Invalid paths.
    let bad_paths = [
        "",
        "/absolute.txt",
        "\\absolute.txt",
        "C:/drive.txt",
        "../traversal.txt",
        "a/../b.txt",
        "a//b.txt",
        "trailing/",
        "CON",
        "nul.txt",
        "COM1",
        "LPT9.log",
        "dot.",
        "space ",
        "ads:stream",
        "bad<char",
        ".git/config",
    ];
    let changes: Vec<FileChange> = bad_paths
        .iter()
        .map(|path| FileChange::write(*path, ExpectedState::Absent, b"x".to_vec()))
        .collect();
    let report = preflight(&ApplyPlan::new(&ws, changes));
    for path in bad_paths {
        assert!(
            matches!(verdict(&report, path), FileVerdict::InvalidPath { .. }),
            "path {path:?} should be InvalidPath, got {:?}",
            verdict(&report, path)
        );
    }

    // Parent is a file.
    fs::write(ws.join("parent-file"), b"file").expect("write parent file");
    let plan = ApplyPlan::new(
        &ws,
        vec![FileChange::write(
            "parent-file/child.txt",
            ExpectedState::Absent,
            b"x".to_vec(),
        )],
    );
    let report = preflight(&plan);
    assert!(matches!(
        verdict(&report, "parent-file/child.txt"),
        FileVerdict::ParentIsFile
    ));

    // Existing directory as target.
    fs::create_dir(ws.join("a-dir")).expect("create dir");
    let plan = ApplyPlan::new(
        &ws,
        vec![FileChange::write(
            "a-dir",
            ExpectedState::Absent,
            b"x".to_vec(),
        )],
    );
    let report = preflight(&plan);
    assert!(matches!(
        verdict(&report, "a-dir"),
        FileVerdict::InvalidPath { .. }
    ));
}

#[test]
fn preflight_rejects_readonly_and_locked_targets() {
    let (_tmp, ws, journal) = setup();
    let readonly_path = ws.join("ro.txt");
    fs::write(&readonly_path, b"r0").expect("write ro");
    let mut perms = fs::metadata(&readonly_path)
        .expect("metadata")
        .permissions();
    perms.set_readonly(true);
    fs::set_permissions(&readonly_path, perms).expect("set readonly");

    let plan = ApplyPlan::new(
        &ws,
        vec![FileChange::write("ro.txt", sha(b"r0"), b"r1".to_vec())],
    );
    let report = preflight(&plan);
    assert_eq!(verdict(&report, "ro.txt"), &FileVerdict::ReadOnly);
    assert!(execute(&plan, &journal).is_err());
    assert!(
        fs::metadata(&readonly_path)
            .expect("metadata")
            .permissions()
            .readonly()
    );
    assert_eq!(read(&readonly_path), b"r0");
    assert!(!journal.exists());

    let mut perms = fs::metadata(&readonly_path)
        .expect("metadata")
        .permissions();
    perms.set_readonly(false);
    fs::set_permissions(&readonly_path, perms).expect("clear readonly");

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let locked_path = ws.join("locked.txt");
        fs::write(&locked_path, b"l0").expect("write locked");
        // FILE_SHARE_READ | FILE_SHARE_WRITE but NOT FILE_SHARE_DELETE.
        let handle = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0x1 | 0x2)
            .open(&locked_path)
            .expect("open with lock");
        let plan = ApplyPlan::new(
            &ws,
            vec![FileChange::write("locked.txt", sha(b"l0"), b"l1".to_vec())],
        );
        let report = preflight(&plan);
        assert_eq!(verdict(&report, "locked.txt"), &FileVerdict::Locked);
        assert!(execute(&plan, &journal).is_err());
        assert_eq!(read(&locked_path), b"l0");
        assert!(!journal.exists());
        drop(handle);

        let report = preflight(&plan);
        assert!(report.is_ok(), "unlocked target should pass: {report:?}");
        execute(&plan, &journal).expect("execute after unlock");
        assert_eq!(read(&locked_path), b"l1");
    }
}

#[test]
fn recover_incomplete_crash_scenarios() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("f1.txt"), b"one").expect("write f1");
    fs::write(ws.join("f2.txt"), b"two").expect("write f2");
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("f1.txt", sha(b"one"), b"ONE".to_vec()),
            FileChange::write("f2.txt", sha(b"two"), b"TWO".to_vec()),
        ],
    );
    let record = execute(&plan, &journal).expect("execute");
    assert_eq!(
        recover_incomplete(&journal).expect("complete"),
        RecoveryOutcome::AlreadyComplete {
            id: record.id.clone(),
            state: JournalState::Committed,
        }
    );

    // --- Crash during commit with f1 applied, f2 not yet: must roll back both. ---
    mutate_journal(&journal, |value| {
        value["state"] = serde_json::json!("committing");
        value["files"][1]["done"] = serde_json::json!(false);
    });
    fs::write(ws.join("f2.txt"), b"two").expect("simulate f2 not applied");
    let leftover_temp = ws.join(record.files[1].temp_name.clone().expect("temp name"));
    fs::write(&leftover_temp, b"stale temp").expect("simulate leftover temp");
    let outcome = recover_incomplete(&journal).expect("recover rollback");
    match outcome {
        RecoveryOutcome::RolledBack { id } => assert_eq!(id, record.id),
        other => panic!("expected RolledBack, got {other:?}"),
    }
    assert_eq!(read(&ws.join("f1.txt")), b"one");
    assert_eq!(read(&ws.join("f2.txt")), b"two");
    assert!(!leftover_temp.exists(), "recovery cleans temp files");
    assert_eq!(
        load_record(&journal).expect("load").expect("journal").state,
        JournalState::RolledBack
    );
    assert_eq!(
        recover_incomplete(&journal).expect("recover again"),
        RecoveryOutcome::AlreadyComplete {
            id: record.id.clone(),
            state: JournalState::RolledBack,
        }
    );

    // --- Crash during commit where all renames actually completed: finish as committed. ---
    let journal2 = journal.with_file_name("journal2");
    let record2 = execute(&plan, &journal2).expect("execute 2");
    mutate_journal(&journal2, |value| {
        value["state"] = serde_json::json!("committing");
        value["files"][1]["done"] = serde_json::json!(false);
        value["completed_at_unix_ms"] = serde_json::Value::Null;
    });
    let outcome = recover_incomplete(&journal2).expect("recover finish");
    match outcome {
        RecoveryOutcome::Finished { record } => {
            assert_eq!(record.id, record2.id);
            assert_eq!(record.state, JournalState::Committed);
            assert!(record.files.iter().all(|file| file.done));
            assert!(record.completed_at_unix_ms.is_some());
        }
        other => panic!("expected Finished, got {other:?}"),
    }
    assert_eq!(read(&ws.join("f1.txt")), b"ONE");
    assert_eq!(read(&ws.join("f2.txt")), b"TWO");

    // --- Crash before commit started (Prepared): roll back to original. ---
    fs::write(ws.join("f1.txt"), b"one").expect("reset f1");
    fs::write(ws.join("f2.txt"), b"two").expect("reset f2");
    let journal3 = journal.with_file_name("journal3");
    let record3 = execute(&plan, &journal3).expect("execute 3");
    mutate_journal(&journal3, |value| {
        value["state"] = serde_json::json!("prepared");
    });
    // Simulate "targets were never touched" by restoring originals from backups.
    let backups = journal3.join("backups");
    fs::write(
        ws.join("f1.txt"),
        fs::read(backups.join("0.bin")).expect("backup 0"),
    )
    .expect("restore f1");
    fs::write(
        ws.join("f2.txt"),
        fs::read(backups.join("1.bin")).expect("backup 1"),
    )
    .expect("restore f2");
    let outcome = recover_incomplete(&journal3).expect("recover prepared");
    assert_eq!(
        outcome,
        RecoveryOutcome::RolledBack {
            id: record3.id.clone()
        }
    );
    assert_eq!(read(&ws.join("f1.txt")), b"one");
    assert_eq!(read(&ws.join("f2.txt")), b"two");

    // No journal at all.
    let empty_dir = journal.with_file_name("no-journal");
    fs::create_dir_all(&empty_dir).expect("create empty dir");
    assert_eq!(
        recover_incomplete(&empty_dir).expect("no journal"),
        RecoveryOutcome::NoJournal
    );
}

fn mutate_journal(journal_dir: &Path, mutate: impl FnOnce(&mut serde_json::Value)) {
    let path = journal_dir.join(rw_apply::JOURNAL_FILE_NAME);
    let text = fs::read_to_string(&path).expect("read journal json");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("parse journal json");
    mutate(&mut value);
    let updated = serde_json::to_string_pretty(&value).expect("serialize journal json");
    fs::write(&path, updated).expect("write journal json");
}

#[test]
fn compose_partial_preserves_crlf_bom_and_gbk() {
    // --- UTF-8 BOM + CRLF ---
    let base_bytes = b"\xEF\xBB\xBFline1\r\nline2\r\nline3\r\n".to_vec();
    let base = TextDocument::from_bytes(&base_bytes).expect("decode bom crlf");
    assert!(base.has_bom());
    let edits = vec![
        LineEdit::new(
            1,
            1,
            vec!["line2 changed".to_owned(), "inserted".to_owned()],
        ),
        LineEdit::new(3, 0, vec!["line4".to_owned()]),
    ];
    let out = compose_partial(&base, &edits).expect("compose bom");
    let expected = b"\xEF\xBB\xBFline1\r\nline2 changed\r\ninserted\r\nline3\r\nline4\r\n";
    assert_eq!(out, expected);
    let doc = TextDocument::from_bytes(&out).expect("decode result");
    assert!(doc.has_bom());
    assert_eq!(doc.line_count(), 5);
    assert!(doc.text().lines().all(|line| !line.contains('\r')));
    assert_eq!(doc.line_eol(0), Some("\r\n"));
    assert_eq!(doc.line_eol(4), Some("\r\n"));

    // --- UTF-8 no BOM, no trailing newline behavior ---
    let base = TextDocument::from_text("a\nb");
    let out = compose_partial(&base, &[LineEdit::new(1, 1, vec!["B".to_owned()])])
        .expect("replace last without newline");
    assert_eq!(out, b"a\nB");
    let out = compose_partial(&base, &[LineEdit::new(2, 0, vec!["c".to_owned()])])
        .expect("append to file without trailing newline");
    assert_eq!(out, b"a\nb\nc");
    let out = compose_partial(
        &base,
        &[
            LineEdit::new(0, 2, vec![]),
            LineEdit::new(2, 0, vec!["only".to_owned()]),
        ],
    )
    .expect("delete all then insert");
    assert_eq!(out, b"only");
    // Empty edits return original bytes untouched.
    assert_eq!(compose_partial(&base, &[]).expect("empty edits"), b"a\nb");

    // --- GBK + CRLF ---
    // "第一行\r\n第二行\r\n第三行\r\n" in GBK/GB18030.
    let mut gbk = Vec::new();
    for line in [
        &[0xB5u8, 0xDA, 0xD2, 0xBB, 0xD0, 0xD0][..],
        &[0xB5u8, 0xDA, 0xB6, 0xFE, 0xD0, 0xD0][..],
        &[0xB5u8, 0xDA, 0xC8, 0xFD, 0xD0, 0xD0][..],
    ] {
        gbk.extend_from_slice(line);
        gbk.extend_from_slice(b"\r\n");
    }
    let base = TextDocument::from_bytes(&gbk).expect("decode gbk");
    assert!(!matches!(
        base.encoding(),
        rw_diff_engine::text::TextEncoding::Utf8
    ));
    let base_encoding = base.encoding().clone();
    let out = compose_partial(&base, &[LineEdit::new(1, 1, vec!["新内容".to_owned()])])
        .expect("compose gbk");
    assert!(out.starts_with(&gbk[..8]), "first GBK line bytes preserved");
    assert!(out.ends_with(b"\r\n"), "CRLF preserved");
    let result = TextDocument::from_bytes(&out).expect("decode gbk result");
    assert_eq!(result.encoding(), &base_encoding);
    assert_eq!(result.line_count(), 3);
    assert_eq!(result.line(0), Some("第一行"));
    assert_eq!(result.line(1), Some("新内容"));
    assert_eq!(result.line(2), Some("第三行"));
    assert_eq!(result.line_eol(0), Some("\r\n"));
    assert_eq!(result.line_eol(1), Some("\r\n"));
    assert_eq!(result.line_eol(2), Some("\r\n"));
}

#[test]
fn compose_partial_validates_edits() {
    let base = TextDocument::from_text("one\ntwo\nthree\n");
    // Overlapping edits.
    let err = compose_partial(
        &base,
        &[
            LineEdit::new(0, 2, vec!["x".to_owned()]),
            LineEdit::new(1, 1, vec!["y".to_owned()]),
        ],
    )
    .expect_err("overlap");
    assert!(matches!(err, rw_apply::ApplyError::InvalidEdit(_)));
    // Unsorted edits.
    let err = compose_partial(
        &base,
        &[
            LineEdit::new(2, 1, vec!["x".to_owned()]),
            LineEdit::new(0, 1, vec!["y".to_owned()]),
        ],
    )
    .expect_err("unsorted");
    assert!(matches!(err, rw_apply::ApplyError::InvalidEdit(_)));
    // Out of range.
    let err = compose_partial(&base, &[LineEdit::new(3, 1, vec!["x".to_owned()])])
        .expect_err("out of range");
    assert!(matches!(err, rw_apply::ApplyError::InvalidEdit(_)));
    // New line containing a terminator.
    let err = compose_partial(&base, &[LineEdit::new(0, 1, vec!["bad\nline".to_owned()])])
        .expect_err("terminator in new line");
    assert!(matches!(err, rw_apply::ApplyError::InvalidEdit(_)));
}

#[test]
fn compose_hunk_then_apply_and_undo_end_to_end() {
    let (_tmp, ws, journal) = setup();
    let original = b"\xEF\xBB\xBFalpha\r\nbeta\r\ngamma\r\n".to_vec();
    fs::write(ws.join("code.txt"), &original).expect("write original");
    let base = TextDocument::from_bytes(&original).expect("decode base");
    let composed = compose_partial(
        &base,
        &[LineEdit::new(
            1,
            1,
            vec!["beta-fixed".to_owned(), "beta-extra".to_owned()],
        )],
    )
    .expect("compose");
    let plan = ApplyPlan::new(
        &ws,
        vec![FileChange::write(
            "code.txt",
            ExpectedState::from_bytes(&original),
            composed.clone(),
        )],
    );
    let report = preflight(&plan);
    assert!(report.is_ok(), "preflight: {report:?}");
    let record = execute(&plan, &journal).expect("execute");
    assert_eq!(read(&ws.join("code.txt")), composed);
    undo(&record, &journal).expect("undo");
    assert_eq!(read(&ws.join("code.txt")), original);
}
