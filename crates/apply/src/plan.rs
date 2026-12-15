//! Apply 计划的数据模型（与 `rw-core` 解耦，来源只以普通字符串标注）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::hash::sha256_hex;

/// 目标文件在 Apply 之前应处的状态。
///
/// 用于检测外部修改：内容不匹配时预检给出 [`ExternalModification`]，绝不静默覆盖。
///
/// [`ExternalModification`]: crate::FileVerdict::ExternalModification
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExpectedState {
    /// 文件必须不存在（新建文件）。
    Absent,
    /// 文件必须存在且 SHA-256（小写十六进制）等于给定值，即 Original / 基准内容。
    Sha256(String),
}

impl ExpectedState {
    /// 由基准内容字节构造 [`ExpectedState::Sha256`]。
    pub fn from_bytes(bytes: &[u8]) -> Self {
        ExpectedState::Sha256(sha256_hex(bytes))
    }

    /// 判断当前文件哈希（`None` 表示文件不存在）是否满足期望。
    pub fn matches(&self, actual: Option<&str>) -> bool {
        match (self, actual) {
            (ExpectedState::Absent, None) => true,
            (ExpectedState::Sha256(expected), Some(actual)) => {
                expected.eq_ignore_ascii_case(actual)
            }
            _ => false,
        }
    }
}

/// 单个文件变更的动作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileAction {
    /// 写入或新建文件。
    Write,
    /// 删除文件。
    Delete,
}

/// 对一个文件的写入或删除计划。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// 工作区相对路径（使用 `/` 或 `\` 分隔；不得越界、不得为设备名或 ADS）。
    pub rel_path: String,
    /// 文件当前必须满足的状态（Original / 基准内容或不存在）。
    pub expected_current: ExpectedState,
    /// 新内容；`None` 表示删除该文件。
    pub new_content: Option<Vec<u8>>,
    /// 是否应视为可执行文件。
    ///
    /// Windows 没有通用的可执行位，该标志只记录在 [`ApplyRecord`] 中供展示与审计，
    /// 不会修改文件系统属性。可通过文件扩展名或 ACL 另行处理。
    ///
    /// [`ApplyRecord`]: crate::ApplyRecord
    pub executable: bool,
}

impl FileChange {
    /// 构造一次文件写入变更。
    pub fn write(
        rel_path: impl Into<String>,
        expected_current: ExpectedState,
        new_content: impl Into<Vec<u8>>,
    ) -> Self {
        FileChange {
            rel_path: rel_path.into(),
            expected_current,
            new_content: Some(new_content.into()),
            executable: false,
        }
    }

    /// 构造一次文件删除变更。
    pub fn delete(rel_path: impl Into<String>, expected_current: ExpectedState) -> Self {
        FileChange {
            rel_path: rel_path.into(),
            expected_current,
            new_content: None,
            executable: false,
        }
    }

    /// 标记为可执行（仅记录，见 [`FileChange::executable`]）。
    pub fn with_executable(mut self, executable: bool) -> Self {
        self.executable = executable;
        self
    }

    /// 变更动作类型。
    pub fn action(&self) -> FileAction {
        if self.new_content.is_some() {
            FileAction::Write
        } else {
            FileAction::Delete
        }
    }
}

/// 一次 Apply 事务的完整计划：工作区根目录、来源标签与全部文件变更。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyPlan {
    /// 用户工作区根目录（绝对路径）；所有写入都限制在该目录之内。
    pub workspace_root: PathBuf,
    /// 来源 Review Session 标识（普通字符串；`rw-apply` 不依赖 `rw-core`）。
    pub session_id: Option<String>,
    /// 来源 Version 标识（普通字符串；`rw-apply` 不依赖 `rw-core`）。
    pub version_id: Option<String>,
    /// 本次要落地或删除的文件列表。
    pub changes: Vec<FileChange>,
}

impl ApplyPlan {
    /// 创建只带工作区根目录与变更列表的计划（来源标签为空）。
    pub fn new(workspace_root: impl Into<PathBuf>, changes: Vec<FileChange>) -> Self {
        ApplyPlan {
            workspace_root: workspace_root.into(),
            session_id: None,
            version_id: None,
            changes,
        }
    }

    /// 设置来源 Session / Version 标识。
    pub fn with_source(mut self, session_id: Option<String>, version_id: Option<String>) -> Self {
        self.session_id = session_id;
        self.version_id = version_id;
        self
    }
}
