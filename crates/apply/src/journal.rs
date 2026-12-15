//! Apply 记录与 journal 持久化（JSON，serde）。
//!
//! 每次 Apply 在调用方提供的 `journal_dir` 下写入：
//! - `journal.json`：本次事务记录（[`ApplyRecord`]），以 临时文件 + `sync_all` + 重命名
//!   原子更新；
//! - `backups/<idx>.bin`：被替换 / 删除文件的原始字节备份（同样 `sync_all`）。
//!
//! 应用层后续可把 [`ApplyRecord`] 存入 SQLite 作为 Apply History；备份与 journal 文件
//! 保留到用户不再需要 Undo 或由上层清理。

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ApplyError;
use crate::meta::{FileTimesRecord, write_file_synced};
use crate::plan::FileAction;

/// journal 文件名。
pub const JOURNAL_FILE_NAME: &str = "journal.json";
/// 备份子目录名。
pub const BACKUPS_DIR_NAME: &str = "backups";
/// Undo 进行中标记文件名（位于 journal 目录内）。
///
/// Undo 恢复文件之前先原子写入该标记；恢复过程（`Committed` + 标记）被崩溃中断时，
/// [`recover_incomplete`](crate::recover_incomplete) 与 [`undo`](crate::undo) 都据此
/// 幂等地完成剩余恢复，全部完成并写入 `Undone` 后删除标记。
pub const UNDO_MARKER_FILE_NAME: &str = "undo-in-progress.json";

/// Apply 事务状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalState {
    /// 备份与临时文件已就绪，尚未改动任何目标。
    Prepared,
    /// 正在逐个替换 / 删除目标。
    Committing,
    /// 全部目标已替换成功。
    Committed,
    /// 事务失败或崩溃后被回滚，工作区已恢复原状。
    RolledBack,
    /// 已通过 Undo 恢复原状。
    Undone,
}

impl JournalState {
    /// 是否为终态（`Committed` / `RolledBack` / `Undone`）。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JournalState::Committed | JournalState::RolledBack | JournalState::Undone
        )
    }
}

/// 单个文件在 Apply 事务中的记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedFile {
    /// 工作区相对路径。
    pub rel_path: String,
    /// 写入或删除。
    pub action: FileAction,
    /// Apply 之前的内容哈希；`None` 表示文件原本不存在。
    pub before_sha256: Option<String>,
    /// Apply 之后的内容哈希；`None` 表示文件被删除。
    pub after_sha256: Option<String>,
    /// 备份文件相对 `journal_dir` 的路径（例如 `backups/0.bin`）；原本不存在时为 `None`。
    pub backup_path: Option<String>,
    /// 备份文件的 SHA-256（与 `before_sha256` 相同，用于校验备份完整性）。
    pub backup_sha256: Option<String>,
    /// 原文件是否带只读属性（回滚 / Undo 恢复时回写）。
    pub original_readonly: bool,
    /// 原文件的访问 / 修改时间（替换时尝试保留，回滚 / Undo 恢复时回写）。
    pub original_times: FileTimesRecord,
    /// 暂存临时文件名（位于目标同目录）；删除操作或已完成的清理后为 `None`。
    pub temp_name: Option<String>,
    /// 该文件的重命名 / 删除是否已经完成（崩溃恢复据此与哈希双重判断）。
    pub done: bool,
}

impl AppliedFile {
    /// Apply 之前文件是否存在。
    pub fn before_existed(&self) -> bool {
        self.before_sha256.is_some()
    }

    /// Apply 之后文件是否存在（写入为 `true`，删除为 `false`）。
    pub fn after_exists(&self) -> bool {
        self.after_sha256.is_some()
    }
}

/// 一次 Apply 事务的完整记录，也是 journal 文件的内容。
///
/// 可序列化为 JSON 供上层持久化到 SQLite（Apply History）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRecord {
    /// 事务唯一标识。
    pub id: String,
    /// 工作区根目录。
    pub workspace_root: PathBuf,
    /// 来源 Review Session 标识（普通字符串）。
    pub session_id: Option<String>,
    /// 来源 Version 标识（普通字符串）。
    pub version_id: Option<String>,
    /// 当前事务状态。
    pub state: JournalState,
    /// 事务开始时间（Unix 毫秒）。
    pub created_at_unix_ms: u64,
    /// 事务提交完成时间（Unix 毫秒）；未提交时为 `None`。
    pub completed_at_unix_ms: Option<u64>,
    /// Apply 期间新建的父目录（相对工作区根，按父 → 子顺序）；回滚 / Undo 时若为空则删除。
    pub created_dirs: Vec<String>,
    /// 逐文件记录，顺序与计划一致。
    pub files: Vec<AppliedFile>,
}

/// journal 文件路径。
pub(crate) fn journal_path(journal_dir: &Path) -> PathBuf {
    journal_dir.join(JOURNAL_FILE_NAME)
}

/// 尽力同步目录项变化（Windows 上无法通过 `std` 打开目录句柄 fsync，故为空操作）。
pub(crate) fn sync_dir_best_effort(_dir: &Path) {}

/// 原子写入 journal：先写 `journal.json.tmp` 并 `sync_all`，再重命名覆盖。
pub(crate) fn write_journal(journal_dir: &Path, record: &ApplyRecord) -> Result<(), ApplyError> {
    fs::create_dir_all(journal_dir).map_err(|e| ApplyError::io("create journal dir", e))?;
    let bytes = serde_json::to_vec(record)
        .map_err(|e| ApplyError::Journal(format!("serialize journal: {e}")))?;
    let target = journal_path(journal_dir);
    let temp = journal_dir.join(format!("{JOURNAL_FILE_NAME}.tmp"));
    write_file_synced(&temp, &bytes, None).map_err(|e| ApplyError::io("write journal temp", e))?;
    fs::rename(&temp, &target).map_err(|e| ApplyError::io("rename journal into place", e))?;
    sync_dir_best_effort(journal_dir);
    Ok(())
}

/// 读取并反序列化 journal；文件不存在返回 [`ApplyError::Journal`]。
pub(crate) fn read_journal(journal_dir: &Path) -> Result<ApplyRecord, ApplyError> {
    let path = journal_path(journal_dir);
    let bytes = fs::read(&path)
        .map_err(|e| ApplyError::Journal(format!("read journal {}: {e}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ApplyError::Journal(format!("corrupt journal {}: {e}", path.display())))
}

/// 若 `journal_dir` 中存在 journal 则读取，否则返回 `Ok(None)`。
///
/// 供应用启动时枚举 Apply History / 触发 [`recover_incomplete`](crate::recover_incomplete)。
pub fn load_record(journal_dir: &Path) -> Result<Option<ApplyRecord>, ApplyError> {
    if !journal_path(journal_dir).is_file() {
        return Ok(None);
    }
    read_journal(journal_dir).map(Some)
}

/// 解析并校验备份文件路径（必须位于 `journal_dir` 之内）。
pub(crate) fn resolve_backup(journal_dir: &Path, backup_rel: &str) -> Result<PathBuf, ApplyError> {
    let relative = Path::new(backup_rel);
    let mut normal_count = 0usize;
    for component in relative.components() {
        match component {
            Component::Normal(_) => normal_count += 1,
            _ => {
                return Err(ApplyError::Journal(format!(
                    "invalid backup path `{backup_rel}`"
                )));
            }
        }
    }
    if normal_count == 0 {
        return Err(ApplyError::Journal(format!(
            "invalid backup path `{backup_rel}`"
        )));
    }
    Ok(journal_dir.join(relative))
}

/// 备份文件的相对路径（例如 `backups/3.bin`）。
pub(crate) fn backup_rel_path(index: usize) -> String {
    format!("{BACKUPS_DIR_NAME}/{index}.bin")
}

/// 把字节写入 `journal_dir/backups/<index>.bin` 并同步。
pub(crate) fn write_backup(
    journal_dir: &Path,
    index: usize,
    bytes: &[u8],
) -> Result<String, ApplyError> {
    let rel = backup_rel_path(index);
    let path = resolve_backup(journal_dir, &rel)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ApplyError::io("create backup dir", e))?;
    }
    write_file_synced(&path, bytes, None).map_err(|e| ApplyError::io("write backup", e))?;
    Ok(rel)
}

/// Undo 进行中标记文件的路径。
pub(crate) fn undo_marker_path(journal_dir: &Path) -> PathBuf {
    journal_dir.join(UNDO_MARKER_FILE_NAME)
}

/// journal 目录中是否存在 Undo 进行中标记。
pub(crate) fn undo_marker_exists(journal_dir: &Path) -> bool {
    undo_marker_path(journal_dir).is_file()
}

/// 原子写入 Undo 进行中标记（先写临时文件并同步，再重命名）。
///
/// 标记内容记录事务 ID，便于排查；恢复逻辑只需确认标记文件存在。
pub(crate) fn write_undo_marker(journal_dir: &Path, id: &str) -> Result<(), ApplyError> {
    let bytes = serde_json::json!({ "id": id }).to_string().into_bytes();
    let target = undo_marker_path(journal_dir);
    let temp = journal_dir.join(format!("{UNDO_MARKER_FILE_NAME}.tmp"));
    write_file_synced(&temp, &bytes, None).map_err(|e| ApplyError::io("write undo marker", e))?;
    fs::rename(&temp, &target).map_err(|e| ApplyError::io("rename undo marker into place", e))?;
    sync_dir_best_effort(journal_dir);
    Ok(())
}

/// 删除 Undo 进行中标记（不存在视为成功）。
pub(crate) fn remove_undo_marker(journal_dir: &Path) -> Result<(), ApplyError> {
    match fs::remove_file(undo_marker_path(journal_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ApplyError::io("remove undo marker", e)),
    }
}
