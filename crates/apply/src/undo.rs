//! Apply Undo：校验每个文件仍处于 Apply 记录中的 before / after 状态，然后事务性地从
//! 备份恢复原状；恢复开始前写入 Undo 进行中标记，使崩溃后的恢复可幂等补完。

use std::fs;
use std::path::Path;

use crate::error::ApplyError;
use crate::hash::{optional_hash_eq, sha256_hex};
use crate::journal::{
    AppliedFile, ApplyRecord, JournalState, read_journal, remove_undo_marker, undo_marker_exists,
    write_journal, write_undo_marker,
};
use crate::meta::{remove_file_force, restore_file_atomic, restore_temp_name_for};
use crate::restore::{
    current_hash, log_cleanup_errors, remove_created_dirs, remove_restore_temps,
    restore_file_from_backup,
};

/// Undo 成功后的报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoReport {
    /// 被撤销的事务 ID。
    pub id: String,
    /// 撤销后的 journal 状态（恒为 [`JournalState::Undone`]）。
    pub state: JournalState,
    /// 实际恢复或删除的文件相对路径（顺序与记录一致）。
    pub restored_files: Vec<String>,
}

/// 撤销一次已提交的 Apply：先把每个文件恢复为 Apply 之前的状态（原始内容与元数据，
/// 原本不存在的文件删除，本次创建的空目录删除），并将 journal 置为 `Undone`。
///
/// 安全性：
/// - 撤销前校验每个文件的当前内容必须处于记录中的 before 或 after 状态。只要任一文件
///   处于**两者之外**（Apply 之后被外部修改 / 缺失 / 出现），就返回
///   [`ApplyError::UndoConflict`]，**不修改任何文件**，绝不覆盖外部修改。
/// - 已处于 before 状态的文件（例如上一次 Undo 崩溃前已恢复完成）会跳过而不重写，
///   因此对部分完成的 Undo 可以安全重试并补完剩余文件。
/// - 修改任何文件之前先原子写入 `undo-in-progress.json` 标记；恢复过程中出错且补偿
///   成功时移除标记并返回错误；补偿失败时保留标记，供启动恢复继续补完 Undo。
/// - 同一 `journal_dir` 只能由同一条 [`ApplyRecord`] 撤销；journal 状态必须为 `Committed`。
pub fn undo(record: &ApplyRecord, journal_dir: &Path) -> Result<UndoReport, ApplyError> {
    let mut journal = read_journal(journal_dir)?;
    verify_undo_journal(record, &journal)?;
    let workspace_root = journal.workspace_root.clone();
    let snapshots = validate_undo_state(&workspace_root, &journal)?;
    if !undo_marker_exists(journal_dir) {
        write_undo_marker(journal_dir, &journal.id)?;
    }
    if let Err(error) = restore_before_state(&workspace_root, journal_dir, &journal, &snapshots) {
        log_cleanup_errors(remove_restore_temps(&workspace_root, &journal));
        if matches!(error, ApplyError::RestoreFailed(_)) {
            let _ = remove_undo_marker(journal_dir);
        }
        return Err(error);
    }
    remove_created_dirs(&workspace_root, &journal.created_dirs);
    log_cleanup_errors(remove_restore_temps(&workspace_root, &journal));
    journal.state = JournalState::Undone;
    write_journal(journal_dir, &journal)?;
    let _ = remove_undo_marker(journal_dir);
    let restored_files = journal
        .files
        .iter()
        .map(|file| file.rel_path.clone())
        .collect();
    Ok(UndoReport {
        id: journal.id.clone(),
        state: JournalState::Undone,
        restored_files,
    })
}

/// 校验 journal 与调用方记录匹配且处于可撤销的 `Committed` 状态。
fn verify_undo_journal(record: &ApplyRecord, journal: &ApplyRecord) -> Result<(), ApplyError> {
    if journal.id != record.id {
        return Err(ApplyError::InvalidState(format!(
            "journal id `{}` does not match record id `{}`",
            journal.id, record.id
        )));
    }
    if journal.workspace_root != record.workspace_root {
        return Err(ApplyError::InvalidState(
            "record workspace root does not match journal workspace root".to_owned(),
        ));
    }
    if journal.state != JournalState::Committed {
        return Err(ApplyError::InvalidState(format!(
            "cannot undo journal in state `{:?}`",
            journal.state
        )));
    }
    Ok(())
}

/// 校验所有文件的当前内容处于 before 或 after 状态，并返回每个文件的当前字节快照
/// （补偿时用于恢复 after 内容）。任一文件处于两者之外返回 [`ApplyError::UndoConflict`]。
fn validate_undo_state(
    workspace_root: &Path,
    journal: &ApplyRecord,
) -> Result<Vec<Option<Vec<u8>>>, ApplyError> {
    let mut mismatched = Vec::new();
    let mut snapshots = Vec::with_capacity(journal.files.len());
    for file in &journal.files {
        let target = workspace_root.join(&file.rel_path);
        let current = read_target_bytes(&target, &file.rel_path)?;
        let actual_hash = current.as_deref().map(sha256_hex);
        if !matches_before_or_after(file, actual_hash.as_deref()) {
            mismatched.push(file.rel_path.clone());
        }
        snapshots.push(current);
    }
    if mismatched.is_empty() {
        Ok(snapshots)
    } else {
        Err(ApplyError::UndoConflict { files: mismatched })
    }
}

/// 读取目标当前字节；不存在返回 `Ok(None)`。
fn read_target_bytes(target: &Path, rel_path: &str) -> Result<Option<Vec<u8>>, ApplyError> {
    match fs::read(target) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ApplyError::io(format!("read {rel_path} before undo"), e)),
    }
}

/// 当前哈希是否与记录的 before 或 after 任一状态一致。
fn matches_before_or_after(file: &AppliedFile, actual_hash: Option<&str>) -> bool {
    optional_hash_eq(file.before_sha256.as_deref(), actual_hash)
        || optional_hash_eq(file.after_sha256.as_deref(), actual_hash)
}

/// 逆序恢复每个文件为 Apply 之前的状态；跳过已处于 before 状态的文件，失败时补偿回
/// Apply 之后的状态。成功返回 `Ok(())`。
fn restore_before_state(
    workspace_root: &Path,
    journal_dir: &Path,
    journal: &ApplyRecord,
    snapshots: &[Option<Vec<u8>>],
) -> Result<(), ApplyError> {
    let mut restored = Vec::with_capacity(journal.files.len());
    for index in (0..journal.files.len()).rev() {
        let file = &journal.files[index];
        let result = restore_undo_one(workspace_root, journal_dir, journal, file, index);
        match result {
            Ok(changed) => {
                if changed {
                    restored.push(index);
                }
            }
            Err(message) => {
                let compensation = compensate_undo(workspace_root, journal, &restored, snapshots);
                if compensation.is_empty() {
                    return Err(ApplyError::RestoreFailed(format!("undo failed: {message}")));
                }
                return Err(ApplyError::RollbackFailed(format!(
                    "undo failed: {message}; compensation errors: {}",
                    compensation.join("; ")
                )));
            }
        }
    }
    Ok(())
}

/// 恢复单个文件：已处于 before 状态返回 `Ok(false)`（不重写）；处于 after 状态则恢复
/// 并返回 `Ok(true)`；处于两者之外返回错误（拒绝覆盖）。
fn restore_undo_one(
    workspace_root: &Path,
    journal_dir: &Path,
    journal: &ApplyRecord,
    file: &AppliedFile,
    index: usize,
) -> Result<bool, String> {
    let target = workspace_root.join(&file.rel_path);
    let current = current_hash(&target).map_err(|e| format!("{}: {e}", file.rel_path))?;
    let before = file.before_sha256.as_deref();
    let after = file.after_sha256.as_deref();
    if optional_hash_eq(before, current.as_deref()) {
        return Ok(false);
    }
    if !optional_hash_eq(after, current.as_deref()) {
        return Err(format!(
            "{}: content changed during undo; refusing to overwrite",
            file.rel_path
        ));
    }
    if file.before_existed() {
        restore_file_from_backup(&target, journal_dir, file, &journal.id, index)?;
    } else {
        remove_file_force(&target)
            .map_err(|e| format!("{}: remove created file: {e}", file.rel_path))?;
    }
    Ok(true)
}

/// 把已经恢复为 before 的文件补偿回 after 状态；返回补偿错误列表。
fn compensate_undo(
    workspace_root: &Path,
    journal: &ApplyRecord,
    restored: &[usize],
    snapshots: &[Option<Vec<u8>>],
) -> Vec<String> {
    let mut errors = Vec::new();
    for &index in restored.iter().rev() {
        let file = &journal.files[index];
        let target = workspace_root.join(&file.rel_path);
        let result = match snapshots.get(index).and_then(Option::as_deref) {
            Some(bytes) => restore_file_atomic(
                &target,
                bytes,
                Some(&file.original_times),
                false,
                &restore_temp_name_for(&journal.id, index),
            ),
            None => {
                remove_file_force(&target).map_err(|e| format!("remove {}: {e}", file.rel_path))
            }
        };
        if let Err(message) = result {
            errors.push(format!("{}: {message}", file.rel_path));
        }
    }
    errors
}
