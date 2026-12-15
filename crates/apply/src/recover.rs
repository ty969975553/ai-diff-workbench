//! 崩溃恢复：根据 journal 与哈希校验，把中断的 Apply 事务补完为 `Committed` 或回滚为
//! `RolledBack`。
//!
//! 应用启动时可对每个 Apply journal 目录调用 [`recover_incomplete`]。恢复不会盲目信任
//! `done` 标记：逐个文件比对当前内容哈希与记录的 before / after 哈希。

use std::fs;
use std::path::Path;

use crate::error::ApplyError;
use crate::hash::{optional_hash_eq, sha256_hex};
use crate::journal::{ApplyRecord, JournalState, journal_path, read_journal, write_journal};
use crate::meta::now_unix_ms;
use crate::restore::{remove_all_temps, rollback_record};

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
    /// 中断的事务实际已替换全部文件，已补记为 `Committed`。
    Finished {
        /// 补全后的完整记录。
        record: ApplyRecord,
    },
}

/// 检查并收尾一个可能因崩溃而中断的 Apply journal。
///
/// - 无 journal：返回 [`RecoveryOutcome::NoJournal`]。
/// - `Committed` / `RolledBack` / `Undone`：原样返回 [`RecoveryOutcome::AlreadyComplete`]。
/// - `Prepared`：尚未改动任何目标，清理临时文件与新建空目录并置 `RolledBack`。
/// - `Committing`：逐个比对目标当前哈希——
///   - 若**所有**目标都已是 Apply 之后的期望状态（写入内容哈希一致 / 删除目标不存在），
///     说明重命名实际已完成，补记 `done` 并置 `Committed`，返回
///     [`RecoveryOutcome::Finished`]；
///   - 否则回滚（已生效的文件从备份恢复、校验备份哈希；新建文件删除；清理临时文件与
///     空目录）并置 `RolledBack`，返回 [`RecoveryOutcome::RolledBack`]。
///
/// 任何目标内容既非 before 也非 after 时拒绝覆盖并返回 [`ApplyError::RollbackFailed`]。
pub fn recover_incomplete(journal_dir: &Path) -> Result<RecoveryOutcome, ApplyError> {
    if !journal_path(journal_dir).is_file() {
        return Ok(RecoveryOutcome::NoJournal);
    }
    let record = read_journal(journal_dir)?;
    match record.state {
        JournalState::Committed | JournalState::RolledBack | JournalState::Undone => {
            Ok(RecoveryOutcome::AlreadyComplete {
                id: record.id,
                state: record.state,
            })
        }
        JournalState::Prepared => roll_back(journal_dir, record),
        JournalState::Committing => {
            if all_files_at_after_state(&record)? {
                finish_commit(journal_dir, record)
            } else {
                roll_back(journal_dir, record)
            }
        }
    }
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

/// 补记提交完成：清理残留临时文件，标记所有文件为 done，写入 `Committed` journal。
fn finish_commit(
    journal_dir: &Path,
    mut record: ApplyRecord,
) -> Result<RecoveryOutcome, ApplyError> {
    let failures = remove_all_temps(&record.workspace_root, &record);
    for failure in failures {
        tracing::warn!("apply recovery: {failure}");
    }
    for file in &mut record.files {
        file.done = true;
    }
    if record.completed_at_unix_ms.is_none() {
        record.completed_at_unix_ms = Some(now_unix_ms());
    }
    record.state = JournalState::Committed;
    write_journal(journal_dir, &record)?;
    Ok(RecoveryOutcome::Finished { record })
}

/// 回滚中断的事务并写入 `RolledBack` journal。
fn roll_back(journal_dir: &Path, mut record: ApplyRecord) -> Result<RecoveryOutcome, ApplyError> {
    let workspace_root = record.workspace_root.clone();
    match rollback_record(&workspace_root, journal_dir, &mut record) {
        Ok(()) => {
            record.state = JournalState::RolledBack;
            write_journal(journal_dir, &record)?;
            Ok(RecoveryOutcome::RolledBack { id: record.id })
        }
        Err(errors) => {
            let _ = write_journal(journal_dir, &record);
            Err(ApplyError::RollbackFailed(errors.join("; ")))
        }
    }
}
