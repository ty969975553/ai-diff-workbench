//! Read-only probes of gix 0.91: discovery/HEAD, tree walk, index, status, filters/hash-object.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use gix::bstr::BStr;
use gix::objs::Kind;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

// ---------------------------------------------------------------------------
// 2a. open / discover / HEAD (attached, detached, unborn)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadState {
    Unborn { branch: String },
    Attached { branch: String, commit: String, tree: String },
    Detached { commit: String, tree: String },
}

pub fn open_repo(worktree_or_git_dir: &Path) -> Result<gix::Repository> {
    let path = std::fs::canonicalize(worktree_or_git_dir)?;
    Ok(gix::open(path)?)
}

pub fn discover_repo(from_subdir: &Path) -> Result<gix::Repository> {
    let path = std::fs::canonicalize(from_subdir)?;
    Ok(gix::discover(path)?)
}

pub fn head_state(repo: &gix::Repository) -> Result<HeadState> {
    let head = repo.head()?;
    if head.is_unborn() {
        let branch = head
            .referent_name()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "HEAD".into());
        return Ok(HeadState::Unborn { branch });
    }
    let commit = repo.head_commit()?;
    let commit_id = commit.id().detach().to_string();
    let tree_id = commit.tree_id()?.detach().to_string();
    if head.is_detached() {
        Ok(HeadState::Detached { commit: commit_id, tree: tree_id })
    } else {
        let branch = head
            .referent_name()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "HEAD".into());
        Ok(HeadState::Attached { branch, commit: commit_id, tree: tree_id })
    }
}

// ---------------------------------------------------------------------------
// 2b. recursive tree walk + blob reading
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeEntryKind {
    Blob,
    BlobExecutable,
    Link,
    Commit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntryInfo {
    /// Repo-relative path with `/` separators.
    pub path: String,
    /// Numeric mode exposed by git (0o100644, 0o100755, 0o120000, 0o160000).
    pub mode: u32,
    pub kind: TreeEntryKind,
    pub oid: gix::ObjectId,
}

pub fn walk_tree(repo: &gix::Repository, tree_id: gix::ObjectId) -> Result<Vec<TreeEntryInfo>> {
    let mut out = Vec::new();
    walk_tree_inner(repo, tree_id, "", &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn walk_tree_inner(
    repo: &gix::Repository,
    tree_id: gix::ObjectId,
    prefix: &str,
    out: &mut Vec<TreeEntryInfo>,
) -> Result<()> {
    let tree = repo.find_tree(tree_id)?;
    for entry in tree.iter() {
        let entry = entry?;
        let name = s(entry.filename());
        let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let kind = entry.kind();
        use gix::objs::tree::EntryKind as E;
        let mapped = match kind {
            E::Tree => {
                walk_tree_inner(repo, entry.oid().to_owned(), &path, out)?;
                continue;
            }
            E::Blob => TreeEntryKind::Blob,
            E::BlobExecutable => TreeEntryKind::BlobExecutable,
            E::Link => TreeEntryKind::Link,
            E::Commit => TreeEntryKind::Commit,
        };
        out.push(TreeEntryInfo {
            path,
            mode: u32::from(entry.mode().value()),
            kind: mapped,
            oid: entry.oid().to_owned(),
        });
    }
    Ok(())
}

pub fn read_blob(repo: &gix::Repository, oid: gix::ObjectId) -> Result<Vec<u8>> {
    Ok(repo.find_blob(oid)?.data.clone())
}

// ---------------------------------------------------------------------------
// 2c. index: stages + flags
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntryInfo {
    pub path: String,
    pub mode: u32,
    pub oid: String,
    pub stage: u8,
    pub intent_to_add: bool,
    pub skip_worktree: bool,
    pub assume_unchanged: bool,
}

pub fn read_index(repo: &gix::Repository) -> Result<Vec<IndexEntryInfo>> {
    let index = repo.open_index()?;
    let flags = gix::index::entry::Flags::INTENT_TO_ADD
        | gix::index::entry::Flags::SKIP_WORKTREE
        | gix::index::entry::Flags::ASSUME_VALID;
    let mut out = Vec::with_capacity(index.entries().len());
    for e in index.entries() {
        let f = e.flags;
        out.push(IndexEntryInfo {
            path: s(e.path(&index)),
            mode: e.mode.bits(),
            oid: e.id.to_hex().to_string(),
            stage: e.stage_raw() as u8,
            intent_to_add: f.contains(gix::index::entry::Flags::INTENT_TO_ADD),
            skip_worktree: f.contains(gix::index::entry::Flags::SKIP_WORKTREE),
            assume_unchanged: f.contains(gix::index::entry::Flags::ASSUME_VALID),
        });
    }
    // touch flags so clippy/compiler keep the combined mask check honest
    let _ = flags;
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2d. status (HEAD<->index, index<->worktree, untracked) + canonical cross-check form
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum StagedStatus {
    Added,
    Modified,
    Deleted,
    Renamed { from: String },
    Copied { from: String },
    TypeChange,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StagedChange {
    pub path: String,
    pub status: StagedStatus,
    pub old_oid: Option<String>,
    pub new_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorktreeStatus {
    Modified,
    Deleted,
    TypeChange,
    Renamed { from: String },
    Copied { from: String },
    IntentToAdd,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorktreeChange {
    pub path: String,
    pub status: WorktreeStatus,
}

#[derive(Debug, Clone, Default)]
pub struct StatusReport {
    pub staged: Vec<StagedChange>,
    pub unstaged: Vec<WorktreeChange>,
    pub untracked: Vec<String>,
    pub ignored: Vec<String>,
    pub conflicts: Vec<String>,
}

impl StatusReport {
    /// Canonical, comparable representation of (staged, unstaged, untracked) used to cross-check git.
    pub fn canonical(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in &self.staged {
            let tag = match &c.status {
                StagedStatus::Added => "S:A".to_string(),
                StagedStatus::Modified => "S:M".to_string(),
                StagedStatus::Deleted => "S:D".to_string(),
                StagedStatus::TypeChange => "S:T".to_string(),
                StagedStatus::Renamed { from } => format!("S:R:{from}"),
                StagedStatus::Copied { from } => format!("S:C:{from}"),
            };
            out.push(format!("{tag}:{}", c.path));
        }
        for c in &self.unstaged {
            let tag = match &c.status {
                WorktreeStatus::Modified => "W:M".to_string(),
                WorktreeStatus::Deleted => "W:D".to_string(),
                WorktreeStatus::TypeChange => "W:T".to_string(),
                WorktreeStatus::Renamed { from } => format!("W:R:{from}"),
                WorktreeStatus::Copied { from } => format!("W:C:{from}"),
                WorktreeStatus::IntentToAdd => "W:I".to_string(),
                WorktreeStatus::Conflict => "W:U".to_string(),
            };
            out.push(format!("{tag}:{}", c.path));
        }
        for p in &self.untracked {
            out.push(format!("? :{p}"));
        }
        out.sort();
        out
    }
}

fn mode_kind_category(mode: gix::index::entry::Mode) -> u8 {
    use gix::index::entry::Mode;
    if mode == Mode::SYMLINK {
        1
    } else if mode == Mode::COMMIT {
        2
    } else if mode == Mode::DIR {
        3
    } else {
        0
    }
}

pub fn status_report(repo: &gix::Repository) -> Result<StatusReport> {
    use gix::status::{index_worktree::Item as IW, Item, UntrackedFiles};

    let mut report = StatusReport::default();
    let platform = repo
        .status(gix::progress::Discard)?
        .untracked_files(UntrackedFiles::Files);
    let iter = platform.into_iter(Vec::<gix::bstr::BString>::new())?;
    for item in iter {
        match item? {
            Item::TreeIndex(change) => {
                use gix::diff::index::ChangeRef as C;
                match change {
                    C::Addition { location, id, .. } => report.staged.push(StagedChange {
                        path: s(location.as_ref()),
                        status: StagedStatus::Added,
                        old_oid: None,
                        new_oid: Some(id.to_hex().to_string()),
                    }),
                    C::Deletion { location, id, .. } => report.staged.push(StagedChange {
                        path: s(location.as_ref()),
                        status: StagedStatus::Deleted,
                        old_oid: Some(id.to_hex().to_string()),
                        new_oid: None,
                    }),
                    C::Modification {
                        location,
                        previous_entry_mode,
                        previous_id,
                        entry_mode,
                        id,
                        ..
                    } => {
                        let kind_changed = mode_kind_category(previous_entry_mode)
                            != mode_kind_category(entry_mode);
                        report.staged.push(StagedChange {
                            path: s(location.as_ref()),
                            status: if kind_changed {
                                StagedStatus::TypeChange
                            } else {
                                StagedStatus::Modified
                            },
                            old_oid: Some(previous_id.to_hex().to_string()),
                            new_oid: Some(id.to_hex().to_string()),
                        });
                    }
                    C::Rewrite {
                        source_location,
                        location,
                        copy,
                        ..
                    } => {
                        let from = s(source_location.as_ref());
                        report.staged.push(StagedChange {
                            path: s(location.as_ref()),
                            status: if copy {
                                StagedStatus::Copied { from }
                            } else {
                                StagedStatus::Renamed { from }
                            },
                            old_oid: None,
                            new_oid: None,
                        });
                    }
                }
            }
            Item::IndexWorktree(iw) => match iw {
                IW::Modification { rela_path, status, .. } => {
                    use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
                    let path = s(rela_path.as_ref());
                    match status {
                        EntryStatus::Change(Change::Removed) => {
                            report.unstaged.push(WorktreeChange { path, status: WorktreeStatus::Deleted });
                        }
                        EntryStatus::Change(Change::Type { .. }) => {
                            report.unstaged.push(WorktreeChange { path, status: WorktreeStatus::TypeChange });
                        }
                        EntryStatus::Change(Change::Modification { .. })
                        | EntryStatus::Change(Change::SubmoduleModification(_)) => {
                            report.unstaged.push(WorktreeChange { path, status: WorktreeStatus::Modified });
                        }
                        EntryStatus::Conflict { .. } => {
                            report.conflicts.push(path.clone());
                            report.unstaged.push(WorktreeChange { path, status: WorktreeStatus::Conflict });
                        }
                        EntryStatus::IntentToAdd => {
                            report.unstaged.push(WorktreeChange { path, status: WorktreeStatus::IntentToAdd });
                        }
                        EntryStatus::NeedsUpdate(_) => {}
                    }
                }
                IW::DirectoryContents { entry, .. } => match entry.status {
                    gix::dir::entry::Status::Untracked => {
                        report.untracked.push(s(entry.rela_path.as_ref()));
                    }
                    gix::dir::entry::Status::Ignored(_) => {
                        report.ignored.push(s(entry.rela_path.as_ref()));
                    }
                    _ => {}
                },
                IW::Rewrite { source, dirwalk_entry, copy, .. } => {
                    let from = s(source.rela_path());
                    report.unstaged.push(WorktreeChange {
                        path: s(dirwalk_entry.rela_path.as_ref()),
                        status: if copy {
                            WorktreeStatus::Copied { from }
                        } else {
                            WorktreeStatus::Renamed { from }
                        },
                    });
                }
            },
        }
    }
    report.staged.sort();
    report.unstaged.sort();
    report.untracked.sort();
    report.ignored.sort();
    report.conflicts.sort();
    Ok(report)
}

/// Parse `git status --porcelain=v2 -z --untracked-files=all` output into the same canonical form.
/// `-z` avoids quoting/escaping issues with paths.
pub fn parse_porcelain_v2_z(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut parts = bytes.split(|b| *b == 0).peekable();
    while let Some(rec) = parts.next() {
        if rec.is_empty() {
            continue;
        }
        let rec = s(rec);
        if let Some(rest) = rec.strip_prefix("1 ") {
            // 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
            let mut it = rest.splitn(8, ' ');
            let xy = it.next().unwrap_or("");
            for _ in 0..6 {
                let _ = it.next();
            }
            let path = it.next().unwrap_or("").to_string();
            let mut chars = xy.chars();
            let x = chars.next().unwrap_or('.');
            let y = chars.next().unwrap_or('.');
            push_porcelain_status(&mut out, x, y, &path, None);
        } else if let Some(rest) = rec.strip_prefix("2 ") {
            // 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\0<origPath>
            let orig = parts.next().map(s).unwrap_or_default();
            let mut it = rest.splitn(9, ' ');
            let xy = it.next().unwrap_or("");
            for _ in 0..6 {
                let _ = it.next();
            }
            let _score = it.next();
            let path = it.next().unwrap_or("").to_string();
            let mut chars = xy.chars();
            let x = chars.next().unwrap_or('.');
            let y = chars.next().unwrap_or('.');
            push_porcelain_status(&mut out, x, y, &path, Some(&orig));
        } else if let Some(rest) = rec.strip_prefix("? ") {
            out.push(format!("? :{rest}"));
        } else if rec.starts_with("! ") {
            // ignored files are not part of the cross-check
        } else if let Some(rest) = rec.strip_prefix("u ") {
            // u <XY> <sub> ... <path>
            let mut it = rest.splitn(10, ' ');
            let xy = it.next().unwrap_or("");
            for _ in 0..8 {
                let _ = it.next();
            }
            let path = it.next().unwrap_or("").to_string();
            let _ = xy;
            out.push(format!("S:T:{path}")); // placeholder; conflicts handled separately
            out.push(format!("W:U:{path}"));
        }
    }
    out.sort();
    out
}

fn push_porcelain_status(out: &mut Vec<String>, x: char, y: char, path: &str, orig: Option<&str>) {
    match x {
        'A' => out.push(format!("S:A:{path}")),
        'M' => out.push(format!("S:M:{path}")),
        'D' => out.push(format!("S:D:{path}")),
        'T' => out.push(format!("S:T:{path}")),
        'R' => out.push(format!("S:R:{}:{path}", orig.unwrap_or(""))),
        'C' => out.push(format!("S:C:{}:{path}", orig.unwrap_or(""))),
        _ => {}
    }
    match y {
        'M' => out.push(format!("W:M:{path}")),
        'D' => out.push(format!("W:D:{path}")),
        'T' => out.push(format!("W:T:{path}")),
        'A' => out.push(format!("W:A:{path}")),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 2e. line ending / filter conversion and hash-object equality
// ---------------------------------------------------------------------------

/// Convert a blob's git-form bytes into the worktree representation (e.g. LF -> CRLF).
pub fn blob_to_worktree(repo: &gix::Repository, blob: &[u8], rela_path: &str) -> Result<Vec<u8>> {
    use gix::filter::plumbing::driver::apply::{Delay, MaybeDelayed};
    use gix::filter::plumbing::pipeline::convert::to_worktree::{Options, UnknownEncoding};

    let (mut pipeline, _index) = repo.filter_pipeline(None)?;
    let path = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(Path::new(rela_path))?);
    let outcome = pipeline.convert_to_worktree(
        blob,
        &path,
        Options {
            can_delay: Delay::Forbid,
            unknown_encoding: UnknownEncoding::Fail,
        },
    )?;
    match outcome {
        gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Unchanged(b)
        | gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Buffer(b) => Ok(b.to_vec()),
        gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(MaybeDelayed::Immediate(mut r)) => {
            let mut out = Vec::new();
            r.read_to_end(&mut out)?;
            Ok(out)
        }
        gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(MaybeDelayed::Delayed(_)) => {
            Err("process filter unexpectedly delayed despite Delay::Forbid".into())
        }
    }
}

/// Convert worktree bytes into git form using the repo's attribute stack and config
/// (`core.autocrlf`, `.gitattributes` `text`/`eol`, `ident`, drivers).
pub fn worktree_to_git(repo: &gix::Repository, worktree_bytes: &[u8], rela_path: &str) -> Result<Vec<u8>> {
    let (mut pipeline, index) = repo.filter_pipeline(None)?;
    let index_state: &gix::index::State = &index;
    let mut outcome = pipeline.convert_to_git(
        std::io::Cursor::new(worktree_bytes),
        Path::new(rela_path),
        index_state,
    )?;
    let mut out = Vec::new();
    outcome.read_to_end(&mut out)?;
    Ok(out)
}

/// Compute the git object id of a blob exactly like `git hash-object` (SHA-1 over "blob <len>\0<data>").
pub fn hash_blob(repo: &gix::Repository, git_form: &[u8]) -> Result<gix::ObjectId> {
    Ok(gix::objs::compute_hash(repo.object_hash(), Kind::Blob, git_form)?)
}

/// Full path: read worktree file, clean filters, hash.
pub fn hash_worktree_file(repo: &gix::Repository, rela_path: &str, file: &Path) -> Result<gix::ObjectId> {
    let raw = std::fs::read(file)?;
    let git_form = worktree_to_git(repo, &raw, rela_path)?;
    hash_blob(repo, &git_form)
}

/// Convenience: convert worktree file through clean filter and keep both byte forms.
pub struct CleanResult {
    pub git_bytes: Vec<u8>,
    pub oid: gix::ObjectId,
}

pub fn clean_file(repo: &gix::Repository, rela_path: &str, raw: &[u8]) -> Result<CleanResult> {
    let git_bytes = worktree_to_git(repo, raw, rela_path)?;
    let oid = hash_blob(repo, &git_bytes)?;
    Ok(CleanResult { git_bytes, oid })
}

/// Read a blob and classify path bytes as BStr for callers that need the raw name.
pub fn bstr_str(b: &BStr) -> String {
    s(b.as_ref())
}

/// Map helper for tests: tree entries keyed by path.
pub fn tree_map(repo: &gix::Repository, tree_id: gix::ObjectId) -> Result<BTreeMap<String, TreeEntryInfo>> {
    Ok(walk_tree(repo, tree_id)?.into_iter().map(|e| (e.path.clone(), e)).collect())
}
