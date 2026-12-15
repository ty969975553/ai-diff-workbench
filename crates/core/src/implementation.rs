//! 实现状态轴：AI 修改是否完成（spec §8.3、§10；docs/AI-REVIEW-POLICY.md §11.3）。
//!
//! AI 可以报告开始修改与实现完成，但 `Verified` 必须基于实际执行的测试/检查记录，
//! `Skipped` 与最终的 `Resolved` 只能由人工设置。本类型不包含 `Resolved`：
//! 批注是否解决是 [`crate::Annotation`] 生命周期的状态，由人工确认后单独推进。

use serde::{Deserialize, Serialize};

use crate::ids::VersionId;

/// 批注对应的修改实现状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ImplementationStatus {
    /// 尚未开始。
    NotStarted,
    /// 已列入修改计划。
    Planned,
    /// 正在目标版本中修改。
    InProgress,
    /// 修改已写入指定版本。
    Implemented {
        /// 承载修改的版本。
        version_id: VersionId,
    },
    /// 已验证修改结果（必须基于实际执行的测试/检查记录）。
    Verified {
        /// 被验证的版本。
        version_id: VersionId,
    },
    /// 修改失败。
    Failed {
        /// 失败原因。
        reason: String,
    },
    /// 人工决定跳过（接受驳回或暂不处理）。
    Skipped {
        /// 跳过原因。
        reason: String,
    },
}

impl ImplementationStatus {
    /// 稳定的状态标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NotStarted => "not_started",
            Self::Planned => "planned",
            Self::InProgress => "in_progress",
            Self::Implemented { .. } => "implemented",
            Self::Verified { .. } => "verified",
            Self::Failed { .. } => "failed",
            Self::Skipped { .. } => "skipped",
        }
    }

    /// 若状态关联某个版本（`Implemented` / `Verified`），返回该版本。
    pub const fn version_id(&self) -> Option<VersionId> {
        match self {
            Self::Implemented { version_id } | Self::Verified { version_id } => Some(*version_id),
            _ => None,
        }
    }
}
