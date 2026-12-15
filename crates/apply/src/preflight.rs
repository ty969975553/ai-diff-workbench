//! Apply 预检：在写入任何字节之前逐文件校验，冲突时禁止静默覆盖。
//!
//! 检查顺序：路径合法性 / 计划内碰撞 → 前缀冲突 → 父路径（是否为文件）→ 目标类型
//! （符号链接 / 目录）→ 只读 → 被占用（无法以删除权限打开）→ 当前内容哈希（外部修改）。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::Path;

use crate::hash::sha256_hex;
use crate::path::{collision_key, prefix_keys, validate_rel_path};
use crate::plan::{ApplyPlan, ExpectedState, FileChange};

/// 单个文件的预检结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileVerdict {
    /// 通过，可安全写入。
    Ok,
    /// 磁盘内容与 `expected_current` 不符（外部修改，或文件凭空出现 / 消失）。
    ExternalModification {
        /// 计划期望的状态。
        expected: ExpectedState,
        /// 实际内容的 SHA-256；`None` 表示文件不存在。
        actual: Option<String>,
    },
    /// 计划内有两个路径仅大小写不同，在 Windows 上指向同一文件。
    CaseCollision,
    /// 目标文件带只读属性。
    ReadOnly,
    /// 目标文件被其他句柄以不含 `FILE_SHARE_DELETE` 的方式打开，无法替换 / 删除。
    Locked,
    /// 路径非法（绝对路径、越界、保留设备名、尾随点或空格、ADS、空组件、目录等）。
    InvalidPath {
        /// 具体原因。
        reason: String,
    },
    /// 目标的某个上级路径已存在且是文件（无法在其下创建文件）。
    ParentIsFile,
    /// 预检期间发生未预期的 IO 错误。
    Io {
        /// 错误描述。
        message: String,
    },
}

impl FileVerdict {
    /// 是否为 [`FileVerdict::Ok`]。
    pub fn is_ok(&self) -> bool {
        matches!(self, FileVerdict::Ok)
    }
}

/// 单个文件的预检条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreflight {
    /// 工作区相对路径。
    pub rel_path: String,
    /// 该文件的预检结论。
    pub verdict: FileVerdict,
}

/// 一次 Apply 计划的预检报告：与 `plan.changes` 等长、顺序一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightReport {
    /// 逐文件预检条目。
    pub files: Vec<FilePreflight>,
}

impl PreflightReport {
    /// 所有文件均为 [`FileVerdict::Ok`] 时返回 `true`。
    pub fn is_ok(&self) -> bool {
        self.files.iter().all(|file| file.verdict.is_ok())
    }

    /// 未通过预检的文件数量。
    pub fn blocking_count(&self) -> usize {
        self.files.iter().filter(|f| !f.verdict.is_ok()).count()
    }

    /// 所有未通过预检的条目（顺序与计划一致）。
    pub fn blocking(&self) -> Vec<&FilePreflight> {
        self.files
            .iter()
            .filter(|file| !file.verdict.is_ok())
            .collect()
    }

    /// 按相对路径查找预检结论（首次出现）。
    pub fn verdict_for(&self, rel_path: &str) -> Option<&FileVerdict> {
        self.files
            .iter()
            .find(|file| file.rel_path == rel_path)
            .map(|file| &file.verdict)
    }
}

impl fmt::Display for PreflightReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of {} file(s) blocked",
            self.blocking_count(),
            self.files.len()
        )
    }
}

/// 计划级碰撞分析结果。
struct PlanCollisions {
    /// 路径键重复（大小写不敏感）的条目。
    case_collisions: HashSet<usize>,
    /// 文件 / 目录前缀冲突的条目及原因。
    prefix_conflicts: HashMap<usize, String>,
}

/// 对 Apply 计划执行预检；不修改工作区，也不创建 journal 目录。
///
/// 返回与 `plan.changes` 等长、顺序一致的逐文件结论。只有 [`PreflightReport::is_ok`]
/// 为 `true` 时才允许调用 [`execute`](crate::execute)。
pub fn preflight(plan: &ApplyPlan) -> PreflightReport {
    if plan.changes.is_empty() {
        return PreflightReport { files: Vec::new() };
    }
    if !workspace_root_is_dir(&plan.workspace_root) {
        return PreflightReport {
            files: plan
                .changes
                .iter()
                .map(|change| FilePreflight {
                    rel_path: change.rel_path.clone(),
                    verdict: FileVerdict::InvalidPath {
                        reason: "workspace root is not an existing directory".to_owned(),
                    },
                })
                .collect(),
        };
    }
    let collisions = analyze_collisions(&plan.changes);
    let files = plan
        .changes
        .iter()
        .enumerate()
        .map(|(index, change)| FilePreflight {
            rel_path: change.rel_path.clone(),
            verdict: evaluate_change(plan, change, index, &collisions),
        })
        .collect();
    PreflightReport { files }
}

/// 工作区根目录是否存在且为目录。
fn workspace_root_is_dir(root: &Path) -> bool {
    fs::metadata(root).map(|m| m.is_dir()).unwrap_or(false)
}

/// 分析计划内的大小写碰撞与文件 / 目录前缀冲突。
fn analyze_collisions(changes: &[FileChange]) -> PlanCollisions {
    let keys: Vec<Option<String>> = changes
        .iter()
        .map(|change| {
            validate_rel_path(&change.rel_path)
                .ok()
                .map(|()| collision_key(&change.rel_path))
        })
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for key in keys.iter().flatten() {
        *counts.entry(key.as_str()).or_insert(0) += 1;
    }
    let existing: HashSet<&str> = keys.iter().flatten().map(String::as_str).collect();
    let mut descendant_counts: HashMap<&str, usize> = HashMap::new();
    for key in keys.iter().flatten() {
        for prefix in prefix_keys(key) {
            *descendant_counts.entry(prefix).or_insert(0) += 1;
        }
    }
    let mut case_collisions = HashSet::new();
    let mut prefix_conflicts = HashMap::new();
    for (index, key) in keys.iter().enumerate() {
        let Some(key) = key.as_deref() else {
            continue;
        };
        if counts.get(key).copied().unwrap_or(0) > 1 {
            case_collisions.insert(index);
            continue;
        }
        if let Some(ancestor) = prefix_keys(key)
            .into_iter()
            .find(|prefix| existing.contains(prefix))
        {
            prefix_conflicts.insert(
                index,
                format!("conflicts with change targeting parent path `{ancestor}`"),
            );
        } else if descendant_counts.get(key).copied().unwrap_or(0) > 0 {
            prefix_conflicts.insert(
                index,
                "conflicts with another change beneath this path".to_owned(),
            );
        }
    }
    PlanCollisions {
        case_collisions,
        prefix_conflicts,
    }
}

/// 计算单个文件的预检结论。
fn evaluate_change(
    plan: &ApplyPlan,
    change: &FileChange,
    index: usize,
    collisions: &PlanCollisions,
) -> FileVerdict {
    if let Err(reason) = validate_rel_path(&change.rel_path) {
        return FileVerdict::InvalidPath { reason };
    }
    if collisions.case_collisions.contains(&index) {
        return FileVerdict::CaseCollision;
    }
    if let Some(reason) = collisions.prefix_conflicts.get(&index) {
        return FileVerdict::InvalidPath {
            reason: reason.clone(),
        };
    }
    match check_parents(&plan.workspace_root, &change.rel_path) {
        Ok(()) => {}
        Err(verdict) => return verdict,
    }
    check_target(&plan.workspace_root.join(&change.rel_path), change)
}

/// 检查目标的每一级父路径：已存在的父路径必须是目录且不能是符号链接。
fn check_parents(root: &Path, rel_path: &str) -> Result<(), FileVerdict> {
    let components: Vec<&str> = rel_path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let Some((_, parents)) = components.split_last() else {
        return Err(FileVerdict::InvalidPath {
            reason: "no file component".to_owned(),
        });
    };
    let mut current = root.to_path_buf();
    for component in parents {
        current.push(component);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(FileVerdict::Io {
                    message: format!("stat parent {}: {e}", current.display()),
                });
            }
        };
        if metadata.file_type().is_symlink() {
            return Err(FileVerdict::InvalidPath {
                reason: format!("parent `{component}` is a symlink"),
            });
        }
        if !metadata.is_dir() {
            return Err(FileVerdict::ParentIsFile);
        }
    }
    Ok(())
}

/// 检查单个目标文件的状态。
fn check_target(target: &Path, change: &FileChange) -> FileVerdict {
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return compare_expected(change, None);
        }
        Err(e) => {
            return FileVerdict::Io {
                message: format!("stat target: {e}"),
            };
        }
    };
    if metadata.file_type().is_symlink() {
        return FileVerdict::InvalidPath {
            reason: "target is a symlink".to_owned(),
        };
    }
    if metadata.is_dir() {
        return FileVerdict::InvalidPath {
            reason: "target is a directory".to_owned(),
        };
    }
    if metadata.permissions().readonly() {
        return FileVerdict::ReadOnly;
    }
    if let Err(verdict) = check_delete_share(target) {
        return verdict;
    }
    match fs::read(target) {
        Ok(bytes) => compare_expected(change, Some(&sha256_hex(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => compare_expected(change, None),
        Err(e) => FileVerdict::Io {
            message: format!("read target: {e}"),
        },
    }
}

/// 将实际哈希（`None` = 不存在）与计划的期望状态比较。
fn compare_expected(change: &FileChange, actual: Option<&str>) -> FileVerdict {
    if change.expected_current.matches(actual) {
        FileVerdict::Ok
    } else {
        FileVerdict::ExternalModification {
            expected: change.expected_current.clone(),
            actual: actual.map(str::to_owned),
        }
    }
}

/// 尝试以删除权限（`DELETE`）打开目标并共享读写删，用于检测占用。
///
/// 其他进程以不含 `FILE_SHARE_DELETE` 的方式打开文件时，此处的打开或随后的 rename
/// 都会失败（Windows 返回共享冲突 `ERROR_SHARING_VIOLATION` 或 `ERROR_ACCESS_DENIED`）。
#[cfg(windows)]
fn check_delete_share(target: &Path) -> Result<(), FileVerdict> {
    use std::os::windows::fs::OpenOptionsExt;

    const DELETE_ACCESS: u32 = 0x0001_0000;
    const SHARE_READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
    let opened = fs::OpenOptions::new()
        .access_mode(DELETE_ACCESS)
        .share_mode(SHARE_READ_WRITE_DELETE)
        .open(target);
    match opened {
        Ok(_file) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if is_sharing_or_access_violation(&e) => Err(FileVerdict::Locked),
        Err(e) => Err(FileVerdict::Io {
            message: format!("open target for delete sharing: {e}"),
        }),
    }
}

/// 判断错误是否为共享冲突 / 访问被拒（通常表示目标被其他句柄占用）。
#[cfg(windows)]
fn is_sharing_or_access_violation(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
        || error.kind() == std::io::ErrorKind::PermissionDenied
}

/// 非 Windows 平台的占位实现（本产品仅面向 Windows 11；其他平台不做占用检测）。
#[cfg(not(windows))]
fn check_delete_share(_target: &Path) -> Result<(), FileVerdict> {
    Ok(())
}
