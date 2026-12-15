mod common;

use common::{init_env, sha1_of};
use git_store::fs_tx::*;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

fn no_temp_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn rec(dir: &Path, out: &mut Vec<String>) {
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    rec(&p, out);
                } else if p.file_name().map(|n| n.to_string_lossy().starts_with(".rwb-")).unwrap_or(false) {
                    out.push(p.to_string_lossy().into_owned());
                }
            }
        }
    }
    rec(root, &mut out);
    out
}

#[test]
fn apply_modify_add_delete_undo_roundtrip() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("workspace");
    let tx_root = tmp.path().join("appdata").join("tx");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    fs::write(ws.join("b.txt"), b"b0").unwrap();
    fs::write(ws.join("del.txt"), b"d0").unwrap();
    let tx_dir = tx_root.join("tx-1");

    let bom_plus_crlf = b"\xEF\xBB\xBFhello\r\n".to_vec();
    let ops = vec![
        FileOp::write("a.txt", b"a1".to_vec()).expect_old_sha1(Some(sha1_of(b"a0"))),
        FileOp::write("nested/deep/new.txt", b"n1".to_vec()),
        FileOp::write("bom.txt", bom_plus_crlf.clone()),
        FileOp::delete("b.txt").expect_old_sha1(Some(sha1_of(b"b0"))),
        FileOp::delete("del.txt"),
    ];
    let tx = apply_transaction(&ws, &tx_dir, "tx-1", &ops).expect("apply");
    assert_eq!(tx.state().unwrap(), TxState::Committed);
    assert_eq!(fs::read(ws.join("a.txt")).unwrap(), b"a1");
    assert_eq!(fs::read(ws.join("nested/deep/new.txt")).unwrap(), b"n1");
    assert_eq!(fs::read(ws.join("bom.txt")).unwrap(), bom_plus_crlf, "exact bytes incl. BOM+CRLF preserved");
    assert!(!ws.join("b.txt").exists());
    assert!(!ws.join("del.txt").exists());
    assert!(no_temp_files(&ws).is_empty(), "leftover temps: {:?}", no_temp_files(&ws));
    assert!(tx.journal_path().is_file());
    assert_eq!(recover_transaction(&ws, &tx_dir).unwrap(), TxState::Committed);

    // Undo restores every file and removes created files/dirs.
    tx.undo().expect("undo");
    assert_eq!(tx.state().unwrap(), TxState::Undone);
    assert_eq!(fs::read(ws.join("a.txt")).unwrap(), b"a0");
    assert_eq!(fs::read(ws.join("b.txt")).unwrap(), b"b0");
    assert_eq!(fs::read(ws.join("del.txt")).unwrap(), b"d0");
    assert!(!ws.join("nested/deep/new.txt").exists());
    assert!(!ws.join("nested").exists(), "created directories should be removed when empty");
    assert!(!ws.join("bom.txt").exists());
    assert!(no_temp_files(&ws).is_empty());
    tx.cleanup().unwrap();
    assert!(!tx_dir.exists());
}

#[test]
fn preflight_rejects_conflict_case_collision_and_readonly() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("workspace");
    let tx_root = tmp.path().join("tx");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("a.txt"), b"a0").unwrap();

    // Expected hash mismatch -> Conflict, nothing written, tx dir not even created
    let conflict_dir = tx_root.join("conflict");
    let err = apply_transaction(
        &ws,
        &conflict_dir,
        "conflict",
        &[FileOp::write("a.txt", b"a1".to_vec()).expect_old_sha1(Some(sha1_of(b"stale")))],
    )
    .unwrap_err();
    assert!(matches!(err, ApplyError::Conflict(_)), "got {err:?}");
    assert_eq!(fs::read(ws.join("a.txt")).unwrap(), b"a0");
    assert!(!conflict_dir.exists());

    // Case-insensitive collision between two ops
    let case_dir = tx_root.join("case");
    let err = apply_transaction(
        &ws,
        &case_dir,
        "case",
        &[FileOp::write("Foo.txt", b"1".to_vec()), FileOp::write("foo.txt", b"2".to_vec())],
    )
    .unwrap_err();
    assert!(matches!(err, ApplyError::CaseCollision(_)), "got {err:?}");
    assert!(!ws.join("Foo.txt").exists() && !ws.join("foo.txt").exists());
    assert!(!case_dir.exists());

    // File/directory prefix collision
    let prefix_dir = tx_root.join("prefix");
    let err = apply_transaction(
        &ws,
        &prefix_dir,
        "prefix",
        &[FileOp::write("dir", b"1".to_vec()), FileOp::write("dir/file.txt", b"2".to_vec())],
    )
    .unwrap_err();
    assert!(matches!(err, ApplyError::InvalidPath(_)), "got {err:?}");
    assert!(!prefix_dir.exists());

    // Path traversal refused
    let bad_dir = tx_root.join("bad");
    let err = apply_transaction(&ws, &bad_dir, "bad", &[FileOp::write("../outside.txt", b"x".to_vec())]).unwrap_err();
    assert!(matches!(err, ApplyError::InvalidPath(_)), "got {err:?}");

    // Read-only target refused in preflight
    let ro = ws.join("ro.txt");
    fs::write(&ro, b"r0").unwrap();
    let mut perms = fs::metadata(&ro).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&ro, perms).unwrap();
    let ro_dir = tx_root.join("ro");
    let err = apply_transaction(&ws, &ro_dir, "ro", &[FileOp::write("ro.txt", b"r1".to_vec())]).unwrap_err();
    assert!(matches!(err, ApplyError::ReadOnlyTarget(_)), "got {err:?}");
    assert!(fs::metadata(&ro).unwrap().permissions().readonly());
    assert!(!ro_dir.exists());
    let mut perms = fs::metadata(&ro).unwrap().permissions();
    perms.set_readonly(false);
    fs::set_permissions(&ro, perms).unwrap();
    assert!(no_temp_files(&ws).is_empty());
}

#[test]
fn failure_mid_commit_rolls_back_completed_ops() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("workspace");
    let tx_root = tmp.path().join("tx");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("f1.txt"), b"one").unwrap();
    fs::write(ws.join("f2.txt"), b"two").unwrap();
    let tx_dir = tx_root.join("tx-fail");

    // Hold f2 open without FILE_SHARE_DELETE so the second rename fails after f1 was replaced.
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0x1 | 0x2)
        .open(ws.join("f2.txt"))
        .unwrap();

    let err = apply_transaction(
        &ws,
        &tx_dir,
        "tx-fail",
        &[FileOp::write("f1.txt", b"ONE".to_vec()), FileOp::write("f2.txt", b"TWO".to_vec())],
    )
    .expect_err("second rename must fail while f2 is locked without delete sharing");
    eprintln!("mid-commit failure error: {err}");
    assert!(matches!(err, ApplyError::Io { .. }), "got {err:?}");
    drop(lock);

    // Rollback must restore f1 and leave f2 untouched; no temp files remain.
    assert_eq!(fs::read(ws.join("f1.txt")).unwrap(), b"one", "completed op must be rolled back");
    assert_eq!(fs::read(ws.join("f2.txt")).unwrap(), b"two");
    assert!(no_temp_files(&ws).is_empty(), "leftover temps: {:?}", no_temp_files(&ws));
    let state = recover_transaction(&ws, &tx_dir).unwrap();
    assert_eq!(state, TxState::RolledBack);

    // After the external lock is gone, a retry succeeds.
    let tx = apply_transaction(
        &ws,
        &tx_root.join("tx-retry"),
        "tx-retry",
        &[FileOp::write("f1.txt", b"ONE".to_vec()), FileOp::write("f2.txt", b"TWO".to_vec())],
    )
    .unwrap();
    assert_eq!(fs::read(ws.join("f1.txt")).unwrap(), b"ONE");
    assert_eq!(fs::read(ws.join("f2.txt")).unwrap(), b"TWO");
    assert_eq!(tx.state().unwrap(), TxState::Committed);
}
