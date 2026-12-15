//! Review 面板的输入数据与用户意图事件（与 GPUI 无关）。
//!
//! 面板只展示宿主传入的 [`ReviewPanelData`] 并发出 [`ReviewPanelEvent`]；
//! 不访问 `rw-service`、持久化、Git 或用户工作区（spec §12、D-022）。

use std::collections::BTreeMap;

use rw_ai_review::{AnnotationRelation, ValidationIssue};
use rw_annotation::LineRange;
use rw_core::{
    AnchorSide, Annotation, AnnotationId, DecisionKind, ImplementationStatus, ReviewApproval,
    VersionId,
};

/// 新建批注的类型（spec §5.2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnnotationKind {
    /// 行级批注。
    Line,
    /// 多行批注。
    MultiLine,
    /// 代码选区批注。
    Selection,
    /// 文件级批注。
    File,
    /// 全局 Review 意见。
    Global,
}

impl AnnotationKind {
    /// 界面中的全部类型（按按钮顺序：行 / 多行 / 选区 / 文件 / 全局）。
    pub const ALL: [Self; 5] = [
        Self::Line,
        Self::MultiLine,
        Self::Selection,
        Self::File,
        Self::Global,
    ];

    /// 中文标签（行 / 多行 / 选区 / 文件 / 全局）。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Line => "行",
            Self::MultiLine => "多行",
            Self::Selection => "选区",
            Self::File => "文件",
            Self::Global => "全局",
        }
    }

    /// 与 `rw-core` 的 `AnnotationTarget::kind_name` 对应的稳定标识。
    pub const fn kind_name(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::MultiLine => "range",
            Self::Selection => "selection",
            Self::File => "file",
            Self::Global => "global",
        }
    }

    /// 是否依赖代码锚点（行 / 多行 / 选区）。
    pub const fn is_anchored(self) -> bool {
        matches!(self, Self::Line | Self::MultiLine | Self::Selection)
    }
}

/// 新建批注时宿主提供的上下文：文件、代码侧、行范围与选中文本。
///
/// 宿主通常在用户于 Diff Viewer 中选择行 / 选区并点击“添加批注”时构造本结构，
/// 传入 [`ReviewPanelData::composer`] 或调用 `ReviewPanel::set_composer`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAnnotationContext {
    /// 目标文件相对路径；全局批注为 `None`。
    pub file: Option<String>,
    /// 代码锚点所在侧；文件级 / 全局批注为 `None`。
    pub side: Option<AnchorSide>,
    /// 行范围（1 起始闭区间）；文件级 / 全局批注为 `None`。
    pub line_range: Option<LineRange>,
    /// 被选中的代码文本（若有）。
    pub selected_text: Option<String>,
}

impl NewAnnotationContext {
    /// 由代码锚点上下文构造（文件、侧、行范围与选中文本）。
    pub fn for_anchor(
        file: impl Into<String>,
        side: AnchorSide,
        line_range: LineRange,
        selected_text: impl Into<String>,
    ) -> Self {
        Self {
            file: Some(file.into()),
            side: Some(side),
            line_range: Some(line_range),
            selected_text: Some(selected_text.into()),
        }
    }

    /// 由文件级上下文构造（无锚点）。
    pub fn for_file(file: impl Into<String>) -> Self {
        Self {
            file: Some(file.into()),
            side: None,
            line_range: None,
            selected_text: None,
        }
    }

    /// 构造全局 Review 意见上下文。
    pub fn global() -> Self {
        Self {
            file: None,
            side: None,
            line_range: None,
            selected_text: None,
        }
    }

    /// 根据上下文推断默认的批注类型（选区 > 多行 > 行 > 文件 > 全局）。
    pub fn default_kind(&self) -> AnnotationKind {
        let has_file = self.file.as_deref().is_some_and(|file| !file.is_empty());
        if !has_file {
            return AnnotationKind::Global;
        }
        let Some(range) = self.valid_range() else {
            return AnnotationKind::File;
        };
        if self.has_selected_text() && self.side.is_some() {
            return AnnotationKind::Selection;
        }
        if self.side.is_some() && range.line_count() >= 2 {
            return AnnotationKind::MultiLine;
        }
        if self.side.is_some() {
            return AnnotationKind::Line;
        }
        AnnotationKind::File
    }

    /// 当前上下文是否允许使用指定批注类型。
    pub fn is_valid_kind(&self, kind: AnnotationKind) -> bool {
        let has_file = self.file.as_deref().is_some_and(|file| !file.is_empty());
        let anchored = has_file && self.side.is_some() && self.valid_range().is_some();
        match kind {
            AnnotationKind::Global => true,
            AnnotationKind::File => has_file,
            AnnotationKind::Line => anchored && self.line_count() == 1,
            AnnotationKind::MultiLine => anchored && self.line_count() >= 2,
            AnnotationKind::Selection => anchored && self.has_selected_text(),
        }
    }

    fn has_selected_text(&self) -> bool {
        self.selected_text
            .as_deref()
            .is_some_and(|text| !text.is_empty())
    }

    fn valid_range(&self) -> Option<LineRange> {
        self.line_range.filter(LineRange::is_valid)
    }

    fn line_count(&self) -> u32 {
        self.valid_range().map_or(0, |range| range.line_count())
    }
}

/// 一条批注及其面板所需的附加只读信息。
#[derive(Clone, Debug)]
pub struct AnnotationEntry {
    /// 领域批注（含评估历史、人工决策、实现状态、回复与审计记录）。
    pub annotation: Annotation,
    /// 失效原因（来自 `rw-annotation` 的重定位结果）；仅用于展示，Stale 标志以批注为准。
    pub stale_reason: Option<String>,
    /// `rw-ai-review` 对该批注评估的校验问题（错误与警告，供人工查看）。
    pub validation_warnings: Vec<ValidationIssue>,
}

impl AnnotationEntry {
    /// 用一条批注构造条目（无失效原因、无校验问题）。
    pub fn new(annotation: Annotation) -> Self {
        Self {
            annotation,
            stale_reason: None,
            validation_warnings: Vec::new(),
        }
    }

    /// 设置失效原因（链式构造）。
    pub fn with_stale_reason(mut self, reason: impl Into<String>) -> Self {
        self.stale_reason = Some(reason.into());
        self
    }

    /// 设置校验问题（链式构造）。
    pub fn with_validation_warnings(mut self, warnings: Vec<ValidationIssue>) -> Self {
        self.validation_warnings = warnings;
        self
    }
}

/// Review 面板的完整输入数据（由宿主从服务层查询后组装）。
#[derive(Clone, Debug, Default)]
pub struct ReviewPanelData {
    /// 会话中的全部批注及其附加信息（顺序不限，面板会按文件 + 行排序）。
    pub annotations: Vec<AnnotationEntry>,
    /// 批注之间的关系（通常来自 `rw_ai_review::detect_relations`）；面板按选中批注过滤展示。
    pub relations: Vec<AnnotationRelation>,
    /// 当前打开的文件（路径与批注目标文件一致时用于“当前文件”筛选）。
    pub current_file: Option<String>,
    /// 当前查看 / 待审批的版本（用于审批“批准此版本”与上下文显示）。
    pub current_version: Option<VersionId>,
    /// 版本标识到显示标签（如 `A`、`A2`）的映射；缺失时回退为短 UUID。
    pub version_labels: BTreeMap<VersionId, String>,
    /// 会话级 Review Approval 状态轴（spec §10）。
    pub approval: ReviewApproval,
    /// 宿主显式指定的选中批注；为 `None` 时面板保留当前有效选择或自动选中首个可见项。
    pub selected_annotation: Option<AnnotationId>,
    /// 新建批注的上下文；为 `Some` 时面板显示新建批注编辑器。
    pub composer: Option<NewAnnotationContext>,
}

impl ReviewPanelData {
    /// 构造空数据集（无批注、审批为 Draft、无新建上下文）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置批注列表（链式构造）。
    pub fn with_annotations(mut self, annotations: Vec<AnnotationEntry>) -> Self {
        self.annotations = annotations;
        self
    }

    /// 设置批注关系列表（链式构造）。
    pub fn with_relations(mut self, relations: Vec<AnnotationRelation>) -> Self {
        self.relations = relations;
        self
    }

    /// 设置当前文件（链式构造）。
    pub fn with_current_file(mut self, file: impl Into<String>) -> Self {
        self.current_file = Some(file.into());
        self
    }

    /// 设置当前版本（链式构造）。
    pub fn with_current_version(mut self, version_id: VersionId) -> Self {
        self.current_version = Some(version_id);
        self
    }

    /// 登记一个版本的显示标签（链式构造）。
    pub fn with_version_label(mut self, version_id: VersionId, label: impl Into<String>) -> Self {
        self.version_labels.insert(version_id, label.into());
        self
    }

    /// 设置审批状态轴（链式构造）。
    pub fn with_approval(mut self, approval: ReviewApproval) -> Self {
        self.approval = approval;
        self
    }

    /// 指定选中批注（链式构造）。
    pub fn with_selected_annotation(mut self, annotation: AnnotationId) -> Self {
        self.selected_annotation = Some(annotation);
        self
    }

    /// 设置新建批注上下文（链式构造）。
    pub fn with_composer(mut self, context: NewAnnotationContext) -> Self {
        self.composer = Some(context);
        self
    }
}

/// 审批区的人工操作意图（spec §10）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalAction {
    /// 请求修改：`HumanReview -> RequestChanges`，或在已批准时撤销批准回到 `RequestChanges`。
    RequestChanges,
    /// 批准当前版本：`HumanReview -> Approved { version_id, .. }`（只有人工可批准）。
    Approve {
        /// 被批准的版本标识（来自 `ReviewPanelData::current_version`）。
        version_id: VersionId,
    },
}

/// Review 面板向宿主发出的用户意图事件。
///
/// 面板不修改持久状态，也不调用服务层；宿主收到事件后经 `rw-service` 持久化，
/// 再调用 `set_data` 回传更新后的数据。
#[derive(Clone, Debug, PartialEq)]
pub enum ReviewPanelEvent {
    /// 用户选中了一条批注（点击列表项或关联批注链接）。
    SelectAnnotation {
        /// 被选中的批注标识。
        annotation: AnnotationId,
    },
    /// 请求在代码 / Diff 视图中定位到指定文件、侧与行范围（点击 AI 证据链接）。
    NavigateTo {
        /// 目标文件相对路径。
        file: String,
        /// 代码侧（Original / Version）。
        side: AnchorSide,
        /// 1 起始闭区间行范围。
        line_range: LineRange,
    },
    /// 新建批注（来自新建批注编辑器）。
    CreateAnnotation {
        /// 批注类型。
        kind: AnnotationKind,
        /// 目标文件（全局批注为 `None`）。
        file: Option<String>,
        /// 代码侧（文件级 / 全局批注为 `None`）。
        side: Option<AnchorSide>,
        /// 行范围（文件级 / 全局批注为 `None`）。
        line_range: Option<LineRange>,
        /// 批注正文（已去除首尾空白）。
        body: String,
    },
    /// 修改已有批注的正文（人工编辑后提交）。
    EditAnnotation {
        /// 被修改的批注标识。
        annotation: AnnotationId,
        /// 修改后的正文（已去除首尾空白）。
        new_body: String,
    },
    /// 删除批注（只有人工可触发；宿主负责确认与持久化）。
    DeleteAnnotation {
        /// 被删除的批注标识。
        annotation: AnnotationId,
    },
    /// 在批注回复线程中追加一条人工回复。
    Reply {
        /// 目标批注标识。
        annotation: AnnotationId,
        /// 回复正文（已去除首尾空白）。
        body: String,
    },
    /// 记录人工决策（接受 AI 建议 / Override / 要求重新评估 / 修改批注 / 暂不处理）。
    Decide {
        /// 目标批注标识。
        annotation: AnnotationId,
        /// 决策类型与附加内容（Override 的指令与已确认风险、澄清问题等）。
        decision: DecisionKind,
    },
    /// 最终审批区的人工操作（请求修改 / 批准此版本）。
    ApprovalAction {
        /// 具体的审批意图。
        action: ApprovalAction,
    },
    /// 请求（重新）触发 AI 技术评估（宿主调用评估流程的钩子按钮）。
    RequestAssessment {
        /// 目标批注标识。
        annotation: AnnotationId,
    },
    /// 请求导出 Review Package（宿主调用 `rw-agent-bridge` 的钩子按钮）。
    ExportPackage,
    /// 请求导入 Agent Result（宿主调用导入流程的钩子按钮）。
    ImportResult,
}

/// 人工生命周期 / 实现状态操作事件（独立事件类型，保持既有 [`ReviewPanelEvent`] 兼容）。
///
/// 面板不修改持久状态，也不调用服务层；宿主订阅 [`ReviewPanelLifecycleEvent`] 后经
/// `rw-service` / `rw-core` 以人工身份校验并持久化，再调用 `set_data` 回传更新后的数据。
#[derive(Clone, Debug, PartialEq)]
pub enum ReviewPanelLifecycleEvent {
    /// 人工确认解决批注（仅人工；宿主调用领域 `Annotation::resolve` 并持久化）。
    ResolveAnnotation {
        /// 目标批注标识。
        annotation: AnnotationId,
    },
    /// 人工重新打开已解决批注（仅人工；宿主调用领域 `Annotation::reopen` 并持久化）。
    ReopenAnnotation {
        /// 目标批注标识。
        annotation: AnnotationId,
    },
    /// 人工手动更新实现状态（仅人工；宿主调用领域 `Annotation::update_implementation` 并持久化）。
    UpdateImplementation {
        /// 目标批注标识。
        annotation: AnnotationId,
        /// 已通过领域状态机校验的目标实现状态（失败 / 跳过原因包含在状态中）。
        status: ImplementationStatus,
    },
}
