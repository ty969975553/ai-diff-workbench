//! 私有快照库必要测试：读写/列出/差异/物化/回写往返（BOM、CRLF、二进制与可执行位精确保留）、
//! 同源多版本隔离与引用删除。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rw_persistence::{
    ChangeKind, MATERIALIZE_MARKER_FILE, PathChange, SnapshotFile, SnapshotStore,
};
use tempfile::tempdir;

fn bom_crlf_v1() -> Vec<u8> {
    b"\xEF\xBB\xBF\xE7\xAC\xAC\xE4\xB8\x80\xE8\xA1\x8C\r\nsecond line\r\n".to_vec()
}

fn bom_crlf_v2() -> Vec<u8> {
    b"\xEF\xBB\xBF\xE7\xAC\xAC\xE4\xBA\x8C\xE7\x89\x88\r\nsecond line changed\r\n".to_vec()
}

fn binary_blob() -> Vec<u8> {
    vec![0x00, 0x01, 0x02, 0xFF, 0xFE, 0x0D, 0x0A, 0x00, 0x7F, 0x80]
}

fn read_tree(list: &[(String, bool, String, u64)], path: &str) -> Option<(bool, String, u64)> {
    list.iter()
        .find(|item| item.0 == path)
        .map(|item| (item.1, item.2.clone(), item.3))
}

#[test]
#[allow(clippy::too_many_lines)]
fn snapshot_roundtrip_preserves_bytes_marker_and_executable() {
    let tmp = tempdir().unwrap();
    let store_dir = tmp.path().join("snapshots.git");
    let store = SnapshotStore::open_or_init(&store_dir).unwrap();
    assert!(
        !store_dir
            .join("objects")
            .join("info")
            .join("alternates")
            .exists()
    );
    assert_eq!(
        store.directory(),
        std::fs::canonicalize(&store_dir).unwrap()
    );

    let files = vec![
        SnapshotFile::new("src/中文.txt", false, bom_crlf_v1()),
        SnapshotFile::new("bin/data.bin", false, binary_blob()),
        SnapshotFile::new("scripts/run.sh", true, b"#!/bin/sh\necho old\n".to_vec()),
    ];
    let tree = store.write_tree_from_files(files.clone()).unwrap();
    assert_eq!(tree.len(), 40);
    let base = store.commit(&tree, &[], "基线与中文说明").unwrap();
    assert_eq!(base.len(), 40);
    store.set_ref("base", "base-1", &base).unwrap();
    assert_eq!(
        store.read_ref("base", "base-1").unwrap(),
        Some(base.clone())
    );
    assert_eq!(
        store.list_refs("base").unwrap(),
        vec![("base-1".to_owned(), base.clone())]
    );
    assert!(
        store
            .write_tree_from_files(vec![SnapshotFile::new(
                "../escape.txt",
                false,
                b"x".to_vec()
            )])
            .is_err()
    );
    assert!(
        store
            .write_tree_from_files(vec![
                SnapshotFile::new("dup.txt", false, b"a".to_vec()),
                SnapshotFile::new("dup.txt", false, b"b".to_vec()),
            ])
            .is_err()
    );
    assert!(
        store
            .write_tree_from_files(vec![SnapshotFile::new(".git/config", false, b"x".to_vec())])
            .is_err()
    );

    drop(store);
    let store = SnapshotStore::open_or_init(&store_dir).unwrap();
    assert_eq!(
        store.read_ref("base", "base-1").unwrap(),
        Some(base.clone())
    );
    for file in &files {
        assert_eq!(
            store.read_file(&base, &file.path).unwrap(),
            Some(file.bytes.clone()),
            "bytes of {}",
            file.path
        );
    }
    assert_eq!(store.read_file(&base, "missing.txt").unwrap(), None);

    let listing = store.list_files(&base).unwrap();
    assert_eq!(listing.len(), 3);
    assert!(!read_tree(&listing, "src/中文.txt").unwrap().0);
    assert_eq!(
        read_tree(&listing, "bin/data.bin").unwrap().2,
        binary_blob().len() as u64
    );
    assert!(read_tree(&listing, "scripts/run.sh").unwrap().0);
    for item in &listing {
        assert_eq!(item.2.len(), 40, "blob id hex");
    }
    assert!(store.changed_paths(&base, &base).unwrap().is_empty());

    let dest = tmp.path().join("versions").join("A");
    store.materialize(&base, &dest).unwrap();
    assert_eq!(
        std::fs::read(dest.join("src").join("中文.txt")).unwrap(),
        bom_crlf_v1()
    );
    assert_eq!(
        std::fs::read(dest.join("bin").join("data.bin")).unwrap(),
        binary_blob()
    );
    assert_eq!(
        std::fs::read(dest.join("scripts").join("run.sh")).unwrap(),
        b"#!/bin/sh\necho old\n"
    );
    assert!(dest.join(MATERIALIZE_MARKER_FILE).is_file());
    assert!(!dest.join(".git").exists());
    // 同一版本再次物化允许。
    store.materialize(&base, &dest).unwrap();

    // 非空且没有相同版本标记的目录被拒绝。
    let foreign = tmp.path().join("foreign");
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::write(foreign.join("keep.txt"), b"keep").unwrap();
    assert!(store.materialize(&base, &foreign).is_err());

    // 模拟外部 Agent 编辑物化目录。
    std::fs::write(dest.join("src").join("中文.txt"), bom_crlf_v2()).unwrap();
    std::fs::write(dest.join("new.bin"), vec![9u8, 8, 7, 0]).unwrap();
    std::fs::remove_file(dest.join("bin").join("data.bin")).unwrap();
    std::fs::write(
        dest.join("scripts").join("run.sh"),
        b"#!/bin/sh\r\necho new\r\n",
    )
    .unwrap();
    std::fs::create_dir_all(dest.join(".git")).unwrap();
    std::fs::write(dest.join(".git").join("config"), b"ignored").unwrap();

    let edited = store
        .snapshot_dir(&dest, Some(&base), "Agent 修改：Version A2")
        .unwrap();
    assert_ne!(edited, base);
    let edited_listing = store.list_files(&edited).unwrap();
    let paths: Vec<&str> = edited_listing.iter().map(|item| item.0.as_str()).collect();
    assert_eq!(paths, vec!["new.bin", "scripts/run.sh", "src/中文.txt"]);
    assert!(read_tree(&edited_listing, "scripts/run.sh").unwrap().0);
    assert!(!read_tree(&edited_listing, "src/中文.txt").unwrap().0);
    assert_eq!(
        store.read_file(&edited, "src/中文.txt").unwrap(),
        Some(bom_crlf_v2())
    );
    assert_eq!(
        store.read_file(&edited, "scripts/run.sh").unwrap(),
        Some(b"#!/bin/sh\r\necho new\r\n".to_vec())
    );
    assert_eq!(
        store.read_file(&edited, "new.bin").unwrap(),
        Some(vec![9u8, 8, 7, 0])
    );
    assert_eq!(store.read_file(&edited, "bin/data.bin").unwrap(), None);
    assert_eq!(
        store.read_file(&edited, MATERIALIZE_MARKER_FILE).unwrap(),
        None
    );

    assert_eq!(
        store.changed_paths(&base, &edited).unwrap(),
        vec![
            PathChange {
                path: "bin/data.bin".to_owned(),
                kind: ChangeKind::Deleted
            },
            PathChange {
                path: "new.bin".to_owned(),
                kind: ChangeKind::Added
            },
            PathChange {
                path: "scripts/run.sh".to_owned(),
                kind: ChangeKind::Modified
            },
            PathChange {
                path: "src/中文.txt".to_owned(),
                kind: ChangeKind::Modified
            },
        ]
    );

    // 物化新提交后，即使没有 parent 也能经标记文件恢复可执行位。
    let dest2 = tmp.path().join("versions").join("A2");
    store.materialize(&edited, &dest2).unwrap();
    assert_eq!(
        std::fs::read(dest2.join("src").join("中文.txt")).unwrap(),
        bom_crlf_v2()
    );
    let roundtrip = store.snapshot_dir(&dest2, None, "无父提交往返").unwrap();
    let roundtrip_listing = store.list_files(&roundtrip).unwrap();
    assert!(read_tree(&roundtrip_listing, "scripts/run.sh").unwrap().0);
    assert_eq!(
        store.read_file(&roundtrip, "src/中文.txt").unwrap(),
        Some(bom_crlf_v2())
    );
    assert!(store.changed_paths(&edited, &roundtrip).unwrap().is_empty());
    // 不同版本不能复用同一物化目录（标记提交不匹配）。
    assert!(store.materialize(&base, &dest2).is_err());
}

#[test]
fn two_versions_from_same_base_stay_isolated_and_refs_can_be_deleted() {
    let tmp = tempdir().unwrap();
    let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();

    let base_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("app.txt", false, b"base\n".to_vec()),
            SnapshotFile::new("keep.txt", false, b"keep\n".to_vec()),
        ])
        .unwrap();
    let base = store.commit(&base_tree, &[], "base").unwrap();
    store.set_ref("base", "base-1", &base).unwrap();

    let a_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("app.txt", false, b"A1\n".to_vec()),
            SnapshotFile::new("keep.txt", false, b"keep\n".to_vec()),
            SnapshotFile::new("a_only.txt", false, b"A only\n".to_vec()),
        ])
        .unwrap();
    let a = store.commit(&a_tree, &[&base], "Version A").unwrap();
    store.set_ref("version", "A", &a).unwrap();
    let dir_a = tmp.path().join("versions").join("A");
    store.materialize(&a, &dir_a).unwrap();
    std::fs::write(dir_a.join("app.txt"), b"A2\n").unwrap();
    let a2 = store.snapshot_dir(&dir_a, Some(&a), "Version A2").unwrap();
    store.set_ref("version", "A2", &a2).unwrap();

    let b_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("app.txt", false, b"B1\n".to_vec()),
            SnapshotFile::new("keep.txt", false, b"keep\n".to_vec()),
        ])
        .unwrap();
    let b = store.commit(&b_tree, &[&base], "Version B").unwrap();
    store.set_ref("version", "B", &b).unwrap();
    let dir_b = tmp.path().join("versions").join("B");
    store.materialize(&b, &dir_b).unwrap();

    // 基线不变，A / A2 / B 相互隔离。
    assert_eq!(
        store.read_file(&base, "app.txt").unwrap(),
        Some(b"base\n".to_vec())
    );
    assert_eq!(
        store.read_file(&a, "app.txt").unwrap(),
        Some(b"A1\n".to_vec())
    );
    assert_eq!(
        store.read_file(&a2, "app.txt").unwrap(),
        Some(b"A2\n".to_vec())
    );
    assert_eq!(
        store.read_file(&b, "app.txt").unwrap(),
        Some(b"B1\n".to_vec())
    );
    assert_eq!(
        store.read_file(&a2, "a_only.txt").unwrap(),
        Some(b"A only\n".to_vec())
    );
    assert_eq!(store.read_file(&b, "a_only.txt").unwrap(), None);
    assert_eq!(std::fs::read(dir_a.join("app.txt")).unwrap(), b"A2\n");
    assert_eq!(std::fs::read(dir_b.join("app.txt")).unwrap(), b"B1\n");
    assert!(store.changed_paths(&a, &b).unwrap().contains(&PathChange {
        path: "app.txt".to_owned(),
        kind: ChangeKind::Modified
    }));
    assert!(store.changed_paths(&a, &b).unwrap().contains(&PathChange {
        path: "a_only.txt".to_owned(),
        kind: ChangeKind::Deleted
    }));

    let refs = store.list_refs("version").unwrap();
    assert_eq!(
        refs,
        vec![
            ("A".to_owned(), a.clone()),
            ("A2".to_owned(), a2.clone()),
            ("B".to_owned(), b.clone())
        ]
    );
    // 删除版本时丢弃其引用：对象仍可读，引用消失，其他版本不受影响。
    store.delete_ref("version", "A").unwrap();
    assert_eq!(store.read_ref("version", "A").unwrap(), None);
    assert_eq!(store.list_refs("version").unwrap().len(), 2);
    assert_eq!(
        store.read_file(&b, "app.txt").unwrap(),
        Some(b"B1\n".to_vec())
    );
    assert_eq!(store.read_ref("base", "base-1").unwrap(), Some(base));
    store.delete_ref("version", "not-there").unwrap();
    assert!(store.read_ref("version", "../escape").is_err());
}
