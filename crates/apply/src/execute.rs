//! Apply 执行：预检 → 备份 → 暂存临时文件 → journal → 逐个原子替换 → 失败回滚。
//!
//! 写入只发生在 `plan.workspace_root` 之内以及 `journal_dir` 之内；不执行任何 Git 操作。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::ApplyError;
use crate::hash::sha256_hex;
use crate::journal::{
    AppliedFile, ApplyRecord, BACKUPS_DIR_NAME, JOURNAL_FILE_NAME, JournalState, journal_path,
    write_backup, write_journal,
};
use crate::meta::{FileTimesRecord, now_unix_ms, remove_file_force, write_file_synced};
use crate::plan::{ApplyPlan, FileAction, FileChange};
use crate::preflight::preflight;
use crate::restore::{remove_all_temps, remove_created_dirs, rollback_record};

/// 执行 Apply 计划，写入用户工作区。
///
/// 流程：
/// 1. 先运行 [`preflight`]；任一文件未通过即返回 [`ApplyError::PreflightFailed`]，
///    不创建 journal 目录、不修改工作区（绝不静默覆盖）。
/// 2. 把已存在目标的原始内容写入 `journal_dir/backups/<idx>.bin` 并同步，记录时间戳与
///    只读属性。
/// 3. 在目标同目录写临时文件 `.rwb-tmp-<id>-<idx>`（写入新内容、复制目标时间戳并
///    `sync_all`）；必要时先创建缺失的父目录并记录以便回滚。
/// 4. 原子写入 `Prepared` journal，再写入 `Committing` journal。
/// 5. 逐个将临时文件重命名覆盖目标（或删除目标），每完成一个即更新 journal 的 `done`
///    标记并原子重写。
/// 6. 全部成功后置 `Committed` 并返回 [`ApplyRecord`]。
///
/// 任一步失败时，逆序回滚已替换 / 已删除的文件（从备份恢复，校验哈希），删除暂存
/// 临时文件与本次创建的空目录，把 journal 置为 `RolledBack`，并返回原始错误；若回滚
/// 自身失败则返回 [`ApplyError::RollbackFailed`]。
///
/// 元数据：时间戳（访问 / 修改）与只读属性按 `std` 能力保留；目标原有的 ACL（显式
/// ACE）、ADS 数据流与创建时间**不会**保留——Windows 重命名后目标继承临时文件的 ACL。
pub fn execute(plan: &ApplyPlan, journal_dir: &Path) -> Result<ApplyRecord, ApplyError> {
    let report = preflight(plan);
    if !report.is_ok() {
        return Err(ApplyError::PreflightFailed { report });
    }
    execute_prepared(plan, journal_dir)
}

/// 预检已通过后的执行入口（crate 内部使用，便于测试提交阶段的竞争 / 失败回滚）。
pub(crate) fn execute_prepared(
    plan: &ApplyPlan,
    journal_dir: &Path,
) -> Result<ApplyRecord, ApplyError> {
    if journal_path(journal_dir).exists() {
        return Err(ApplyError::InvalidState(
            "journal directory already contains a journal".to_owned(),
        ));
    }
    let id = generate_transaction_id();
    let created_ms = now_unix_ms();
    let record = prepare(plan, journal_dir, &id, created_ms)?;
    commit(plan, journal_dir, record)
}

/// 生成事务 ID：时间戳（毫秒 + 纳秒）与进程号组合，足够在单机内唯一。
fn generate_transaction_id() -> String {
    let parsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_millis(), d.as_nanos()))
        .unwrap_or((0, 0));
    format!(
        "apply-{:x}-{:x}-{:x}",
        parsed.0,
        parsed.1,
        std::process::id()
    )
}

/// 准备阶段的清理守卫：出错时自动删除已写入的暂存临时文件、新建目录与 journal 目录残留。
struct PrepareCleanup<'a> {
    workspace_root: &'a Path,
    journal_dir: &'a Path,
    journal_existed: bool,
    created_dirs: Vec<String>,
    temps: Vec<PathBuf>,
    active: bool,
}

impl Drop for PrepareCleanup<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        for temp in &self.temps {
            let _ = remove_file_force(temp);
        }
        remove_created_dirs(self.workspace_root, &self.created_dirs);
        cleanup_journal_dir(self.journal_dir, self.journal_existed);
    }
}

/// 清除准备阶段写入的 journal 目录内容；若目录由本次创建则整体删除。
fn cleanup_journal_dir(journal_dir: &Path, existed: bool) {
    if !existed {
        let _ = fs::remove_dir_all(journal_dir);
        return;
    }
    let _ = fs::remove_dir_all(journal_dir.join(BACKUPS_DIR_NAME));
    let _ = fs::remove_file(journal_dir.join(format!("{JOURNAL_FILE_NAME}.tmp")));
}

/// 准备阶段：校验当前内容、写备份、创建父目录与暂存临时文件，生成 `Prepared` 记录。
fn prepare(
    plan: &ApplyPlan,
    journal_dir: &Path,
    id: &str,
    created_ms: u64,
) -> Result<ApplyRecord, ApplyError> {
    let journal_existed = journal_dir.exists();
    fs::create_dir_all(journal_dir.join(BACKUPS_DIR_NAME))
        .map_err(|e| ApplyError::io("create journal directory", e))?;
    let mut guard = PrepareCleanup {
        workspace_root: &plan.workspace_root,
        journal_dir,
        journal_existed,
        created_dirs: Vec::new(),
        temps: Vec::new(),
        active: true,
    };
    let mut files = Vec::with_capacity(plan.changes.len());
    for (index, change) in plan.changes.iter().enumerate() {
        let file = prepare_one(plan, journal_dir, id, index, change, &mut guard)?;
        files.push(file);
    }
    guard.active = false;
    let created_dirs = std::mem::take(&mut guard.created_dirs);
    Ok(ApplyRecord {
        id: id.to_owned(),
        workspace_root: plan.workspace_root.clone(),
        session_id: plan.session_id.clone(),
        version_id: plan.version_id.clone(),
        state: JournalState::Prepared,
        created_at_unix_ms: created_ms,
        completed_at_unix_ms: None,
        created_dirs,
        files,
    })
}

/// 目标当前状态的快照。
struct CurrentTarget {
    bytes: Vec<u8>,
    times: FileTimesRecord,
    readonly: bool,
}

/// 读取并校验单个目标的当前内容；文件不存在返回 `Ok(None)`。
fn read_and_verify(
    target: &Path,
    change: &FileChange,
) -> Result<Option<CurrentTarget>, ApplyError> {
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            verify_expected(change, None)?;
            return Ok(None);
        }
        Err(e) => return Err(ApplyError::io("stat target during prepare", e)),
    };
    if metadata.file_type().is_symlink() || metadata.is_dir() {
        return Err(ApplyError::InvalidPath {
            path: change.rel_path.clone(),
            reason: "target is a directory or symlink".to_owned(),
        });
    }
    let times = FileTimesRecord::from_metadata(&metadata);
    let readonly = metadata.permissions().readonly();
    let bytes = fs::read(target).map_err(|e| ApplyError::io("read target for backup", e))?;
    let actual = sha256_hex(&bytes);
    verify_expected(change, Some(&actual))?;
    Ok(Some(CurrentTarget {
        bytes,
        times,
        readonly,
    }))
}

/// 核对实际哈希与计划期望；不符返回 [`ApplyError::ExternalModification`]。
fn verify_expected(change: &FileChange, actual: Option<&str>) -> Result<(), ApplyError> {
    if change.expected_current.matches(actual) {
        return Ok(());
    }
    let expected = match &change.expected_current {
        crate::plan::ExpectedState::Absent => None,
        crate::plan::ExpectedState::Sha256(hash) => Some(hash.clone()),
    };
    Err(ApplyError::ExternalModification {
        rel_path: change.rel_path.clone(),
        expected,
        actual: actual.map(str::to_owned),
    })
}

/// 准备单个文件：备份当前内容并（写操作）创建同目录临时文件。
fn prepare_one(
    plan: &ApplyPlan,
    journal_dir: &Path,
    id: &str,
    index: usize,
    change: &FileChange,
    guard: &mut PrepareCleanup<'_>,
) -> Result<AppliedFile, ApplyError> {
    let target = plan.workspace_root.join(&change.rel_path);
    let current = read_and_verify(&target, change)?;
    let (before_sha256, backup_path, backup_sha256, original_readonly, original_times) =
        match &current {
            Some(existing) => {
                let hash = sha256_hex(&existing.bytes);
                let rel = write_backup(journal_dir, index, &existing.bytes)?;
                (
                    Some(hash.clone()),
                    Some(rel),
                    Some(hash),
                    existing.readonly,
                    existing.times,
                )
            }
            None => (None, None, None, false, FileTimesRecord::default()),
        };
    let action = change.action();
    match (&change.new_content, action) {
        (Some(content), FileAction::Write) => {
            let after_sha256 = Some(sha256_hex(content));
            let temp_name = format!(".rwb-tmp-{id}-{index}");
            stage_temp(
                plan,
                &target,
                &change.rel_path,
                &temp_name,
                content,
                current.as_ref().map(|c| c.times),
                guard,
            )?;
            Ok(AppliedFile {
                rel_path: change.rel_path.clone(),
                action,
                before_sha256,
                after_sha256,
                backup_path,
                backup_sha256,
                original_readonly,
                original_times,
                temp_name: Some(temp_name),
                done: false,
            })
        }
        _ => Ok(AppliedFile {
            rel_path: change.rel_path.clone(),
            action: FileAction::Delete,
            before_sha256,
            after_sha256: None,
            backup_path,
            backup_sha256,
            original_readonly,
            original_times,
            temp_name: None,
            done: false,
        }),
    }
}

/// 在目标同目录写入并同步暂存临时文件；先创建缺失的父目录并登记到守卫。
fn stage_temp(
    plan: &ApplyPlan,
    target: &Path,
    rel_path: &str,
    temp_name: &str,
    content: &[u8],
    times: Option<FileTimesRecord>,
    guard: &mut PrepareCleanup<'_>,
) -> Result<(), ApplyError> {
    let parent = target.parent().ok_or_else(|| ApplyError::InvalidPath {
        path: rel_path.to_owned(),
        reason: "target has no parent directory".to_owned(),
    })?;
    ensure_parent_dirs(&plan.workspace_root, parent, &mut guard.created_dirs)?;
    let temp_path = parent.join(temp_name);
    if let Err(e) = write_file_synced(&temp_path, content, times.as_ref()) {
        let _ = remove_file_force(&temp_path);
        return Err(ApplyError::io("write staged temp file", e));
    }
    guard.temps.push(temp_path);
    Ok(())
}

/// 逐级创建缺失的父目录（不越过工作区根），把新建目录的相对路径记入 `created`。
fn ensure_parent_dirs(
    root: &Path,
    parent: &Path,
    created: &mut Vec<String>,
) -> Result<(), ApplyError> {
    let mut missing = Vec::new();
    let mut current = parent.to_path_buf();
    while !current.exists() && current != root && current.starts_with(root) {
        missing.push(current.clone());
        match current.parent() {
            Some(next) => current = next.to_path_buf(),
            None => break,
        }
    }
    for dir in missing.into_iter().rev() {
        fs::create_dir(&dir).map_err(|e| ApplyError::io("create parent directory", e))?;
        if let Ok(rel) = dir.strip_prefix(root) {
            created.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

/// 提交阶段：写 journal 并逐个替换 / 删除目标；失败时回滚。
fn commit(
    plan: &ApplyPlan,
    journal_dir: &Path,
    mut record: ApplyRecord,
) -> Result<ApplyRecord, ApplyError> {
    let workspace_root = plan.workspace_root.clone();
    if let Err(error) = write_journal(journal_dir, &record) {
        let _ = remove_all_temps(&workspace_root, &record);
        remove_created_dirs(&workspace_root, &record.created_dirs);
        return Err(error);
    }
    record.state = JournalState::Committing;
    if let Err(error) = write_journal(journal_dir, &record) {
        return fail_and_rollback(&workspace_root, journal_dir, record, error);
    }
    for index in 0..record.files.len() {
        let file = record.files[index].clone();
        if let Err(error) = apply_file_step(&workspace_root, &file) {
            return fail_and_rollback(&workspace_root, journal_dir, record, error);
        }
        record.files[index].done = true;
        if let Err(error) = write_journal(journal_dir, &record) {
            return fail_and_rollback(&workspace_root, journal_dir, record, error);
        }
    }
    record.state = JournalState::Committed;
    record.completed_at_unix_ms = Some(now_unix_ms());
    write_journal(journal_dir, &record)?;
    Ok(record)
}

/// 执行单个文件的替换（rename 临时文件）或删除。
fn apply_file_step(workspace_root: &Path, file: &AppliedFile) -> Result<(), ApplyError> {
    let target = workspace_root.join(&file.rel_path);
    match file.action {
        FileAction::Write => {
            let temp_name = file.temp_name.as_deref().ok_or_else(|| {
                ApplyError::InvalidState(format!("{}: write op missing temp file", file.rel_path))
            })?;
            let parent = target.parent().ok_or_else(|| ApplyError::InvalidPath {
                path: file.rel_path.clone(),
                reason: "target has no parent directory".to_owned(),
            })?;
            fs::rename(parent.join(temp_name), &target)
                .map_err(|e| ApplyError::io("rename temp over target", e))
        }
        FileAction::Delete => match fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ApplyError::io("delete target", e)),
        },
    }
}

/// 提交失败：回滚已生效的文件，记录 `RolledBack`，并返回原始错误或回滚失败错误。
fn fail_and_rollback(
    workspace_root: &Path,
    journal_dir: &Path,
    mut record: ApplyRecord,
    cause: ApplyError,
) -> Result<ApplyRecord, ApplyError> {
    match rollback_record(workspace_root, journal_dir, &mut record) {
        Ok(()) => {
            record.state = JournalState::RolledBack;
            let _ = write_journal(journal_dir, &record);
            Err(cause)
        }
        Err(errors) => {
            let _ = write_journal(journal_dir, &record);
            Err(ApplyError::RollbackFailed(format!(
                "{cause}; rollback errors: {}",
                errors.join("; ")
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::load_record;
    use crate::plan::ExpectedState;

    fn find_temp_files(dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                find_temp_files(&path, out);
            } else if entry.file_name().to_string_lossy().starts_with(".rwb-") {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }

    /// 第二个目标在 preflight 之后被外部句柄锁定（无 FILE_SHARE_DELETE）：
    /// 第一个文件已替换后第二步失败，必须回滚第一个文件且清理全部临时文件。
    #[cfg(windows)]
    #[test]
    fn mid_commit_failure_rolls_back_completed_ops() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("workspace");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("f1.txt"), b"one").unwrap();
        fs::write(ws.join("f2.txt"), b"two").unwrap();
        let plan = ApplyPlan::new(
            &ws,
            vec![
                FileChange::write("f1.txt", ExpectedState::from_bytes(b"one"), b"ONE".to_vec()),
                FileChange::write("f2.txt", ExpectedState::from_bytes(b"two"), b"TWO".to_vec()),
            ],
        );
        assert!(preflight(&plan).is_ok());
        let journal = tmp.path().join("tx");
        // Simulate the race: lock f2 after preflight, before commit.
        let handle = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0x1 | 0x2)
            .open(ws.join("f2.txt"))
            .unwrap();
        let err = execute_prepared(&plan, &journal).expect_err("f2 rename must fail");
        assert!(matches!(err, ApplyError::Io { .. }), "got {err:?}");
        drop(handle);

        assert_eq!(fs::read(ws.join("f1.txt")).unwrap(), b"one");
        assert_eq!(fs::read(ws.join("f2.txt")).unwrap(), b"two");
        let mut temps = Vec::new();
        find_temp_files(&ws, &mut temps);
        assert!(temps.is_empty(), "leftover temps: {temps:?}");
        let record = load_record(&journal).unwrap().unwrap();
        assert_eq!(record.state, JournalState::RolledBack);

        // Retry after the lock is gone succeeds in a fresh journal directory.
        let record = execute(&plan, &tmp.path().join("tx-retry")).unwrap();
        assert_eq!(record.state, JournalState::Committed);
        assert_eq!(fs::read(ws.join("f1.txt")).unwrap(), b"ONE");
        assert_eq!(fs::read(ws.join("f2.txt")).unwrap(), b"TWO");
    }
}
