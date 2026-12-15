//! 回滚 / 恢复辅助：按记录把目标恢复到原始内容，并在恢复前用哈希校验当前状态，
//! 拒绝覆盖既非 before 也非 after 的外部内容。

use std::fs;
use std::path::Path;

use crate::error::ApplyError;
use crate::hash::{optional_hash_eq, sha256_hex};
use crate::journal::{AppliedFile, ApplyRecord, resolve_backup};
use crate::meta::{remove_file_force, restore_file_atomic, restore_temp_name_for};

/// 读取目标当前内容的 SHA-256；文件不存在返回 `Ok(None)`。
pub(crate) fn current_hash(target: &Path) -> Result<Option<String>, ApplyError> {
    match fs::read(target) {
        Ok(bytes) => Ok(Some(sha256_hex(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ApplyError::io(
            format!("read {} for hash check", target.display()),
            e,
        )),
    }
}

/// 读取备份内容并校验其哈希与记录中的 `before_sha256` / `backup_sha256` 一致。
pub(crate) fn load_verified_backup(
    journal_dir: &Path,
    file: &AppliedFile,
) -> Result<Vec<u8>, String> {
    let backup_rel = file
        .backup_path
        .as_deref()
        .ok_or_else(|| format!("{}: missing backup path", file.rel_path))?;
    let backup_path =
        resolve_backup(journal_dir, backup_rel).map_err(|e| format!("{}: {e}", file.rel_path))?;
    let bytes = fs::read(&backup_path).map_err(|e| {
        format!(
            "{}: read backup {}: {e}",
            file.rel_path,
            backup_path.display()
        )
    })?;
    let actual = sha256_hex(&bytes);
    let expected_before = file
        .before_sha256
        .as_deref()
        .ok_or_else(|| format!("{}: before hash missing for backup", file.rel_path))?;
    if !actual.eq_ignore_ascii_case(expected_before) {
        return Err(format!(
            "{}: backup hash {actual} does not match recorded {expected_before}",
            file.rel_path
        ));
    }
    if let Some(expected_backup) = file.backup_sha256.as_deref()
        && !actual.eq_ignore_ascii_case(expected_backup)
    {
        return Err(format!(
            "{}: backup hash {actual} does not match backup_sha256 {expected_backup}",
            file.rel_path
        ));
    }
    Ok(bytes)
}

/// 从备份恢复单个原本存在的文件（写确定性临时文件 + 重命名 + 回写时间戳与只读属性）。
pub(crate) fn restore_file_from_backup(
    target: &Path,
    journal_dir: &Path,
    file: &AppliedFile,
    record_id: &str,
    seq: usize,
) -> Result<(), String> {
    let bytes = load_verified_backup(journal_dir, file)?;
    let temp_name = restore_temp_name_for(record_id, seq);
    restore_file_atomic(
        target,
        &bytes,
        Some(&file.original_times),
        file.original_readonly,
        &temp_name,
    )
}

/// 删除临时暂存文件（若仍存在）；返回错误描述。
fn remove_temp_file(target: &Path, file: &AppliedFile) -> Result<(), String> {
    let Some(temp_name) = file.temp_name.as_deref() else {
        return Ok(());
    };
    let parent = target
        .parent()
        .ok_or_else(|| format!("{}: no parent directory", file.rel_path))?;
    remove_file_force(&parent.join(temp_name))
        .map_err(|e| format!("{}: remove temp {temp_name}: {e}", file.rel_path))
}

/// 把单个目标恢复为 Apply 之前的状态（要求当前内容等于 before 或 after）。
fn rollback_one(
    workspace_root: &Path,
    journal_dir: &Path,
    record_id: &str,
    file: &AppliedFile,
    seq: usize,
) -> Result<(), String> {
    let target = workspace_root.join(&file.rel_path);
    let current = current_hash(&target).map_err(|e| format!("{}: {e}", file.rel_path))?;
    let before = file.before_sha256.as_deref();
    let after = file.after_sha256.as_deref();
    if optional_hash_eq(before, current.as_deref()) {
        return Ok(());
    }
    if !optional_hash_eq(after, current.as_deref()) {
        return Err(format!(
            "{}: content matches neither before nor after state; refusing to overwrite",
            file.rel_path
        ));
    }
    if file.before_existed() {
        restore_file_from_backup(&target, journal_dir, file, record_id, seq)
    } else {
        remove_file_force(&target)
            .map_err(|e| format!("{}: remove created file: {e}", file.rel_path))
    }
}

/// 逆序回滚记录中的全部文件：已替换的从备份恢复，新建的删除，并清理临时文件与空目录。
///
/// 每个目标先与记录的 before / after 哈希比对；两者都不匹配说明发生了外部修改，
/// 拒绝覆盖并记入错误列表。全部成功返回 `Ok(())`，否则返回每个失败文件的原因。
///
/// 用于崩溃恢复（`Committing` journal 回滚），因此检查所有文件而不只看 `done`。
pub(crate) fn rollback_record(
    workspace_root: &Path,
    journal_dir: &Path,
    record: &mut ApplyRecord,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for index in (0..record.files.len()).rev() {
        let file = record.files[index].clone();
        let target = workspace_root.join(&file.rel_path);
        if let Err(error) = rollback_one(workspace_root, journal_dir, &record.id, &file, index) {
            errors.push(error);
        } else {
            record.files[index].done = false;
        }
        if let Err(error) = remove_temp_file(&target, &file) {
            errors.push(error);
        }
    }
    remove_created_dirs(workspace_root, &record.created_dirs);
    log_cleanup_errors(remove_restore_temps(workspace_root, record));
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 回滚本次进程内已经生效（`done == true`）的文件；未生效的目标绝不触碰。
///
/// 用于提交阶段的失败回滚：如果某个尚未处理的目标已被外部修改（例如检测到 TOCTOU
/// 后返回 [`ApplyError::ExternalModification`](crate::ApplyError::ExternalModification)），
/// 该目标不在已生效集合内，回滚只恢复之前已替换的文件，完整保留用户的外部内容。
pub(crate) fn rollback_applied(
    workspace_root: &Path,
    journal_dir: &Path,
    record: &mut ApplyRecord,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for index in (0..record.files.len()).rev() {
        let file = record.files[index].clone();
        let target = workspace_root.join(&file.rel_path);
        if file.done {
            match rollback_one(workspace_root, journal_dir, &record.id, &file, index) {
                Ok(()) => record.files[index].done = false,
                Err(error) => errors.push(error),
            }
        }
        if let Err(error) = remove_temp_file(&target, &file) {
            errors.push(error);
        }
    }
    remove_created_dirs(workspace_root, &record.created_dirs);
    log_cleanup_errors(remove_restore_temps(workspace_root, record));
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 清理全部暂存临时文件；返回错误描述列表（用于提交完成 / 恢复完成后的收尾）。
pub(crate) fn remove_all_temps(workspace_root: &Path, record: &ApplyRecord) -> Vec<String> {
    let mut errors = Vec::new();
    for file in &record.files {
        let target = workspace_root.join(&file.rel_path);
        if let Err(error) = remove_temp_file(&target, file) {
            errors.push(error);
        }
    }
    errors
}

/// 清理 Undo / 回滚可能残留的确定性恢复临时文件；返回错误描述列表。
pub(crate) fn remove_restore_temps(workspace_root: &Path, record: &ApplyRecord) -> Vec<String> {
    let mut errors = Vec::new();
    for (index, file) in record.files.iter().enumerate() {
        let target = workspace_root.join(&file.rel_path);
        let Some(parent) = target.parent() else {
            continue;
        };
        let temp = parent.join(restore_temp_name_for(&record.id, index));
        if let Err(e) = remove_file_force(&temp) {
            errors.push(format!(
                "{}: remove restore temp {}: {e}",
                file.rel_path,
                temp.display()
            ));
        }
    }
    errors
}

/// 尽力记录清理错误到日志（清理失败不改变主操作结果）。
pub(crate) fn log_cleanup_errors(errors: Vec<String>) {
    for error in errors {
        tracing::warn!("apply cleanup: {error}");
    }
}

/// 逆序删除 Apply 期间创建的空父目录（非空目录保留）。
pub(crate) fn remove_created_dirs(workspace_root: &Path, created_dirs: &[String]) {
    for dir in created_dirs.iter().rev() {
        let path = workspace_root.join(dir);
        let _ = fs::remove_dir(path);
    }
}
