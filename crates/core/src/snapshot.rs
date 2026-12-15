//! BaseSnapshot：创建 Session 时冻结的原始代码基准（spec §4.2）。
//!
//! Original 是工作区快照（Working Tree，包含未跟踪文件、排除被忽略文件），**不是**简单的 HEAD。
//! 各层快照引用（`head` / `index` / `working_tree`）是私有快照库中的不透明字符串（提交 ID）。
//! 本类型不提供任何修改快照内容的 API：Original 一旦捕获即不可变（spec §4.2、§8.1、§20）。

use serde::{Deserialize, Serialize};

use crate::ids::BaseSnapshotId;
use crate::time::Timestamp;

/// 文件换行符风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EolStyle {
    /// 仅 LF（`\n`）。
    #[serde(rename = "lf")]
    Lf,
    /// 仅 CRLF（`\r\n`）。
    #[serde(rename = "crlf")]
    CrLf,
    /// 仅 CR（`\r`）。
    #[serde(rename = "cr")]
    Cr,
    /// 混合换行符。
    #[serde(rename = "mixed")]
    Mixed,
    /// 无换行符（单行文件或空文件）。
    #[serde(rename = "none")]
    None,
}

impl EolStyle {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Lf => "lf",
            Self::CrLf => "crlf",
            Self::Cr => "cr",
            Self::Mixed => "mixed",
            Self::None => "none",
        }
    }
}

impl std::fmt::Display for EolStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Git HEAD 元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadInfo {
    /// HEAD 提交的完整 SHA（十六进制字符串）。
    pub commit: String,
    /// 当前分支名；分离 HEAD 时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// BaseSnapshot 的三层快照引用（不透明字符串，来自私有快照库）。
///
/// - `head`：Git HEAD 对应的快照（仓库尚无提交时为 `None`）；
/// - `index`：Git Index（暂存区）对应的快照；
/// - `working_tree`：**Original**，工作区内容，包含未跟踪文件、排除被忽略文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotLayers {
    /// HEAD 层快照引用；无提交时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Index 层快照引用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    /// Working Tree 层快照引用，即 Original（包含未跟踪文件，排除忽略文件）。
    pub working_tree: String,
}

/// 基准快照中单个文件的元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMetadata {
    /// 相对仓库根的路径（使用 `/` 分隔）。
    pub path: String,
    /// 是否具有可执行位。
    #[serde(default)]
    pub executable: bool,
    /// 文件字节大小。
    pub size: u64,
    /// 编码标签（如 `UTF-8`、`UTF-16LE`、`GB18030`）。
    pub encoding: String,
    /// 换行符风格。
    pub eol_style: EolStyle,
    /// 快照库中对应的 blob ID（不透明字符串）。
    pub blob_id: String,
}

/// 创建 Session 时保存的原始代码基准（Original）。
///
/// 捕获后不可变：本类型字段私有、只提供只读访问器，不提供任何修改方法（spec §4.2、§8.1）。
/// 快照服务层通过 [`BaseSnapshot::new`] 构造；持久层通过 serde JSON 往返恢复完整状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSnapshot {
    id: BaseSnapshotId,
    captured_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head: Option<HeadInfo>,
    layers: SnapshotLayers,
    #[serde(default)]
    untracked_paths: Vec<String>,
    #[serde(default)]
    files: Vec<FileMetadata>,
}

impl BaseSnapshot {
    /// 创建新的 BaseSnapshot（生成新的 [`BaseSnapshotId`]）。
    pub fn new(
        captured_at: Timestamp,
        head: Option<HeadInfo>,
        layers: SnapshotLayers,
        untracked_paths: Vec<String>,
        files: Vec<FileMetadata>,
    ) -> Self {
        Self {
            id: BaseSnapshotId::new(),
            captured_at,
            head,
            layers,
            untracked_paths,
            files,
        }
    }

    /// 快照唯一标识。
    pub const fn id(&self) -> BaseSnapshotId {
        self.id
    }

    /// 捕获时间（UTC）。
    pub const fn captured_at(&self) -> Timestamp {
        self.captured_at
    }

    /// 捕获时的 Git HEAD；无提交时为 `None`。
    pub fn head(&self) -> Option<&HeadInfo> {
        self.head.as_ref()
    }

    /// 三层快照引用。
    pub fn layers(&self) -> &SnapshotLayers {
        &self.layers
    }

    /// 未跟踪文件路径列表（这些文件已包含在 `working_tree` 快照中）。
    pub fn untracked_paths(&self) -> &[String] {
        &self.untracked_paths
    }

    /// 文件元数据列表。
    pub fn files(&self) -> &[FileMetadata] {
        &self.files
    }

    /// 返回 Original 的快照引用（即 `working_tree` 层，不是 HEAD）。
    pub fn original_ref(&self) -> &str {
        &self.layers.working_tree
    }

    /// 按路径查找文件元数据。
    pub fn file(&self, path: &str) -> Option<&FileMetadata> {
        self.files.iter().find(|file| file.path == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_snapshot_serde_roundtrip_keeps_layers_and_metadata() {
        let snapshot = BaseSnapshot::new(
            Timestamp::from_unix_millis(1_234),
            Some(HeadInfo {
                commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                branch: Some("main".to_owned()),
            }),
            SnapshotLayers {
                head: Some("layer-head".to_owned()),
                index: Some("layer-index".to_owned()),
                working_tree: "layer-working-tree".to_owned(),
            },
            vec!["new file.rs".to_owned()],
            vec![FileMetadata {
                path: "src/lib.rs".to_owned(),
                executable: false,
                size: 42,
                encoding: "UTF-8".to_owned(),
                eol_style: EolStyle::CrLf,
                blob_id: "blob-1".to_owned(),
            }],
        );
        assert_eq!(snapshot.original_ref(), "layer-working-tree");
        assert_ne!(snapshot.original_ref(), "layer-head");
        let json = serde_json::to_string(&snapshot).unwrap();
        let back: BaseSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snapshot);
        assert_eq!(back.file("src/lib.rs").unwrap().eol_style, EolStyle::CrLf);
        assert_eq!(back.untracked_paths(), ["new file.rs".to_owned()]);
    }
}
