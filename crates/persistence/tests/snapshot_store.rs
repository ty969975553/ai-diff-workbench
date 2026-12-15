//! 私有快照库必要测试：读写/列出/差异/物化/回写往返（BOM、CRLF、二进制与可执行位精确保留）、
//! 同源多版本隔离与引用删除。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rw_persistence::{
    ChangeKind, MATERIALIZE_MARKER_FILE, PathChange, PersistenceError, SnapshotChangeKind,
    SnapshotFile, SnapshotPathChange, SnapshotStore, materialize_marker_path,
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
    // 标记文件位于物化目录同级的旁路文件中，不进入用户可见目录（RS-11）。
    assert!(materialize_marker_path(&dest).is_file());
    assert!(!dest.join(MATERIALIZE_MARKER_FILE).exists());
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

/// 统计私有对象库中的 loose 对象文件数量（用于验证 blob 去重）。
fn loose_object_count(git_dir: &std::path::Path) -> usize {
    fn walk(dir: &std::path::Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .filter_map(std::result::Result::ok)
            .map(|entry| {
                let path = entry.path();
                if path.is_dir() { walk(&path) } else { 1 }
            })
            .sum()
    }
    let objects = git_dir.join("objects");
    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(&objects) {
        for entry in entries.filter_map(std::result::Result::ok) {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "info" || name == "pack" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                total += walk(&path);
            }
        }
    }
    total
}

#[test]
fn rs_7_path_validation_rejects_windows_invalid_names_and_case_collisions() {
    let tmp = tempdir().unwrap();
    let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();

    let rejected = [
        "NUL",
        "nul",
        "NUL.txt",
        "Con.rs",
        "PRN.log",
        "AUX",
        "COM1",
        "com9.txt",
        "LPT1",
        "lpt9.tar.gz",
        "CONIN$",
        "CONOUT$",
        "trailing.",
        "trailing ",
        "dir/trailing.",
        "dir/trailing ",
        "bad<name>.txt",
        "bad>name",
        "bad\"quote",
        "bad|pipe",
        "bad?mark",
        "bad*star",
        "ads:stream",
        "dir/ads:stream",
        "ctrl\u{0001}.txt",
        "dir/\u{001f}",
        ".GIT/config",
    ];
    for path in rejected {
        let error = store
            .write_tree_from_files(vec![SnapshotFile::new(path, false, b"x".to_vec())])
            .unwrap_err();
        assert!(
            matches!(error, PersistenceError::InvalidPath(_)),
            "path {path:?} must be rejected, got {error:?}"
        );
    }

    let collisions: Vec<Vec<&str>> = vec![
        vec!["a.txt", "A.txt"],
        vec!["src/File.rs", "src/file.rs"],
        vec!["dir/a.txt", "DIR/b.txt"],
        vec!["dup", "DUP/child.txt"],
        vec!["dir/Child.txt", "Dir/child.txt"],
    ];
    for paths in collisions {
        let files = paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                SnapshotFile::new(*path, false, vec![b'0' + u8::try_from(index).unwrap()])
            })
            .collect::<Vec<_>>();
        let error = store.write_tree_from_files(files).unwrap_err();
        let message = error.to_string();
        assert!(
            matches!(error, PersistenceError::InvalidPath(_))
                && (message.contains("collision") || message.contains("conflict")),
            "paths {paths:?} must collide with a clear error, got {error:?}"
        );
    }

    let duplicate = store
        .write_tree_from_files(vec![
            SnapshotFile::new("same.txt", false, b"a".to_vec()),
            SnapshotFile::new("same.txt", false, b"b".to_vec()),
        ])
        .unwrap_err();
    assert!(matches!(duplicate, PersistenceError::InvalidPath(_)));

    // 合法 Unicode 路径与仓库中的 `.workbench-version.json` 文件均可正常写入。
    let tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("src/中文 名称.txt", false, b"ok".to_vec()),
            SnapshotFile::new(MATERIALIZE_MARKER_FILE, false, b"user content".to_vec()),
        ])
        .unwrap();
    assert_eq!(tree.len(), 40);
}

#[test]
fn rs_11_marker_filename_is_ordinary_repository_content() {
    let tmp = tempdir().unwrap();
    let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();
    // 故意使用看起来像合法标记 JSON 的用户内容，验证 parent 树包含该路径时不会被当作元数据丢弃。
    let user_marker =
        br#"{"format_version":1,"commit":"0000000000000000000000000000000000000000","executable":[]}"#
            .to_vec();
    let base_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("main.rs", false, b"fn main() {}\n".to_vec()),
            SnapshotFile::new(MATERIALIZE_MARKER_FILE, false, user_marker.clone()),
        ])
        .unwrap();
    let base = store.commit(&base_tree, &[], "base").unwrap();

    let dest = tmp.path().join("versions").join("A");
    store.materialize(&base, &dest).unwrap();
    assert_eq!(
        std::fs::read(dest.join(MATERIALIZE_MARKER_FILE)).unwrap(),
        user_marker
    );
    let sidecar = materialize_marker_path(&dest);
    assert!(sidecar.is_file());
    assert!(!dest.join(".workbench-legacy-marker.json").exists());

    // 同版本再次物化仍通过旁路标记复用目录。
    store.materialize(&base, &dest).unwrap();
    assert_eq!(
        std::fs::read(dest.join(MATERIALIZE_MARKER_FILE)).unwrap(),
        user_marker
    );

    // 更新旁路标记不会覆盖目录中的同名用户文件。
    store.write_materialize_marker(&dest, &base).unwrap();
    assert_eq!(
        std::fs::read(dest.join(MATERIALIZE_MARKER_FILE)).unwrap(),
        user_marker
    );
    let sidecar_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
    assert_eq!(
        sidecar_json["commit"],
        serde_json::Value::String(base.clone())
    );

    // Agent 编辑后回写：标记文件仍作为普通文件保留在树中。
    std::fs::write(dest.join("main.rs"), b"fn main() { println!(); }\n").unwrap();
    let a2 = store.snapshot_dir(&dest, Some(&base), "A2").unwrap();
    assert_eq!(
        store.read_file(&a2, MATERIALIZE_MARKER_FILE).unwrap(),
        Some(user_marker.clone())
    );
    assert_eq!(
        store.read_file(&a2, "main.rs").unwrap(),
        Some(b"fn main() { println!(); }\n".to_vec())
    );
    let listing = store.list_files(&a2).unwrap();
    assert!(
        listing
            .iter()
            .any(|(path, _, _, _)| path == MATERIALIZE_MARKER_FILE)
    );

    // 无 parent 往返（依赖旁路标记中的提交判断树是否包含该文件）也保留该文件。
    let dest2 = tmp.path().join("versions").join("A2");
    store.materialize(&a2, &dest2).unwrap();
    let roundtrip = store.snapshot_dir(&dest2, None, "roundtrip").unwrap();
    assert_eq!(
        store
            .read_file(&roundtrip, MATERIALIZE_MARKER_FILE)
            .unwrap(),
        Some(user_marker)
    );
}

#[test]
fn rs_11_legacy_root_marker_directories_remain_supported() {
    let tmp = tempdir().unwrap();
    let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();
    let base_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("a.txt", false, b"a\n".to_vec()),
            SnapshotFile::new("run.sh", true, b"#!/bin/sh\n".to_vec()),
        ])
        .unwrap();
    let base = store.commit(&base_tree, &[], "base").unwrap();

    // 模拟旧版物化目录：标记文件位于目录根部。
    let legacy_dir = tmp.path().join("versions").join("legacy");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(legacy_dir.join("a.txt"), b"a\n").unwrap();
    std::fs::write(legacy_dir.join("run.sh"), b"#!/bin/sh\n").unwrap();
    let legacy_marker = serde_json::json!({
        "format_version": 1,
        "commit": base,
        "executable": ["run.sh"],
    });
    std::fs::write(
        legacy_dir.join(MATERIALIZE_MARKER_FILE),
        serde_json::to_vec_pretty(&legacy_marker).unwrap(),
    )
    .unwrap();

    // 旧版标记仍可识别：允许同版本重新物化，并升级为旁路标记。
    store.materialize(&base, &legacy_dir).unwrap();
    assert!(materialize_marker_path(&legacy_dir).is_file());
    assert!(!legacy_dir.join(MATERIALIZE_MARKER_FILE).exists());

    // 模拟没有重新物化的旧版目录：snapshot_dir 忽略根部标记并从标记恢复可执行位。
    let legacy_scan = tmp.path().join("versions").join("legacy-scan");
    std::fs::create_dir_all(&legacy_scan).unwrap();
    std::fs::write(legacy_scan.join("a.txt"), b"a\n").unwrap();
    std::fs::write(legacy_scan.join("run.sh"), b"#!/bin/sh\n").unwrap();
    std::fs::write(
        legacy_scan.join(MATERIALIZE_MARKER_FILE),
        serde_json::to_vec_pretty(&legacy_marker).unwrap(),
    )
    .unwrap();
    let roundtrip = store.snapshot_dir(&legacy_scan, None, "legacy").unwrap();
    let listing = store.list_files(&roundtrip).unwrap();
    assert_eq!(
        listing
            .iter()
            .map(|(path, _, _, _)| path.as_str())
            .collect::<Vec<_>>(),
        vec!["a.txt", "run.sh"]
    );
    assert!(
        listing
            .iter()
            .find(|(path, _, _, _)| path == "run.sh")
            .unwrap()
            .1
    );
}

#[test]
fn mx_01_changed_paths_with_renames_detects_exact_content_renames() {
    let tmp = tempdir().unwrap();
    let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();
    let base_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("src/old_name.rs", false, b"pub fn alpha() {}\n".to_vec()),
            SnapshotFile::new("src/keep.txt", false, b"keep\n".to_vec()),
            SnapshotFile::new("src/delete_me.txt", false, b"deleted\n".to_vec()),
            SnapshotFile::new("src/modified.txt", false, b"before\n".to_vec()),
        ])
        .unwrap();
    let base = store.commit(&base_tree, &[], "base").unwrap();
    let next_tree = store
        .write_tree_from_files(vec![
            SnapshotFile::new("src/new_name.rs", false, b"pub fn alpha() {}\n".to_vec()),
            SnapshotFile::new("src/keep.txt", false, b"keep\n".to_vec()),
            SnapshotFile::new("src/fresh.txt", false, b"fresh\n".to_vec()),
            SnapshotFile::new("src/modified.txt", false, b"after\n".to_vec()),
        ])
        .unwrap();
    let next = store.commit(&next_tree, &[&base], "next").unwrap();

    let changes = store.changed_paths_with_renames(&base, &next).unwrap();
    assert_eq!(
        changes,
        vec![
            SnapshotPathChange {
                path: "src/delete_me.txt".to_owned(),
                old_path: None,
                kind: SnapshotChangeKind::Deleted,
            },
            SnapshotPathChange {
                path: "src/fresh.txt".to_owned(),
                old_path: None,
                kind: SnapshotChangeKind::Added,
            },
            SnapshotPathChange {
                path: "src/modified.txt".to_owned(),
                old_path: None,
                kind: SnapshotChangeKind::Modified,
            },
            SnapshotPathChange {
                path: "src/new_name.rs".to_owned(),
                old_path: Some("src/old_name.rs".to_owned()),
                kind: SnapshotChangeKind::Renamed,
            },
        ]
    );

    // 原有 changed_paths 的公共类型保持不变（兼容既有调用方）。
    let legacy = store.changed_paths(&base, &next).unwrap();
    assert!(legacy.contains(&PathChange {
        path: "src/new_name.rs".to_owned(),
        kind: ChangeKind::Added,
    }));
    assert!(legacy.contains(&PathChange {
        path: "src/old_name.rs".to_owned(),
        kind: ChangeKind::Deleted,
    }));

    // 反向比较同样识别重命名，old_path 为右侧（原左侧新路径）。
    let reverse = store.changed_paths_with_renames(&next, &base).unwrap();
    let renamed = reverse
        .iter()
        .find(|change| change.kind == SnapshotChangeKind::Renamed)
        .unwrap();
    assert_eq!(renamed.path, "src/old_name.rs");
    assert_eq!(renamed.old_path.as_deref(), Some("src/new_name.rs"));
}

#[test]
fn pf_3_write_tree_dedupes_blobs_and_reports_metadata() {
    let tmp = tempdir().unwrap();
    let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();
    let tree = store
        .write_tree_from_files_with_metadata(vec![
            SnapshotFile::new("a.txt", false, b"shared content\n".to_vec()),
            SnapshotFile::new("b.txt", false, b"shared content\n".to_vec()),
            SnapshotFile::new("c.bin", true, vec![1u8, 2, 3, 4, 5]),
        ])
        .unwrap();
    assert_eq!(tree.tree_id.len(), 40);
    assert_eq!(tree.files.len(), 3);
    let a = tree.files.iter().find(|file| file.path == "a.txt").unwrap();
    let b = tree.files.iter().find(|file| file.path == "b.txt").unwrap();
    let c = tree.files.iter().find(|file| file.path == "c.bin").unwrap();
    assert_eq!(a.blob_id, b.blob_id, "相同内容必须复用同一个 blob ID");
    assert_eq!(a.size, 15);
    assert_eq!(b.size, 15);
    assert_eq!(c.size, 5);
    assert!(!a.executable);
    assert!(c.executable);
    assert_eq!(a.blob_id.len(), 40);

    let commit = store.commit(&tree.tree_id, &[], "v1").unwrap();
    let listing = store.list_files(&commit).unwrap();
    assert_eq!(
        listing,
        vec![
            ("a.txt".to_owned(), false, a.blob_id.clone(), 15),
            ("b.txt".to_owned(), false, b.blob_id.clone(), 15),
            ("c.bin".to_owned(), true, c.blob_id.clone(), 5),
        ]
    );

    // 第二次写入相同内容（模拟下一层快照）只新增真正的新对象，不重复写入已有 blob。
    let before = loose_object_count(store.directory());
    assert!(before >= 4, "expected loose objects, found {before}");
    let second = store
        .write_tree_from_files_with_metadata(vec![
            SnapshotFile::new("a.txt", false, b"shared content\n".to_vec()),
            SnapshotFile::new("b.txt", false, b"shared content\n".to_vec()),
            SnapshotFile::new("c.bin", true, vec![1u8, 2, 3, 4, 5]),
            SnapshotFile::new("d.txt", false, b"new content\n".to_vec()),
        ])
        .unwrap();
    let after = loose_object_count(store.directory());
    assert_eq!(
        after,
        before + 2,
        "dedupe must only add the new d.txt blob and the new tree object: before={before}, after={after}"
    );
    assert_eq!(
        second
            .files
            .iter()
            .find(|file| file.path == "a.txt")
            .unwrap()
            .blob_id,
        a.blob_id
    );

    // 兼容入口返回相同 tree ID。
    let plain = store
        .write_tree_from_files(vec![
            SnapshotFile::new("a.txt", false, b"shared content\n".to_vec()),
            SnapshotFile::new("b.txt", false, b"shared content\n".to_vec()),
            SnapshotFile::new("c.bin", true, vec![1u8, 2, 3, 4, 5]),
        ])
        .unwrap();
    assert_eq!(plain, tree.tree_id);
}
