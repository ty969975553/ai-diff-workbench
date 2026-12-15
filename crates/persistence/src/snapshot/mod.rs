//! 独立私有快照对象库 [`SnapshotStore`]（D-008）。
//!
//! - 在应用数据目录下创建完全独立的 bare Git 对象库，**不使用 alternates**，永不打开用户仓库；
//! - 所有对象按内容哈希写入私有主对象库（相同内容只写一次并复用对象 ID，不依赖 alternates）；
//! - BaseSnapshot 与每个 Version 都是私有提交，通过 `refs/rw/<kind>/<id>` 保持可达；
//! - Version 可物化为普通目录供外部 Agent 编辑，再经 [`SnapshotStore::snapshot_dir`] 回写为新提交。

mod materialize;
mod tree;

pub use materialize::materialize_marker_path;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use gix::objs::tree::EntryKind;

use tree::{
    commit_tree, is_executable, lookup_entry, parse_oid, validate_path_set, validate_rel_path,
    walk_tree, write_blob_private, write_commit_private, write_tree_private,
};

use crate::error::{PersistenceError, Result};

/// 旧版物化目录根部的标记文件名；不属于 Version tree。
///
/// 新物化目录把标记写到目标目录同级的旁路文件（[`materialize_marker_path`]），使仓库中
/// 合法存在的同名文件（`.workbench-version.json`）可以像普通文件一样被快照与物化（RS-11）；
/// 本常量保留用于识别并兼容既有物化目录。
pub const MATERIALIZE_MARKER_FILE: &str = ".workbench-version.json";

/// 由外部提供写入快照 tree 的单个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotFile {
    /// `/` 分隔的相对路径。
    pub path: String,
    /// 是否带可执行位（`100755`）；否则为普通文件（`100644`）。
    pub executable: bool,
    /// 文件原始字节（保留 BOM、CRLF 与二进制内容，不做任何换行/编码转换）。
    pub bytes: Vec<u8>,
}

impl SnapshotFile {
    /// 构造一个快照文件条目。
    pub fn new(path: impl Into<String>, executable: bool, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            executable,
            bytes: bytes.into(),
        }
    }
}

/// 两个快照之间路径变化类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    /// 后一快照新增该路径。
    Added,
    /// 后一快照删除了该路径。
    Deleted,
    /// 内容或可执行位发生变化。
    Modified,
}

impl ChangeKind {
    /// 稳定的小写标识（`added` / `deleted` / `modified`）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Deleted => "deleted",
            Self::Modified => "modified",
        }
    }
}

impl fmt::Display for ChangeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 单个路径的变化描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathChange {
    /// `/` 分隔的相对路径。
    pub path: String,
    /// 变化类型（相对 `a -> b` 的方向）。
    pub kind: ChangeKind,
}

/// 含重命名检测的快照变化类型（[`SnapshotStore::changed_paths_with_renames`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SnapshotChangeKind {
    /// 右侧新增该路径。
    Added,
    /// 右侧删除了该路径。
    Deleted,
    /// 内容或可执行位发生变化。
    Modified,
    /// 文件从 `old_path` 重命名到 `path`（内容相同）。
    Renamed,
}

impl SnapshotChangeKind {
    /// 稳定的小写标识（`added` / `deleted` / `modified` / `renamed`）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Deleted => "deleted",
            Self::Modified => "modified",
            Self::Renamed => "renamed",
        }
    }
}

impl fmt::Display for SnapshotChangeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 含旧路径信息的单个快照变化（重命名时 `old_path` 为源路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPathChange {
    /// 变化后的 `/` 分隔路径（重命名为新路径，删除为被删除路径）。
    pub path: String,
    /// 重命名前的源路径；非重命名为 `None`。
    pub old_path: Option<String>,
    /// 变化类型。
    pub kind: SnapshotChangeKind,
}

/// 写入快照 tree 后每个文件的元数据（无需从对象库重新读取 blob）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenSnapshotFile {
    /// `/` 分隔的相对路径。
    pub path: String,
    /// 是否带可执行位。
    pub executable: bool,
    /// 私有对象库中的 blob ID（40 位十六进制）。
    pub blob_id: String,
    /// 文件字节长度。
    pub size: u64,
}

/// [`SnapshotStore::write_tree_from_files_with_metadata`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenTree {
    /// 根 tree ID（40 位十六进制）。
    pub tree_id: String,
    /// 写入的文件元数据，按路径排序。
    pub files: Vec<WrittenSnapshotFile>,
}

/// 独立私有 bare 快照对象库。
pub struct SnapshotStore {
    repo: gix::Repository,
    git_dir: PathBuf,
}

impl SnapshotStore {
    /// 打开已有私有 bare 仓库，或在该目录初始化一个新的仓库。
    ///
    /// 若目录已存在且包含 `HEAD` 与 `objects/` 则视为仓库并打开；否则要求目录不存在或为空。
    /// 若对象库存在非空的 `objects/info/alternates`，返回 [`PersistenceError::AlternatesNotAllowed`]。
    pub fn open_or_init(dir: &Path) -> Result<Self> {
        let looks_like_repo = dir.join("HEAD").is_file() && dir.join("objects").is_dir();
        if !looks_like_repo {
            if dir.exists() {
                if !dir.is_dir() || std::fs::read_dir(dir)?.next().is_some() {
                    return Err(PersistenceError::InvalidStoreDirectory(dir.to_path_buf()));
                }
            } else {
                std::fs::create_dir_all(dir)?;
            }
            gix::init_bare(dir)?;
        }
        let canonical = std::fs::canonicalize(dir)?;
        let alternates = canonical.join("objects").join("info").join("alternates");
        if alternates.is_file() && !alternates_file_empty(&alternates)? {
            return Err(PersistenceError::AlternatesNotAllowed(alternates));
        }
        let repo = gix::open(&canonical)?;
        tracing::debug!(directory = %canonical.display(), "opened private snapshot store");
        Ok(Self {
            repo,
            git_dir: canonical,
        })
    }

    /// 私有仓库根目录（规范化后的 bare 仓库路径）。
    pub fn directory(&self) -> &Path {
        &self.git_dir
    }

    /// 把一组文件写为私有 blob 并构造 tree，返回根 tree ID（40 位十六进制）。
    ///
    /// 所有路径在写入任何对象之前统一校验：必须为合法 Windows 相对路径，不得重复、不得存在
    /// 大小写不敏感的碰撞或文件/目录前缀冲突。相同内容只写入一次并复用 blob ID（PF-3）。
    pub fn write_tree_from_files<I>(&self, files: I) -> Result<String>
    where
        I: IntoIterator<Item = SnapshotFile>,
    {
        Ok(self.write_tree_from_files_with_metadata(files)?.tree_id)
    }

    /// 与 [`SnapshotStore::write_tree_from_files`] 相同，但同时返回每个文件的 blob ID 与大小，
    /// 使调用方构造文件元数据时无需再读取对象库（PF-3）。
    pub fn write_tree_from_files_with_metadata<I>(&self, files: I) -> Result<WrittenTree>
    where
        I: IntoIterator<Item = SnapshotFile>,
    {
        let files: Vec<SnapshotFile> = files.into_iter().collect();
        validate_path_set(files.iter().map(|file| file.path.as_str()))?;
        let mut entries: BTreeMap<String, (EntryKind, gix::ObjectId)> = BTreeMap::new();
        let mut written = Vec::with_capacity(files.len());
        for file in files {
            let oid = write_blob_private(&self.repo, &file.bytes)?;
            let kind = if file.executable {
                EntryKind::BlobExecutable
            } else {
                EntryKind::Blob
            };
            let size = u64::try_from(file.bytes.len()).unwrap_or(u64::MAX);
            written.push(WrittenSnapshotFile {
                path: file.path.clone(),
                executable: file.executable,
                blob_id: oid.to_hex().to_string(),
                size,
            });
            entries.insert(file.path, (kind, oid));
        }
        let tree_id = write_tree_private(&self.repo, &entries)?;
        written.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(WrittenTree {
            tree_id: tree_id.to_hex().to_string(),
            files: written,
        })
    }

    /// 在 `tree` 之上创建提交，返回 commit ID（40 位十六进制）。
    ///
    /// `parents` 中的每个 ID 必须是本库中已存在的提交；空切片表示根提交。
    pub fn commit(&self, tree: &str, parents: &[&str], message: &str) -> Result<String> {
        let tree_oid = parse_oid(tree)?;
        self.repo.find_tree(tree_oid)?;
        let mut parent_oids = Vec::with_capacity(parents.len());
        for parent in parents {
            let parent_oid = parse_oid(parent)?;
            self.repo.find_commit(parent_oid)?;
            parent_oids.push(parent_oid);
        }
        let commit = write_commit_private(&self.repo, tree_oid, &parent_oids, message)?;
        Ok(commit.to_hex().to_string())
    }

    /// 写入或更新引用 `refs/rw/<kind>/<id>` 指向指定提交，使提交保持可达。
    pub fn set_ref(&self, kind: &str, id: &str, commit: &str) -> Result<()> {
        validate_ref_part(kind)?;
        validate_ref_part(id)?;
        let commit_oid = parse_oid(commit)?;
        self.repo.find_commit(commit_oid)?;
        let path = self.ref_path(kind, id);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let hex = commit_oid.to_hex().to_string();
        std::fs::write(&path, format!("{hex}\n"))?;
        Ok(())
    }

    /// 删除引用（例如删除版本时调用 `delete_ref("version", &version_id.to_string())`）。
    ///
    /// 引用不存在时不报错。对象回收（GC）策略见 crate 文档；本实现不自动删除不可达对象。
    pub fn delete_ref(&self, kind: &str, id: &str) -> Result<()> {
        validate_ref_part(kind)?;
        validate_ref_part(id)?;
        let path = self.ref_path(kind, id);
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        if let Some(kind_dir) = path.parent() {
            let _ = std::fs::remove_dir(kind_dir);
        }
        let _ = std::fs::remove_dir(self.git_dir.join("refs").join("rw"));
        Ok(())
    }

    /// 读取引用 `refs/rw/<kind>/<id>` 指向的提交 ID；不存在返回 `None`。
    pub fn read_ref(&self, kind: &str, id: &str) -> Result<Option<String>> {
        validate_ref_part(kind)?;
        validate_ref_part(id)?;
        let path = self.ref_path(kind, id);
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)?;
        let hex = parse_oid(text.trim())?;
        Ok(Some(hex.to_hex().to_string()))
    }

    /// 列出某类引用（`refs/rw/<kind>/*`），返回按 id 排序的 `(id, commit)`。
    pub fn list_refs(&self, kind: &str) -> Result<Vec<(String, String)>> {
        validate_ref_part(kind)?;
        let dir = self.git_dir.join("refs").join("rw").join(kind);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut refs = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let text = std::fs::read_to_string(entry.path())?;
            let commit = parse_oid(text.trim())?.to_hex().to_string();
            refs.push((id, commit));
        }
        refs.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(refs)
    }

    /// 读取 `commit` 对应快照中的文件字节；文件不存在返回 `None`。
    pub fn read_file(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>> {
        validate_rel_path(path)?;
        let (_, tree_id) = commit_tree(&self.repo, commit)?;
        let Some((kind, oid)) = lookup_entry(&self.repo, tree_id, path)? else {
            return Ok(None);
        };
        match kind {
            EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                Ok(Some(self.repo.find_blob(oid)?.data.clone()))
            }
            EntryKind::Tree | EntryKind::Commit => Ok(None),
        }
    }

    /// 列出 `commit` 对应快照中的全部文件，返回 `(path, executable, blob id, size)`，按路径排序。
    ///
    /// 文件大小通过对象头读取，无需解压/加载完整 blob 内容（PF-3）。
    pub fn list_files(&self, commit: &str) -> Result<Vec<(String, bool, String, u64)>> {
        let (_, tree_id) = commit_tree(&self.repo, commit)?;
        let mut out = Vec::new();
        for file in walk_tree(&self.repo, tree_id)? {
            if file.kind == EntryKind::Commit {
                continue;
            }
            let size = match self.repo.try_find_header(file.oid)? {
                Some(header) => header.size(),
                None => {
                    let data = self.repo.find_blob(file.oid)?.data.clone();
                    u64::try_from(data.len()).unwrap_or(u64::MAX)
                }
            };
            out.push((
                file.path,
                is_executable(file.kind),
                file.oid.to_hex().to_string(),
                size,
            ));
        }
        Ok(out)
    }

    /// 比较两个提交的 tree，返回按路径排序的变化列表（`a -> b`）。
    pub fn changed_paths(&self, a: &str, b: &str) -> Result<Vec<PathChange>> {
        let left = self.tree_entries(a)?;
        let right = self.tree_entries(b)?;
        let mut paths: BTreeMap<String, ()> = BTreeMap::new();
        for path in left.keys().chain(right.keys()) {
            paths.insert(path.clone(), ());
        }
        let mut changes = Vec::new();
        for path in paths.into_keys() {
            match (left.get(&path), right.get(&path)) {
                (None, Some(_)) => changes.push(PathChange {
                    path,
                    kind: ChangeKind::Added,
                }),
                (Some(_), None) => changes.push(PathChange {
                    path,
                    kind: ChangeKind::Deleted,
                }),
                (Some((left_kind, left_oid)), Some((right_kind, right_oid))) => {
                    let changed = left_oid != right_oid
                        || is_executable(*left_kind) != is_executable(*right_kind)
                        || left_kind != right_kind;
                    if changed {
                        changes.push(PathChange {
                            path,
                            kind: ChangeKind::Modified,
                        });
                    }
                }
                (None, None) => {}
            }
        }
        Ok(changes)
    }

    /// 比较两个提交的 tree 并识别精确内容重命名（blob ID 相同的删除 + 新增配对），
    /// 返回按 `(path, old_path)` 排序的变化列表（`a -> b`）。
    ///
    /// 重命名报告为单条 [`SnapshotChangeKind::Renamed`]（`path` 为新路径，`old_path` 为旧路径），
    /// 不再重复报告 Deleted + Added；无法配对的新增/删除保持原有语义（MX-01）。
    pub fn changed_paths_with_renames(&self, a: &str, b: &str) -> Result<Vec<SnapshotPathChange>> {
        let left = self.tree_entries(a)?;
        let right = self.tree_entries(b)?;
        let mut changes = Vec::new();
        let mut deleted: BTreeMap<gix::ObjectId, Vec<String>> = BTreeMap::new();
        let mut added: BTreeMap<gix::ObjectId, Vec<String>> = BTreeMap::new();
        let mut all_paths: BTreeSet<String> = BTreeSet::new();
        all_paths.extend(left.keys().cloned());
        all_paths.extend(right.keys().cloned());
        for path in all_paths {
            match (left.get(&path), right.get(&path)) {
                (None, Some((_, right_oid))) => {
                    added.entry(*right_oid).or_default().push(path);
                }
                (Some((_, left_oid)), None) => {
                    deleted.entry(*left_oid).or_default().push(path);
                }
                (Some((left_kind, left_oid)), Some((right_kind, right_oid))) => {
                    let changed = left_oid != right_oid
                        || is_executable(*left_kind) != is_executable(*right_kind)
                        || left_kind != right_kind;
                    if changed {
                        changes.push(SnapshotPathChange {
                            path,
                            old_path: None,
                            kind: SnapshotChangeKind::Modified,
                        });
                    }
                }
                (None, None) => {}
            }
        }
        let mut paired_old: BTreeSet<String> = BTreeSet::new();
        let mut paired_new: BTreeSet<String> = BTreeSet::new();
        for (oid, old_paths) in &deleted {
            let Some(new_paths) = added.get(oid) else {
                continue;
            };
            for (old_path, new_path) in old_paths.iter().zip(new_paths.iter()) {
                paired_old.insert(old_path.clone());
                paired_new.insert(new_path.clone());
                changes.push(SnapshotPathChange {
                    path: new_path.clone(),
                    old_path: Some(old_path.clone()),
                    kind: SnapshotChangeKind::Renamed,
                });
            }
        }
        for old_paths in deleted.values() {
            for old_path in old_paths {
                if !paired_old.contains(old_path) {
                    changes.push(SnapshotPathChange {
                        path: old_path.clone(),
                        old_path: None,
                        kind: SnapshotChangeKind::Deleted,
                    });
                }
            }
        }
        for new_paths in added.values() {
            for new_path in new_paths {
                if !paired_new.contains(new_path) {
                    changes.push(SnapshotPathChange {
                        path: new_path.clone(),
                        old_path: None,
                        kind: SnapshotChangeKind::Added,
                    });
                }
            }
        }
        changes.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then_with(|| a.old_path.cmp(&b.old_path))
        });
        Ok(changes)
    }

    /// 读取提交的 tree 条目映射（内部辅助）。
    fn tree_entries(&self, commit: &str) -> Result<BTreeMap<String, (EntryKind, gix::ObjectId)>> {
        let (_, tree_id) = commit_tree(&self.repo, commit)?;
        let mut map = BTreeMap::new();
        for entry in walk_tree(&self.repo, tree_id)? {
            map.insert(entry.path, (entry.kind, entry.oid));
        }
        Ok(map)
    }

    /// 引用文件路径。
    fn ref_path(&self, kind: &str, id: &str) -> PathBuf {
        self.git_dir.join("refs").join("rw").join(kind).join(id)
    }
}

/// 判断 alternates 文件是否为空（空白行视为空）。
fn alternates_file_empty(path: &Path) -> Result<bool> {
    let content = std::fs::read_to_string(path)?;
    Ok(content.trim().is_empty())
}

/// 校验引用路径段，防止路径穿越。
fn validate_ref_part(part: &str) -> Result<()> {
    let valid = !part.is_empty()
        && part.len() <= 128
        && part != "."
        && part != ".."
        && !part.starts_with('.')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(PersistenceError::InvalidRef(part.to_owned()))
    }
}
