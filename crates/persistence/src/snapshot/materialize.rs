//! 版本物化（把私有提交展开为普通目录供外部 Agent 编辑）与目录回写（`snapshot_dir`）。
//!
//! 物化目录不含 `.git`；提交 ID 与可执行位记录在物化目录**同级**的旁路标记文件
//! `.<目录名>.workbench-version.json` 中（[`materialize_marker_path`]），不写入用户可见的
//! 目录树，因此仓库中合法的 `.workbench-version.json` 文件会被当作普通内容处理（RS-11）。
//! 回写时忽略 `.git` 与旧版/服务写入的标记文件。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gix::ObjectId;
use gix::objs::tree::EntryKind;
use serde::{Deserialize, Serialize};

use super::SnapshotStore;
use super::tree::{
    commit_tree, is_executable, lookup_entry, parse_oid, validate_path_set, validate_rel_path,
    walk_tree, write_blob_private, write_commit_private, write_tree_private,
};
use crate::error::{PersistenceError, Result};

/// 物化标记文件的格式版本。
const MARKER_FORMAT_VERSION: u32 = 1;

/// 物化目录标记文件内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MaterializeMarker {
    format_version: u32,
    commit: String,
    #[serde(default)]
    executable: Vec<String>,
}

/// 计算物化目录对应的旁路标记文件路径（位于物化目录同级）。
///
/// 例如物化目录为 `data/versions/s1/A` 时，标记为 `data/versions/s1/.A.workbench-version.json`。
/// 该文件不属于物化目录内的用户可见树。
pub fn materialize_marker_path(dest_dir: &Path) -> PathBuf {
    let Some(name) = dest_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
    else {
        return dest_dir.join(super::MATERIALIZE_MARKER_FILE);
    };
    let parent = dest_dir.parent().unwrap_or_else(|| Path::new(""));
    parent.join(format!(".{name}.workbench-version.json"))
}

impl SnapshotStore {
    /// 把 `commit` 的 tree 物化为普通目录 `dest_dir`。
    ///
    /// - 写入前先校验全部路径（Windows 保留名、非法字符、大小写碰撞等），失败时不会创建或修改目标目录；
    /// - 目标不存在或为空目录时直接写入；
    /// - 目标非空时仅当旁路标记（或兼容的旧版根部标记）记录的提交与 `commit` 相同才允许，
    ///   并先清空目录再重新写入；
    /// - 写入完成后在物化目录同级生成旁路标记文件（标记文件本身不属于 tree 内容）。
    pub fn materialize(&self, commit: &str, dest_dir: &Path) -> Result<()> {
        let (_, tree_id) = commit_tree(&self.repo, commit)?;
        let commit_hex = parse_oid(commit)?.to_hex().to_string();
        let files = walk_tree(&self.repo, tree_id)?;
        validate_path_set(files.iter().map(|file| file.path.as_str()))?;
        prepare_destination(dest_dir, &commit_hex)?;
        let mut executable = Vec::new();
        for file in &files {
            let target = join_rel(dest_dir, &file.path)?;
            match file.kind {
                EntryKind::Commit => {
                    std::fs::create_dir_all(&target)?;
                }
                EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let data = self.repo.find_blob(file.oid)?.data.clone();
                    std::fs::write(&target, data)?;
                    if is_executable(file.kind) {
                        executable.push(file.path.clone());
                    }
                }
                EntryKind::Tree => {}
            }
        }
        executable.sort();
        let marker = MaterializeMarker {
            format_version: MARKER_FORMAT_VERSION,
            commit: commit_hex,
            executable,
        };
        write_marker_file(dest_dir, &marker)?;
        Ok(())
    }

    /// 重写物化目录的旁路标记，使其指向 `commit` 并记录该提交的可执行位。
    ///
    /// 供外部导入等流程在更新版本快照后调用；不会写入或覆盖物化目录内同名的用户文件。
    /// 若目录根部存在旧版/服务写入的标记文件且它不是 tree 内容，会被移除以免遗留过期元数据。
    pub fn write_materialize_marker(&self, dest_dir: &Path, commit: &str) -> Result<()> {
        let (_, tree_id) = commit_tree(&self.repo, commit)?;
        let commit_hex = parse_oid(commit)?.to_hex().to_string();
        let mut executable = Vec::new();
        let mut tree_has_marker = false;
        for file in walk_tree(&self.repo, tree_id)? {
            validate_rel_path(&file.path)?;
            if is_executable(file.kind) {
                executable.push(file.path.clone());
            }
            if file.path == super::MATERIALIZE_MARKER_FILE {
                tree_has_marker = true;
            }
        }
        executable.sort();
        let marker = MaterializeMarker {
            format_version: MARKER_FORMAT_VERSION,
            commit: commit_hex,
            executable,
        };
        write_marker_file(dest_dir, &marker)?;
        if !tree_has_marker {
            let legacy = dest_dir.join(super::MATERIALIZE_MARKER_FILE);
            if is_strict_marker_file(&legacy) {
                let _ = std::fs::remove_file(&legacy);
            }
        }
        Ok(())
    }

    /// 读取物化目录（或任意 Agent 编辑目录）的当前文件，生成一个新的提交。
    ///
    /// 忽略 `.git` 目录与标记文件（旧版根部标记或服务写入的合法标记 JSON，且 parent 树本身
    /// 不含该路径时）；`parent` 存在时保留原 tree 中已有文件的条目类型（尤其是可执行位），
    /// 并在新提交中作为父提交。
    pub fn snapshot_dir(&self, dir: &Path, parent: Option<&str>, message: &str) -> Result<String> {
        if !dir.is_dir() {
            return Err(PersistenceError::InvalidPath(format!(
                "snapshot_dir requires a directory: {}",
                dir.display()
            )));
        }
        let old_entries = match parent {
            Some(parent) => {
                let (_, tree_id) = commit_tree(&self.repo, parent)?;
                let mut map = BTreeMap::new();
                for entry in walk_tree(&self.repo, tree_id)? {
                    map.insert(entry.path, (entry.kind, entry.oid));
                }
                map
            }
            None => BTreeMap::new(),
        };
        let keep_root_marker = old_entries.contains_key(super::MATERIALIZE_MARKER_FILE)
            || sidecar_tree_contains_marker(self, dir);
        let exec_hint = read_executable_hint(dir);
        let files = scan_dir(dir, keep_root_marker)?;
        let entries = build_entries(self, &files, &old_entries, &exec_hint)?;
        let tree_id = write_tree_private(&self.repo, &entries)?;
        let parents: Vec<ObjectId> = match parent {
            Some(parent) => vec![parse_oid(parent)?],
            None => Vec::new(),
        };
        let commit = write_commit_private(&self.repo, tree_id, &parents, message)?;
        Ok(commit.to_hex().to_string())
    }
}

/// 校验目标目录；返回前确保目录存在且为空。
fn prepare_destination(dest_dir: &Path, commit_hex: &str) -> Result<()> {
    if !dest_dir.exists() {
        std::fs::create_dir_all(dest_dir)?;
        return Ok(());
    }
    if !dest_dir.is_dir() {
        return Err(PersistenceError::DestinationNotEmpty(
            dest_dir.to_path_buf(),
        ));
    }
    let empty = std::fs::read_dir(dest_dir)?.next().is_none();
    if empty {
        return Ok(());
    }
    let marker = read_marker_strict(dest_dir)?;
    if marker.commit != commit_hex {
        return Err(PersistenceError::DestinationNotEmpty(
            dest_dir.to_path_buf(),
        ));
    }
    clear_dir(dest_dir)
}

/// 严格读取标记文件：优先旁路标记，其次兼容旧版物化目录根部的标记文件。
fn read_marker_strict(dest_dir: &Path) -> Result<MaterializeMarker> {
    let sidecar = materialize_marker_path(dest_dir);
    if sidecar.is_file() {
        return parse_marker_file(&sidecar);
    }
    let legacy = dest_dir.join(super::MATERIALIZE_MARKER_FILE);
    if legacy.is_file() {
        // 旧版物化目录根部标记：只有符合标记结构时才视为应用元数据；
        // 否则是普通用户文件（如合法的 `.workbench-version.json`），目录不可复用。
        match parse_marker_file(&legacy) {
            Ok(marker) => return Ok(marker),
            Err(_) => {
                return Err(PersistenceError::DestinationNotEmpty(
                    dest_dir.to_path_buf(),
                ));
            }
        }
    }
    Err(PersistenceError::DestinationNotEmpty(
        dest_dir.to_path_buf(),
    ))
}

/// 读取并校验标记文件内容。
fn parse_marker_file(path: &Path) -> Result<MaterializeMarker> {
    let bytes = std::fs::read(path)?;
    let marker: MaterializeMarker = serde_json::from_slice(&bytes)
        .map_err(|err| PersistenceError::InvalidMarker(err.to_string()))?;
    if marker.format_version != MARKER_FORMAT_VERSION {
        return Err(PersistenceError::InvalidMarker(format!(
            "unsupported marker format version {}",
            marker.format_version
        )));
    }
    if parse_oid(&marker.commit).is_err() {
        return Err(PersistenceError::InvalidMarker(
            "marker commit is not a valid object id".to_owned(),
        ));
    }
    Ok(marker)
}

/// 判断字节内容是否为严格的标记文件 JSON。
fn is_strict_marker_bytes(bytes: &[u8]) -> bool {
    let Ok(marker) = serde_json::from_slice::<MaterializeMarker>(bytes) else {
        return false;
    };
    marker.format_version == MARKER_FORMAT_VERSION && parse_oid(&marker.commit).is_ok()
}

/// 判断路径是否为严格的应用标记文件。
fn is_strict_marker_file(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    is_strict_marker_bytes(&bytes)
}

/// 写出旁路标记文件。
fn write_marker_file(dest_dir: &Path, marker: &MaterializeMarker) -> Result<()> {
    let path = materialize_marker_path(dest_dir);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(marker)?)?;
    Ok(())
}

/// 判断旁路标记所指的提交树是否真的包含 `.workbench-version.json` 文件（即该文件是树内容）。
fn sidecar_tree_contains_marker(store: &SnapshotStore, dir: &Path) -> bool {
    let Ok(marker) = parse_marker_file(&materialize_marker_path(dir)) else {
        return false;
    };
    let Ok((_, tree_id)) = commit_tree(&store.repo, &marker.commit) else {
        return false;
    };
    matches!(
        lookup_entry(&store.repo, tree_id, super::MATERIALIZE_MARKER_FILE),
        Ok(Some(_))
    )
}

/// 宽松读取标记文件以取得可执行位提示；优先旁路标记，兼容旧版根部标记；不存在或损坏时返回空集合。
fn read_executable_hint(dir: &Path) -> BTreeSet<String> {
    if let Ok(marker) = parse_marker_file(&materialize_marker_path(dir)) {
        return marker.executable.into_iter().collect();
    }
    let legacy = dir.join(super::MATERIALIZE_MARKER_FILE);
    if let Ok(marker) = parse_marker_file(&legacy) {
        return marker.executable.into_iter().collect();
    }
    BTreeSet::new()
}

/// 清空目录内全部条目（保留目录本身）。
fn clear_dir(dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// 把 `/` 分隔的相对路径安全地拼接到目标目录下。
fn join_rel(base: &Path, rel: &str) -> Result<PathBuf> {
    let mut out = base.to_path_buf();
    for segment in rel.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(PersistenceError::InvalidPath(rel.to_owned()));
        }
        out.push(segment);
    }
    Ok(out)
}

/// 递归扫描目录中的普通文件，忽略 `.git` 与真正的标记文件。
fn scan_dir(root: &Path, keep_root_marker: bool) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    scan_dir_inner(root, "", &mut out, keep_root_marker)?;
    validate_path_set(out.keys().map(String::as_str))?;
    Ok(out)
}

fn scan_dir_inner(
    root: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, Vec<u8>>,
    keep_root_marker: bool,
) -> Result<()> {
    let dir = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        join_rel(root, prefix)?
    };
    let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err(PersistenceError::InvalidPath(
                entry.path().display().to_string(),
            ));
        };
        if name.eq_ignore_ascii_case(".git") {
            continue;
        }
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if prefix.is_empty() && name == super::MATERIALIZE_MARKER_FILE && !keep_root_marker {
            // 旧版/服务写入的标记 JSON 不是 tree 内容；内容不符合标记结构的同名文件是用户内容。
            if metadata.is_file() && is_strict_marker_file(&path) {
                continue;
            }
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if metadata.is_dir() {
            scan_dir_inner(root, &rel, out, keep_root_marker)?;
        } else if metadata.is_file() {
            out.insert(rel, std::fs::read(path)?);
        }
    }
    Ok(())
}

/// 组合新 tree 条目：保持旧条目的 Link/Executable 类型，并保留旧 gitlink 占位条目。
fn build_entries(
    store: &SnapshotStore,
    files: &BTreeMap<String, Vec<u8>>,
    old_entries: &BTreeMap<String, (EntryKind, ObjectId)>,
    exec_hint: &BTreeSet<String>,
) -> Result<BTreeMap<String, (EntryKind, ObjectId)>> {
    let mut entries = BTreeMap::new();
    for (path, bytes) in files {
        let kind = match old_entries.get(path).map(|(kind, _)| *kind) {
            Some(EntryKind::Link) => EntryKind::Link,
            Some(EntryKind::BlobExecutable) => EntryKind::BlobExecutable,
            None if exec_hint.contains(path) => EntryKind::BlobExecutable,
            _ => EntryKind::Blob,
        };
        let oid = write_blob_private(&store.repo, bytes)?;
        entries.insert(path.clone(), (kind, oid));
    }
    for (path, (kind, oid)) in old_entries {
        if *kind == EntryKind::Commit && !entries.contains_key(path) {
            entries.insert(path.clone(), (*kind, *oid));
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::snapshot::tree::{write_blob_private, write_commit_private, write_object_private};
    use gix::objs::Kind;

    fn raw_tree(repo: &gix::Repository, entries: &[(&str, ObjectId)]) -> ObjectId {
        let mut sorted: Vec<(&str, ObjectId)> = entries.to_vec();
        sorted.sort_by(|a, b| {
            gix::objs::tree::name_order(a.0.as_bytes(), false, b.0.as_bytes(), false)
        });
        let mut data = Vec::new();
        for (name, oid) in sorted {
            data.extend_from_slice(b"100644 ");
            data.extend_from_slice(name.as_bytes());
            data.push(0);
            data.extend_from_slice(oid.as_bytes());
        }
        write_object_private(repo, Kind::Tree, &data).unwrap()
    }

    /// RS-7：物化前对整棵树做 Windows 规则预校验；失败时不创建/不修改目标目录。
    #[test]
    fn rs_7_materialize_rejects_invalid_tree_before_touching_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open_or_init(&tmp.path().join("store.git")).unwrap();
        let upper = write_blob_private(&store.repo, b"UPPER").unwrap();
        let lower = write_blob_private(&store.repo, b"lower").unwrap();
        let tree = raw_tree(&store.repo, &[("A.txt", upper), ("a.txt", lower)]);
        let commit = write_commit_private(&store.repo, tree, &[], "collision")
            .unwrap()
            .to_hex()
            .to_string();

        let dest = tmp.path().join("versions").join("A");
        let error = store.materialize(&commit, &dest).unwrap_err();
        assert!(
            matches!(error, PersistenceError::InvalidPath(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("case-insensitive"), "{error}");
        assert!(
            !dest.exists(),
            "destination must not be created on collision"
        );

        // 目标目录已存在时保持原样（不会清空或写入部分文件）。
        let dest2 = tmp.path().join("versions").join("B");
        std::fs::create_dir_all(&dest2).unwrap();
        std::fs::write(dest2.join("keep.txt"), b"keep").unwrap();
        let error2 = store.materialize(&commit, &dest2).unwrap_err();
        assert!(
            matches!(error2, PersistenceError::InvalidPath(_)),
            "{error2:?}"
        );
        assert_eq!(std::fs::read(dest2.join("keep.txt")).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(&dest2).unwrap().count(), 1);

        let device = write_blob_private(&store.repo, b"device").unwrap();
        let tree2 = raw_tree(&store.repo, &[("NUL", device)]);
        let commit2 = write_commit_private(&store.repo, tree2, &[], "reserved")
            .unwrap()
            .to_hex()
            .to_string();
        let dest3 = tmp.path().join("versions").join("C");
        let error3 = store.materialize(&commit2, &dest3).unwrap_err();
        assert!(
            matches!(error3, PersistenceError::InvalidPath(_)),
            "{error3:?}"
        );
        assert!(error3.to_string().contains("reserved"), "{error3}");
        assert!(!dest3.exists());
    }
}
