//! Review 面板的 GPUI 无关视图模型（[`ReviewPanelModel`]）。
//!
//! 承担所有逻辑：筛选、按文件 + 行排序、四条独立状态轴的徽标与显示字符串、
//! 人工决策 / 审批按钮的启用判断（严格对齐 `rw-core` 状态机）、Override 与
//! 重新评估表单、新建批注上下文与事件构造。GPUI 视图只负责渲染与转发输入。

use std::collections::BTreeMap;

use rw_ai_review::{AnnotationRelation, RelationKind, ValidationIssue};
use rw_annotation::LineRange;
use rw_core::{
    AiAssessment, AnchorSide, Annotation, AnnotationId, AnnotationStatus, ApprovalState,
    AssessmentVerdict, DecisionKind, Evidence, EvidenceKind, HumanDecision, ImplementationStatus,
    ReviewApproval, VersionId,
};

use crate::data::{
    AnnotationEntry, AnnotationKind, ApprovalAction, NewAnnotationContext, ReviewPanelData,
    ReviewPanelEvent, ReviewPanelLifecycleEvent,
};
use crate::format;

/// 置信度免责声明（spec §6.3）：自评置信度不是经过客观验证的概率。
pub const CONFIDENCE_DISCLAIMER: &str =
    "自评置信度仅为模型自我评估，不代表经过客观验证的概率，也不是证据。";

/// 审批说明（spec §10）：审批永远不会自动通过。
pub const APPROVAL_NEVER_AUTOMATIC_NOTE: &str =
    "审批绝不会自动完成：即使所有批注都被 AI 接受或驳回，也必须由人工明确批准某个版本。";

/// 批注列表筛选条件（spec §7.1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnnotationFilter {
    /// 全部批注。
    All,
    /// 仅当前文件（目标文件等于当前打开文件）的批注；全局批注不在此筛选中。
    CurrentFile,
    /// 待人工决策：已有需要人工判断的 AI 评估且尚未作出人工决策。
    NeedsDecision,
    /// 已失效（Stale）的批注。
    Stale,
}

impl AnnotationFilter {
    /// 界面中的全部筛选项（按显示顺序）。
    pub const ALL: [Self; 4] = [
        Self::All,
        Self::CurrentFile,
        Self::NeedsDecision,
        Self::Stale,
    ];

    /// 中文标签：全部 / 当前文件 / 待人工决策 / 已失效。
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::CurrentFile => "当前文件",
            Self::NeedsDecision => "待人工决策",
            Self::Stale => "已失效",
        }
    }
}

/// 筛选标签页的显示数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterTabView {
    /// 对应筛选条件。
    pub filter: AnnotationFilter,
    /// 中文标签。
    pub label: &'static str,
    /// 匹配该筛选条件的批注数量。
    pub count: usize,
    /// 是否为当前激活筛选。
    pub active: bool,
}

/// 徽标色调（视图映射到 GPUI Kit 主题颜色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    /// 中性（灰）。
    Neutral,
    /// 信息（蓝）。
    Info,
    /// 成功 / 通过（绿）。
    Success,
    /// 警告 / 需注意（黄）。
    Warning,
    /// 危险 / 驳回 / 冲突（红）。
    Danger,
}

/// 单个徽标：文字 + 色调。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadgeView {
    /// 徽标文字。
    pub text: String,
    /// 色调。
    pub tone: BadgeTone,
}

impl BadgeView {
    /// 构造徽标。
    pub fn new(text: impl Into<String>, tone: BadgeTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

/// 带轴名称的状态徽标（用于批注列表中区分四条独立状态轴）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AxisBadge {
    /// 轴名称（AI 评估 / 人工决策 / 实现状态）。
    pub axis: &'static str,
    /// 当前状态文字。
    pub text: String,
    /// 色调。
    pub tone: BadgeTone,
}

impl AxisBadge {
    /// 列表徽标显示文字：`AI 评估 · 技术驳回`。
    pub fn display_text(&self) -> String {
        format!("{} · {}", self.axis, self.text)
    }
}

/// 批注列表项的显示数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationRowView {
    /// 批注标识。
    pub id: AnnotationId,
    /// 是否为当前选中项。
    pub selected: bool,
    /// 位置显示（文件 + 行范围 / 文件级 / 全局）。
    pub location: String,
    /// 目标文件（全局批注为 `None`）。
    pub target_file: Option<String>,
    /// 锚点所在侧（文件级 / 全局为 `None`）。
    pub anchor_side: Option<AnchorSide>,
    /// 锚点行范围（文件级 / 全局为 `None`）。
    pub anchor_range: Option<LineRange>,
    /// 目标类型名称（行级批注 / 多行批注 / ...）。
    pub kind_label: &'static str,
    /// 正文单行预览（已截断）。
    pub body_preview: String,
    /// 创建时间显示。
    pub created_at: String,
    /// AI 评估轴徽标。
    pub assessment: AxisBadge,
    /// 人工决策轴徽标。
    pub decision: AxisBadge,
    /// 实现状态轴徽标。
    pub implementation: AxisBadge,
    /// 失效警告徽标（有效时为 `None`）。
    pub stale: Option<BadgeView>,
}

/// 校验问题显示条目（来自 `rw-ai-review`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationIssueView {
    /// 稳定的问题代码（snake_case）。
    pub code: String,
    /// 面向用户的中文说明。
    pub message: String,
}

/// AI 证据显示条目；点击后发出 [`ReviewPanelEvent::NavigateTo`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceView {
    /// 证据所在文件。
    pub file: String,
    /// 可点击链接文字：`file:start-end`。
    pub label: String,
    /// 该位置证明了什么。
    pub description: String,
    /// 事实 / 推断标签。
    pub kind_label: &'static str,
    /// 证据类型色调。
    pub tone: BadgeTone,
    /// 目标代码侧（优先使用批注锚点所在侧，否则为 Version）。
    pub side: AnchorSide,
    /// 1 起始闭区间行范围。
    pub line_range: LineRange,
}

/// AI 技术评估区的显示数据（展示最近一次评估）。
#[derive(Clone, Debug, PartialEq)]
pub struct AssessmentView {
    /// 评估结论徽标。
    pub verdict: BadgeView,
    /// 评估结论稳定标识（accepted / partially_accepted / rejected / need_clarification）。
    pub verdict_code: &'static str,
    /// 自评置信度百分比（0..=100）。
    pub confidence_percent: u32,
    /// 置信度免责声明（[`CONFIDENCE_DISCLAIMER`]）。
    pub confidence_disclaimer: &'static str,
    /// AI 理解的修改意图。
    pub intent: String,
    /// 技术判断理由摘要。
    pub reasoning_summary: String,
    /// 代码证据列表。
    pub evidence: Vec<EvidenceView>,
    /// 潜在风险列表。
    pub risks: Vec<String>,
    /// 替代方案。
    pub alternative: Option<String>,
    /// 澄清问题列表。
    pub questions: Vec<String>,
    /// 是否需要人工决定。
    pub requires_human_decision: bool,
    /// 评估时间显示。
    pub assessed_at: String,
    /// 评估者显示名。
    pub assessor: String,
    /// 评估序号说明（如“第 2 次评估（共 2 次，展示最新）”）。
    pub index_label: String,
    /// `rw-ai-review` 对该评估的校验问题（错误与警告）。
    pub validation_warnings: Vec<ValidationIssueView>,
}

/// 当前人工决策的显示数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionView {
    /// 决策类型徽标。
    pub badge: BadgeView,
    /// 决策摘要（含 Override 指令 / 澄清问题）。
    pub summary: String,
    /// Override 指令。
    pub instruction: Option<String>,
    /// Override 已确认的风险列表。
    pub risks_acknowledged: Vec<String>,
    /// 要求进一步解释的问题。
    pub question: Option<String>,
    /// 补充说明。
    pub note: Option<String>,
    /// 决策人显示名。
    pub decided_by: String,
    /// 决策时间显示。
    pub decided_at: String,
    /// 决策所依据的评估说明（如“基于第 1 次评估”）。
    pub based_on_assessment: Option<String>,
}

/// 审计记录显示条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntryView {
    /// 事件时间显示。
    pub time: String,
    /// 操作者显示名。
    pub actor: String,
    /// 稳定的英文动作标识。
    pub action: String,
    /// 中文动作标签。
    pub action_label: String,
    /// 详细说明（保留领域原始文本）。
    pub details: String,
}

/// 回复线程显示条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyView {
    /// 回复者显示名。
    pub author: String,
    /// 是否为 AI Agent。
    pub is_agent: bool,
    /// 回复正文。
    pub body: String,
    /// 回复时间显示。
    pub time: String,
}

/// 修改记录显示条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModificationView {
    /// 记录时间显示。
    pub time: String,
    /// 操作者显示名。
    pub actor: String,
    /// 关联版本显示标签。
    pub version_label: Option<String>,
    /// 修改摘要。
    pub summary: String,
    /// 涉及文件。
    pub files: Vec<String>,
}

/// 实现状态区显示数据（含关联版本）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImplementationView {
    /// 实现状态徽标。
    pub badge: BadgeView,
    /// 关联版本（Implemented / Verified 时有值）。
    pub linked_version: Option<VersionId>,
    /// 关联版本显示标签。
    pub linked_version_label: Option<String>,
    /// 状态说明（原因或关联版本）。
    pub detail: String,
    /// 修改记录列表。
    pub modifications: Vec<ModificationView>,
}

/// 批注关系显示条目（重复 / 冲突 / 同目标 / 依赖）；点击关联批注触发选中。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationView {
    /// 关系类型中文标签。
    pub kind_label: &'static str,
    /// 关系类型色调。
    pub tone: BadgeTone,
    /// 关联的另一条批注标识。
    pub other_id: AnnotationId,
    /// 关联批注的位置显示。
    pub other_location: String,
    /// 关系说明。
    pub reason: String,
    /// 当前批注是否为关系的 source。
    pub is_source: bool,
    /// 触发冲突的关键词对。
    pub conflicting_terms: Vec<String>,
}

/// 人工决策按钮的启用状态（严格对齐 `rw-core::Annotation::decide`、`resolve`、`reopen` 与 `edit_body`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecisionActions {
    /// 接受 AI 建议（AgreeWithAi）是否可用。
    pub agree_with_ai: bool,
    /// 坚持原始批注（Override）是否可用。
    pub override_original: bool,
    /// 要求进一步解释（RequestReassessment）是否可用。
    pub request_reassessment: bool,
    /// 修改批注正文是否可用。
    pub edit_annotation: bool,
    /// 暂不处理（Defer）是否可用。
    pub defer: bool,
    /// 删除批注是否可用。
    pub delete: bool,
    /// 请求（重新）AI 评估钩子是否可用。
    pub request_assessment: bool,
    /// 人工确认解决（Resolve）是否可用；严格对齐 `Annotation::resolve` 的状态机。
    pub resolve: bool,
    /// 人工重新打开（Reopen）是否可用；仅 `Resolved` 状态可用。
    pub reopen: bool,
}

/// 人工实现状态更新操作种类（用于面板按钮与事件构造）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImplementationUpdateKind {
    /// 列入修改计划（`ImplementationStatus::Planned`）。
    Planned,
    /// 开始 / 回到进行中（`ImplementationStatus::InProgress`）。
    StartProgress,
    /// 人工标记已实现（`ImplementationStatus::Implemented`，关联当前版本）。
    MarkImplemented,
    /// 人工标记已验证（`ImplementationStatus::Verified`，关联实现 / 当前版本）。
    MarkVerified,
    /// 标记修改失败（`ImplementationStatus::Failed`，需要原因）。
    MarkFailed,
    /// 人工跳过（`ImplementationStatus::Skipped`，需要原因；仅人工）。
    Skip,
}

impl ImplementationUpdateKind {
    /// 界面展示的全部实现状态操作（按按钮顺序）。
    pub const ALL: [Self; 6] = [
        Self::Planned,
        Self::StartProgress,
        Self::MarkImplemented,
        Self::MarkVerified,
        Self::MarkFailed,
        Self::Skip,
    ];

    /// 中文按钮标签。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Planned => "列入计划",
            Self::StartProgress => "开始修改",
            Self::MarkImplemented => "标记已实现",
            Self::MarkVerified => "标记已验证",
            Self::MarkFailed => "标记失败",
            Self::Skip => "人工跳过",
        }
    }

    /// 是否需要人工填写原因（失败 / 跳过）。
    pub const fn requires_reason(self) -> bool {
        matches!(self, Self::MarkFailed | Self::Skip)
    }
}

/// 人工实现状态操作按钮的启用状态（严格对齐 `rw-core::Annotation::update_implementation`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImplementationActions {
    /// 列入修改计划（Planned）是否可用。
    pub plan: bool,
    /// 开始 / 回到进行中（InProgress）是否可用。
    pub start_progress: bool,
    /// 人工标记已实现（Implemented，关联当前版本）是否可用。
    pub mark_implemented: bool,
    /// 人工标记已验证（Verified）是否可用。
    pub mark_verified: bool,
    /// 标记修改失败（Failed）是否可用。
    pub mark_failed: bool,
    /// 人工跳过（Skipped）是否可用。
    pub skip: bool,
}

impl ImplementationActions {
    /// 是否存在任何可用的人工实现状态操作。
    pub fn any(self) -> bool {
        self.plan
            || self.start_progress
            || self.mark_implemented
            || self.mark_verified
            || self.mark_failed
            || self.skip
    }

    /// 指定人工实现状态操作是否可用。
    pub fn allows(self, kind: ImplementationUpdateKind) -> bool {
        match kind {
            ImplementationUpdateKind::Planned => self.plan,
            ImplementationUpdateKind::StartProgress => self.start_progress,
            ImplementationUpdateKind::MarkImplemented => self.mark_implemented,
            ImplementationUpdateKind::MarkVerified => self.mark_verified,
            ImplementationUpdateKind::MarkFailed => self.mark_failed,
            ImplementationUpdateKind::Skip => self.skip,
        }
    }
}

/// Override 风险确认项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskAcknowledgementView {
    /// 风险说明（来自最近一次 AI 评估的 `risks`）。
    pub text: String,
    /// 人工是否已勾选确认。
    pub acknowledged: bool,
}

/// Override 表单显示数据（指令输入框由视图持有；风险确认状态在模型中）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverrideFormView {
    /// 最近一次 AI 评估列出的风险及确认状态。
    pub risks: Vec<RiskAcknowledgementView>,
    /// 是否已确认全部风险（无风险时视为已满足）。
    pub all_acknowledged: bool,
    /// 已确认数量。
    pub acknowledged_count: usize,
}

/// 选中批注的完整详情显示数据。
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationDetailView {
    /// 批注标识。
    pub id: AnnotationId,
    /// 目标类型名称。
    pub kind_label: &'static str,
    /// 位置显示。
    pub location: String,
    /// 目标文件（全局批注为 `None`）。
    pub target_file: Option<String>,
    /// 锚点所在侧（文件级 / 全局为 `None`）。
    pub anchor_side: Option<AnchorSide>,
    /// 锚点行范围。
    pub anchor_range: Option<LineRange>,
    /// 被选中的代码原文片段。
    pub selected_text: Option<String>,
    /// 批注正文。
    pub body: String,
    /// 作者显示名。
    pub author: String,
    /// 创建时间显示。
    pub created_at: String,
    /// 最近编辑时间显示。
    pub edited_at: Option<String>,
    /// 生命周期状态徽标。
    pub status: BadgeView,
    /// 是否已失效。
    pub is_stale: bool,
    /// 失效原因（若有）。
    pub stale_reason: Option<String>,
    /// 最近一次 AI 评估的显示数据（未评估时为 `None`）。
    pub assessment: Option<AssessmentView>,
    /// AI 评估历史总数。
    pub assessment_count: usize,
    /// 当前人工决策显示数据。
    pub decision: Option<DecisionView>,
    /// 历史人工决策记录（来自审计中 `decision_recorded` 事件，按时间顺序）。
    pub decision_history: Vec<AuditEntryView>,
    /// 完整审计记录（按时间顺序）。
    pub audit: Vec<AuditEntryView>,
    /// 审计区当前是否展开。
    pub audit_expanded: bool,
    /// 回复线程。
    pub replies: Vec<ReplyView>,
    /// 实现状态与关联版本。
    pub implementation: ImplementationView,
    /// 与其他批注的关系。
    pub relations: Vec<RelationView>,
    /// 人工决策 / 编辑 / 删除等动作启用状态。
    pub actions: DecisionActions,
    /// 人工实现状态操作启用状态。
    pub implementation_actions: ImplementationActions,
    /// 实现状态区提示文字（说明当前为何可用或不可用）。
    pub implementation_hint: String,
    /// 决策区提示文字（说明当前为何可用或不可用）。
    pub decision_hint: String,
    /// Override 表单是否打开。
    pub override_open: bool,
    /// Override 表单显示数据（关闭时为 `None`）。
    pub override_form: Option<OverrideFormView>,
    /// “要求进一步解释”表单是否打开。
    pub reassess_open: bool,
}

/// 审批区显示数据（spec §10）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalView {
    /// 审批状态徽标（含版本标签）。
    pub state: BadgeView,
    /// 是否已批准。
    pub approved: bool,
    /// 已批准的版本。
    pub approved_version: Option<VersionId>,
    /// 已批准版本的显示标签。
    pub approved_version_label: Option<String>,
    /// 批准人显示名。
    pub approved_by: Option<String>,
    /// 批准时间显示。
    pub approved_at: Option<String>,
    /// 当前版本显示标签。
    pub current_version_label: Option<String>,
    /// “请求修改”按钮是否可用。
    pub can_request_changes: bool,
    /// “批准此版本”按钮是否可用。
    pub can_approve: bool,
    /// 若可批准，将被批准的版本。
    pub approve_version: Option<VersionId>,
    /// 若可批准，被批准版本的显示标签。
    pub approve_version_label: Option<String>,
    /// 当前审批状态的说明文字。
    pub hint: String,
    /// 审批绝不自动通过的固定说明（[`APPROVAL_NEVER_AUTOMATIC_NOTE`]）。
    pub never_automatic_note: &'static str,
    /// 审批状态机审计记录。
    pub audit: Vec<AuditEntryView>,
}

/// 新建批注类型选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerTypeOption {
    /// 批注类型。
    pub kind: AnnotationKind,
    /// 中文标签。
    pub label: &'static str,
    /// 当前上下文是否允许该类型。
    pub enabled: bool,
    /// 是否为当前选中类型。
    pub selected: bool,
}

/// 新建批注编辑器的显示数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerView {
    /// 上下文位置显示（文件 + 行范围 / 文件级 / 全局）。
    pub context_label: String,
    /// 选中代码预览（若有）。
    pub selected_text_preview: Option<String>,
    /// 批注类型选项。
    pub options: Vec<ComposerTypeOption>,
    /// 当前选中的批注类型。
    pub selected_kind: AnnotationKind,
}

/// Review 面板视图模型。
#[derive(Clone, Debug)]
pub struct ReviewPanelModel {
    data: ReviewPanelData,
    filter: AnnotationFilter,
    selected: Option<AnnotationId>,
    pending_selection: Option<AnnotationId>,
    composer_kind: AnnotationKind,
    audit_expanded: bool,
    override_open: bool,
    reassess_open: bool,
    risk_acknowledged: Vec<bool>,
}

impl Default for ReviewPanelModel {
    fn default() -> Self {
        Self::new()
    }
}

impl ReviewPanelModel {
    /// 构造空视图模型（筛选为“全部”，无选中项）。
    pub fn new() -> Self {
        Self {
            data: ReviewPanelData::new(),
            filter: AnnotationFilter::All,
            selected: None,
            pending_selection: None,
            composer_kind: AnnotationKind::Global,
            audit_expanded: false,
            override_open: false,
            reassess_open: false,
            risk_acknowledged: Vec::new(),
        }
    }

    /// 只读访问底层数据。
    pub fn data(&self) -> &ReviewPanelData {
        &self.data
    }

    /// 设置数据并保持/修正选择与表单状态。
    ///
    /// - 若 `data.selected_annotation` 指定了存在的批注，则选中它（并清除待选请求）；
    /// - 否则若存在待选请求（见 [`ReviewPanelModel::request_selection`]）且该批注已出现，则选中它；
    /// - 否则保留当前仍存在的选择；当前选择无效或为空时自动选中首个可见批注；
    /// - 待选批注尚未出现在数据中时视为“待选”：[`ReviewPanelModel::selected_id`] 返回该 ID，
    ///   详情为空，避免短暂显示上一条批注的旧详情；
    /// - 选中批注变化时关闭表单并折叠审计区；
    /// - 新建上下文变化时重置批注类型为该上下文的默认类型。
    pub fn set_data(&mut self, data: ReviewPanelData) {
        let old_selected = self.selected_id();
        let prev_composer = self.data.composer.clone();
        let explicit = data.selected_annotation;
        let new_composer = data.composer.clone();
        self.data = data;
        if let Some(id) = explicit
            && self.contains(id)
        {
            self.selected = Some(id);
            self.pending_selection = None;
        } else if let Some(pending) = self.pending_selection
            && self.contains(pending)
        {
            self.selected = Some(pending);
            self.pending_selection = None;
        }
        if self.pending_selection.is_none() {
            if self.selected.is_some_and(|id| !self.contains(id)) {
                self.selected = None;
            }
            if self.selected.is_none() {
                self.selected = self.first_visible_id();
            }
        }
        if self.selected_id() != old_selected {
            self.reset_selection_state();
        }
        self.sync_composer_kind(prev_composer.as_ref(), new_composer.as_ref());
        let risk_count = self.selected_risk_count();
        self.risk_acknowledged.resize(risk_count, false);
    }

    /// 设置数据并显式请求选中指定批注。
    ///
    /// 等价于先 [`ReviewPanelModel::set_data`] 再 [`ReviewPanelModel::request_selection`]：
    /// 批注已存在时立即选中并同步详情；尚未出现在数据中时记为待选，下一次数据包含它时自动选中。
    pub fn set_data_and_select(&mut self, data: ReviewPanelData, selected: AnnotationId) {
        self.set_data(data);
        let _ = self.request_selection(selected);
    }

    fn sync_composer_kind(
        &mut self,
        previous: Option<&NewAnnotationContext>,
        current: Option<&NewAnnotationContext>,
    ) {
        match current {
            Some(context) => {
                if previous != Some(context) || !context.is_valid_kind(self.composer_kind) {
                    self.composer_kind = context.default_kind();
                }
            }
            None => {
                if previous.is_some() {
                    self.composer_kind = AnnotationKind::Global;
                }
            }
        }
    }

    /// 当前筛选条件。
    pub fn filter(&self) -> AnnotationFilter {
        self.filter
    }

    /// 切换筛选条件；若当前选中项不在新筛选结果中，自动选中首个可见项。
    /// 返回选择是否发生变化。
    pub fn set_filter(&mut self, filter: AnnotationFilter) -> bool {
        if self.filter == filter {
            return false;
        }
        let old_selected = self.selected_id();
        self.filter = filter;
        if let Some(pending) = self.pending_selection
            && self.contains(pending)
            && !self
                .filtered_sorted_entries()
                .iter()
                .any(|entry| entry.annotation.id() == pending)
        {
            self.pending_selection = None;
        }
        if self.pending_selection.is_none()
            && self.selected.is_none_or(|id| {
                !self
                    .filtered_sorted_entries()
                    .iter()
                    .any(|e| e.annotation.id() == id)
            })
        {
            self.selected = self.first_visible_id();
        }
        if self.selected_id() != old_selected {
            self.reset_selection_state();
            true
        } else {
            false
        }
    }

    /// 选中指定批注（必须存在于数据中）；返回选择是否发生变化。
    pub fn select(&mut self, id: AnnotationId) -> bool {
        if !self.contains(id) {
            return false;
        }
        let old_selected = self.selected_id();
        let old_slot = self.selected;
        self.pending_selection = None;
        self.selected = Some(id);
        let changed = old_selected != Some(id) || old_slot != Some(id);
        if changed {
            self.reset_selection_state();
        }
        changed
    }

    /// 请求选中指定批注，可在数据刷新前调用（例如新建批注后立即选中新批注）。
    ///
    /// - 若批注已在当前数据中：立即选中并同步详情卡，返回 `true`；
    /// - 若尚未出现：记为待选（[`ReviewPanelModel::selected_id`] 返回该 ID、详情为空，
    ///   不会停留在旧批注），下一次 [`ReviewPanelModel::set_data`] 包含它时自动选中并同步详情卡，
    ///   返回 `false`。
    pub fn request_selection(&mut self, id: AnnotationId) -> bool {
        if self.contains(id) {
            let _ = self.select(id);
            return true;
        }
        let old_selected = self.selected_id();
        self.pending_selection = Some(id);
        if old_selected != Some(id) {
            self.reset_selection_state();
        }
        false
    }

    /// 当前待选批注（已请求但尚未出现在数据中）。
    pub fn pending_selection(&self) -> Option<AnnotationId> {
        self.pending_selection
    }

    /// 清除待选请求；返回是否确实清除了待选状态。
    pub fn clear_pending_selection(&mut self) -> bool {
        let Some(pending) = self.pending_selection.take() else {
            return false;
        };
        if self.selected.is_some_and(|id| !self.contains(id)) {
            self.selected = None;
        }
        if self.selected.is_none() && !self.contains(pending) {
            self.selected = self.first_visible_id();
        }
        self.reset_selection_state();
        true
    }

    /// 当前选中的批注标识；存在待选请求时返回待选 ID。
    pub fn selected_id(&self) -> Option<AnnotationId> {
        self.pending_selection.or(self.selected)
    }

    /// 当前选中的批注条目。
    pub fn selected_entry(&self) -> Option<&AnnotationEntry> {
        let id = self.selected_id()?;
        self.data
            .annotations
            .iter()
            .find(|entry| entry.annotation.id() == id)
    }

    /// 筛选标签页（含各筛选项计数与激活状态）。
    pub fn filter_tabs(&self) -> Vec<FilterTabView> {
        AnnotationFilter::ALL
            .into_iter()
            .map(|filter| FilterTabView {
                filter,
                label: filter.label(),
                count: self
                    .data
                    .annotations
                    .iter()
                    .filter(|entry| self.matches_filter(entry, filter))
                    .count(),
                active: filter == self.filter,
            })
            .collect()
    }

    /// 当前筛选下的批注列表（已按文件 + 行排序）。
    pub fn list_rows(&self) -> Vec<AnnotationRowView> {
        self.filtered_sorted_entries()
            .into_iter()
            .map(|entry| self.build_row(entry))
            .collect()
    }

    /// 当前选中批注的详情。
    pub fn detail(&self) -> Option<AnnotationDetailView> {
        let entry = self.selected_entry()?;
        Some(self.build_detail(entry))
    }

    /// 审批区显示数据。
    pub fn approval_view(&self) -> ApprovalView {
        build_approval_view(&self.data)
    }

    /// 新建批注编辑器显示数据（无上下文时为 `None`）。
    pub fn composer_view(&self) -> Option<ComposerView> {
        let context = self.data.composer.as_ref()?;
        let selected_kind = self.effective_composer_kind()?;
        let options = AnnotationKind::ALL
            .into_iter()
            .map(|kind| ComposerTypeOption {
                kind,
                label: kind.label(),
                enabled: context.is_valid_kind(kind),
                selected: kind == selected_kind,
            })
            .collect();
        let range = context.line_range.filter(LineRange::is_valid);
        let selected_text_preview = context
            .selected_text
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| format::truncate_chars(text, 180));
        Some(ComposerView {
            context_label: format::composer_context_label(context.file.as_deref(), range),
            selected_text_preview,
            options,
            selected_kind,
        })
    }

    /// 设置 / 清除新建批注上下文（保持已选类型，若仍合法）。
    pub fn set_composer(&mut self, context: Option<NewAnnotationContext>) {
        if self.data.composer == context {
            return;
        }
        let previous = self.data.composer.clone();
        self.data.composer = context;
        let current = self.data.composer.clone();
        self.sync_composer_kind(previous.as_ref(), current.as_ref());
    }

    /// 切换新建批注类型（仅当上下文允许时生效）；返回是否发生变化。
    pub fn set_composer_kind(&mut self, kind: AnnotationKind) -> bool {
        let Some(context) = &self.data.composer else {
            return false;
        };
        if !context.is_valid_kind(kind) || self.composer_kind == kind {
            return false;
        }
        self.composer_kind = kind;
        true
    }

    /// 根据当前输入正文构造 [`ReviewPanelEvent::CreateAnnotation`]；正文为空或类型不合法时为 `None`。
    pub fn build_create_event(&self, body: &str) -> Option<ReviewPanelEvent> {
        let context = self.data.composer.as_ref()?;
        let kind = self.effective_composer_kind()?;
        let body = body.trim();
        if body.is_empty() || !context.is_valid_kind(kind) {
            return None;
        }
        let (file, side, line_range) = match kind {
            AnnotationKind::Global => (None, None, None),
            AnnotationKind::File => (context.file.clone(), None, None),
            AnnotationKind::Line | AnnotationKind::MultiLine | AnnotationKind::Selection => {
                (context.file.clone(), context.side, context.line_range)
            }
        };
        Some(ReviewPanelEvent::CreateAnnotation {
            kind,
            file,
            side,
            line_range,
            body: body.to_string(),
        })
    }

    /// 审计区是否展开。
    pub fn audit_expanded(&self) -> bool {
        self.audit_expanded
    }

    /// 切换审计区展开状态；返回切换后的状态。
    pub fn toggle_audit(&mut self) -> bool {
        self.audit_expanded = !self.audit_expanded;
        self.audit_expanded
    }

    /// 切换 Override 表单；返回切换后是否打开。
    pub fn toggle_override_form(&mut self) -> bool {
        if self.override_open {
            self.override_open = false;
            self.risk_acknowledged.clear();
            return false;
        }
        let Some((allowed, risk_count)) = self.selected_annotation().map(|annotation| {
            (
                decision_actions(annotation).override_original,
                annotation
                    .latest_assessment()
                    .map_or(0, |assessment| assessment.risks.len()),
            )
        }) else {
            return false;
        };
        if !allowed {
            return false;
        }
        self.override_open = true;
        self.reassess_open = false;
        self.risk_acknowledged = vec![false; risk_count];
        true
    }

    /// Override 表单是否打开。
    pub fn override_open(&self) -> bool {
        self.override_open
    }

    /// 勾选 / 取消勾选第 `index` 条风险确认；返回是否有效。
    pub fn toggle_risk_ack(&mut self, index: usize) -> bool {
        let risk_count = self.selected_risk_count();
        if index >= risk_count {
            return false;
        }
        if self.risk_acknowledged.len() < risk_count {
            self.risk_acknowledged.resize(risk_count, false);
        }
        if let Some(slot) = self.risk_acknowledged.get_mut(index) {
            *slot = !*slot;
        }
        true
    }

    /// Override 表单的显示数据（表单未打开或当前不可 Override 时为 `None`）。
    pub fn override_form(&self) -> Option<OverrideFormView> {
        if !self.override_open {
            return None;
        }
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).override_original {
            return None;
        }
        Some(build_override_form(annotation, &self.risk_acknowledged))
    }

    /// 根据 Override 指令与风险确认构造决策事件；未填写指令、风险未全部确认或当前不可 Override 时为 `None`。
    pub fn build_override_event(&self, instruction: &str) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).override_original {
            return None;
        }
        let instruction = instruction.trim();
        if instruction.is_empty() {
            return None;
        }
        let risks = annotation
            .latest_assessment()
            .map_or(&[][..], |assessment| assessment.risks.as_slice());
        let all_acknowledged = (0..risks.len())
            .all(|index| self.risk_acknowledged.get(index).copied().unwrap_or(false));
        if !all_acknowledged {
            return None;
        }
        Some(ReviewPanelEvent::Decide {
            annotation: annotation.id(),
            decision: DecisionKind::Override {
                instruction: instruction.to_string(),
                risks_acknowledged: risks.to_vec(),
            },
        })
    }

    /// 切换“要求进一步解释”表单；返回切换后是否打开。
    pub fn toggle_reassess_form(&mut self) -> bool {
        if self.reassess_open {
            self.reassess_open = false;
            return false;
        }
        let Some(allowed) = self
            .selected_annotation()
            .map(|annotation| decision_actions(annotation).request_reassessment)
        else {
            return false;
        };
        if !allowed {
            return false;
        }
        self.reassess_open = true;
        self.override_open = false;
        self.risk_acknowledged.clear();
        true
    }

    /// “要求进一步解释”表单是否打开。
    pub fn reassess_open(&self) -> bool {
        self.reassess_open
    }

    /// 构造“要求进一步解释”决策事件；问题为空或当前不可请求时为 `None`。
    pub fn build_reassess_event(&self, question: &str) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).request_reassessment {
            return None;
        }
        let question = question.trim();
        if question.is_empty() {
            return None;
        }
        Some(ReviewPanelEvent::Decide {
            annotation: annotation.id(),
            decision: DecisionKind::RequestReassessment {
                question: question.to_string(),
            },
        })
    }

    /// 关闭 Override / 重新评估表单并清空风险确认。
    pub fn close_decision_forms(&mut self) {
        self.override_open = false;
        self.reassess_open = false;
        self.risk_acknowledged.clear();
    }

    /// 构造“接受 AI 建议”决策事件。
    pub fn build_agree_event(&self) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).agree_with_ai {
            return None;
        }
        Some(ReviewPanelEvent::Decide {
            annotation: annotation.id(),
            decision: DecisionKind::AgreeWithAi,
        })
    }

    /// 构造“暂不处理”决策事件。
    pub fn build_defer_event(&self) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).defer {
            return None;
        }
        Some(ReviewPanelEvent::Decide {
            annotation: annotation.id(),
            decision: DecisionKind::Defer,
        })
    }

    /// 构造修改批注正文事件；正文为空或批注已解决时为 `None`。
    pub fn build_edit_event(&self, new_body: &str) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).edit_annotation {
            return None;
        }
        let new_body = new_body.trim();
        if new_body.is_empty() {
            return None;
        }
        Some(ReviewPanelEvent::EditAnnotation {
            annotation: annotation.id(),
            new_body: new_body.to_string(),
        })
    }

    /// 构造删除批注事件；批注已解决时为 `None`。
    pub fn build_delete_event(&self) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).delete {
            return None;
        }
        Some(ReviewPanelEvent::DeleteAnnotation {
            annotation: annotation.id(),
        })
    }

    /// 构造回复事件；正文为空时为 `None`。
    pub fn build_reply_event(&self, body: &str) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        let body = body.trim();
        if body.is_empty() {
            return None;
        }
        Some(ReviewPanelEvent::Reply {
            annotation: annotation.id(),
            body: body.to_string(),
        })
    }

    /// 构造请求 AI 评估事件；当前状态不允许时为 `None`。
    pub fn build_request_assessment_event(&self) -> Option<ReviewPanelEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).request_assessment {
            return None;
        }
        Some(ReviewPanelEvent::RequestAssessment {
            annotation: annotation.id(),
        })
    }

    /// 构造人工 Resolve 事件；当前状态不允许人工解决时为 `None`。
    pub fn build_resolve_event(&self) -> Option<ReviewPanelLifecycleEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).resolve {
            return None;
        }
        Some(ReviewPanelLifecycleEvent::ResolveAnnotation {
            annotation: annotation.id(),
        })
    }

    /// 构造人工 Reopen 事件；仅 `Resolved` 状态可用，否则为 `None`。
    pub fn build_reopen_event(&self) -> Option<ReviewPanelLifecycleEvent> {
        let annotation = self.selected_annotation()?;
        if !decision_actions(annotation).reopen {
            return None;
        }
        Some(ReviewPanelLifecycleEvent::ReopenAnnotation {
            annotation: annotation.id(),
        })
    }

    /// 当前选中批注的人工实现状态操作启用状态。
    pub fn implementation_actions(&self) -> ImplementationActions {
        self.selected_annotation()
            .map_or_else(ImplementationActions::default, |annotation| {
                implementation_actions(annotation, self.data.current_version)
            })
    }

    /// 构造人工实现状态更新事件；按领域状态机与当前版本校验。
    ///
    /// - 失败 / 跳过需要非空原因（自动去除首尾空白），否则返回 `None`；
    /// - 标记已实现 / 已验证需要当前版本（已验证优先沿用已关联实现版本），否则返回 `None`；
    /// - 当前生命周期或实现状态转换不允许该操作时返回 `None`。
    pub fn build_implementation_update_event(
        &self,
        kind: ImplementationUpdateKind,
        reason: &str,
    ) -> Option<ReviewPanelLifecycleEvent> {
        let annotation = self.selected_annotation()?;
        if !implementation_action_enabled(kind, annotation, self.data.current_version) {
            return None;
        }
        let status =
            implementation_target_status(kind, annotation, self.data.current_version, reason)?;
        if kind.requires_reason() && reason.trim().is_empty() {
            return None;
        }
        Some(ReviewPanelLifecycleEvent::UpdateImplementation {
            annotation: annotation.id(),
            status,
        })
    }

    /// 构造审批“请求修改”事件；仅在 HumanReview 或 Approved 状态可用。
    pub fn build_approval_request_changes_event(&self) -> Option<ReviewPanelEvent> {
        let view = self.approval_view();
        view.can_request_changes
            .then_some(ReviewPanelEvent::ApprovalAction {
                action: ApprovalAction::RequestChanges,
            })
    }

    /// 构造审批“批准此版本”事件；仅在 HumanReview 且已指定当前版本时可用。
    pub fn build_approval_approve_event(&self) -> Option<ReviewPanelEvent> {
        let view = self.approval_view();
        let version_id = view.approve_version?;
        Some(ReviewPanelEvent::ApprovalAction {
            action: ApprovalAction::Approve { version_id },
        })
    }

    // ---- 内部辅助 --------------------------------------------------------

    fn contains(&self, id: AnnotationId) -> bool {
        self.data
            .annotations
            .iter()
            .any(|entry| entry.annotation.id() == id)
    }

    fn selected_annotation(&self) -> Option<&Annotation> {
        self.selected_entry().map(|entry| &entry.annotation)
    }

    fn selected_risk_count(&self) -> usize {
        self.selected_annotation()
            .and_then(Annotation::latest_assessment)
            .map_or(0, |assessment| assessment.risks.len())
    }

    fn reset_selection_state(&mut self) {
        self.override_open = false;
        self.reassess_open = false;
        self.risk_acknowledged.clear();
        self.audit_expanded = false;
    }

    fn effective_composer_kind(&self) -> Option<AnnotationKind> {
        let context = self.data.composer.as_ref()?;
        Some(if context.is_valid_kind(self.composer_kind) {
            self.composer_kind
        } else {
            context.default_kind()
        })
    }

    fn first_visible_id(&self) -> Option<AnnotationId> {
        self.filtered_sorted_entries()
            .first()
            .map(|entry| entry.annotation.id())
    }

    fn filtered_sorted_entries(&self) -> Vec<&AnnotationEntry> {
        let mut entries: Vec<&AnnotationEntry> = self
            .data
            .annotations
            .iter()
            .filter(|entry| self.matches_filter(entry, self.filter))
            .collect();
        entries.sort_by_key(|entry| sort_key(entry));
        entries
    }

    fn matches_filter(&self, entry: &AnnotationEntry, filter: AnnotationFilter) -> bool {
        match filter {
            AnnotationFilter::All => true,
            AnnotationFilter::CurrentFile => match (
                entry.annotation.target().file(),
                self.data.current_file.as_deref(),
            ) {
                (Some(file), Some(current)) => file == current,
                _ => false,
            },
            AnnotationFilter::NeedsDecision => needs_human_decision(&entry.annotation),
            AnnotationFilter::Stale => is_entry_stale(entry),
        }
    }

    fn build_row(&self, entry: &AnnotationEntry) -> AnnotationRowView {
        let annotation = &entry.annotation;
        let assessment = verdict_badge(annotation.latest_assessment());
        let decision = decision_badge(annotation.human_decision());
        let implementation = implementation_badge(
            annotation.implementation_status(),
            &self.data.version_labels,
        );
        let stale = is_entry_stale(entry).then(|| BadgeView::new("已失效", BadgeTone::Warning));
        let anchor = annotation.target().anchor();
        let anchor_range = anchor
            .map(|anchor| LineRange::new(anchor.start_line, anchor.end_line))
            .filter(LineRange::is_valid);
        let anchor_side = anchor.map(|anchor| anchor.side);
        AnnotationRowView {
            id: annotation.id(),
            selected: self.selected_id() == Some(annotation.id()),
            location: format::location_label(annotation.target()),
            target_file: annotation.target().file().map(str::to_string),
            anchor_side,
            anchor_range,
            kind_label: format::target_kind_label(annotation.target()),
            body_preview: format::preview_text(annotation.body(), 96),
            created_at: format::format_time(annotation.created_at()),
            assessment: AxisBadge {
                axis: "AI 评估",
                text: assessment.text,
                tone: assessment.tone,
            },
            decision: AxisBadge {
                axis: "人工决策",
                text: decision.text,
                tone: decision.tone,
            },
            implementation: AxisBadge {
                axis: "实现状态",
                text: implementation.text,
                tone: implementation.tone,
            },
            stale,
        }
    }

    fn build_detail(&self, entry: &AnnotationEntry) -> AnnotationDetailView {
        let annotation = &entry.annotation;
        let actions = decision_actions(annotation);
        let anchor = annotation.target().anchor();
        let anchor_range = anchor
            .map(|anchor| LineRange::new(anchor.start_line, anchor.end_line))
            .filter(LineRange::is_valid);
        let anchor_side = anchor.map(|anchor| anchor.side);
        let stale_reason = entry.stale_reason.clone();
        let is_stale = annotation.is_stale() || stale_reason.is_some();
        let assessments = annotation.assessments();
        let assessment = assessments.last().map(|latest| {
            build_assessment_view(
                latest,
                assessments.len(),
                anchor_side,
                &entry.validation_warnings,
            )
        });
        let decision = annotation
            .human_decision()
            .map(|decision| build_decision_view(decision, assessments));
        let audit = build_audit(annotation.audit());
        let decision_history = audit
            .iter()
            .filter(|item| item.action == "decision_recorded")
            .cloned()
            .collect();
        let replies = annotation
            .replies()
            .iter()
            .map(|reply| ReplyView {
                author: format::actor_label(&reply.author),
                is_agent: reply.author.is_agent(),
                body: reply.body.clone(),
                time: format::format_time(reply.created_at),
            })
            .collect();
        let implementation = build_implementation(annotation, &self.data.version_labels);
        let implementation_actions = implementation_actions(annotation, self.data.current_version);
        let implementation_hint = implementation_hint(annotation, self.data.current_version);
        let relations = build_relations(annotation.id(), &self.data);
        let override_open = self.override_open && actions.override_original;
        let override_form =
            override_open.then(|| build_override_form(annotation, &self.risk_acknowledged));
        let reassess_open = self.reassess_open && actions.request_reassessment;
        AnnotationDetailView {
            id: annotation.id(),
            kind_label: format::target_kind_label(annotation.target()),
            location: format::location_label(annotation.target()),
            target_file: annotation.target().file().map(str::to_string),
            anchor_side,
            anchor_range,
            selected_text: anchor.map(|anchor| anchor.selected_text.clone()),
            body: annotation.body().to_string(),
            author: format::actor_label(annotation.author()),
            created_at: format::format_time(annotation.created_at()),
            edited_at: annotation.edited_at().map(format::format_time),
            status: status_badge(annotation.status()),
            is_stale,
            stale_reason,
            assessment,
            assessment_count: assessments.len(),
            decision,
            decision_history,
            audit,
            audit_expanded: self.audit_expanded,
            replies,
            implementation,
            relations,
            actions,
            implementation_actions,
            implementation_hint,
            decision_hint: decision_hint(annotation),
            override_open,
            override_form,
            reassess_open,
        }
    }
}

/// 列表排序键：文件（全局最后）→ 起始行（文件级最后）→ 结束行 → 批注 ID。
fn sort_key(entry: &AnnotationEntry) -> (u8, String, u32, u32, AnnotationId) {
    let annotation = &entry.annotation;
    let id = annotation.id();
    match annotation.target() {
        rw_core::AnnotationTarget::Global => (1, String::new(), u32::MAX, u32::MAX, id),
        rw_core::AnnotationTarget::File { file } => (0, file.clone(), u32::MAX, u32::MAX, id),
        _ => match annotation.target().anchor() {
            Some(anchor) => (
                0,
                anchor.file.clone(),
                anchor.start_line,
                anchor.end_line,
                id,
            ),
            None => (1, String::new(), u32::MAX, u32::MAX, id),
        },
    }
}

fn is_entry_stale(entry: &AnnotationEntry) -> bool {
    entry.annotation.is_stale() || entry.stale_reason.is_some()
}

fn needs_human_decision(annotation: &Annotation) -> bool {
    if annotation.is_resolved() {
        return false;
    }
    matches!(
        annotation.status(),
        AnnotationStatus::Assessed | AnnotationStatus::Reopened
    ) && annotation.human_decision().is_none()
        && annotation
            .latest_assessment()
            .is_some_and(|assessment| assessment.requires_human_decision)
}

fn decision_actions(annotation: &Annotation) -> DecisionActions {
    let has_assessment = annotation.latest_assessment().is_some();
    let decidable = matches!(
        annotation.status(),
        AnnotationStatus::Assessed | AnnotationStatus::Decided | AnnotationStatus::Reopened
    );
    let reagree_base = has_assessment && decidable;
    let can_reassess = has_assessment
        && (decidable
            || matches!(
                annotation.status(),
                AnnotationStatus::Modifying | AnnotationStatus::Verifying
            ));
    let editable = !annotation.is_resolved();
    DecisionActions {
        agree_with_ai: reagree_base,
        override_original: reagree_base,
        request_reassessment: can_reassess,
        edit_annotation: editable,
        defer: reagree_base,
        delete: editable,
        request_assessment: matches!(
            annotation.status(),
            AnnotationStatus::Created
                | AnnotationStatus::Reopened
                | AnnotationStatus::Assessed
                | AnnotationStatus::Decided
        ),
        resolve: can_human_resolve(annotation),
        reopen: annotation.status() == AnnotationStatus::Resolved,
    }
}

/// 镜像 `rw-core::Annotation::resolve` 的人工解决前提（含实现是否属于当前决策）。
fn can_human_resolve(annotation: &Annotation) -> bool {
    let implementation_done = matches!(
        annotation.implementation_status(),
        ImplementationStatus::Implemented { .. } | ImplementationStatus::Verified { .. }
    ) && annotation.implementation_matches_current_decision();
    match annotation.status() {
        AnnotationStatus::Verifying => implementation_done,
        AnnotationStatus::Decided => {
            implementation_done
                || match annotation.human_decision().map(|decision| &decision.kind) {
                    Some(DecisionKind::Defer) => true,
                    Some(DecisionKind::AgreeWithAi) => {
                        let assessment = annotation
                            .decision_assessment()
                            .or_else(|| annotation.latest_assessment());
                        matches!(
                            assessment.map(|item| item.verdict),
                            Some(AssessmentVerdict::Rejected)
                        )
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

/// 镜像 `rw-core` 的实现状态转换表（`validate_implementation_transition`）。
fn implementation_transition_allowed(
    from: &ImplementationStatus,
    to: &ImplementationStatus,
) -> bool {
    use ImplementationStatus::{
        Failed, Implemented, InProgress, NotStarted, Planned, Skipped, Verified,
    };
    let allowed = matches!(
        (from, to),
        (
            NotStarted | Planned | InProgress,
            Planned | InProgress | Implemented { .. } | Failed { .. } | Skipped { .. },
        ) | (
            Implemented { .. },
            Implemented { .. } | InProgress | Verified { .. }
        ) | (Verified { .. }, Verified { .. } | InProgress)
            | (
                Failed { .. },
                Planned | InProgress | Failed { .. } | Skipped { .. }
            )
            | (Skipped { .. }, InProgress)
    );
    if !allowed {
        return false;
    }
    if let (
        Implemented {
            version_id: implemented,
        },
        Verified {
            version_id: verified,
        },
    ) = (from, to)
        && implemented != verified
    {
        return false;
    }
    true
}

/// 人工更新实现状态必须处于这些生命周期状态（镜像 `Annotation::update_implementation`）。
fn implementation_lifecycle_allows(annotation: &Annotation) -> bool {
    matches!(
        annotation.status(),
        AnnotationStatus::Decided
            | AnnotationStatus::Modifying
            | AnnotationStatus::Verifying
            | AnnotationStatus::Reopened
    )
}

/// 构造目标实现状态但不校验原因是否非空（供按钮启用判断与事件构造共用）。
fn implementation_target_status(
    kind: ImplementationUpdateKind,
    annotation: &Annotation,
    current_version: Option<VersionId>,
    reason: &str,
) -> Option<ImplementationStatus> {
    match kind {
        ImplementationUpdateKind::Planned => Some(ImplementationStatus::Planned),
        ImplementationUpdateKind::StartProgress => Some(ImplementationStatus::InProgress),
        ImplementationUpdateKind::MarkImplemented => Some(ImplementationStatus::Implemented {
            version_id: current_version?,
        }),
        ImplementationUpdateKind::MarkVerified => {
            let version_id = annotation
                .implementation_status()
                .version_id()
                .or(current_version)?;
            Some(ImplementationStatus::Verified { version_id })
        }
        ImplementationUpdateKind::MarkFailed => {
            let reason = reason.trim();
            if reason.is_empty() {
                return None;
            }
            Some(ImplementationStatus::Failed {
                reason: reason.to_string(),
            })
        }
        ImplementationUpdateKind::Skip => {
            let reason = reason.trim();
            if reason.is_empty() {
                return None;
            }
            Some(ImplementationStatus::Skipped {
                reason: reason.to_string(),
            })
        }
    }
}

fn implementation_action_enabled(
    kind: ImplementationUpdateKind,
    annotation: &Annotation,
    current_version: Option<VersionId>,
) -> bool {
    if !implementation_lifecycle_allows(annotation) {
        return false;
    }
    let from = annotation.implementation_status();
    let target = match kind {
        ImplementationUpdateKind::MarkFailed => ImplementationStatus::Failed {
            reason: String::new(),
        },
        ImplementationUpdateKind::Skip => ImplementationStatus::Skipped {
            reason: String::new(),
        },
        other => match implementation_target_status(other, annotation, current_version, "") {
            Some(status) => status,
            None => return false,
        },
    };
    from != &target && implementation_transition_allowed(from, &target)
}

fn implementation_actions(
    annotation: &Annotation,
    current_version: Option<VersionId>,
) -> ImplementationActions {
    ImplementationActions {
        plan: implementation_action_enabled(
            ImplementationUpdateKind::Planned,
            annotation,
            current_version,
        ),
        start_progress: implementation_action_enabled(
            ImplementationUpdateKind::StartProgress,
            annotation,
            current_version,
        ),
        mark_implemented: implementation_action_enabled(
            ImplementationUpdateKind::MarkImplemented,
            annotation,
            current_version,
        ),
        mark_verified: implementation_action_enabled(
            ImplementationUpdateKind::MarkVerified,
            annotation,
            current_version,
        ),
        mark_failed: implementation_action_enabled(
            ImplementationUpdateKind::MarkFailed,
            annotation,
            current_version,
        ),
        skip: implementation_action_enabled(
            ImplementationUpdateKind::Skip,
            annotation,
            current_version,
        ),
    }
}

fn implementation_hint(annotation: &Annotation, current_version: Option<VersionId>) -> String {
    if annotation.is_resolved() {
        return "批注已解决；如需继续处理，请由人工重新打开。".to_string();
    }
    if !implementation_lifecycle_allows(annotation) {
        return "作出人工决策后，可手动更新实现状态或由 AI 更新实现进度。".to_string();
    }
    let actions = implementation_actions(annotation, current_version);
    if !actions.any() {
        return "当前实现状态没有可用的人工更新操作。".to_string();
    }
    if current_version.is_none() && !actions.mark_verified {
        return "人工可更新实现状态；标记已实现 / 已验证需要当前版本，失败 / 跳过需要填写原因。"
            .to_string();
    }
    "人工可更新实现状态；失败 / 跳过需要填写原因，标记已验证需基于已实现状态并关联同一版本。"
        .to_string()
}

fn decision_hint(annotation: &Annotation) -> String {
    let status = annotation.status();
    if annotation.is_resolved() {
        return "批注已解决；如需继续处理，请先由人工重新打开。".to_string();
    }
    if can_human_resolve(annotation) {
        return match status {
            AnnotationStatus::Verifying => {
                "修改已实现 / 已验证，等待人工确认解决（Resolve）。".to_string()
            }
            _ => "人工可确认解决（Resolve），或继续由 AI 修改 / 补充说明。".to_string(),
        };
    }
    if annotation.latest_assessment().is_none() {
        return match status {
            AnnotationStatus::Assessing => "AI 正在评估，等待评估结果。".to_string(),
            _ => "尚未有 AI 评估，请先请求 AI 评估后再作人工决策。".to_string(),
        };
    }
    match status {
        AnnotationStatus::Assessing => "已请求进一步解释，等待 AI 重新评估。".to_string(),
        AnnotationStatus::Modifying | AnnotationStatus::Verifying => {
            "修改 / 验证进行中，仅可要求进一步解释。".to_string()
        }
        _ => "请选择：接受 AI 建议、坚持原始批注、要求进一步解释、修改批注或暂不处理。".to_string(),
    }
}

fn verdict_tone(verdict: Option<AssessmentVerdict>) -> BadgeTone {
    match verdict {
        None => BadgeTone::Neutral,
        Some(AssessmentVerdict::Accepted) => BadgeTone::Success,
        Some(AssessmentVerdict::PartiallyAccepted) => BadgeTone::Warning,
        Some(AssessmentVerdict::Rejected) => BadgeTone::Danger,
        Some(AssessmentVerdict::NeedClarification) => BadgeTone::Info,
    }
}

fn verdict_badge(assessment: Option<&AiAssessment>) -> BadgeView {
    let verdict = assessment.map(|assessment| assessment.verdict);
    BadgeView::new(format::verdict_label(verdict), verdict_tone(verdict))
}

fn decision_tone(kind: Option<&DecisionKind>) -> BadgeTone {
    match kind {
        None => BadgeTone::Neutral,
        Some(DecisionKind::AgreeWithAi) => BadgeTone::Success,
        Some(DecisionKind::Override { .. }) => BadgeTone::Warning,
        Some(DecisionKind::RequestReassessment { .. }) => BadgeTone::Info,
        Some(DecisionKind::EditAnnotation) => BadgeTone::Info,
        Some(DecisionKind::Defer) => BadgeTone::Neutral,
    }
}

fn decision_badge(decision: Option<&HumanDecision>) -> BadgeView {
    let kind = decision.map(|decision| &decision.kind);
    BadgeView::new(format::decision_label(kind), decision_tone(kind))
}

fn implementation_tone(status: &ImplementationStatus) -> BadgeTone {
    match status {
        ImplementationStatus::NotStarted => BadgeTone::Neutral,
        ImplementationStatus::Planned | ImplementationStatus::InProgress => BadgeTone::Info,
        ImplementationStatus::Implemented { .. } | ImplementationStatus::Verified { .. } => {
            BadgeTone::Success
        }
        ImplementationStatus::Failed { .. } => BadgeTone::Danger,
        ImplementationStatus::Skipped { .. } => BadgeTone::Neutral,
    }
}

fn implementation_badge(
    status: &ImplementationStatus,
    labels: &BTreeMap<VersionId, String>,
) -> BadgeView {
    BadgeView::new(
        format::implementation_label(status, labels),
        implementation_tone(status),
    )
}

fn status_tone(status: AnnotationStatus) -> BadgeTone {
    match status {
        AnnotationStatus::Created => BadgeTone::Neutral,
        AnnotationStatus::Assessing => BadgeTone::Info,
        AnnotationStatus::Assessed => BadgeTone::Warning,
        AnnotationStatus::Decided => BadgeTone::Info,
        AnnotationStatus::Modifying | AnnotationStatus::Verifying => BadgeTone::Warning,
        AnnotationStatus::Resolved => BadgeTone::Success,
        AnnotationStatus::Reopened => BadgeTone::Warning,
    }
}

fn status_badge(status: AnnotationStatus) -> BadgeView {
    BadgeView::new(format::status_label(status), status_tone(status))
}

fn relation_tone(kind: RelationKind) -> BadgeTone {
    match kind {
        RelationKind::Duplicate => BadgeTone::Info,
        RelationKind::Conflict => BadgeTone::Danger,
        RelationKind::SameTarget => BadgeTone::Info,
        RelationKind::Dependency => BadgeTone::Neutral,
    }
}

fn build_evidence(evidence: &Evidence, side: AnchorSide) -> EvidenceView {
    let start = evidence.start_line.max(1);
    let end = evidence.end_line.max(start);
    let line_range = LineRange::new(start, end);
    let tone = match evidence.kind {
        EvidenceKind::Fact => BadgeTone::Info,
        EvidenceKind::Inference => BadgeTone::Warning,
    };
    EvidenceView {
        file: evidence.file.clone(),
        label: format::evidence_location_label(&evidence.file, line_range),
        description: evidence.description.clone(),
        kind_label: format::evidence_kind_label(evidence.kind),
        tone,
        side,
        line_range,
    }
}

fn build_assessment_view(
    assessment: &AiAssessment,
    total: usize,
    anchor_side: Option<AnchorSide>,
    validation_warnings: &[ValidationIssue],
) -> AssessmentView {
    let side = anchor_side.unwrap_or(AnchorSide::Version);
    let index_label = if total <= 1 {
        "第 1 次评估".to_string()
    } else {
        format!("第 {total} 次评估（共 {total} 次，展示最新）")
    };
    AssessmentView {
        verdict: verdict_badge(Some(assessment)),
        verdict_code: assessment.verdict.as_str(),
        confidence_percent: format::confidence_percent(assessment.confidence),
        confidence_disclaimer: CONFIDENCE_DISCLAIMER,
        intent: assessment.intent.clone(),
        reasoning_summary: assessment.reasoning_summary.clone(),
        evidence: assessment
            .evidence
            .iter()
            .map(|evidence| build_evidence(evidence, side))
            .collect(),
        risks: assessment.risks.clone(),
        alternative: assessment.alternative.clone(),
        questions: assessment.questions.clone(),
        requires_human_decision: assessment.requires_human_decision,
        assessed_at: format::format_time(assessment.assessed_at),
        assessor: format::actor_label(&assessment.assessor),
        index_label,
        validation_warnings: validation_warnings
            .iter()
            .map(|issue| ValidationIssueView {
                code: issue.code.as_str().to_string(),
                message: issue.message.clone(),
            })
            .collect(),
    }
}

fn build_decision_view(decision: &HumanDecision, assessments: &[AiAssessment]) -> DecisionView {
    let referenced = decision
        .assessment_index
        .and_then(|index| assessments.get(index));
    let verdict = referenced
        .or_else(|| assessments.last())
        .map(|assessment| assessment.verdict);
    let summary = format::decision_summary(&decision.kind, verdict);
    let (instruction, risks_acknowledged, question) = match &decision.kind {
        DecisionKind::Override {
            instruction,
            risks_acknowledged,
        } => (Some(instruction.clone()), risks_acknowledged.clone(), None),
        DecisionKind::RequestReassessment { question } => {
            (None, Vec::new(), Some(question.clone()))
        }
        _ => (None, Vec::new(), None),
    };
    DecisionView {
        badge: decision_badge(Some(decision)),
        summary,
        instruction,
        risks_acknowledged,
        question,
        note: decision.note.clone(),
        decided_by: format::actor_label(&decision.decided_by),
        decided_at: format::format_time(decision.decided_at),
        based_on_assessment: decision
            .assessment_index
            .map(|index| format!("基于第 {} 次评估", index + 1)),
    }
}

fn build_audit(events: &[rw_core::AuditEvent]) -> Vec<AuditEntryView> {
    events
        .iter()
        .map(|event| AuditEntryView {
            time: format::format_time(event.at),
            actor: format::actor_label(&event.actor),
            action: event.action.clone(),
            action_label: format::audit_action_label(&event.action),
            details: event.details.clone(),
        })
        .collect()
}

fn build_implementation(
    annotation: &Annotation,
    labels: &BTreeMap<VersionId, String>,
) -> ImplementationView {
    let status = annotation.implementation_status();
    let linked_version = status.version_id();
    let linked_version_label =
        linked_version.map(|version_id| format::version_display_label(labels, version_id));
    let modifications = annotation
        .modifications()
        .iter()
        .map(|record| ModificationView {
            time: format::format_time(record.at),
            actor: format::actor_label(&record.actor),
            version_label: record
                .version_id
                .map(|version_id| format::version_display_label(labels, version_id)),
            summary: record.summary.clone(),
            files: record.files.clone(),
        })
        .collect();
    ImplementationView {
        badge: implementation_badge(status, labels),
        linked_version,
        linked_version_label,
        detail: format::implementation_detail(status, labels),
        modifications,
    }
}

fn build_relations(id: AnnotationId, data: &ReviewPanelData) -> Vec<RelationView> {
    data.relations
        .iter()
        .filter_map(|relation| {
            if relation.source_id != id && relation.target_id != id {
                return None;
            }
            build_relation_view(id, relation, data)
        })
        .collect()
}

fn build_relation_view(
    id: AnnotationId,
    relation: &AnnotationRelation,
    data: &ReviewPanelData,
) -> Option<RelationView> {
    if relation.source_id != id && relation.target_id != id {
        return None;
    }
    let other_id = if relation.source_id == id {
        relation.target_id
    } else {
        relation.source_id
    };
    let other_location = data
        .annotations
        .iter()
        .find(|entry| entry.annotation.id() == other_id)
        .map(|entry| format::location_label(entry.annotation.target()))
        .unwrap_or_else(|| format!("批注 {}", format::short_id(other_id)));
    Some(RelationView {
        kind_label: format::relation_label(relation.kind),
        tone: relation_tone(relation.kind),
        other_id,
        other_location,
        reason: relation.reason.clone(),
        is_source: relation.source_id == id,
        conflicting_terms: relation.conflicting_terms.clone(),
    })
}

fn build_override_form(annotation: &Annotation, acknowledged: &[bool]) -> OverrideFormView {
    let risks = annotation
        .latest_assessment()
        .map_or(&[][..], |assessment| assessment.risks.as_slice());
    let items: Vec<RiskAcknowledgementView> = risks
        .iter()
        .enumerate()
        .map(|(index, risk)| RiskAcknowledgementView {
            text: risk.clone(),
            acknowledged: acknowledged.get(index).copied().unwrap_or(false),
        })
        .collect();
    let acknowledged_count = items.iter().filter(|item| item.acknowledged).count();
    OverrideFormView {
        all_acknowledged: acknowledged_count == items.len(),
        acknowledged_count,
        risks: items,
    }
}

fn approval_tone(state: &ApprovalState) -> BadgeTone {
    match state {
        ApprovalState::Draft => BadgeTone::Neutral,
        ApprovalState::AiAssessmentCompleted
        | ApprovalState::ImplementationCompleted
        | ApprovalState::VerificationCompleted => BadgeTone::Info,
        ApprovalState::HumanReview => BadgeTone::Warning,
        ApprovalState::RequestChanges => BadgeTone::Warning,
        ApprovalState::Approved { .. } => BadgeTone::Success,
    }
}

fn approval_hint(state: &ApprovalState, can_approve: bool) -> String {
    match state {
        ApprovalState::Draft => "等待 AI 评估完成。".to_string(),
        ApprovalState::AiAssessmentCompleted => "等待修改实现完成。".to_string(),
        ApprovalState::ImplementationCompleted => "等待验证完成。".to_string(),
        ApprovalState::VerificationCompleted => "等待人工发起人工审查。".to_string(),
        ApprovalState::HumanReview if can_approve => {
            "人工审查中：可批准当前版本或请求修改。".to_string()
        }
        ApprovalState::HumanReview => "人工审查中：当前未指定可批准的版本。".to_string(),
        ApprovalState::RequestChanges => "已要求修改；修改完成后需重新进入人工审查。".to_string(),
        ApprovalState::Approved { .. } => {
            "版本已获人工批准，但尚未自动落地；Apply 仍需单独人工确认。".to_string()
        }
    }
}

fn build_approval_view(data: &ReviewPanelData) -> ApprovalView {
    let approval: &ReviewApproval = &data.approval;
    let state = approval.state();
    let labels = &data.version_labels;
    let state_label = format::approval_state_label(state, labels);
    let approved_version = approval.approved_version();
    let approved_version_label =
        approved_version.map(|version_id| format::version_display_label(labels, version_id));
    let (approved_by, approved_at) = match state {
        ApprovalState::Approved { by, at, .. } => (
            Some(format::actor_label(by)),
            Some(format::format_time(*at)),
        ),
        _ => (None, None),
    };
    let can_request_changes = matches!(
        state,
        ApprovalState::HumanReview | ApprovalState::Approved { .. }
    );
    let approve_version = matches!(state, ApprovalState::HumanReview)
        .then_some(data.current_version)
        .flatten();
    let can_approve = approve_version.is_some();
    ApprovalView {
        state: BadgeView::new(state_label, approval_tone(state)),
        approved: approval.is_approved(),
        approved_version,
        approved_version_label,
        approved_by,
        approved_at,
        current_version_label: data
            .current_version
            .map(|version_id| format::version_display_label(labels, version_id)),
        can_request_changes,
        can_approve,
        approve_version,
        approve_version_label: approve_version
            .map(|version_id| format::version_display_label(labels, version_id)),
        hint: approval_hint(state, can_approve),
        never_automatic_note: APPROVAL_NEVER_AUTOMATIC_NOTE,
        audit: build_audit(approval.audit()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_ai_review::{RelationKind, ValidationCode, ValidationIssue};
    use rw_annotation::create_anchor;
    use rw_core::{Actor, AnnotationTarget, Evidence, EvidenceKind, Timestamp, VersionId};

    fn at(millis: i64) -> Timestamp {
        Timestamp::from_unix_millis(millis)
    }

    fn anchor(file: &str, start: u32, end: u32, side: AnchorSide) -> rw_core::CodeAnchor {
        let lines: Vec<&str> = (0..100).map(|_| "let value = 1;").collect();
        create_anchor(&lines, side, start, end, VersionId::new(), file, "blob")
    }

    fn make_annotation(file: &str, line: u32, body: &str, created: i64) -> Annotation {
        let human = Actor::human("alice");
        let version_id = VersionId::new();
        let target = AnnotationTarget::Line {
            anchor: anchor(file, line, line, AnchorSide::Version),
        };
        Annotation::new(
            rw_core::SessionId::new(),
            version_id,
            target,
            body,
            &human,
            at(created),
        )
        .expect("human creates annotation")
    }

    fn assessment(verdict: AssessmentVerdict, risks: Vec<&str>) -> AiAssessment {
        AiAssessment {
            verdict,
            confidence: 0.92,
            intent: "简化网络请求结果处理".to_string(),
            reasoning_summary: "当前函数运行在 UI 主线程，不适合改为同步请求".to_string(),
            evidence: vec![Evidence {
                file: "src/network.cpp".to_string(),
                start_line: 120,
                end_line: 125,
                description: "调用链涉及 UI 线程".to_string(),
                kind: EvidenceKind::Fact,
            }],
            risks: risks.into_iter().map(str::to_string).collect(),
            alternative: Some("保留异步请求，调整结果处理方式".to_string()),
            questions: Vec::new(),
            requires_human_decision: true,
            assessed_at: at(1_700_000_000_000),
            assessor: Actor::agent("reviewer", None),
        }
    }

    fn assessed(verdict: AssessmentVerdict, risks: Vec<&str>) -> Annotation {
        let mut annotation =
            make_annotation("src/network.cpp", 120, "这里应该使用同步调用。", 1_000);
        let agent = Actor::agent("reviewer", None);
        annotation
            .add_assessment(&agent, assessment(verdict, risks), at(2_000))
            .expect("agent assessment");
        annotation
    }

    fn model_with(entries: Vec<AnnotationEntry>) -> ReviewPanelModel {
        let mut model = ReviewPanelModel::new();
        model.set_data(ReviewPanelData::new().with_annotations(entries));
        model
    }

    #[test]
    fn filters_and_sorting_by_file_and_line() {
        let mut entries = vec![
            AnnotationEntry::new(make_annotation("src/b.rs", 5, "b5", 1)),
            AnnotationEntry::new(make_annotation("src/a.rs", 20, "a20", 2)),
            AnnotationEntry::new(make_annotation("src/a.rs", 3, "a3", 3)),
            AnnotationEntry {
                annotation: {
                    let human = Actor::human("alice");
                    Annotation::new(
                        rw_core::SessionId::new(),
                        VersionId::new(),
                        AnnotationTarget::Global,
                        "全局意见",
                        &human,
                        at(4),
                    )
                    .expect("global annotation")
                },
                stale_reason: None,
                validation_warnings: Vec::new(),
            },
        ];
        entries[0]
            .annotation
            .set_stale(true, &Actor::human("alice"), at(5));
        let mut model = model_with(entries);
        let rows = model.list_rows();
        let locations: Vec<&str> = rows.iter().map(|row| row.location.as_str()).collect();
        assert_eq!(
            locations,
            vec![
                "src/a.rs:3",
                "src/a.rs:20",
                "src/b.rs:5",
                "全局 Review 意见"
            ]
        );
        // 行级批注行携带可点击跳转目标（文件 / 侧 / 行范围）；全局批注没有。
        assert_eq!(rows[0].target_file.as_deref(), Some("src/a.rs"));
        assert!(rows[0].anchor_side.is_some());
        assert!(rows[0].anchor_range.is_some());
        assert_eq!(rows[3].target_file, None);
        assert!(rows[3].anchor_side.is_none());
        assert!(rows[3].anchor_range.is_none());
        let tabs = model.filter_tabs();
        assert_eq!(tabs[0].count, 4);
        assert_eq!(tabs[2].count, 0);
        assert_eq!(tabs[3].count, 1);

        let annotations = model.data().annotations.clone();
        model.set_data(
            ReviewPanelData::new()
                .with_annotations(annotations)
                .with_current_file("src/a.rs"),
        );
        model.set_filter(AnnotationFilter::CurrentFile);
        assert_eq!(model.list_rows().len(), 2);
        assert!(
            model
                .list_rows()
                .iter()
                .all(|row| row.location.starts_with("src/a.rs"))
        );

        model.set_filter(AnnotationFilter::Stale);
        assert_eq!(model.list_rows().len(), 1);
        assert_eq!(model.list_rows()[0].location, "src/b.rs:5");
        assert_eq!(model.selected_id(), Some(model.list_rows()[0].id));
    }

    #[test]
    fn axis_badges_are_independent() {
        let stale = make_annotation("src/network.cpp", 120, "过期批注", 3);
        let mut stale = AnnotationEntry::new(stale).with_stale_reason("content_not_found");
        stale
            .annotation
            .set_stale(true, &Actor::human("alice"), at(4));
        let mut override_annotation =
            assessed(AssessmentVerdict::Rejected, vec!["可能产生数据竞争"]);
        override_annotation
            .decide(
                &Actor::human("alice"),
                DecisionKind::Override {
                    instruction: "删除该锁".to_string(),
                    risks_acknowledged: vec!["可能产生数据竞争".to_string()],
                },
                None,
                at(3_000),
            )
            .expect("override");
        override_annotation
            .update_implementation(
                &Actor::agent("modifier", None),
                ImplementationStatus::Implemented {
                    version_id: VersionId::new(),
                },
                at(4_000),
            )
            .expect("implementation");

        let rejection = assessed(AssessmentVerdict::Rejected, vec!["可能产生数据竞争"]);
        let partial = assessed(AssessmentVerdict::PartiallyAccepted, vec![]);
        let unclear = assessed(AssessmentVerdict::NeedClarification, vec![]);
        let rejected = assessed(AssessmentVerdict::Accepted, vec![]);
        let model = model_with(vec![
            AnnotationEntry::new(rejection),
            AnnotationEntry::new(partial),
            AnnotationEntry::new(unclear),
            AnnotationEntry::new(rejected),
            AnnotationEntry::new(override_annotation),
            stale,
        ]);
        let rows = model.list_rows();
        let verdicts: Vec<(String, BadgeTone)> = rows
            .iter()
            .map(|row| (row.assessment.text.clone(), row.assessment.tone))
            .collect();
        assert!(verdicts.contains(&("技术驳回".to_string(), BadgeTone::Danger)));
        assert!(verdicts.contains(&("部分合理".to_string(), BadgeTone::Warning)));
        assert!(verdicts.contains(&("需要澄清".to_string(), BadgeTone::Info)));
        assert!(verdicts.contains(&("合理接受".to_string(), BadgeTone::Success)));
        assert!(verdicts.contains(&("未评估".to_string(), BadgeTone::Neutral)));
        let override_row = rows
            .iter()
            .find(|row| row.decision.text == "坚持原始批注")
            .expect("override row");
        assert_eq!(override_row.assessment.text, "技术驳回");
        assert_eq!(override_row.decision.tone, BadgeTone::Warning);
        assert!(override_row.implementation.text.contains("已实现"));
        let stale_row = rows
            .iter()
            .find(|row| row.stale.is_some())
            .expect("stale row");
        assert_eq!(
            stale_row.stale.as_ref().map(|b| b.text.as_str()),
            Some("已失效")
        );
    }

    #[test]
    fn decision_actions_follow_state_machine() {
        let created = make_annotation("src/a.rs", 1, "尚未评估", 1);
        let model = model_with(vec![AnnotationEntry::new(created)]);
        let detail = model.detail().expect("selected first");
        assert!(!detail.actions.agree_with_ai);
        assert!(!detail.actions.override_original);
        assert!(!detail.actions.request_reassessment);
        assert!(detail.actions.edit_annotation);
        assert!(detail.actions.request_assessment);
        assert!(model.build_agree_event().is_none());
        assert!(model.build_request_assessment_event().is_some());

        let mut accepted = assessed(AssessmentVerdict::Accepted, vec![]);
        let detail = model_with(vec![AnnotationEntry::new(accepted.clone())])
            .detail()
            .unwrap();
        assert!(detail.actions.agree_with_ai);
        assert!(detail.actions.override_original);
        assert!(detail.actions.defer);
        assert!(detail.actions.request_reassessment);

        accepted
            .decide(
                &Actor::human("alice"),
                DecisionKind::AgreeWithAi,
                None,
                at(3_000),
            )
            .expect("agree");
        accepted
            .update_implementation(
                &Actor::agent("modifier", None),
                ImplementationStatus::InProgress,
                at(4_000),
            )
            .expect("in progress");
        let detail = model_with(vec![AnnotationEntry::new(accepted.clone())])
            .detail()
            .unwrap();
        assert!(!detail.actions.agree_with_ai);
        assert!(!detail.actions.override_original);
        assert!(!detail.actions.defer);
        assert!(detail.actions.request_reassessment);
        assert!(detail.actions.edit_annotation);

        accepted
            .update_implementation(
                &Actor::agent("modifier", None),
                ImplementationStatus::Implemented {
                    version_id: VersionId::new(),
                },
                at(5_000),
            )
            .expect("implemented");
        accepted
            .resolve(&Actor::human("alice"), at(6_000))
            .expect("resolve");
        let resolved_model = model_with(vec![AnnotationEntry::new(accepted)]);
        let detail = resolved_model.detail().unwrap();
        assert!(!detail.actions.agree_with_ai);
        assert!(!detail.actions.request_reassessment);
        assert!(!detail.actions.edit_annotation);
        assert!(!detail.actions.delete);
        assert!(!detail.actions.request_assessment);
        assert!(detail.decision_hint.contains("已解决"));
    }

    #[test]
    fn override_and_reassessment_forms_require_inputs_and_risk_ack() {
        let annotation = assessed(
            AssessmentVerdict::Rejected,
            vec!["可能产生数据竞争", "性能退化"],
        );
        let mut model = model_with(vec![AnnotationEntry::new(annotation)]);
        assert!(model.toggle_override_form());
        let form = model.override_form().expect("override form");
        assert_eq!(form.risks.len(), 2);
        assert!(!form.all_acknowledged);
        assert!(model.build_override_event("删除该锁").is_none());
        assert!(model.build_override_event("   ").is_none());
        assert!(model.toggle_risk_ack(0));
        assert!(model.build_override_event("删除该锁").is_none());
        assert!(model.toggle_risk_ack(1));
        assert!(!model.toggle_risk_ack(9));
        let event = model
            .build_override_event(" 删除该锁 ")
            .expect("override event");
        assert_eq!(
            event,
            ReviewPanelEvent::Decide {
                annotation: model.selected_id().unwrap(),
                decision: DecisionKind::Override {
                    instruction: "删除该锁".to_string(),
                    risks_acknowledged: vec![
                        "可能产生数据竞争".to_string(),
                        "性能退化".to_string()
                    ],
                },
            }
        );

        assert!(model.toggle_reassess_form());
        assert!(!model.override_open());
        assert!(model.build_reassess_event(" ").is_none());
        let event = model
            .build_reassess_event(" 为什么删除后会竞争？ ")
            .expect("reassess");
        assert_eq!(
            event,
            ReviewPanelEvent::Decide {
                annotation: model.selected_id().unwrap(),
                decision: DecisionKind::RequestReassessment {
                    question: "为什么删除后会竞争？".to_string(),
                },
            }
        );
        model.close_decision_forms();
        assert!(!model.reassess_open());
        assert!(model.override_form().is_none());
    }

    #[test]
    fn detail_shows_assessment_evidence_validation_and_relations() {
        let mut annotation = assessed(AssessmentVerdict::PartiallyAccepted, vec!["UI 阻塞"]);
        let agent = Actor::agent("reviewer", None);
        assert_eq!(annotation.assessments().len(), 1);
        annotation
            .add_assessment(
                &agent,
                assessment(AssessmentVerdict::PartiallyAccepted, vec!["UI 阻塞"]),
                at(2_600),
            )
            .expect("second assessment");
        annotation
            .add_reply(&Actor::human("alice"), "请给出替代方案细节", at(3_000))
            .expect("reply");
        let other = make_annotation("src/network.cpp", 121, "重复建议", 2);
        let other_id = other.id();
        let id = annotation.id();
        let warning = ValidationIssue {
            code: ValidationCode::StyleOnlyRejection,
            message: "仅基于风格偏好".to_string(),
            field: None,
        };
        let entry = AnnotationEntry::new(annotation).with_validation_warnings(vec![warning]);
        let relation = AnnotationRelation {
            kind: RelationKind::Conflict,
            source_id: id,
            target_id: other_id,
            reason: "两条批注修改指令冲突".to_string(),
            similarity: None,
            conflicting_terms: vec!["同步/异步".to_string()],
        };
        let mut data = ReviewPanelData::new()
            .with_annotations(vec![entry, AnnotationEntry::new(other)])
            .with_relations(vec![relation]);
        data.selected_annotation = Some(id);
        let mut model = ReviewPanelModel::new();
        model.set_data(data);
        let detail = model.detail().expect("detail");
        let ai = detail.assessment.expect("latest assessment");
        assert_eq!(ai.verdict.text, "部分合理");
        assert_eq!(ai.verdict_code, "partially_accepted");
        assert_eq!(ai.confidence_percent, 92);
        assert_eq!(ai.confidence_disclaimer, CONFIDENCE_DISCLAIMER);
        assert_eq!(ai.index_label, "第 2 次评估（共 2 次，展示最新）");
        assert_eq!(detail.assessment_count, 2);
        assert_eq!(ai.evidence.len(), 1);
        assert_eq!(ai.evidence[0].label, "src/network.cpp:120-125");
        assert_eq!(ai.evidence[0].side, AnchorSide::Version);
        assert_eq!(ai.risks, vec!["UI 阻塞".to_string()]);
        assert_eq!(ai.validation_warnings.len(), 1);
        assert_eq!(ai.validation_warnings[0].code, "style_only_rejection");
        assert_eq!(detail.replies.len(), 1);
        assert_eq!(detail.replies[0].author, "alice");
        assert_eq!(detail.relations.len(), 1);
        assert_eq!(detail.relations[0].other_id, other_id);
        assert_eq!(detail.relations[0].kind_label, "相互冲突");
        assert_eq!(detail.relations[0].tone, BadgeTone::Danger);
        assert!(directed_relation_links_both_ends(&mut model, other_id, id));
        assert!(!detail.audit.is_empty());
        assert!(detail.decision_history.is_empty());
    }

    fn directed_relation_links_both_ends(
        model: &mut ReviewPanelModel,
        other_id: AnnotationId,
        id: AnnotationId,
    ) -> bool {
        model.select(other_id);
        let other_detail = model.detail().expect("other detail");
        other_detail
            .relations
            .iter()
            .any(|relation| relation.other_id == id && !relation.is_source)
    }

    #[test]
    fn decision_history_audit_and_implementation_link_version() {
        let version_id = VersionId::new();
        let mut annotation = assessed(AssessmentVerdict::Rejected, vec!["数据竞争"]);
        annotation
            .decide(
                &Actor::human("alice"),
                DecisionKind::RequestReassessment {
                    question: "解释线程模型".to_string(),
                },
                None,
                at(3_000),
            )
            .expect("request reassessment");
        annotation
            .add_assessment(
                &Actor::agent("reviewer", None),
                assessment(AssessmentVerdict::Rejected, vec!["数据竞争"]),
                at(4_000),
            )
            .expect("new assessment clears request");
        annotation
            .decide(
                &Actor::human("alice"),
                DecisionKind::Override {
                    instruction: "仍要修改".to_string(),
                    risks_acknowledged: vec!["数据竞争".to_string()],
                },
                Some("确认风险".to_string()),
                at(5_000),
            )
            .expect("override");
        annotation
            .update_implementation(
                &Actor::agent("modifier", None),
                ImplementationStatus::Implemented { version_id },
                at(6_000),
            )
            .expect("implemented");
        let data = ReviewPanelData::new()
            .with_annotations(vec![AnnotationEntry::new(annotation)])
            .with_version_label(version_id, "A");
        let mut model = ReviewPanelModel::new();
        model.set_data(data);
        let detail = model.detail().unwrap();
        assert_eq!(detail.decision_history.len(), 2);
        assert!(!detail.audit.iter().any(|item| item.action == "resolved"));
        assert!(!detail.audit.iter().any(|item| item.action == "reply_added"));
        let decision = detail.decision.expect("decision");
        assert_eq!(decision.summary, "坚持原始批注：仍要修改");
        assert_eq!(decision.risks_acknowledged, vec!["数据竞争".to_string()]);
        assert_eq!(
            decision.based_on_assessment.as_deref(),
            Some("基于第 2 次评估")
        );
        assert_eq!(detail.implementation.linked_version, Some(version_id));
        assert_eq!(
            detail.implementation.linked_version_label.as_deref(),
            Some("版本 A")
        );
        assert!(detail.implementation.badge.text.contains("已实现"));
        assert_eq!(detail.implementation.modifications.len(), 1);
        let before = detail.audit_expanded;
        assert!(model.toggle_audit() != before);
        assert!(model.detail().unwrap().audit_expanded);
    }

    #[test]
    fn approval_view_enables_only_valid_transitions() {
        let version_id = VersionId::new();
        let mut data = ReviewPanelData::new()
            .with_current_version(version_id)
            .with_version_label(version_id, "A");
        let mut model = ReviewPanelModel::new();
        model.set_data(data.clone());
        let view = model.approval_view();
        assert!(!view.approved);
        assert!(!view.can_approve);
        assert!(!view.can_request_changes);
        assert_eq!(view.never_automatic_note, APPROVAL_NEVER_AUTOMATIC_NOTE);
        assert!(model.build_approval_approve_event().is_none());

        let alice = Actor::human("alice");
        let agent = Actor::agent("reviewer", None);
        data.approval
            .mark_ai_assessment_completed(&agent, at(1))
            .unwrap();
        data.approval
            .mark_implementation_completed(&agent, at(2))
            .unwrap();
        data.approval
            .mark_verification_completed(&agent, at(3))
            .unwrap();
        model.set_data(data.clone());
        assert!(!model.approval_view().can_approve);
        data.approval.start_human_review(&alice, at(4)).unwrap();
        model.set_data(data.clone());
        let view = model.approval_view();
        assert!(view.can_approve);
        assert!(view.can_request_changes);
        assert_eq!(view.state.text, "人工审查中");
        assert_eq!(view.approve_version, Some(version_id));
        assert_eq!(
            model.build_approval_approve_event(),
            Some(ReviewPanelEvent::ApprovalAction {
                action: ApprovalAction::Approve { version_id }
            })
        );
        assert_eq!(
            model.build_approval_request_changes_event(),
            Some(ReviewPanelEvent::ApprovalAction {
                action: ApprovalAction::RequestChanges
            })
        );
        data.approval.approve(&alice, version_id, at(5)).unwrap();
        model.set_data(data.clone());
        let view = model.approval_view();
        assert!(view.approved);
        assert!(!view.can_approve);
        assert!(view.can_request_changes);
        assert_eq!(view.state.text, "已批准 版本 A");
        assert_eq!(view.approved_by.as_deref(), Some("alice"));
        assert!(view.audit.len() >= 5);
    }

    #[test]
    fn composer_kind_selection_and_event_construction() {
        let context = NewAnnotationContext::for_anchor(
            "src/network.cpp",
            AnchorSide::Version,
            LineRange::new(120, 125),
            "example code",
        );
        assert_eq!(context.default_kind(), AnnotationKind::Selection);
        assert!(context.is_valid_kind(AnnotationKind::Selection));
        assert!(context.is_valid_kind(AnnotationKind::MultiLine));
        assert!(context.is_valid_kind(AnnotationKind::File));
        assert!(context.is_valid_kind(AnnotationKind::Global));
        assert!(!context.is_valid_kind(AnnotationKind::Line));

        let mut data = ReviewPanelData::new().with_composer(context);
        let mut model = ReviewPanelModel::new();
        model.set_data(data.clone());
        let view = model.composer_view().expect("composer");
        assert_eq!(view.selected_kind, AnnotationKind::Selection);
        assert_eq!(view.context_label, "src/network.cpp:120-125");
        assert_eq!(view.selected_text_preview.as_deref(), Some("example code"));
        assert!(!model.set_composer_kind(AnnotationKind::Line));
        assert!(model.set_composer_kind(AnnotationKind::MultiLine));
        assert!(model.build_create_event("  ").is_none());
        let event = model
            .build_create_event(" 这里应该使用异步处理 ")
            .expect("create event");
        assert_eq!(
            event,
            ReviewPanelEvent::CreateAnnotation {
                kind: AnnotationKind::MultiLine,
                file: Some("src/network.cpp".to_string()),
                side: Some(AnchorSide::Version),
                line_range: Some(LineRange::new(120, 125)),
                body: "这里应该使用异步处理".to_string(),
            }
        );
        assert!(model.set_composer_kind(AnnotationKind::File));
        let file_event = model.build_create_event("文件级意见").expect("file event");
        assert_eq!(
            file_event,
            ReviewPanelEvent::CreateAnnotation {
                kind: AnnotationKind::File,
                file: Some("src/network.cpp".to_string()),
                side: None,
                line_range: None,
                body: "文件级意见".to_string(),
            }
        );
        data.composer = Some(NewAnnotationContext::global());
        model.set_data(data);
        let global_event = model.build_create_event("全局意见").expect("global event");
        assert_eq!(
            global_event,
            ReviewPanelEvent::CreateAnnotation {
                kind: AnnotationKind::Global,
                file: None,
                side: None,
                line_range: None,
                body: "全局意见".to_string(),
            }
        );
        model.set_composer(None);
        assert!(model.composer_view().is_none());
        assert!(model.build_create_event("x").is_none());
    }

    #[test]
    fn edit_reply_and_delete_builders_validate_input() {
        let model = model_with(vec![AnnotationEntry::new(assessed(
            AssessmentVerdict::Accepted,
            vec![],
        ))]);
        let annotation_id = model.selected_id().unwrap();
        assert_eq!(
            model.build_edit_event(" 新正文 "),
            Some(ReviewPanelEvent::EditAnnotation {
                annotation: annotation_id,
                new_body: "新正文".to_string(),
            })
        );
        assert!(model.build_edit_event("   ").is_none());
        assert_eq!(
            model.build_reply_event(" 已确认 "),
            Some(ReviewPanelEvent::Reply {
                annotation: annotation_id,
                body: "已确认".to_string(),
            })
        );
        assert!(model.build_reply_event("").is_none());
        assert_eq!(
            model.build_delete_event(),
            Some(ReviewPanelEvent::DeleteAnnotation {
                annotation: annotation_id,
            })
        );
        assert_eq!(
            model.build_defer_event(),
            Some(ReviewPanelEvent::Decide {
                annotation: annotation_id,
                decision: DecisionKind::Defer,
            })
        );
    }

    #[test]
    fn set_data_keeps_valid_selection_and_selection_change_resets_forms() {
        let first = assessed(AssessmentVerdict::Rejected, vec!["风险"]);
        let second = make_annotation("src/other.rs", 10, "另一条", 9);
        let second_id = second.id();
        let mut model = model_with(vec![
            AnnotationEntry::new(first),
            AnnotationEntry::new(second),
        ]);
        let first_id = model.selected_id().unwrap();
        assert!(model.toggle_override_form());
        assert!(model.toggle_audit());
        let mut data = model.data().clone();
        data.selected_annotation = Some(second_id);
        model.set_data(data);
        assert_eq!(model.selected_id(), Some(second_id));
        assert!(!model.override_open());
        assert!(!model.audit_expanded());
        let mut data = model.data().clone();
        data.selected_annotation = None;
        model.set_data(data);
        assert_eq!(model.selected_id(), Some(second_id));

        model.select(first_id);
        assert_eq!(model.selected_id(), Some(first_id));
        assert_eq!(
            model.build_agree_event(),
            Some(ReviewPanelEvent::Decide {
                annotation: first_id,
                decision: DecisionKind::AgreeWithAi,
            })
        );
    }

    #[test]
    fn ub_02_request_selection_keeps_pending_until_annotation_arrives() {
        let first = make_annotation("src/a.rs", 1, "第一条", 1);
        let first_id = first.id();
        let second = make_annotation("src/b.rs", 8, "第二条", 2);
        let second_id = second.id();
        let mut model = model_with(vec![AnnotationEntry::new(first.clone())]);
        assert_eq!(model.selected_id(), Some(first_id));
        // 新批注尚未出现在数据中：记为待选，绝不继续显示旧批注详情或高亮旧行。
        assert!(!model.request_selection(second_id));
        assert_eq!(model.pending_selection(), Some(second_id));
        assert_eq!(model.selected_id(), Some(second_id));
        assert!(model.detail().is_none());
        assert!(model.list_rows().iter().all(|row| !row.selected));
        assert!(model.build_edit_event("新正文").is_none());

        // 用仍然滞后的数据刷新（模拟 push 旧快照）：待选保持，不会被旧选择覆盖。
        model.set_data(
            ReviewPanelData::new().with_annotations(vec![AnnotationEntry::new(first.clone())]),
        );
        assert_eq!(model.selected_id(), Some(second_id));
        assert_eq!(model.pending_selection(), Some(second_id));
        assert!(model.detail().is_none());

        // 新快照包含新批注：自动选中并同步详情卡与列表高亮。
        model.set_data(ReviewPanelData::new().with_annotations(vec![
            AnnotationEntry::new(first),
            AnnotationEntry::new(second),
        ]));
        assert_eq!(model.pending_selection(), None);
        assert_eq!(model.selected_id(), Some(second_id));
        assert_eq!(model.detail().expect("detail").id, second_id);
        let rows = model.list_rows();
        let selected_rows: Vec<_> = rows.iter().filter(|row| row.selected).collect();
        assert_eq!(selected_rows.len(), 1);
        assert_eq!(selected_rows[0].id, second_id);
        assert_eq!(selected_rows[0].location, "src/b.rs:8");
    }

    #[test]
    fn ub_02_set_data_and_select_syncs_detail_immediately() {
        let first = make_annotation("src/a.rs", 1, "第一条", 1);
        let first_id = first.id();
        let second = make_annotation("src/b.rs", 8, "第二条", 2);
        let second_id = second.id();
        let mut model = model_with(vec![AnnotationEntry::new(first.clone())]);
        assert_eq!(model.selected_id(), Some(first_id));
        let data = ReviewPanelData::new().with_annotations(vec![
            AnnotationEntry::new(first),
            AnnotationEntry::new(second),
        ]);
        model.set_data_and_select(data, second_id);
        assert_eq!(model.pending_selection(), None);
        assert_eq!(model.selected_id(), Some(second_id));
        assert_eq!(model.detail().expect("detail").id, second_id);
        assert!(
            model
                .list_rows()
                .iter()
                .any(|row| row.id == second_id && row.selected)
        );

        // 选回有效批注后，待选与清晰选中均正确切换；清除待选恢复之前的有效选择。
        assert!(!model.request_selection(AnnotationId::new()));
        assert!(model.pending_selection().is_some());
        assert!(model.detail().is_none());
        assert!(model.clear_pending_selection());
        assert_eq!(model.selected_id(), Some(second_id));
        assert_eq!(model.detail().expect("detail").id, second_id);
    }

    #[test]
    fn rm_01_resolve_and_reopen_follow_domain_state_machine() {
        let alice = Actor::human("alice");
        let mut annotation = assessed(AssessmentVerdict::Accepted, vec![]);
        let id = annotation.id();
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, at(3_000))
            .expect("agree");
        let version_id = VersionId::new();
        let data_for = |annotation: &Annotation| {
            ReviewPanelData::new()
                .with_annotations(vec![AnnotationEntry::new(annotation.clone())])
                .with_current_version(version_id)
                .with_version_label(version_id, "A")
        };
        let mut model = ReviewPanelModel::new();
        model.set_data(data_for(&annotation));

        let detail = model.detail().expect("detail");
        assert!(!detail.actions.resolve);
        assert!(!detail.actions.reopen);
        assert!(model.build_resolve_event().is_none());
        assert!(model.build_reopen_event().is_none());
        assert!(detail.implementation_actions.plan);
        assert!(detail.implementation_actions.start_progress);
        assert!(detail.implementation_actions.mark_implemented);
        assert!(!detail.implementation_actions.mark_verified);
        assert!(detail.implementation_actions.mark_failed);
        assert!(detail.implementation_actions.skip);
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::MarkFailed, "  ")
                .is_none()
        );
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::Skip, "")
                .is_none()
        );

        let implemented_event = model
            .build_implementation_update_event(ImplementationUpdateKind::MarkImplemented, "")
            .expect("implemented event");
        assert_eq!(
            implemented_event,
            ReviewPanelLifecycleEvent::UpdateImplementation {
                annotation: id,
                status: ImplementationStatus::Implemented { version_id },
            }
        );
        annotation
            .update_implementation(
                &alice,
                ImplementationStatus::Implemented { version_id },
                at(4_000),
            )
            .expect("mark implemented");
        model.set_data(data_for(&annotation));
        let detail = model.detail().expect("detail");
        assert_eq!(annotation.status(), AnnotationStatus::Verifying);
        assert!(detail.actions.resolve);
        assert!(!detail.actions.reopen);
        assert_eq!(
            model.build_resolve_event(),
            Some(ReviewPanelLifecycleEvent::ResolveAnnotation { annotation: id })
        );
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::MarkVerified, "")
                .is_some()
        );

        annotation.resolve(&alice, at(5_000)).expect("resolve");
        model.set_data(data_for(&annotation));
        let detail = model.detail().expect("detail");
        assert_eq!(annotation.status(), AnnotationStatus::Resolved);
        assert!(detail.actions.reopen);
        assert!(!detail.actions.resolve);
        assert!(!detail.actions.edit_annotation);
        assert!(!detail.actions.delete);
        assert!(!detail.implementation_actions.any());
        assert!(detail.decision_hint.contains("已解决"));
        assert!(model.build_resolve_event().is_none());
        assert_eq!(
            model.build_reopen_event(),
            Some(ReviewPanelLifecycleEvent::ReopenAnnotation { annotation: id })
        );

        annotation.reopen(&alice, at(6_000)).expect("reopen");
        model.set_data(data_for(&annotation));
        let detail = model.detail().expect("detail");
        assert_eq!(annotation.status(), AnnotationStatus::Reopened);
        assert!(!detail.actions.reopen);
        assert!(!detail.actions.resolve);
        assert!(detail.implementation_actions.plan);
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::StartProgress, "")
                .is_some()
        );
    }

    #[test]
    fn rm_01_resolve_available_for_defer_and_ai_rejected_decisions() {
        let alice = Actor::human("alice");
        let mut deferred = assessed(AssessmentVerdict::Accepted, vec![]);
        deferred
            .decide(&alice, DecisionKind::Defer, None, at(3_000))
            .expect("defer");
        let model = model_with(vec![AnnotationEntry::new(deferred)]);
        assert!(model.detail().expect("detail").actions.resolve);
        assert!(model.build_resolve_event().is_some());
        assert!(model.build_reopen_event().is_none());

        let mut accepted_rejection = assessed(AssessmentVerdict::Rejected, vec!["风险"]);
        accepted_rejection
            .decide(&alice, DecisionKind::AgreeWithAi, None, at(3_000))
            .expect("agree rejected");
        let model = model_with(vec![AnnotationEntry::new(accepted_rejection)]);
        assert!(model.detail().expect("detail").actions.resolve);
        assert!(model.build_resolve_event().is_some());
        assert!(model.build_reopen_event().is_none());
    }

    #[test]
    fn rm_01_implementation_actions_follow_domain_transitions() {
        let alice = Actor::human("alice");
        let version_id = VersionId::new();
        let mut annotation = assessed(AssessmentVerdict::Accepted, vec![]);
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, at(3_000))
            .expect("agree");
        let data_for = |annotation: &Annotation| {
            ReviewPanelData::new()
                .with_annotations(vec![AnnotationEntry::new(annotation.clone())])
                .with_current_version(version_id)
        };
        let mut model = ReviewPanelModel::new();
        model.set_data(data_for(&annotation));

        annotation
            .update_implementation(&alice, ImplementationStatus::InProgress, at(4_000))
            .expect("in progress");
        model.set_data(data_for(&annotation));
        let actions = model.implementation_actions();
        assert!(actions.plan);
        assert!(!actions.start_progress);
        assert!(actions.mark_implemented);
        assert!(!actions.mark_verified);
        assert!(actions.mark_failed);
        assert!(actions.skip);

        annotation
            .update_implementation(
                &alice,
                ImplementationStatus::Implemented { version_id },
                at(5_000),
            )
            .expect("implemented");
        model.set_data(data_for(&annotation));
        let actions = model.implementation_actions();
        assert!(!actions.plan);
        assert!(actions.start_progress);
        assert!(!actions.mark_implemented);
        assert!(actions.mark_verified);
        assert!(!actions.mark_failed);
        assert!(!actions.skip);
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::MarkVerified, "")
                .is_some()
        );

        annotation
            .update_implementation(
                &alice,
                ImplementationStatus::Verified { version_id },
                at(6_000),
            )
            .expect("verified");
        model.set_data(data_for(&annotation));
        let actions = model.implementation_actions();
        assert!(!actions.plan);
        assert!(actions.start_progress);
        assert!(!actions.mark_implemented);
        assert!(!actions.mark_verified);
        assert!(!actions.mark_failed);
        assert!(!actions.skip);

        annotation
            .update_implementation(&alice, ImplementationStatus::InProgress, at(7_000))
            .expect("back to in progress");
        model.set_data(data_for(&annotation));
        let actions = model.implementation_actions();
        assert!(actions.plan);
        assert!(!actions.start_progress);
        assert!(actions.mark_implemented);
        assert!(!actions.mark_verified);
        assert!(actions.mark_failed);
        assert!(actions.skip);
    }

    #[test]
    fn rm_01_implementation_actions_after_failure_and_skip() {
        let alice = Actor::human("alice");
        let version_id = VersionId::new();
        let mut annotation = assessed(AssessmentVerdict::Accepted, vec![]);
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, at(3_000))
            .expect("agree");
        let data_for = |annotation: &Annotation| {
            ReviewPanelData::new()
                .with_annotations(vec![AnnotationEntry::new(annotation.clone())])
                .with_current_version(version_id)
        };
        let mut model = ReviewPanelModel::new();
        annotation
            .update_implementation(
                &alice,
                ImplementationStatus::Failed {
                    reason: "boom".to_string(),
                },
                at(4_000),
            )
            .expect("failed");
        model.set_data(data_for(&annotation));
        let actions = model.implementation_actions();
        assert!(actions.plan);
        assert!(actions.start_progress);
        assert!(!actions.mark_implemented);
        assert!(!actions.mark_verified);
        assert!(actions.mark_failed);
        assert!(actions.skip);
        assert_eq!(
            model.build_implementation_update_event(
                ImplementationUpdateKind::MarkFailed,
                "  编译失败  "
            ),
            Some(ReviewPanelLifecycleEvent::UpdateImplementation {
                annotation: annotation.id(),
                status: ImplementationStatus::Failed {
                    reason: "编译失败".to_string(),
                },
            })
        );
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::MarkFailed, " ")
                .is_none()
        );

        annotation
            .update_implementation(
                &alice,
                ImplementationStatus::Skipped {
                    reason: "人工接受驳回".to_string(),
                },
                at(5_000),
            )
            .expect("skipped");
        model.set_data(data_for(&annotation));
        let actions = model.implementation_actions();
        assert!(!actions.plan);
        assert!(actions.start_progress);
        assert!(!actions.mark_implemented);
        assert!(!actions.mark_verified);
        assert!(!actions.mark_failed);
        assert!(!actions.skip);
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::Skip, "again")
                .is_none()
        );
    }

    #[test]
    fn rm_01_mark_verified_without_current_version_uses_linked_version() {
        let alice = Actor::human("alice");
        let version_id = VersionId::new();
        let mut annotation = assessed(AssessmentVerdict::Accepted, vec![]);
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, at(3_000))
            .expect("agree");
        annotation
            .update_implementation(
                &alice,
                ImplementationStatus::Implemented { version_id },
                at(4_000),
            )
            .expect("implemented");
        let model = model_with(vec![AnnotationEntry::new(annotation.clone())]);
        assert!(model.implementation_actions().mark_verified);
        assert_eq!(
            model.build_implementation_update_event(ImplementationUpdateKind::MarkVerified, ""),
            Some(ReviewPanelLifecycleEvent::UpdateImplementation {
                annotation: annotation.id(),
                status: ImplementationStatus::Verified { version_id },
            })
        );
        // 无当前版本时不能凭空标记“已实现”
        assert!(
            model
                .build_implementation_update_event(ImplementationUpdateKind::MarkImplemented, "")
                .is_none()
        );
    }

    #[test]
    fn format_helpers_cover_cjk_and_truncation() {
        assert_eq!(
            format::format_line_range(LineRange::new(120, 125)),
            "120-125"
        );
        assert_eq!(format::format_line_range(LineRange::new(120, 120)), "120");
        assert_eq!(
            format::format_time(Timestamp::from_unix_millis(0)),
            "1970-01-01 00:00:00 UTC"
        );
        assert_eq!(format::actor_label(&Actor::human("张三")), "张三");
        assert_eq!(
            format::actor_label(&Actor::agent("reviewer", None)),
            "AI · reviewer"
        );
        assert_eq!(format::confidence_percent(0.925), 93);
        assert_eq!(format::truncate_chars("中文批注很长", 4), "中文批注…");
        assert_eq!(
            format::preview_text("第一行\n  第二行  ", 20),
            "第一行 第二行"
        );
        assert_eq!(
            format::location_label(&AnnotationTarget::Global),
            "全局 Review 意见"
        );
    }
}
