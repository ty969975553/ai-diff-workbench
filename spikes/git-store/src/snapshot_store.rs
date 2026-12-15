//! Private snapshot store probe: a bare repository in an "app data" directory whose
//! `objects/info/alternates` points at the user repo, plus BaseSnapshot / Version commits,
//! materialization into a plain directory, and change detection after external edits.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gix::objs::Kind;
use gix::objs::tree::EntryKind;

use crate::git_probe::{self, status_report, walk_tree, Result, StatusReport};

// ---------------------------------------------------------------------------
// Directory fingerprinting (to prove the user .git is untouched)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMeta {
    pub size: u64,
    pub sha1: String,
    /// Modified time in nanoseconds since the Unix epoch (detects rewrites with identical content).
    pub mtime_ns: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirSnapshot {
    pub files: BTreeMap<String, FileMeta>,
    pub digest: String,
}

impl DirSnapshot {
    pub fn changed_paths(&self, other: &DirSnapshot) -> Vec<String> {
        let mut out = Vec::new();
        for (p, m) in &self.files {
            match other.files.get(p) {
                None => out.push(format!("removed: {p}")),
                Some(o) if o != m => out.push(format!("modified: {p}")),
                _ => {}
            }
        }
        for p in other.files.keys() {
            if !self.files.contains_key(p) {
                out.push(format!("added: {p}"));
            }
        }
        out
    }
}

fn sha1_bytes(data: &[u8]) -> String {
    let mut h = gix::hash::hasher(gix::hash::Kind::Sha1);
    h.update(data);
    match h.try_finalize() {
        Ok(oid) => oid.to_hex().to_string(),
        Err(_) => "hash-error".into(),
    }
}

/// Snapshot every file below `root` (path relative with `/`, size, SHA-1) plus a combined digest.
pub fn snapshot_dir(root: &Path) -> Result<DirSnapshot> {
    let mut files = BTreeMap::new();
    if root.exists() {
        collect_files(root, "", &mut files)?;
    }
    let mut h = gix::hash::hasher(gix::hash::Kind::Sha1);
    for (path, meta) in &files {
        h.update(path.as_bytes());
        h.update(&[0]);
        h.update(meta.sha1.as_bytes());
        h.update(&[0]);
        h.update(meta.mtime_ns.to_string().as_bytes());
        h.update(&[0]);
    }
    let digest = match h.try_finalize() {
        Ok(oid) => oid.to_hex().to_string(),
        Err(_) => "hash-error".into(),
    };
    Ok(DirSnapshot { files, digest })
}

fn collect_files(base: &Path, prefix: &str, out: &mut BTreeMap<String, FileMeta>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(if prefix.is_empty() { base.to_owned() } else { base.join(prefix) })?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let meta = std::fs::symlink_metadata(e.path())?;
        if meta.is_dir() {
            collect_files(base, &rel, out)?;
        } else if meta.is_file() {
            let bytes = std::fs::read(e.path())?;
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.insert(
                rel,
                FileMeta { size: bytes.len() as u64, sha1: sha1_bytes(&bytes), mtime_ns },
            );
        } else {
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.insert(
                rel,
                FileMeta {
                    size: bytes.len() as u64,
                    sha1: format!("special:{}", sha1_bytes(&bytes)),
                    mtime_ns,
                },
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Low-level private object writing
// ---------------------------------------------------------------------------

/// Write an object directly into the PRIMARY (private) loose object store, even if the same
/// oid happens to exist in an alternate. gix's `repo.write_object()` skips the write when
/// `exists_without_refresh()` is true, which includes objects visible through alternates.
pub fn write_object_private(repo: &gix::Repository, kind: Kind, data: &[u8]) -> Result<gix::ObjectId> {
    use gix::objs::Write as _;
    Ok(repo.objects.write_buf(kind, data)?)
}

pub fn write_blob_private(repo: &gix::Repository, data: &[u8]) -> Result<gix::ObjectId> {
    write_object_private(repo, Kind::Blob, data)
}

pub fn write_commit_private(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    parents: &[gix::ObjectId],
    message: &str,
    timestamp_secs: i64,
) -> Result<gix::ObjectId> {
    use gix::objs::WriteTo as _;
    let sig = gix::actor::Signature {
        name: "AI Review Workbench".into(),
        email: "workbench@local".into(),
        time: gix::date::Time { seconds: timestamp_secs, offset: 0 },
    };
    let commit = gix::objs::Commit {
        tree,
        parents: parents.iter().copied().collect(),
        author: sig.clone(),
        committer: sig,
        encoding: None,
        message: message.into(),
        extra_headers: Vec::new(),
    };
    let mut buf = Vec::new();
    commit.write_to(&mut buf)?;
    write_object_private(repo, Kind::Commit, &buf)
}

fn mode_str(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Tree => "40000",
        EntryKind::Blob => "100644",
        EntryKind::BlobExecutable => "100755",
        EntryKind::Link => "120000",
        EntryKind::Commit => "160000",
    }
}

enum TreeNode {
    Leaf(EntryKind, gix::ObjectId),
    Dir(BTreeMap<String, TreeNode>),
}

/// Build git tree objects from `path -> (kind, oid)` and write them into the private store.
/// Paths use `/` separators. All tree objects are written with `write_object_private`.
pub fn write_tree(repo: &gix::Repository, entries: &BTreeMap<String, (EntryKind, gix::ObjectId)>) -> Result<gix::ObjectId> {
    let mut root = BTreeMap::new();
    for (path, (kind, oid)) in entries {
        let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
        if comps.is_empty() {
            return Err(format!("empty path in tree entries").into());
        }
        insert_node(&mut root, &comps, *kind, *oid)?;
    }
    write_tree_node(repo, &root)
}

fn insert_node(
    map: &mut BTreeMap<String, TreeNode>,
    comps: &[&str],
    kind: EntryKind,
    oid: gix::ObjectId,
) -> Result<()> {
    if comps.len() == 1 {
        map.insert(comps[0].to_string(), TreeNode::Leaf(kind, oid));
        return Ok(());
    }
    let entry = map
        .entry(comps[0].to_string())
        .or_insert_with(|| TreeNode::Dir(BTreeMap::new()));
    match entry {
        TreeNode::Dir(child) => insert_node(child, &comps[1..], kind, oid),
        TreeNode::Leaf(_, _) => Err(format!("path conflict at {}", comps[0]).into()),
    }
}

fn write_tree_node(repo: &gix::Repository, map: &BTreeMap<String, TreeNode>) -> Result<gix::ObjectId> {
    let mut items: Vec<(String, bool, EntryKind, gix::ObjectId)> = Vec::with_capacity(map.len());
    for (name, node) in map {
        match node {
            TreeNode::Leaf(kind, oid) => items.push((name.clone(), false, *kind, *oid)),
            TreeNode::Dir(child) => {
                let oid = write_tree_node(repo, child)?;
                items.push((name.clone(), true, EntryKind::Tree, oid));
            }
        }
    }
    items.sort_by(|a, b| gix::objs::tree::name_order(a.0.as_bytes(), a.1, b.0.as_bytes(), b.1));
    let mut data = Vec::new();
    for (name, _is_tree, kind, oid) in items {
        data.extend_from_slice(mode_str(kind).as_bytes());
        data.push(b' ');
        data.extend_from_slice(name.as_bytes());
        data.push(0);
        data.extend_from_slice(oid.as_bytes());
    }
    write_object_private(repo, Kind::Tree, &data)
}

// ---------------------------------------------------------------------------
// SnapshotStore
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BaseSnapshot {
    pub head_commit: Option<gix::ObjectId>,
    pub head_tree: gix::ObjectId,
    pub index_tree: gix::ObjectId,
    pub worktree_tree: gix::ObjectId,
    pub untracked_tree: gix::ObjectId,
    pub base_tree: gix::ObjectId,
    pub base_commit: gix::ObjectId,
    pub manifest_blob: gix::ObjectId,
    pub status: StatusReport,
}

#[derive(Debug, Clone, Default)]
pub struct MaterializeReport {
    pub files_written: Vec<String>,
    pub dirs_created: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CommitDirOutcome {
    pub commit: gix::ObjectId,
    pub tree: gix::ObjectId,
    pub changed: Vec<String>,
    pub added: Vec<String>,
    pub deleted: Vec<String>,
}

pub struct SnapshotStore {
    /// Directory containing `snapshot.git` (the "app data" dir for this store).
    pub root: PathBuf,
    pub repo: gix::Repository,
}

impl SnapshotStore {
    /// Create a private bare repository under `root/snapshot.git` and point its alternates at the
    /// user repository's object database. The user repository is only read.
    pub fn create(root: &Path, user_repo: &gix::Repository) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let git_dir = root.join("snapshot.git");
        if !git_dir.exists() {
            gix::init_bare(&git_dir)?;
        }
        let user_objects = std::fs::canonicalize(user_repo.common_dir().join("objects"))?;
        let alternates_path = git_dir.join("objects").join("info").join("alternates");
        std::fs::create_dir_all(alternates_path.parent().expect("parent exists"))?;
        // Forward slashes: accepted by both git and gix on Windows.
        let line = format!("{}\n", user_objects.to_string_lossy().replace('\\', "/"));
        std::fs::write(&alternates_path, line)?;
        // Re-open so the ODB snapshot picks up the alternates file.
        let repo = gix::open(std::fs::canonicalize(&git_dir)?)?;
        Ok(Self { root: root.to_owned(), repo })
    }

    /// Re-open an existing private store (without touching alternates).
    pub fn open(root: &Path) -> Result<Self> {
        let git_dir = std::fs::canonicalize(root.join("snapshot.git"))?;
        let repo = gix::open(git_dir)?;
        Ok(Self { root: root.to_owned(), repo })
    }

    pub fn git_dir(&self) -> PathBuf {
        self.root.join("snapshot.git")
    }

    pub fn alternates_path(&self) -> PathBuf {
        self.git_dir().join("objects").join("info").join("alternates")
    }

    /// Remove the alternates file: the store must now only see its own objects.
    pub fn remove_alternates(&self) -> Result<()> {
        let p = self.alternates_path();
        if p.exists() {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }

    /// True if the object exists as a loose object in the private store's OWN objects dir.
    pub fn owns_loose_object(&self, oid: gix::ObjectId) -> bool {
        let hex = oid.to_hex().to_string();
        self.git_dir()
            .join("objects")
            .join(&hex[..2])
            .join(&hex[2..])
            .is_file()
    }

    pub fn count_loose_objects(&self) -> Result<usize> {
        let objects = self.git_dir().join("objects");
        let mut count = 0;
        for dir in std::fs::read_dir(&objects)? {
            let dir = dir?;
            let name = dir.file_name();
            let name = name.to_string_lossy();
            if name.len() == 2 && name.chars().all(|c| c.is_ascii_hexdigit()) {
                count += std::fs::read_dir(dir.path())?.count();
            }
        }
        Ok(count)
    }

    /// Capture HEAD tree + index state + worktree content + untracked files into private objects.
    pub fn snapshot_base(&self, user_repo: &gix::Repository) -> Result<BaseSnapshot> {
        let head = user_repo.head()?;
        let head_commit = if head.is_unborn() {
            None
        } else {
            Some(user_repo.head_commit()?.id().detach())
        };
        let head_tree = user_repo.head_tree_id_or_empty()?.detach();
        let status = status_report(user_repo)?;
        let workdir = user_repo
            .workdir()
            .ok_or("snapshot_base requires a repository with a worktree")?
            .to_owned();

        let index_file = user_repo.index_or_empty()?;
        let index_state: &gix::index::State = &index_file;
        let mut index_entries: Vec<(String, u32, gix::ObjectId, u8, bool, bool, bool)> = Vec::new();
        for e in index_file.entries() {
            let flags = e.flags;
            index_entries.push((
                String::from_utf8_lossy(e.path(index_state)).into_owned(),
                e.mode.bits(),
                e.id,
                e.stage_raw() as u8,
                flags.contains(gix::index::entry::Flags::INTENT_TO_ADD),
                flags.contains(gix::index::entry::Flags::SKIP_WORKTREE),
                flags.contains(gix::index::entry::Flags::ASSUME_VALID),
            ));
        }

        // Build the index tree from stage-0 entries (references the user's existing objects).
        let mut index_tree_entries: BTreeMap<String, (EntryKind, gix::ObjectId)> = BTreeMap::new();
        for (path, mode, oid, stage, intent, _skip, _assume) in &index_entries {
            if *stage != 0 || *intent {
                continue;
            }
            let kind = match *mode {
                0o100755 => EntryKind::BlobExecutable,
                0o120000 => EntryKind::Link,
                0o160000 => EntryKind::Commit,
                _ => EntryKind::Blob,
            };
            index_tree_entries.insert(path.clone(), (kind, *oid));
        }
        let index_tree = write_tree(&self.repo, &index_tree_entries)?;

        // One filter pipeline based on the user repo's config + attributes.
        let (mut pipeline, pipeline_index) = user_repo.filter_pipeline(None)?;
        let pipeline_index_state: &gix::index::State = &pipeline_index;
        let mut clean = |rela: &str, raw: &[u8]| -> Result<Vec<u8>> {
            let mut outcome = pipeline.convert_to_git(
                std::io::Cursor::new(raw),
                Path::new(rela),
                pipeline_index_state,
            )?;
            let mut out = Vec::new();
            outcome.read_to_end(&mut out)?;
            Ok(out)
        };

        let mut worktree_tree_entries: BTreeMap<String, (EntryKind, gix::ObjectId)> = BTreeMap::new();
        for (path, mode, _oid, stage, _intent, skip, _assume) in &index_entries {
            if *stage != 0 || *skip {
                continue;
            }
            let kind = match *mode {
                0o100755 => EntryKind::BlobExecutable,
                0o120000 => EntryKind::Link,
                0o160000 => continue, // gitlink: recorded in manifest only
                _ => EntryKind::Blob,
            };
            let abs = workdir.join(path);
            let md = match std::fs::symlink_metadata(&abs) {
                Ok(md) => md,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            };
            if md.is_dir() {
                continue;
            }
            let raw = std::fs::read(&abs)?;
            let git_form = if kind == EntryKind::Link {
                raw
            } else {
                clean(path, &raw)?
            };
            let oid = write_blob_private(&self.repo, &git_form)?;
            worktree_tree_entries.insert(path.clone(), (kind, oid));
        }
        let worktree_tree = write_tree(&self.repo, &worktree_tree_entries)?;

        let mut untracked_tree_entries: BTreeMap<String, (EntryKind, gix::ObjectId)> = BTreeMap::new();
        for path in &status.untracked {
            let abs = workdir.join(path);
            let md = match std::fs::symlink_metadata(&abs) {
                Ok(md) => md,
                Err(_) => continue,
            };
            if !md.is_file() {
                continue;
            }
            let raw = std::fs::read(&abs)?;
            let git_form = clean(path, &raw)?;
            let oid = write_blob_private(&self.repo, &git_form)?;
            untracked_tree_entries.insert(path.clone(), (EntryKind::Blob, oid));
        }
        let untracked_tree = write_tree(&self.repo, &untracked_tree_entries)?;

        let mut base_tree_entries = worktree_tree_entries.clone();
        for (p, v) in &untracked_tree_entries {
            base_tree_entries.insert(p.clone(), *v);
        }
        let base_tree = write_tree(&self.repo, &base_tree_entries)?;

        let manifest = build_manifest_text(
            head_commit,
            head_tree,
            index_tree,
            worktree_tree,
            untracked_tree,
            base_tree,
            &index_entries,
            &status,
        );
        let manifest_blob = write_blob_private(&self.repo, manifest.as_bytes())?;

        let ts = now_unix();
        let parents: Vec<gix::ObjectId> = head_commit.into_iter().collect();
        let base_commit = write_commit_private(
            &self.repo,
            base_tree,
            &parents,
            "BaseSnapshot: working tree + untracked files (workbench-internal)",
            ts,
        )?;

        Ok(BaseSnapshot {
            head_commit,
            head_tree,
            index_tree,
            worktree_tree,
            untracked_tree,
            base_tree,
            base_commit,
            manifest_blob,
            status,
        })
    }

    /// Write a new commit on top of `parent_commit` for the given tree.
    pub fn create_version_commit(
        &self,
        parent_commit: gix::ObjectId,
        tree: gix::ObjectId,
        message: &str,
    ) -> Result<gix::ObjectId> {
        write_commit_private(&self.repo, tree, &[parent_commit], message, now_unix())
    }

    /// Materialize a tree into a plain directory (no `.git` inside) so an external AI agent can edit it.
    pub fn materialize(&self, tree: gix::ObjectId, dest: &Path) -> Result<MaterializeReport> {
        std::fs::create_dir_all(dest)?;
        let mut report = MaterializeReport::default();
        for entry in walk_tree(&self.repo, tree)? {
            let target = dest.join(&entry.path);
            match entry.kind {
                crate::git_probe::TreeEntryKind::Blob
                | crate::git_probe::TreeEntryKind::BlobExecutable
                | crate::git_probe::TreeEntryKind::Link => {
                    if let Some(parent) = target.parent() {
                        if !parent.exists() {
                            std::fs::create_dir_all(parent)?;
                            report.dirs_created.push(parent.to_string_lossy().into_owned());
                        }
                    }
                    let data = gix::Repository::find_blob(&self.repo, entry.oid)?.data.clone();
                    // Link entries are written as regular files containing the target bytes,
                    // matching git's own fallback on Windows without symlink privileges.
                    std::fs::write(&target, &data)?;
                    report.files_written.push(entry.path);
                }
                crate::git_probe::TreeEntryKind::Commit => {
                    std::fs::create_dir_all(&target)?;
                }
            }
        }
        report.files_written.sort();
        Ok(report)
    }

    /// Scan `dir`, compare against the tree of `parent_commit`, write blobs/tree/commit for changes.
    /// `clean` converts worktree bytes into git form (e.g. CRLF -> LF); pass `|_, b| Ok(b.to_vec())`
    /// for raw content.
    pub fn commit_dir_changes<F>(
        &self,
        parent_commit: gix::ObjectId,
        dir: &Path,
        message: &str,
        mut clean: F,
    ) -> Result<CommitDirOutcome>
    where
        F: FnMut(&str, &[u8]) -> Result<Vec<u8>>,
    {
        let parent_tree = self.repo.find_commit(parent_commit)?.tree_id()?.detach();
        let old_entries: BTreeMap<String, (EntryKind, gix::ObjectId)> = walk_tree(&self.repo, parent_tree)?
            .into_iter()
            .map(|e| {
                let kind = match e.kind {
                    crate::git_probe::TreeEntryKind::Blob => EntryKind::Blob,
                    crate::git_probe::TreeEntryKind::BlobExecutable => EntryKind::BlobExecutable,
                    crate::git_probe::TreeEntryKind::Link => EntryKind::Link,
                    crate::git_probe::TreeEntryKind::Commit => EntryKind::Commit,
                };
                (e.path, (kind, e.oid))
            })
            .collect();

        let files = scan_files(dir)?;
        let mut new_entries = old_entries.clone();
        let mut changed = Vec::new();
        let mut added = Vec::new();
        for (path, raw) in &files {
            let git_form = clean(path, raw)?;
            let oid = gix::objs::compute_hash(self.repo.object_hash(), Kind::Blob, &git_form)?;
            match old_entries.get(path) {
                Some((old_kind, old_oid)) => {
                    if *old_oid != oid {
                        // Preserve symlink/executable kinds when their byte content changes.
                        let kind = match old_kind {
                            EntryKind::BlobExecutable => EntryKind::BlobExecutable,
                            EntryKind::Link => EntryKind::Link,
                            _ => EntryKind::Blob,
                        };
                        write_blob_private(&self.repo, &git_form)?;
                        new_entries.insert(path.clone(), (kind, oid));
                        changed.push(path.clone());
                    }
                }
                None => {
                    write_blob_private(&self.repo, &git_form)?;
                    new_entries.insert(path.clone(), (EntryKind::Blob, oid));
                    added.push(path.clone());
                }
            }
        }
        let mut deleted = Vec::new();
        for (path, (kind, _)) in &old_entries {
            // Preserve gitlink (submodule) entries: materialization creates an empty placeholder dir.
            if !files.contains_key(path) && *kind != EntryKind::Commit {
                new_entries.remove(path);
                deleted.push(path.clone());
            }
        }
        changed.sort();
        added.sort();
        deleted.sort();

        let tree = write_tree(&self.repo, &new_entries)?;
        let commit = write_commit_private(&self.repo, tree, &[parent_commit], message, now_unix())?;
        Ok(CommitDirOutcome { commit, tree, changed, added, deleted })
    }

    /// Copy all objects reachable from `roots` (commits, trees, blobs) into the private store's own
    /// object database, so that the store no longer depends on the alternate. Returns objects copied.
    pub fn copy_reachable_objects(&self, roots: &[gix::ObjectId]) -> Result<usize> {
        let mut visited = BTreeSet::new();
        for root in roots {
            self.copy_object_recursive(*root, &mut visited)?;
        }
        Ok(visited.len())
    }

    fn copy_object_recursive(&self, oid: gix::ObjectId, visited: &mut BTreeSet<gix::ObjectId>) -> Result<()> {
        if !visited.insert(oid) {
            return Ok(());
        }
        let obj = self.repo.find_object(oid)?;
        let kind = obj.kind;
        let data = obj.data.clone();
        write_object_private(&self.repo, kind, &data)?;
        match kind {
            Kind::Tree => {
                let tree = self.repo.find_tree(oid)?;
                for entry in tree.iter() {
                    let entry = entry?;
                    match entry.kind() {
                        EntryKind::Tree | EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                            self.copy_object_recursive(entry.oid().to_owned(), visited)?;
                        }
                        EntryKind::Commit => {
                            // gitlink to a submodule commit: not expected in the superproject ODB.
                        }
                    }
                }
            }
            Kind::Commit => {
                let commit = self.repo.find_commit(oid)?;
                self.copy_object_recursive(commit.tree_id()?.detach(), visited)?;
                for parent in commit.parent_ids() {
                    self.copy_object_recursive(parent.detach(), visited)?;
                }
            }
            Kind::Blob | Kind::Tag => {}
        }
        Ok(())
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn scan_files(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    fn rec(base: &Path, rel_prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
        let dir = if rel_prefix.is_empty() { base.to_owned() } else { base.join(rel_prefix) };
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            let rel = if rel_prefix.is_empty() { name } else { format!("{rel_prefix}/{name}") };
            let md = std::fs::symlink_metadata(e.path())?;
            if md.is_dir() {
                rec(base, &rel, out)?;
            } else if md.is_file() {
                out.insert(rel, std::fs::read(e.path())?);
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    rec(root, "", &mut out)?;
    Ok(out)
}

fn build_manifest_text(
    head_commit: Option<gix::ObjectId>,
    head_tree: gix::ObjectId,
    index_tree: gix::ObjectId,
    worktree_tree: gix::ObjectId,
    untracked_tree: gix::ObjectId,
    base_tree: gix::ObjectId,
    index_entries: &[(String, u32, gix::ObjectId, u8, bool, bool, bool)],
    status: &StatusReport,
) -> String {
    let mut s = String::new();
    s.push_str("{\n");
    s.push_str(&format!(
        "  \"head_commit\": \"{}\",\n",
        head_commit.map(|o| o.to_string()).unwrap_or_default()
    ));
    s.push_str(&format!("  \"head_tree\": \"{}\",\n", head_tree));
    s.push_str(&format!("  \"index_tree\": \"{}\",\n", index_tree));
    s.push_str(&format!("  \"worktree_tree\": \"{}\",\n", worktree_tree));
    s.push_str(&format!("  \"untracked_tree\": \"{}\",\n", untracked_tree));
    s.push_str(&format!("  \"base_tree\": \"{}\",\n", base_tree));
    s.push_str("  \"index_entries\": [\n");
    for (path, mode, oid, stage, intent, skip, assume) in index_entries {
        s.push_str(&format!(
            "    {{\"path\": {:?}, \"mode\": {:o}, \"oid\": \"{}\", \"stage\": {}, \"intent_to_add\": {}, \"skip_worktree\": {}, \"assume_unchanged\": {}}},\n",
            path, mode, oid, stage, intent, skip, assume
        ));
    }
    s.push_str("  ],\n");
    s.push_str(&format!("  \"status\": {:?},\n", status.canonical()));
    s.push_str("}\n");
    s
}

/// Read a blob from a store, returning bytes. Useful in tests to prove pruned alternates fail.
pub fn read_blob_from_store(store: &SnapshotStore, oid: gix::ObjectId) -> Result<Vec<u8>> {
    Ok(store.repo.find_blob(oid)?.data.clone())
}

/// Helper used in tests: hash a worktree file through gix (with the user repo's filter config).
pub fn clean_with_user_repo(user_repo: &gix::Repository, rela: &str, raw: &[u8]) -> Result<Vec<u8>> {
    git_probe::worktree_to_git(user_repo, raw, rela)
}
