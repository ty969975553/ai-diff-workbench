//! 文件元数据辅助：时间戳、只读属性与原子恢复写入。
//!
//! 在 Windows 上 `std::fs::rename` 替换目标时保留的是**临时文件**的属性、ACL 与时间戳，
//! 因此暂存临时文件在重命名前需要复制目标的时间戳。`std` 无法复制 ACL / ADS /
//! 创建时间，这些元数据在 Apply 后会变为临时文件（继承自父目录）的值——见 crate 文档。

use std::fs::{self, FileTimes, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// 捕获到的文件时间戳（Unix 纪元起的纳秒数）。
///
/// 用于在替换 / 回滚 / Undo 时恢复目标文件的访问时间与修改时间。创建时间无法通过
/// `std` 设置，不在保留范围内。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FileTimesRecord {
    /// 访问时间（Unix 纳秒）；不可表示时为 `None`。
    pub accessed_ns: Option<u64>,
    /// 修改时间（Unix 纳秒）；不可表示时为 `None`。
    pub modified_ns: Option<u64>,
}

impl FileTimesRecord {
    /// 从文件元数据捕获访问时间与修改时间。
    pub fn from_metadata(metadata: &fs::Metadata) -> Self {
        FileTimesRecord {
            accessed_ns: metadata.accessed().ok().and_then(system_time_to_ns),
            modified_ns: metadata.modified().ok().and_then(system_time_to_ns),
        }
    }

    /// 转换为 `std::fs::FileTimes`；两个时间都缺失时返回 `None`。
    pub fn to_file_times(&self) -> Option<FileTimes> {
        let accessed = self.accessed_ns.map(ns_to_system_time);
        let modified = self.modified_ns.map(ns_to_system_time);
        if accessed.is_none() && modified.is_none() {
            return None;
        }
        let mut times = FileTimes::new();
        if let Some(value) = accessed {
            times = times.set_accessed(value);
        }
        if let Some(value) = modified {
            times = times.set_modified(value);
        }
        Some(times)
    }
}

/// 将 `SystemTime` 转为 Unix 纳秒；早于纪元时返回 `None`。
fn system_time_to_ns(time: SystemTime) -> Option<u64> {
    let nanos = time.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    u64::try_from(nanos).ok()
}

/// 由 Unix 纳秒重建 `SystemTime`（溢出时饱和到 `u64::MAX` 纳秒）。
fn ns_to_system_time(ns: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(ns)
}

/// 当前 Unix 毫秒时间戳（用于 Apply 记录）。
pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 清除只读属性（仅当文件存在且当前只读）。
pub(crate) fn clear_readonly(path: &Path) -> std::io::Result<()> {
    let metadata = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if metadata.permissions().readonly() {
        set_readonly(path, false)?;
    }
    Ok(())
}

/// 设置只读属性。
pub(crate) fn set_readonly(path: &Path, readonly: bool) -> std::io::Result<()> {
    let metadata = fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    if permissions.readonly() != readonly {
        permissions.set_readonly(readonly);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

/// 删除文件；若目标带只读属性先清除（用于回滚 / Undo 恢复原状）。
///
/// 目标不存在视为成功。
pub(crate) fn remove_file_force(path: &Path) -> std::io::Result<()> {
    clear_readonly(path)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// 同步写入（创建 / 截断）文件内容，可选设置时间戳，并 `sync_all`。
///
/// 用于暂存临时文件、备份与恢复内容。
pub(crate) fn write_file_synced(
    path: &Path,
    bytes: &[u8],
    times: Option<&FileTimesRecord>,
) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    if let Some(record) = times
        && let Some(file_times) = record.to_file_times()
    {
        file.set_times(file_times)?;
    }
    file.sync_all()?;
    Ok(())
}

/// 生成恢复用的确定性临时文件名（与目标同目录、可被崩溃恢复重新计算并清理）。
///
/// 名称由事务 ID 的 SHA-256 前 16 位十六进制与文件序号组成，前缀 `.rwb-restore-`；
/// 同一事务同一文件在 Undo / 回滚重试时复用同一名称，恢复据此清理崩溃残留。
pub(crate) fn restore_temp_name_for(transaction_id: &str, seq: usize) -> String {
    let digest = crate::hash::sha256_hex(transaction_id.as_bytes());
    format!(".rwb-restore-{}-{seq}", &digest[..16])
}

/// 原子恢复一个文件：同目录临时文件 → 写入并同步 → 重命名替换 → 回写只读属性。
///
/// 时间戳来自 `times`（原文件捕获值），只读属性按 `readonly` 设置。
pub(crate) fn restore_file_atomic(
    target: &Path,
    bytes: &[u8],
    times: Option<&FileTimesRecord>,
    readonly: bool,
    temp_name: &str,
) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", target.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("create parent for {}: {e}", target.display()))?;
    let temp_path = parent.join(temp_name);
    if let Err(e) = write_file_synced(&temp_path, bytes, times) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("write restore temp for {}: {e}", target.display()));
    }
    if let Err(e) = clear_readonly(target) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("clear readonly on {}: {e}", target.display()));
    }
    if let Err(e) = fs::rename(&temp_path, target) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!(
            "rename restore temp onto {}: {e}",
            target.display()
        ));
    }
    if let Err(e) = set_readonly(target, readonly) {
        return Err(format!("restore readonly on {}: {e}", target.display()));
    }
    Ok(())
}

/// 打开文件并设置时间戳（用于测试或外部工具）。
///
/// 对不存在或只读文件返回错误。
pub fn set_file_times(path: &Path, times: &FileTimesRecord) -> std::io::Result<()> {
    let Some(file_times) = times.to_file_times() else {
        return Ok(());
    };
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_times(file_times)
}
