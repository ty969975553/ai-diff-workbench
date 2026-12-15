//! Windows file-transaction strategy for Apply (spec section 11):
//! stage temp in same dir -> flush -> backup -> journal -> rename-replace -> undo/rollback.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, ApplyError>;

#[derive(Debug)]
pub enum ApplyError {
    InvalidPath(String),
    CaseCollision(String),
    Conflict(String),
    ReadOnlyTarget(String),
    Io { context: String, source: std::io::Error },
    RollbackFailed(String),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::InvalidPath(m) => write!(f, "invalid path: {m}"),
            ApplyError::CaseCollision(m) => write!(f, "case-insensitive collision: {m}"),
            ApplyError::Conflict(m) => write!(f, "target modified externally: {m}"),
            ApplyError::ReadOnlyTarget(m) => write!(f, "target is read-only: {m}"),
            ApplyError::Io { context, source } => write!(f, "io error during {context}: {source}"),
            ApplyError::RollbackFailed(m) => write!(f, "rollback failed: {m}"),
        }
    }
}

impl std::error::Error for ApplyError {}

impl From<std::io::Error> for ApplyError {
    fn from(source: std::io::Error) -> Self {
        ApplyError::Io { context: "filesystem".into(), source }
    }
}

fn io_ctx(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> ApplyError {
    let context = context.into();
    move |source| ApplyError::Io { context, source }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpAction {
    Write,
    Delete,
}

#[derive(Debug, Clone)]
pub struct FileOp {
    /// Workspace-relative path using `/` separators.
    pub path: String,
    pub action: OpAction,
    pub content: Vec<u8>,
    /// If set, the file on disk must currently hash to this SHA-1 (hex), otherwise conflict.
    pub expected_old_sha1: Option<String>,
}

impl FileOp {
    pub fn write(path: impl Into<String>, content: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            action: OpAction::Write,
            content: content.into(),
            expected_old_sha1: None,
        }
    }

    pub fn delete(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            action: OpAction::Delete,
            content: Vec::new(),
            expected_old_sha1: None,
        }
    }

    pub fn expect_old_sha1(mut self, hex: Option<String>) -> Self {
        self.expected_old_sha1 = hex;
        self
    }
}

pub fn sha1_hex(bytes: &[u8]) -> String {
    let mut h = gix::hash::hasher(gix::hash::Kind::Sha1);
    h.update(bytes);
    match h.try_finalize() {
        Ok(oid) => oid.to_hex().to_string(),
        Err(_) => "hash-error".into(),
    }
}

pub fn file_sha1_hex(path: &Path) -> std::io::Result<String> {
    let bytes = fs::read(path)?;
    Ok(sha1_hex(&bytes))
}

fn validate_rel_path(path: &str) -> Result<()> {
    if path.is_empty() {
        return Err(ApplyError::InvalidPath("empty path".into()));
    }
    let p = Path::new(path);
    let mut normal_count = 0usize;
    for comp in p.components() {
        match comp {
            Component::Normal(s) => {
                let name = s.to_string_lossy();
                if name == ".git" {
                    return Err(ApplyError::InvalidPath(format!("{path}: refuses to touch .git")));
                }
                normal_count += 1;
            }
            Component::CurDir => {}
            _ => {
                return Err(ApplyError::InvalidPath(format!(
                    "{path}: absolute, prefixed or parent components are not allowed"
                )));
            }
        }
    }
    if normal_count == 0 {
        return Err(ApplyError::InvalidPath(format!("{path}: no file component")));
    }
    Ok(())
}

fn is_readonly(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.permissions().readonly()).unwrap_or(false)
}

fn clear_readonly(path: &Path) -> std::io::Result<()> {
    if path.exists() && is_readonly(path) {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_readonly(false);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

fn set_readonly(path: &Path, readonly: bool) -> std::io::Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_readonly(readonly);
    fs::set_permissions(path, perms)
}

fn hex_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hex_decode(s: &str) -> Option<String> {
    if s.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(s.len() / 2);
    let raw = s.as_bytes();
    for pair in raw.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        bytes.push((hi << 4) | lo);
    }
    String::from_utf8(bytes).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxState {
    Prepared,
    Committing,
    Committed,
    RolledBack,
    Undone,
}

impl TxState {
    fn as_str(self) -> &'static str {
        match self {
            TxState::Prepared => "prepared",
            TxState::Committing => "committing",
            TxState::Committed => "committed",
            TxState::RolledBack => "rolled_back",
            TxState::Undone => "undone",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "prepared" => TxState::Prepared,
            "committing" => TxState::Committing,
            "committed" => TxState::Committed,
            "rolled_back" => TxState::RolledBack,
            "undone" => TxState::Undone,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
struct TxOpRecord {
    action: OpAction,
    path: String,
    original_existed: bool,
    temp_name: Option<String>,
    backup_file: Option<String>,
    original_readonly: bool,
    done: bool,
}

struct Journal {
    state: TxState,
    created_dirs: Vec<String>,
    ops: Vec<TxOpRecord>,
}

impl Journal {
    fn serialize(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!("version=1\nstate={}\n", self.state.as_str()));
        for d in &self.created_dirs {
            s.push_str(&format!("dir={}\n", hex_encode(d)));
        }
        for op in &self.ops {
            s.push_str(&format!(
                "op={}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                match op.action {
                    OpAction::Write => "write",
                    OpAction::Delete => "delete",
                },
                hex_encode(&op.path),
                if op.original_existed { 1 } else { 0 },
                op.temp_name.as_deref().map(hex_encode).unwrap_or_else(|| "-".into()),
                op.backup_file.as_deref().map(hex_encode).unwrap_or_else(|| "-".into()),
                if op.original_readonly { 1 } else { 0 },
                if op.done { 1 } else { 0 },
            ));
        }
        s
    }

    fn parse(text: &str) -> Option<Self> {
        let mut state = None;
        let mut created_dirs = Vec::new();
        let mut ops = Vec::new();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("state=") {
                state = TxState::parse(v);
            } else if let Some(v) = line.strip_prefix("dir=") {
                created_dirs.push(hex_decode(v)?);
            } else if let Some(v) = line.strip_prefix("op=") {
                let parts: Vec<&str> = v.split('\t').collect();
                if parts.len() != 7 {
                    return None;
                }
                let action = match parts[0] {
                    "write" => OpAction::Write,
                    "delete" => OpAction::Delete,
                    _ => return None,
                };
                ops.push(TxOpRecord {
                    action,
                    path: hex_decode(parts[1])?,
                    original_existed: parts[2] == "1",
                    temp_name: if parts[3] == "-" { None } else { Some(hex_decode(parts[3])?) },
                    backup_file: if parts[4] == "-" { None } else { Some(hex_decode(parts[4])?) },
                    original_readonly: parts[5] == "1",
                    done: parts[6] == "1",
                });
            }
        }
        Some(Journal { state: state?, created_dirs, ops })
    }
}

fn write_journal_atomic(tx_dir: &Path, journal: &Journal) -> Result<()> {
    let path = tx_dir.join("journal.txt");
    let tmp = tx_dir.join("journal.txt.tmp");
    let mut f = File::create(&tmp).map_err(io_ctx("create journal temp"))?;
    f.write_all(journal.serialize().as_bytes()).map_err(io_ctx("write journal"))?;
    f.sync_all().map_err(io_ctx("fsync journal temp"))?;
    drop(f);
    fs::rename(&tmp, &path).map_err(io_ctx("rename journal into place"))?;
    Ok(())
}

fn read_journal(tx_dir: &Path) -> Result<Journal> {
    let text = fs::read_to_string(tx_dir.join("journal.txt")).map_err(io_ctx("read journal"))?;
    Journal::parse(&text).ok_or_else(|| ApplyError::RollbackFailed("corrupt journal".into()))
}

/// Result of a successful multi-file apply. Backups/journal are retained for undo.
#[derive(Debug)]
pub struct Transaction {
    pub workspace_root: PathBuf,
    pub tx_dir: PathBuf,
    pub id: String,
}

impl Transaction {
    pub fn journal_path(&self) -> PathBuf {
        self.tx_dir.join("journal.txt")
    }

    /// Load the last persisted state from the journal.
    pub fn state(&self) -> Result<TxState> {
        Ok(read_journal(&self.tx_dir)?.state)
    }

    /// Restore every file to its pre-transaction content (and remove files created by Apply).
    pub fn undo(&self) -> Result<()> {
        let mut journal = read_journal(&self.tx_dir)?;
        let ops = journal.ops.clone();
        restore_ops(&self.workspace_root, &self.tx_dir, &ops, &mut journal)?;
        journal.state = TxState::Undone;
        write_journal_atomic(&self.tx_dir, &journal)?;
        Ok(())
    }

    /// Remove a journal directory after Undo (or after commit when undo is no longer needed).
    pub fn cleanup(&self) -> Result<()> {
        fs::remove_dir_all(&self.tx_dir).map_err(io_ctx("remove transaction dir"))
    }
}

fn restore_ops(
    workspace_root: &Path,
    tx_dir: &Path,
    ops: &[TxOpRecord],
    journal: &mut Journal,
) -> Result<()> {
    let mut errors = Vec::new();
    // Restore in reverse order.
    for (idx, op) in ops.iter().enumerate().rev() {
        let target = workspace_root.join(&op.path);
        if op.done {
            let res = if op.original_existed {
                op.backup_file.as_ref().ok_or_else(|| {
                    ApplyError::RollbackFailed(format!("missing backup for {}", op.path))
                }).and_then(|backup| {
                    let backup_path = tx_dir.join(backup);
                    let bytes = fs::read(&backup_path).map_err(io_ctx("read backup"))?;
                    restore_file(&target, &bytes, op.original_readonly)
                })
            } else {
                // File was created by the transaction: remove it.
                remove_file_force(&target).map_err(io_ctx("remove created file"))
            };
            if let Err(e) = res {
                errors.push(format!("{}: {e}", op.path));
            } else if let Some(jop) = journal.ops.get_mut(idx) {
                jop.done = false;
            }
        }
        // Always clean up staged temps.
        if let Some(name) = &op.temp_name {
            if let Some(parent) = target.parent() {
                let tmp = parent.join(name);
                let _ = remove_file_force(&tmp);
            }
        }
    }
    for dir in journal.created_dirs.iter().rev() {
        let p = workspace_root.join(dir);
        let _ = fs::remove_dir(&p); // only succeeds if empty; children were created after parents
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApplyError::RollbackFailed(errors.join("; ")))
    }
}

fn remove_file_force(path: &Path) -> std::io::Result<()> {
    clear_readonly(path)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Write `bytes` to `target` atomically via a temp file in the same directory + rename.
fn restore_file(target: &Path, bytes: &[u8], readonly: bool) -> Result<()> {
    let parent = target.parent().ok_or_else(|| ApplyError::InvalidPath("no parent".into()))?;
    fs::create_dir_all(parent).map_err(io_ctx("create parent dir"))?;
    let tmp = parent.join(format!(
        ".rwb-restore-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    {
        let mut f = File::create(&tmp).map_err(io_ctx("create restore temp"))?;
        f.write_all(bytes).map_err(io_ctx("write restore temp"))?;
        f.sync_all().map_err(io_ctx("fsync restore temp"))?;
    }
    clear_readonly(target).map_err(io_ctx("clear readonly before replace"))?;
    fs::rename(&tmp, target).map_err(io_ctx("rename restore temp into place"))?;
    set_readonly(target, readonly).map_err(io_ctx("restore readonly attribute"))?;
    Ok(())
}

/// Crash recovery: if the journal is not in a terminal state (Committed/Undone/RolledBack),
/// roll back partially applied operations. Returns the resulting state.
pub fn recover_transaction(workspace_root: &Path, tx_dir: &Path) -> Result<TxState> {
    let mut journal = read_journal(tx_dir)?;
    match journal.state {
        TxState::Prepared | TxState::Committing => {
            let ops = journal.ops.clone();
            restore_ops(workspace_root, tx_dir, &ops, &mut journal)?;
            journal.state = TxState::RolledBack;
            write_journal_atomic(tx_dir, &journal)?;
            Ok(TxState::RolledBack)
        }
        other => Ok(other),
    }
}

/// Apply `ops` to `workspace_root` as one transaction with rollback on failure.
/// `tx_dir` holds the journal and backups for this transaction (e.g. `app_data/tx/<id>`).
pub fn apply_transaction(
    workspace_root: &Path,
    tx_dir: &Path,
    id: &str,
    ops: &[FileOp],
) -> Result<Transaction> {
    // ---- 1. Pre-flight validation (no workspace mutation yet) -----------------
    let mut lower_seen: BTreeMap<String, String> = BTreeMap::new();
    for op in ops {
        validate_rel_path(&op.path)?;
        let key = op.path.to_lowercase();
        if let Some(prev) = lower_seen.insert(key.clone(), op.path.clone()) {
            return Err(ApplyError::CaseCollision(format!(
                "{} collides with {} on a case-insensitive filesystem",
                op.path, prev
            )));
        }
    }
    // directory/file prefix collisions among ops ("a" and "a/b")
    let mut lower_paths: Vec<&String> = lower_seen.keys().collect();
    lower_paths.sort();
    for w in lower_paths.windows(2) {
        if w[1].starts_with(&format!("{}/", w[0])) {
            return Err(ApplyError::InvalidPath(format!(
                "{} conflicts with directory {}",
                w[1], w[0]
            )));
        }
    }
    for op in ops {
        let target = workspace_root.join(&op.path);
        let md = fs::symlink_metadata(&target);
        match (&op.action, md) {
            (OpAction::Write, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
            (OpAction::Write, Ok(m)) if m.is_dir() => {
                return Err(ApplyError::InvalidPath(format!(
                    "{}: target is a directory",
                    op.path
                )));
            }
            (OpAction::Write, Ok(_)) | (OpAction::Delete, Ok(_)) => {}
            (OpAction::Delete, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
            (_, Err(e)) => {
                return Err(ApplyError::Io { context: "stat target".into(), source: e });
            }
        }
        if let Ok(m) = fs::symlink_metadata(&target) {
            if m.is_dir() {
                return Err(ApplyError::InvalidPath(format!("{}: target is a directory", op.path)));
            }
            if m.permissions().readonly() {
                return Err(ApplyError::ReadOnlyTarget(op.path.clone()));
            }
        }
        if let Some(expected) = &op.expected_old_sha1 {
            let actual = match fs::read(&target) {
                Ok(bytes) => Some(sha1_hex(&bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e).map_err(io_ctx("read target for conflict check")),
            };
            if actual.as_deref() != Some(expected.as_str()) {
                return Err(ApplyError::Conflict(format!(
                    "{}: expected sha1 {} but found {:?}",
                    op.path, expected, actual
                )));
            }
        }
    }

    // ---- 2. Prepare tx dir, backups, and staged temp files --------------------
    fs::create_dir_all(tx_dir.join("backups")).map_err(io_ctx("create tx dir"))?;
    let mut records: Vec<TxOpRecord> = Vec::with_capacity(ops.len());
    let mut created_dirs: Vec<String> = Vec::new();

    // Rollback helper for failures during preparation.
    let cleanup_prepared = |records: &[TxOpRecord], created_dirs: &[String]| {
        for rec in records {
            if let Some(name) = &rec.temp_name {
                if let Some(parent) = workspace_root.join(&rec.path).parent() {
                    let _ = remove_file_force(&parent.join(name));
                }
            }
        }
        for d in created_dirs.iter().rev() {
            let _ = fs::remove_dir(workspace_root.join(d));
        }
    };

    for (idx, op) in ops.iter().enumerate() {
        let target = workspace_root.join(&op.path);
        let existed = target.is_file();
        let original_readonly = existed && is_readonly(&target);
        let mut backup_file = None;
        if existed {
            let original = fs::read(&target).map_err(io_ctx("read original for backup"))?;
            let rel = format!("backups/{idx}.bin");
            let mut bf = File::create(tx_dir.join(&rel)).map_err(io_ctx("create backup"))?;
            bf.write_all(&original).map_err(io_ctx("write backup"))?;
            bf.sync_all().map_err(io_ctx("fsync backup"))?;
            backup_file = Some(rel);
        }

        let mut temp_name = None;
        if op.action == OpAction::Write {
            if let Some(parent) = target.parent() {
                // Record directories we create so undo/rollback can remove them if empty.
                let mut missing = Vec::new();
                let mut cur = parent.to_owned();
                while !cur.exists() {
                    missing.push(cur.clone());
                    match cur.parent() {
                        Some(p) if p != cur => cur = p.to_owned(),
                        _ => break,
                    }
                }
                for dir in missing.into_iter().rev() {
                    fs::create_dir_all(&dir).map_err(io_ctx("create parent directory"))?;
                    if let Ok(rel) = dir.strip_prefix(workspace_root) {
                        let rel = rel.to_string_lossy().replace('\\', "/");
                        if !created_dirs.contains(&rel) {
                            created_dirs.push(rel);
                        }
                    }
                }
            } else {
                return Err(ApplyError::InvalidPath(format!("{}: no parent", op.path)));
            }
            let name = format!(".rwb-tmp-{id}-{idx}");
            let tmp_path = target.parent().expect("checked").join(&name);
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&tmp_path)
                .map_err(io_ctx("create staged temp"))?;
            if let Err(e) = f.write_all(&op.content).and_then(|_| f.sync_all()) {
                drop(f);
                let cleanup_records = records.clone();
                cleanup_prepared(&cleanup_records, &created_dirs);
                let _ = remove_file_force(&tmp_path);
                return Err(ApplyError::Io {
                    context: "write/fdatasync staged temp".into(),
                    source: e,
                });
            }
            drop(f);
            temp_name = Some(name);
        }
        records.push(TxOpRecord {
            action: op.action,
            path: op.path.clone(),
            original_existed: existed,
            temp_name,
            backup_file,
            original_readonly,
            done: false,
        });
    }

    // ---- 3. Persist Prepared journal ------------------------------------------
    let mut journal = Journal { state: TxState::Prepared, created_dirs, ops: records };
    write_journal_atomic(tx_dir, &journal)?;

    // ---- 4. Commit: rename temp over target / delete targets ------------------
    journal.state = TxState::Committing;
    write_journal_atomic(tx_dir, &journal)?;
    for i in 0..journal.ops.len() {
        let op = journal.ops[i].clone();
        let target = workspace_root.join(&op.path);
        let step_result: Result<()> = match op.action {
            OpAction::Write => {
                let name = op.temp_name.as_ref().expect("write op has temp");
                let tmp = target.parent().expect("parent").join(name);
                fs::rename(&tmp, &target).map_err(io_ctx("rename temp over target"))
            }
            OpAction::Delete => remove_file_force(&target).map_err(io_ctx("delete target")),
        };
        if let Err(e) = step_result {
            // Roll back all completed ops, remove temps, leave a rolled_back journal.
            let ops_snapshot = journal.ops.clone();
            let rollback = restore_ops(workspace_root, tx_dir, &ops_snapshot, &mut journal);
            journal.state = TxState::RolledBack;
            let _ = write_journal_atomic(tx_dir, &journal);
            return match rollback {
                Ok(()) => Err(e),
                Err(re) => Err(ApplyError::RollbackFailed(format!(
                    "{e}; additionally rollback failed: {re}"
                ))),
            };
        }
        journal.ops[i].done = true;
        write_journal_atomic(tx_dir, &journal)?;
    }
    journal.state = TxState::Committed;
    write_journal_atomic(tx_dir, &journal)?;
    Ok(Transaction {
        workspace_root: workspace_root.to_owned(),
        tx_dir: tx_dir.to_owned(),
        id: id.to_owned(),
    })
}
