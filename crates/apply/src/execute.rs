//! Apply 执行：预检 → 生成 Prepared journal → 备份 / 暂存临时文件 → 逐个原子替换 → 失败回滚。
//!
//! 写入只发生在 `plan.workspace_root` 之内以及 `journal_dir` 之内；不执行任何 Git 操作。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::ApplyError;
use crate::hash::{optional_hash_eq, sha256_hex};
use crate::journal::{
    AppliedFile, ApplyRecord, BACKUPS_DIR_NAME, JOURNAL_FILE_NAME, JournalState, backup_rel_path,
    journal_path, write_backup, write_journal,
};
use crate::meta::{FileTimesRecord, now_unix_ms, remove_file_force, write_file_synced};
use crate::plan::{ApplyPlan, ExpectedState, FileAction, FileChange};
use crate::preflight::preflight;
use crate::restore::{remove_created_dirs, rollback_applied};

/// 执行 Apply 计划，写入用户工作区。
///
/// 流程：
/// 1. 先运行 [`preflight`]；任一文件未通过即返回 [`ApplyError::PreflightFailed`]，
///    不创建 journal 目录、不修改工作区（绝不静默覆盖）。
/// 2. 只读地核对全部目标并计算哈希，生成包含确定性临时文件名与逐文件哈希的
///    `Prepared` 记录，并**在创建任何工作区目录或临时文件之前**原子写入 journal。
/// 3. 写备份（`journal_dir/backups/<idx>.bin`，同步）与同目录临时文件
///    `.rwb-tmp-<id>-<idx>`；新建父目录前先把该目录登记进 journal，崩溃恢复可据此
///    清理遗留的临时文件与新目录；必要时先创建缺失的父目录。
/// 4. 把 journal 置为 `Committing`，逐个文件：
///    - 替换 / 删除前立即重新校验目标的当前哈希与类型（拒绝覆盖 preflight / 准备阶段
///      之后发生的外部修改，返回 [`ApplyError::ExternalModification`]）；
///    - 将临时文件重命名覆盖目标（或删除目标），并立即更新 journal 的 `done` 标记。
/// 5. 全部成功后置 `Committed` 并返回 [`ApplyRecord`]。
///
/// 任一步失败时，逆序回滚本次已经生效的文件（从备份恢复，校验哈希），删除暂存临时
/// 文件与本次创建的空目录，把 journal 置为 `RolledBack`，并返回原始错误；若回滚自身
/// 失败则返回 [`ApplyError::RollbackFailed`]。尚未生效的目标不会被回滚触碰，外部修改
/// 原样保留。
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
    commit(journal_dir, record)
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

/// 预先确定某文件在本事务中的暂存临时文件名（位于目标同目录）。
fn planned_temp_name(id: &str, index: usize) -> String {
    format!(".rwb-tmp-{id}-{index}")
}

/// 准备阶段的清理守卫：出错时自动删除已写入的暂存临时文件、新建目录与 journal 残留。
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
    let _ = fs::remove_file(journal_dir.join(JOURNAL_FILE_NAME));
    let _ = fs::remove_file(journal_dir.join(format!("{JOURNAL_FILE_NAME}.tmp")));
    let _ = fs::remove_file(journal_dir.join(crate::journal::UNDO_MARKER_FILE_NAME));
}

/// 准备阶段：只读核对并生成记录 → 写 Prepared journal → 写备份 / 创建目录 / 暂存临时文件。
fn prepare(
    plan: &ApplyPlan,
    journal_dir: &Path,
    id: &str,
    created_ms: u64,
) -> Result<ApplyRecord, ApplyError> {
    let journal_existed = journal_dir.exists();
    fs::create_dir_all(journal_dir).map_err(|e| ApplyError::io("create journal directory", e))?;
    let mut guard = PrepareCleanup {
        workspace_root: &plan.workspace_root,
        journal_dir,
        journal_existed,
        created_dirs: Vec::new(),
        temps: Vec::new(),
        active: true,
    };
    let mut record = build_prepared_record(plan, id, created_ms)?;
    // 关键顺序：先持久化 Prepared journal，再触碰工作区（创建目录 / 临时文件）。
    write_journal(journal_dir, &record)?;
    for (index, change) in plan.changes.iter().enumerate() {
        stage_one(plan, journal_dir, &mut record, &mut guard, index, change)?;
    }
    guard.active = false;
    Ok(record)
}

/// 第一遍（只读）：核对每个目标的当前内容并构造包含确定性临时文件名的 `Prepared` 记录。
fn build_prepared_record(
    plan: &ApplyPlan,
    id: &str,
    created_ms: u64,
) -> Result<ApplyRecord, ApplyError> {
    let mut files = Vec::with_capacity(plan.changes.len());
    for (index, change) in plan.changes.iter().enumerate() {
        let target = plan.workspace_root.join(&change.rel_path);
        let current = read_and_verify(&target, change)?;
        let (before_sha256, backup_path, backup_sha256, original_readonly, original_times) =
            match &current {
                Some(existing) => {
                    let hash = sha256_hex(&existing.bytes);
                    (
                        Some(hash.clone()),
                        Some(backup_rel_path(index)),
                        Some(hash),
                        existing.readonly,
                        existing.times,
                    )
                }
                None => (None, None, None, false, FileTimesRecord::default()),
            };
        let action = change.action();
        let (after_sha256, temp_name) = match (&change.new_content, action) {
            (Some(content), FileAction::Write) => (
                Some(sha256_hex(content)),
                Some(planned_temp_name(id, index)),
            ),
            _ => (None, None),
        };
        files.push(AppliedFile {
            rel_path: change.rel_path.clone(),
            action,
            before_sha256,
            after_sha256,
            backup_path,
            backup_sha256,
            original_readonly,
            original_times,
            temp_name,
            done: false,
        });
    }
    Ok(ApplyRecord {
        id: id.to_owned(),
        workspace_root: plan.workspace_root.clone(),
        session_id: plan.session_id.clone(),
        version_id: plan.version_id.clone(),
        state: JournalState::Prepared,
        created_at_unix_ms: created_ms,
        completed_at_unix_ms: None,
        created_dirs: Vec::new(),
        files,
    })
}

/// 第二遍：重新核对目标、写备份，并为写操作创建父目录与暂存临时文件。
fn stage_one(
    plan: &ApplyPlan,
    journal_dir: &Path,
    record: &mut ApplyRecord,
    guard: &mut PrepareCleanup<'_>,
    index: usize,
    change: &FileChange,
) -> Result<(), ApplyError> {
    let target = plan.workspace_root.join(&change.rel_path);
    let current = read_and_verify(&target, change)?;
    if let Some(existing) = &current {
        write_backup(journal_dir, index, &existing.bytes)?;
    }
    if let (Some(content), FileAction::Write) = (&change.new_content, change.action()) {
        let temp_name = record.files[index].temp_name.clone().ok_or_else(|| {
            ApplyError::InvalidState(format!("{}: write op missing temp name", change.rel_path))
        })?;
        let times = current.as_ref().map(|c| c.times);
        stage_temp(
            plan,
            journal_dir,
            record,
            guard,
            &target,
            &change.rel_path,
            &temp_name,
            content,
            times,
        )?;
    }
    Ok(())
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
        ExpectedState::Absent => None,
        ExpectedState::Sha256(hash) => Some(hash.clone()),
    };
    Err(ApplyError::ExternalModification {
        rel_path: change.rel_path.clone(),
        expected,
        actual: actual.map(str::to_owned),
    })
}

/// 在目标同目录写入并同步暂存临时文件；先创建缺失的父目录并登记到 journal 与守卫。
#[allow(clippy::too_many_arguments)]
fn stage_temp(
    plan: &ApplyPlan,
    journal_dir: &Path,
    record: &mut ApplyRecord,
    guard: &mut PrepareCleanup<'_>,
    target: &Path,
    rel_path: &str,
    temp_name: &str,
    content: &[u8],
    times: Option<FileTimesRecord>,
) -> Result<(), ApplyError> {
    let parent = target.parent().ok_or_else(|| ApplyError::InvalidPath {
        path: rel_path.to_owned(),
        reason: "target has no parent directory".to_owned(),
    })?;
    ensure_parent_dirs(&plan.workspace_root, parent, journal_dir, record, guard)?;
    let temp_path = parent.join(temp_name);
    if let Err(e) = write_file_synced(&temp_path, content, times.as_ref()) {
        let _ = remove_file_force(&temp_path);
        return Err(ApplyError::io("write staged temp file", e));
    }
    guard.temps.push(temp_path);
    Ok(())
}

/// 逐级创建缺失的父目录（不越过工作区根）；每个目录先写入 journal 再创建，以便崩溃
/// 恢复清理。
fn ensure_parent_dirs(
    root: &Path,
    parent: &Path,
    journal_dir: &Path,
    record: &mut ApplyRecord,
    guard: &mut PrepareCleanup<'_>,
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
        let rel = dir
            .strip_prefix(root)
            .map_err(|_| ApplyError::InvalidPath {
                path: dir.display().to_string(),
                reason: "parent directory escapes workspace root".to_owned(),
            })?
            .to_string_lossy()
            .replace('\\', "/");
        record.created_dirs.push(rel.clone());
        guard.created_dirs.push(rel);
        write_journal(journal_dir, record)?;
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                record.created_dirs.pop();
                guard.created_dirs.pop();
                let _ = write_journal(journal_dir, record);
            }
            Err(e) => return Err(ApplyError::io("create parent directory", e)),
        }
    }
    Ok(())
}

/// 提交阶段：置 `Committing` 并逐个替换 / 删除目标；失败时回滚已生效的文件。
fn commit(journal_dir: &Path, mut record: ApplyRecord) -> Result<ApplyRecord, ApplyError> {
    let workspace_root = record.workspace_root.clone();
    record.state = JournalState::Committing;
    if let Err(error) = write_journal(journal_dir, &record) {
        return fail_and_rollback(&workspace_root, journal_dir, record, error);
    }
    for index in 0..record.files.len() {
        let file = record.files[index].clone();
        if let Err(error) = verify_target_before_step(&workspace_root, &file) {
            return fail_and_rollback(&workspace_root, journal_dir, record, error);
        }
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

/// 替换 / 删除前立即重新校验目标：内容哈希必须仍等于记录的 before 状态，且不得变成
/// 目录、符号链接或只读（关闭 prepare 与 commit 之间的 TOCTOU 窗口）。
fn verify_target_before_step(workspace_root: &Path, file: &AppliedFile) -> Result<(), ApplyError> {
    let target = workspace_root.join(&file.rel_path);
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return verify_before_hash(file, None);
        }
        Err(e) => return Err(ApplyError::io("stat target before replace", e)),
    };
    if metadata.file_type().is_symlink() || metadata.is_dir() {
        return Err(ApplyError::InvalidPath {
            path: file.rel_path.clone(),
            reason: "target became a directory or symlink before replace".to_owned(),
        });
    }
    if metadata.permissions().readonly() {
        return Err(ApplyError::Io {
            context: format!("target {} became read-only before replace", file.rel_path),
            source: std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "target is read-only",
            ),
        });
    }
    let bytes = fs::read(&target)
        .map_err(|e| ApplyError::io(format!("read {} before replace", file.rel_path), e))?;
    let actual = sha256_hex(&bytes);
    verify_before_hash(file, Some(&actual))
}

/// 比较目标当前哈希与记录中的 Apply 之前哈希；不符返回外部修改错误。
fn verify_before_hash(file: &AppliedFile, actual: Option<&str>) -> Result<(), ApplyError> {
    if optional_hash_eq(file.before_sha256.as_deref(), actual) {
        return Ok(());
    }
    Err(ApplyError::ExternalModification {
        rel_path: file.rel_path.clone(),
        expected: file.before_sha256.clone(),
        actual: actual.map(str::to_owned),
    })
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

/// 提交失败：只回滚已生效的文件，记录 `RolledBack`，并返回原始错误或回滚失败错误。
fn fail_and_rollback(
    workspace_root: &Path,
    journal_dir: &Path,
    mut record: ApplyRecord,
    cause: ApplyError,
) -> Result<ApplyRecord, ApplyError> {
    match rollback_applied(workspace_root, journal_dir, &mut record) {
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
    use crate::recover::{RecoveryOutcome, recover_incomplete};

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

    /// RS-2：prepare 完成后、commit 之前外部修改了后续目标；commit 必须拒绝覆盖并回滚
    /// 已生效的前序文件，完整保留外部内容。
    #[test]
    fn rs_2_commit_rejects_external_modification_after_prepare() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("workspace");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("f0.txt"), b"zero").unwrap();
        fs::write(ws.join("f1.txt"), b"one").unwrap();
        fs::write(ws.join("f2.txt"), b"two").unwrap();
        let plan = ApplyPlan::new(
            &ws,
            vec![
                FileChange::write(
                    "f0.txt",
                    ExpectedState::from_bytes(b"zero"),
                    b"ZERO".to_vec(),
                ),
                FileChange::write("f1.txt", ExpectedState::from_bytes(b"one"), b"ONE".to_vec()),
                FileChange::write("f2.txt", ExpectedState::from_bytes(b"two"), b"TWO".to_vec()),
            ],
        );
        let journal = tmp.path().join("tx");
        let record = prepare(&plan, &journal, "rs2-tx", 1).unwrap();
        assert_eq!(record.state, JournalState::Prepared);
        fs::write(ws.join("f1.txt"), b"EXTERNAL-EDIT").unwrap();

        let err = commit(&journal, record).expect_err("external edit must be detected");
        match err {
            ApplyError::ExternalModification {
                rel_path,
                expected,
                actual,
            } => {
                assert_eq!(rel_path, "f1.txt");
                assert_eq!(expected.as_deref(), Some(sha256_hex(b"one").as_str()));
                assert_eq!(
                    actual.as_deref(),
                    Some(sha256_hex(b"EXTERNAL-EDIT").as_str())
                );
            }
            other => panic!("expected ExternalModification, got {other:?}"),
        }
        assert_eq!(fs::read(ws.join("f0.txt")).unwrap(), b"zero");
        assert_eq!(fs::read(ws.join("f1.txt")).unwrap(), b"EXTERNAL-EDIT");
        assert_eq!(fs::read(ws.join("f2.txt")).unwrap(), b"two");
        let mut temps = Vec::new();
        find_temp_files(&ws, &mut temps);
        assert!(temps.is_empty(), "leftover temps: {temps:?}");
        let saved = load_record(&journal).unwrap().unwrap();
        assert_eq!(saved.state, JournalState::RolledBack);
        assert!(saved.files.iter().all(|file| !file.done));
    }

    /// RS-2：删除动作同样在删除前重新校验；外部修改后的目标不得被删除。
    #[test]
    fn rs_2_delete_step_detects_external_edit_and_new_target() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("workspace");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("gone.txt"), b"old").unwrap();
        let plan = ApplyPlan::new(
            &ws,
            vec![FileChange::delete(
                "gone.txt",
                ExpectedState::from_bytes(b"old"),
            )],
        );
        let journal = tmp.path().join("tx");
        let record = prepare(&plan, &journal, "rs2-del", 1).unwrap();
        fs::write(ws.join("gone.txt"), b"user-kept").unwrap();
        let err = commit(&journal, record).expect_err("delete must re-verify");
        assert!(matches!(err, ApplyError::ExternalModification { .. }));
        assert_eq!(fs::read(ws.join("gone.txt")).unwrap(), b"user-kept");

        // New target appearing before commit for an absent file is also rejected.
        let plan = ApplyPlan::new(
            &ws,
            vec![FileChange::write(
                "new.txt",
                ExpectedState::Absent,
                b"content".to_vec(),
            )],
        );
        let journal = tmp.path().join("tx2");
        let record = prepare(&plan, &journal, "rs2-new", 1).unwrap();
        fs::write(ws.join("new.txt"), b"appeared").unwrap();
        let err = commit(&journal, record).expect_err("appearing target must be rejected");
        match err {
            ApplyError::ExternalModification {
                rel_path,
                expected,
                actual,
            } => {
                assert_eq!(rel_path, "new.txt");
                assert_eq!(expected, None);
                assert_eq!(actual.as_deref(), Some(sha256_hex(b"appeared").as_str()));
            }
            other => panic!("expected ExternalModification, got {other:?}"),
        }
        assert_eq!(fs::read(ws.join("new.txt")).unwrap(), b"appeared");
    }

    /// RS-5：Prepared journal 在创建临时文件 / 目录之前已落盘；只准备好第一个文件后崩溃，
    /// recovery 也能清理暂存临时文件与新建目录且不触碰目标。
    #[test]
    fn rs_5_prepared_journal_allows_cleaning_partial_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("workspace");
        fs::create_dir_all(&ws).unwrap();
        let plan = ApplyPlan::new(
            &ws,
            vec![
                FileChange::write("newdir/f.bin", ExpectedState::Absent, b"data".to_vec()),
                FileChange::write("other/g.bin", ExpectedState::Absent, b"more".to_vec()),
            ],
        );
        let journal = tmp.path().join("tx");
        fs::create_dir_all(&journal).unwrap();
        let id = "rs5-tx";
        let mut record = build_prepared_record(&plan, id, 1).unwrap();
        write_journal(&journal, &record).unwrap();
        assert!(journal.join(JOURNAL_FILE_NAME).is_file());
        // Simulate a crash after staging file 0 only (no Drop cleanup runs).
        let mut guard = PrepareCleanup {
            workspace_root: &ws,
            journal_dir: &journal,
            journal_existed: true,
            created_dirs: Vec::new(),
            temps: Vec::new(),
            active: false,
        };
        stage_one(
            &plan,
            &journal,
            &mut record,
            &mut guard,
            0,
            &plan.changes[0],
        )
        .unwrap();
        guard.active = false;
        let temp_path = ws.join("newdir").join(".rwb-tmp-rs5-tx-0");
        assert!(temp_path.is_file(), "staged temp should exist");
        assert!(ws.join("newdir").is_dir());
        assert!(!ws.join("newdir/f.bin").exists());

        let outcome = recover_incomplete(&journal).unwrap();
        assert_eq!(outcome, RecoveryOutcome::RolledBack { id: id.to_owned() });
        assert!(!temp_path.exists(), "recovery removes staged temp");
        assert!(!ws.join("newdir").exists(), "recovery removes created dir");
        assert!(!ws.join("other").exists());
        let saved = load_record(&journal).unwrap().unwrap();
        assert_eq!(saved.state, JournalState::RolledBack);
    }
}
