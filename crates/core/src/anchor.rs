//! 代码锚点（spec §5.5）：仅承载锚定数据，哈希与重定位算法位于 `rw-annotation`。

use serde::{Deserialize, Serialize};

use crate::ids::VersionId;

/// 锚点所在的代码侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorSide {
    /// 原始版本侧（BaseSnapshot / Original）。
    Original,
    /// 版本侧（某个 Version）。
    Version,
}

/// 代码锚点：把批注稳定地绑定到某段代码，而不仅仅依赖行号。
///
/// 行号均为 1 起始、闭区间（`start_line <= end_line`）。`original_line` 记录批注最初锚定时的行号，
/// 重定位后 `start_line` / `end_line` 可以变化。哈希字段均为十六进制字符串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeAnchor {
    /// 文件相对路径。
    pub file: String,
    /// 锚点位于哪一侧。
    pub side: AnchorSide,
    /// 当前起始行号（1 起始）。
    pub start_line: u32,
    /// 当前结束行号（1 起始，包含）。
    pub end_line: u32,
    /// 批注最初锚定时的行号（1 起始）。
    pub original_line: u32,
    /// 被选中的代码原文片段。
    pub selected_text: String,
    /// 选中内容的哈希。
    pub content_hash: String,
    /// 上下文内容的哈希。
    pub context_hash: String,
    /// 文件 Blob 的哈希。
    pub blob_hash: String,
    /// 锚点所属版本。
    pub version_id: VersionId,
}

impl CodeAnchor {
    /// 行范围是否合法（1 起始且 `start_line <= end_line`）。
    pub fn is_range_valid(&self) -> bool {
        self.start_line >= 1 && self.start_line <= self.end_line
    }
}
