//! # rw-ui-review
//!
//! Review Panel（GPUI）：批注列表、AI 技术评估、人工决策与最终审批面板（spec §7.1、§5.3、
//! §6.2、§6.3、§7.2、§10）。
//!
//! - [`model`]：与 GPUI 无关、可单元测试的视图模型（筛选、按文件 + 行排序、四条独立状态轴的
//!   徽标、决策 / 审批按钮启用判断、显示字符串、Override 与重新评估表单、新建批注上下文）；
//! - [`panel`]：薄的 GPUI 视图 [`ReviewPanel`]，只负责渲染、中文输入与发出 [`ReviewPanelEvent`]；
//! - [`data`]：宿主传入的 [`ReviewPanelData`] 与用户意图事件。
//!
//! 面板不访问 `rw-service` / 持久化 / Git / 用户工作区（spec §12、D-022）：宿主收到事件后
//! 通过服务层持久化，再以 [`ReviewPanel::set_data`] 回传新数据。
//!
//! 本 crate 通过 `extern crate gpui_kit as gpui;` 使用 GPUI Kit 再导出的 GPUI 0.3.0，
//! 不直接依赖 `gpui`。

extern crate gpui_kit as gpui;

pub mod data;
mod format;
pub mod model;
pub mod panel;

pub use data::{
    AnnotationEntry, AnnotationKind, ApprovalAction, NewAnnotationContext, ReviewPanelData,
    ReviewPanelEvent, ReviewPanelLifecycleEvent,
};
pub use model::{
    APPROVAL_NEVER_AUTOMATIC_NOTE, AnnotationDetailView, AnnotationFilter, AnnotationRowView,
    AssessmentView, AuditEntryView, AxisBadge, BadgeTone, BadgeView, CONFIDENCE_DISCLAIMER,
    ComposerTypeOption, ComposerView, DecisionActions, DecisionView, EvidenceView, FilterTabView,
    ImplementationActions, ImplementationUpdateKind, ImplementationView, ModificationView,
    OverrideFormView, RelationView, ReplyView, ReviewPanelModel, RiskAcknowledgementView,
    ValidationIssueView,
};
pub use panel::ReviewPanel;
pub use rw_annotation::LineRange;
