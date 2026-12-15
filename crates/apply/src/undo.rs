//! Apply Undo：校验每个文件仍等于 Apply 后的哈希，然后事务性地从备份恢复原状。

use std::fs;
use std::path::Path;

use crate::error::ApplyError;
use crate::hash::{hash_eq, sha256_hex};
use crate::journal::{AppliedFile, ApplyRecord, JournalState, read_journal, write_journal};
use crate::meta::{remove_file_force, restore_file_atomic, restore_temp_name};
use crate::restore::{remove_created_dirs, restore_file_from_backup};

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
/// - 撤销前校验每个文件的当前 SHA-256 等于记录中的 `after_sha256`（或删除操作时文件
///   确实不存在）。只要**任一文件**在 Apply 之后被修改 / 缺失 / 出现，就返回
///   [`ApplyError::UndoConflict`]，**不修改任何文件**，绝不覆盖外部修改。
/// - 恢复过程中若某个文件失败，会把已恢复的文件补偿回 Apply 之后的内容，再返回错误
///   （补偿失败时返回 [`ApplyError::RollbackFailed`]）。
/// - 同一 `journal_dir` 只能由同一条 [`ApplyRecord`] 撤销；journal 状态必须为 `Committed`。
pub fn undo(record: &ApplyRecord, journal_dir: &Path) -> Result<UndoReport, ApplyError> {
    let mut journal = read_journal(journal_dir)?;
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
    let workspace_root = journal.workspace_root.clone();
    let snapshots = verify_after_state(&workspace_root, &journal)?;
    restore_before_state(&workspace_root, journal_dir, &journal, &snapshots)?;
    remove_created_dirs(&workspace_root, &journal.created_dirs);
    journal.state = JournalState::Undone;
    write_journal(journal_dir, &journal)?;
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

/// 校验所有文件的当前内容仍等于 Apply 之后的状态，并返回每个文件的当前字节快照
/// （`None` 表示 Apply 后应为删除状态）。任一不匹配返回 [`ApplyError::UndoConflict`]。
fn verify_after_state(
    workspace_root: &Path,
    journal: &ApplyRecord,
) -> Result<Vec<Option<Vec<u8>>>, ApplyError> {
    let mut mismatched = Vec::new();
    let mut snapshots = Vec::with_capacity(journal.files.len());
    for file in &journal.files {
        let target = workspace_root.join(&file.rel_path);
        let current = match fs::read(&target) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(ApplyError::io(
                    format!("read {} before undo", file.rel_path),
                    e,
                ));
            }
        };
        let actual_hash = current.as_deref().map(sha256_hex);
        if !matches_after(file, actual_hash.as_deref()) {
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

/// 判断当前哈希是否与记录的 Apply 之后状态一致。
fn matches_after(file: &AppliedFile, actual_hash: Option<&str>) -> bool {
    match (file.after_sha256.as_deref(), actual_hash) {
        (Some(expected), Some(actual)) => hash_eq(expected, actual),
        (None, None) => true,
        _ => false,
    }
}

/// 逆序恢复每个文件为 Apply 之前的状态；失败时补偿回 Apply 之后的状态。
fn restore_before_state(
    workspace_root: &Path,
    journal_dir: &Path,
    journal: &ApplyRecord,
    snapshots: &[Option<Vec<u8>>],
) -> Result<(), ApplyError> {
    let mut restored = Vec::with_capacity(journal.files.len());
    for index in (0..journal.files.len()).rev() {
        let file = &journal.files[index];
        let target = workspace_root.join(&file.rel_path);
        let result = if file.before_existed() {
            restore_file_from_backup(&target, journal_dir, file, index)
        } else {
            remove_file_force(&target)
                .map_err(|e| format!("{}: remove created file: {e}", file.rel_path))
        };
        if let Err(message) = result {
            let compensation = compensate_undo(workspace_root, journal, &restored, snapshots);
            if compensation.is_empty() {
                return Err(ApplyError::RestoreFailed(format!("undo failed: {message}")));
            }
            return Err(ApplyError::RollbackFailed(format!(
                "undo failed: {message}; compensation errors: {}",
                compensation.join("; ")
            )));
        }
        restored.push(index);
    }
    Ok(())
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
                &restore_temp_name(index),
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
