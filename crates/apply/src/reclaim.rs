//! 回收已结束 Apply 事务的 journal 与备份目录（RQ-15）。
//!
//! 备份与 journal 是 Undo 的数据来源，`rw-apply` 不会自动删除它们；调用方（服务层 /
//! 启动恢复 / 历史保留策略）决定何时回收。

use std::fs;
use std::path::Path;

use crate::error::ApplyError;
use crate::journal::{JournalState, journal_path, read_journal};

/// [`reclaim_journal`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReclaimOutcome {
    /// 目录中没有 journal 文件，未做任何修改（可用
    /// [`reclaim_orphan_journal_dir`] 清理仅含残留文件的目录）。
    NoJournal,
    /// 已整体删除 journal 与备份目录。
    Reclaimed {
        /// 被回收的事务 ID。
        id: String,
        /// 回收时 journal 的终态。
        state: JournalState,
    },
}

/// 回收一个已结束事务的 journal 与备份：整体删除 `journal_dir`（含 `journal.json`、
/// `backups/` 与残留临时文件）。
///
/// 只允许终态（`Committed` / `RolledBack` / `Undone`）；`Prepared` / `Committing` 先调用
/// [`recover_incomplete`](crate::recover_incomplete) 处理。`Committed` 事务仍可支持
/// Undo——**由调用方决定何时放弃该能力**；`RolledBack` 与 `Undone` 事务可安全回收。
/// 目录中不存在 `journal.json` 时返回 [`ReclaimOutcome::NoJournal`] 且不删除目录。
pub fn reclaim_journal(journal_dir: &Path) -> Result<ReclaimOutcome, ApplyError> {
    if !journal_path(journal_dir).is_file() {
        return Ok(ReclaimOutcome::NoJournal);
    }
    let record = read_journal(journal_dir)?;
    if !record.state.is_terminal() {
        return Err(ApplyError::InvalidState(format!(
            "cannot reclaim journal in state `{:?}`; run recover_incomplete first",
            record.state
        )));
    }
    remove_journal_directory(journal_dir)?;
    Ok(ReclaimOutcome::Reclaimed {
        id: record.id,
        state: record.state,
    })
}

/// 清理没有 `journal.json` 的 Apply 目录（例如崩溃于写入首个 journal 之前、仅留下空
/// 目录或临时文件的残留）。存在 journal 时拒绝删除并返回 `Ok(false)`。
///
/// 返回是否删除了目录。
pub fn reclaim_orphan_journal_dir(journal_dir: &Path) -> Result<bool, ApplyError> {
    if !journal_dir.is_dir() {
        return Ok(false);
    }
    if journal_path(journal_dir).exists() {
        return Ok(false);
    }
    match fs::remove_dir_all(journal_dir) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(ApplyError::io("remove orphan journal directory", e)),
    }
}

/// 删除整个 journal 目录（不存在视为成功）。
fn remove_journal_directory(journal_dir: &Path) -> Result<(), ApplyError> {
    match fs::remove_dir_all(journal_dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ApplyError::io("remove journal directory", e)),
    }
}
