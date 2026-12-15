//! 版本物化（把私有提交展开为普通目录供外部 Agent 编辑）与目录回写（`snapshot_dir`）。
//!
//! 物化目录不含 `.git`；根目录写入标记文件 `.workbench-version.json` 记录提交 ID 与可执行位
//! （Windows 文件系统没有可执行位，回写时据此恢复）。回写时忽略标记文件与任何 `.git`。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gix::ObjectId;
use gix::objs::tree::EntryKind;
use serde::{Deserialize, Serialize};

use super::SnapshotStore;
use super::tree::{
    commit_tree, is_executable, parse_oid, validate_rel_path, walk_tree, write_blob_private,
    write_commit_private, write_tree_private,
};
use crate::error::{PersistenceError, Result};

/// 物化标记文件的格式版本。
const MARKER_FORMAT_VERSION: u32 = 1;

/// 物化目录根部的标记文件内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MaterializeMarker {
    format_version: u32,
    commit: String,
    #[serde(default)]
    executable: Vec<String>,
}

impl SnapshotStore {
    /// 把 `commit` 的 tree 物化为普通目录 `dest_dir`。
    ///
    /// - 目标不存在或为空目录时直接写入；
    /// - 目标非空时仅当根部标记文件记录的提交与 `commit` 相同才允许，并先清空目录再重新写入；
    /// - 写入完成后生成标记文件（标记文件本身不属于 tree 内容）。
    pub fn materialize(&self, commit: &str, dest_dir: &Path) -> Result<()> {
        let (_, tree_id) = commit_tree(&self.repo, commit)?;
        let commit_hex = parse_oid(commit)?.to_hex().to_string();
        prepare_destination(dest_dir, &commit_hex)?;
        let files = walk_tree(&self.repo, tree_id)?;
        let mut executable = Vec::new();
        for file in &files {
            validate_rel_path(&file.path)?;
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
        std::fs::write(
            dest_dir.join(super::MATERIALIZE_MARKER_FILE),
            serde_json::to_vec_pretty(&marker)?,
        )?;
        Ok(())
    }

    /// 读取物化目录（或任意 Agent 编辑目录）的当前文件，生成一个新的提交。
    ///
    /// 忽略标记文件与任何 `.git` 目录；`parent` 存在时保留原 tree 中已有文件的条目类型
    /// （尤其是可执行位），并在新提交中作为父提交。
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
        let exec_hint = read_executable_hint(dir);
        let files = scan_dir(dir)?;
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

/// 严格读取标记文件；不存在或非法均视为不可复用。
fn read_marker_strict(dest_dir: &Path) -> Result<MaterializeMarker> {
    let path = dest_dir.join(super::MATERIALIZE_MARKER_FILE);
    if !path.is_file() {
        return Err(PersistenceError::DestinationNotEmpty(
            dest_dir.to_path_buf(),
        ));
    }
    let bytes = std::fs::read(&path)?;
    let marker: MaterializeMarker = serde_json::from_slice(&bytes)
        .map_err(|err| PersistenceError::InvalidMarker(err.to_string()))?;
    if marker.format_version != MARKER_FORMAT_VERSION {
        return Err(PersistenceError::InvalidMarker(format!(
            "unsupported marker format version {}",
            marker.format_version
        )));
    }
    Ok(marker)
}

/// 宽松读取标记文件以取得可执行位提示；不存在或损坏时返回空集合。
fn read_executable_hint(dir: &Path) -> BTreeSet<String> {
    let path = dir.join(super::MATERIALIZE_MARKER_FILE);
    let Ok(bytes) = std::fs::read(path) else {
        return BTreeSet::new();
    };
    let Ok(marker) = serde_json::from_slice::<MaterializeMarker>(&bytes) else {
        return BTreeSet::new();
    };
    if marker.format_version != MARKER_FORMAT_VERSION {
        return BTreeSet::new();
    }
    marker.executable.into_iter().collect()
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

/// 递归扫描目录中的普通文件，忽略 `.git` 与根目录标记文件。
fn scan_dir(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut out = BTreeMap::new();
    scan_dir_inner(root, "", &mut out)?;
    Ok(out)
}

fn scan_dir_inner(root: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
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
        if name == ".git" || (prefix.is_empty() && name == super::MATERIALIZE_MARKER_FILE) {
            continue;
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            scan_dir_inner(root, &rel, out)?;
        } else if metadata.is_file() {
            validate_rel_path(&rel)?;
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
