//! 崩溃恢复：根据 journal 与哈希校验，把中断的 Apply / Undo 事务补完为 `Committed`、
//! `RolledBack` 或 `Undone`。
//!
//! 应用启动时可对每个 Apply journal 目录调用 [`recover_incomplete`]。恢复不会盲目信任
//! `done` 标记：逐个文件比对当前内容哈希与记录的 before / after 哈希。

use std::fs;
use std::path::Path;

use crate::error::ApplyError;
use crate::hash::{optional_hash_eq, sha256_hex};
use crate::journal::{
    ApplyRecord, JournalState, journal_path, read_journal, remove_undo_marker, undo_marker_exists,
    write_journal,
};
use crate::meta::{now_unix_ms, remove_file_force};
use crate::restore::{
    current_hash, log_cleanup_errors, remove_all_temps, remove_created_dirs, remove_restore_temps,
    restore_file_from_backup, rollback_record,
};

/// [`recover_incomplete`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryOutcome {
    /// 指定目录中没有 journal 文件。
    NoJournal,
    /// journal 已处于终态（`Committed` / `RolledBack` / `Undone`），无需处理。
    AlreadyComplete {
        /// 事务 ID。
        id: String,
        /// 现有终态。
        state: JournalState,
    },
    /// 中断的事务已回滚，工作区恢复为 Apply 之前的状态。
    RolledBack {
        /// 事务 ID。
        id: String,
    },
    /// 中断的事务已补完：Apply 补齐为 `Committed`，或被中断的 Undo 补完为 `Undone`
    ///（见 `record.state`）。
    Finished {
        /// 补全后的完整记录。
        record: ApplyRecord,
    },
}

/// 检查并收尾一个可能因崩溃而中断的 Apply journal。
///
/// - 无 journal：返回 [`RecoveryOutcome::NoJournal`]。
/// - `RolledBack` / `Undone`：原样返回 [`RecoveryOutcome::AlreadyComplete`]（顺带清理
///   残留的 Undo 标记）。
/// - `Prepared`：尚未改动任何目标，**只**清理记录的暂存临时文件与新建空目录并置
///   `RolledBack`；不读取、不哈希校验、不触碰任何目标文件（即使目标已被外部编辑也
///   原样保留）。
/// - `Committing`：逐个比对目标当前哈希——
///   - 若**所有**目标都已是 Apply 之后的期望状态（写入内容哈希一致 / 删除目标不存在），
///     说明重命名实际已完成，补记 `done` 并置 `Committed`，返回
///     [`RecoveryOutcome::Finished`]；
///   - 否则回滚（已生效的文件从备份恢复、校验备份哈希；新建文件删除；清理临时文件与
///     空目录）并置 `RolledBack`，返回 [`RecoveryOutcome::RolledBack`]。
///   - 任何目标内容既非 before 也非 after 时拒绝覆盖并返回 [`ApplyError::RollbackFailed`]。
/// - `Committed`：
///   - 若存在 Undo 进行中标记（由 [`undo`](crate::undo) 在改动文件前原子写入），或所有
///     目标都处于记录的 before / after 状态且并非全部处于 after（部分 Undo 的状态），
///     则幂等补完 Undo：跳过已处于 before 的文件，把仍处于 after 的文件恢复为 before，
///     清理空目录与恢复临时文件，写入 `Undone` 并移除标记，返回
///     [`RecoveryOutcome::Finished`]（`record.state == Undone`）。
///   - 若任一文件处于两者之外（外部修改），拒绝覆盖并返回 [`ApplyError::RollbackFailed`]。
///   - 否则视为正常已提交事务，返回 [`RecoveryOutcome::AlreadyComplete`]。
pub fn recover_incomplete(journal_dir: &Path) -> Result<RecoveryOutcome, ApplyError> {
    if !journal_path(journal_dir).is_file() {
        return Ok(RecoveryOutcome::NoJournal);
    }
    let record = read_journal(journal_dir)?;
    match record.state {
        JournalState::Committed => recover_committed(journal_dir, record),
        JournalState::RolledBack | JournalState::Undone => {
            let _ = remove_undo_marker(journal_dir);
            Ok(RecoveryOutcome::AlreadyComplete {
                id: record.id,
                state: record.state,
            })
        }
        JournalState::Prepared => cleanup_prepared(journal_dir, record),
        JournalState::Committing => {
            if all_files_at_after_state(&record)? {
                finish_commit(journal_dir, record)
            } else {
                roll_back(journal_dir, record)
            }
        }
    }
}

/// 处理 `Committed` journal：识别被中断的 Undo 并补完，否则视为已完成。
fn recover_committed(
    journal_dir: &Path,
    record: ApplyRecord,
) -> Result<RecoveryOutcome, ApplyError> {
    if undo_marker_exists(journal_dir) || is_partial_undo_state(&record)? {
        let record = finish_undo(journal_dir, record)?;
        return Ok(RecoveryOutcome::Finished { record });
    }
    Ok(RecoveryOutcome::AlreadyComplete {
        id: record.id,
        state: JournalState::Committed,
    })
}

/// 判断 `Committed` 事务的工作区是否处于部分 Undo 状态：所有目标均在 before / after
/// 之一，且至少有一个目标只匹配 before（即 Undo 已恢复了一部分文件）。
fn is_partial_undo_state(record: &ApplyRecord) -> Result<bool, ApplyError> {
    let mut any_before_only = false;
    for file in &record.files {
        let target = record.workspace_root.join(&file.rel_path);
        let Ok(current) = current_hash(&target) else {
            return Ok(false);
        };
        let at_before = optional_hash_eq(file.before_sha256.as_deref(), current.as_deref());
        let at_after = optional_hash_eq(file.after_sha256.as_deref(), current.as_deref());
        if !at_before && !at_after {
            return Ok(false);
        }
        if at_before && !at_after {
            any_before_only = true;
        }
    }
    Ok(any_before_only)
}

/// 幂等补完被中断的 Undo，并写入 `Undone` journal、移除 Undo 标记。
fn finish_undo(journal_dir: &Path, mut record: ApplyRecord) -> Result<ApplyRecord, ApplyError> {
    let workspace_root = record.workspace_root.clone();
    log_cleanup_errors(remove_restore_temps(&workspace_root, &record));
    let mut errors = Vec::new();
    for index in (0..record.files.len()).rev() {
        let file = record.files[index].clone();
        if let Err(error) = finish_undo_one(journal_dir, &workspace_root, &record.id, &file, index)
        {
            errors.push(error);
        }
    }
    if !errors.is_empty() {
        return Err(ApplyError::RollbackFailed(format!(
            "undo recovery failed: {}",
            errors.join("; ")
        )));
    }
    remove_created_dirs(&workspace_root, &record.created_dirs);
    log_cleanup_errors(remove_restore_temps(&workspace_root, &record));
    record.state = JournalState::Undone;
    write_journal(journal_dir, &record)?;
    let _ = remove_undo_marker(journal_dir);
    Ok(record)
}

/// 补完单个文件的 Undo：已处于 before 跳过；处于 after 则从备份恢复 / 删除新建文件；
/// 处于两者之外拒绝覆盖。
fn finish_undo_one(
    journal_dir: &Path,
    workspace_root: &Path,
    record_id: &str,
    file: &crate::journal::AppliedFile,
    index: usize,
) -> Result<(), String> {
    let target = workspace_root.join(&file.rel_path);
    let current = current_hash(&target).map_err(|e| format!("{}: {e}", file.rel_path))?;
    if optional_hash_eq(file.before_sha256.as_deref(), current.as_deref()) {
        return Ok(());
    }
    if !optional_hash_eq(file.after_sha256.as_deref(), current.as_deref()) {
        return Err(format!(
            "{}: content matches neither before nor after state; refusing to overwrite",
            file.rel_path
        ));
    }
    if file.before_existed() {
        restore_file_from_backup(&target, journal_dir, file, record_id, index)
    } else {
        remove_file_force(&target)
            .map_err(|e| format!("{}: remove created file: {e}", file.rel_path))
    }
}

/// 补完提交：清理残留临时文件，标记所有文件为 done，写入 `Committed` journal。
fn finish_commit(
    journal_dir: &Path,
    mut record: ApplyRecord,
) -> Result<RecoveryOutcome, ApplyError> {
    let failures = remove_all_temps(&record.workspace_root, &record);
    for failure in failures {
        tracing::warn!("apply recovery: {failure}");
    }
    log_cleanup_errors(remove_restore_temps(&record.workspace_root, &record));
    for file in &mut record.files {
        file.done = true;
    }
    if record.completed_at_unix_ms.is_none() {
        record.completed_at_unix_ms = Some(now_unix_ms());
    }
    record.state = JournalState::Committed;
    write_journal(journal_dir, &record)?;
    let _ = remove_undo_marker(journal_dir);
    Ok(RecoveryOutcome::Finished { record })
}

/// 回滚中断的提交并写入 `RolledBack` journal。
fn roll_back(journal_dir: &Path, mut record: ApplyRecord) -> Result<RecoveryOutcome, ApplyError> {
    let workspace_root = record.workspace_root.clone();
    match rollback_record(&workspace_root, journal_dir, &mut record) {
        Ok(()) => {
            record.state = JournalState::RolledBack;
            write_journal(journal_dir, &record)?;
            let _ = remove_undo_marker(journal_dir);
            Ok(RecoveryOutcome::RolledBack { id: record.id })
        }
        Err(errors) => {
            let _ = write_journal(journal_dir, &record);
            Err(ApplyError::RollbackFailed(errors.join("; ")))
        }
    }
}

/// `Prepared` 状态的恢复：只清理暂存临时文件与本次创建的空目录，绝不触碰目标文件。
///
/// 即使某个目标已被外部修改（既非 before 也非 after），清理仍会成功并置 `RolledBack`，
/// 外部内容原样保留。
fn cleanup_prepared(
    journal_dir: &Path,
    mut record: ApplyRecord,
) -> Result<RecoveryOutcome, ApplyError> {
    let workspace_root = record.workspace_root.clone();
    let mut errors = remove_all_temps(&workspace_root, &record);
    errors.extend(remove_restore_temps(&workspace_root, &record));
    if !errors.is_empty() {
        return Err(ApplyError::RollbackFailed(format!(
            "prepared cleanup failed: {}",
            errors.join("; ")
        )));
    }
    remove_created_dirs(&workspace_root, &record.created_dirs);
    let _ = remove_undo_marker(journal_dir);
    record.state = JournalState::RolledBack;
    write_journal(journal_dir, &record)?;
    Ok(RecoveryOutcome::RolledBack { id: record.id })
}

/// 判断记录中所有目标当前是否均已达到 Apply 之后的状态。
fn all_files_at_after_state(record: &ApplyRecord) -> Result<bool, ApplyError> {
    for file in &record.files {
        let target = record.workspace_root.join(&file.rel_path);
        let current = match fs::read(&target) {
            Ok(bytes) => Some(sha256_hex(&bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(ApplyError::io(
                    format!("read {} during recovery", file.rel_path),
                    e,
                ));
            }
        };
        if !optional_hash_eq(file.after_sha256.as_deref(), current.as_deref()) {
            return Ok(false);
        }
    }
    Ok(true)
}
