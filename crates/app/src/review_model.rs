//! Review 面板的 GPUI 无关映射模型（spec 3.1、3.3、5、6、7、10）。
//!
//! 负责把 `rw-service` 返回的会话批注、评估校验结果、人工决策、审批状态与当前对比端
//! 映射为 `rw-ui-review` 的 `ReviewPanelData`；同时提供：
//!
//! - 对比侧（`rw_service::Side`）↔ 批注锚点侧（`AnchorSide`）↔ Diff 显示侧（`DiffSide`）的
//!   转换，以及行范围类型转换（`rw-ui-diff::LineRange` ↔ `rw_ui_review::LineRange`）；
//! - 按当前对比的版本谱系过滤面板批注、计算 Diff 行号栏批注标记与「查看批注」命中；
//! - 新建批注请求构造、面板审批意图到服务层审批动作的映射、版本轮次切换时的重定位判定
//!   与重定位结果摘要；
//! - AI 评估 `ValidationReport` 的界面提示文本。
//!
//! 本模块不依赖 GPUI，也不调用服务层，可在普通单元测试中完整验证。

use std::collections::{BTreeMap, BTreeSet};

use rw_service::{
    AddAnnotationRequest, AnchorSide, Annotation, AnnotationId, AnnotationRelation, ApprovalState,
    Relocation, RelocationOutcome, ReviewApproval, Side, ValidationIssue, ValidationReport,
    VersionId, VersionParent,
};
use rw_ui_diff::{DiffSide, LineMarkers};
use rw_ui_review::{
    AnnotationEntry, AnnotationKind, ApprovalAction as PanelApprovalAction,
    LineRange as ReviewLineRange, NewAnnotationContext, ReviewPanelData,
};

use crate::session_model::{VersionInfo, info_by_id};

/// 服务层审批动作在应用内的别名，避免与面板意图 [`PanelApprovalAction`] 混淆。
pub(crate) use rw_service::ApprovalAction as ServiceApprovalAction;

/// 一次审核面板刷新所需的服务层快照。
#[derive(Clone, Debug)]
pub(crate) struct ReviewSnapshot {
    /// 会话内全部批注（含评估历史、人工决策、实现状态与回复）。
    pub annotations: Vec<Annotation>,
    /// 批注之间的关系建议（来自 `rw-service::relations`）。
    pub relations: Vec<AnnotationRelation>,
    /// 会话级审批状态轴。
    pub approval: ReviewApproval,
}

impl Default for ReviewSnapshot {
    fn default() -> Self {
        Self {
            annotations: Vec::new(),
            relations: Vec::new(),
            approval: ReviewApproval::new(),
        }
    }
}

/// 面板工具条提示的严重级别（决定界面颜色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeLevel {
    /// 一般信息（成功 / 无警告）。
    Info,
    /// 警告（例如校验通过但有策略警告、批注重定位出现失效）。
    Warning,
    /// 错误（操作失败或评估校验未通过）。
    Error,
}

/// 面板上方显示的一条最近操作 / 校验结果提示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewNotice {
    /// 提示正文。
    pub text: String,
    /// 严重级别。
    pub level: NoticeLevel,
}

impl ReviewNotice {
    /// 构造一条提示。
    pub(crate) fn new(text: impl Into<String>, level: NoticeLevel) -> Self {
        Self {
            text: text.into(),
            level,
        }
    }
}

/// 等待文件 Diff 加载完成后执行的定位请求（证据跳转）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewNavigation {
    /// 目标文件相对路径。
    pub path: String,
    /// Diff 视图中的目标侧。
    pub side: DiffSide,
    /// 目标行号（1 起始）。
    pub line: u32,
    /// 目标范围结束行号（1 起始闭区间；单行时等于 `line`）。
    pub end_line: u32,
}

/// 会话模式下的 Review 面板状态（不含 GPUI 实体）。
#[derive(Default)]
pub(crate) struct ReviewState {
    /// 最近一次加载的服务层快照；尚未加载时为 `None`。
    pub snapshot: Option<ReviewSnapshot>,
    /// 是否正在后台读取批注 / 审批快照。
    pub loading: bool,
    /// 当前选中的批注（用于跨刷新保留选择与 Diff 标记跳转）。
    pub selected_annotation: Option<AnnotationId>,
    /// 新建批注编辑器上下文（`Some` 表示编辑器展开）。
    pub composer: Option<NewAnnotationContext>,
    /// 新建批注所属版本（打开编辑器时由当前对比与 Diff 侧确定）。
    pub composer_version: Option<VersionId>,
    /// 最近一次导入评估时得到的校验警告（按批注 ID 缓存，供面板展示）。
    pub warnings: BTreeMap<AnnotationId, Vec<ValidationIssue>>,
    /// 最近一次重定位得到的失效原因（按批注 ID 缓存，供面板展示）。
    pub stale_reasons: BTreeMap<AnnotationId, String>,
    /// 面板工具条下方的最近提示（校验报告、重定位摘要或操作错误）。
    pub notice: Option<ReviewNotice>,
    /// 待执行的证据定位请求（文件切换时延迟到 Diff 加载完成）。
    pub pending_navigation: Option<ReviewNavigation>,
}

impl ReviewState {
    /// 清空新建批注编辑器上下文。
    pub(crate) fn clear_composer(&mut self) {
        self.composer = None;
        self.composer_version = None;
    }
}

/// 构造 [`ReviewPanelData`] 所需的全部输入（由宿主从会话状态组装）。
pub(crate) struct ReviewPanelInput {
    /// 会话内全部批注。
    pub annotations: Vec<Annotation>,
    /// 批注关系。
    pub relations: Vec<AnnotationRelation>,
    /// 当前审批状态轴。
    pub approval: ReviewApproval,
    /// 版本摘要（用于标签与谱系计算）。
    pub infos: Vec<VersionInfo>,
    /// 当前左侧对比端。
    pub left: Side,
    /// 当前右侧对比端。
    pub right: Side,
    /// 版本栏当前选中的版本（用于对比没有版本侧时回退）。
    pub selected_version: Option<VersionId>,
    /// 当前打开的文件。
    pub current_file: Option<String>,
    /// 需要面板选中的批注。
    pub selected_annotation: Option<AnnotationId>,
    /// 新建批注上下文。
    pub composer: Option<NewAnnotationContext>,
    /// 评估校验警告（按批注 ID）。
    pub warnings: BTreeMap<AnnotationId, Vec<ValidationIssue>>,
    /// 重定位失效原因（按批注 ID）。
    pub stale_reasons: BTreeMap<AnnotationId, String>,
}

/// 由服务层快照与当前界面上下文组装 Review 面板数据。
pub(crate) fn build_review_panel_data(input: ReviewPanelInput) -> ReviewPanelData {
    let ReviewPanelInput {
        annotations,
        relations,
        approval,
        infos,
        left,
        right,
        selected_version,
        current_file,
        selected_annotation,
        composer,
        warnings,
        stale_reasons,
    } = input;
    let scope = version_scope(&infos, left, right);
    let entries: Vec<AnnotationEntry> = annotations
        .into_iter()
        .filter(|annotation| annotation_in_scope(annotation, scope.as_ref()))
        .map(|annotation| {
            let id = annotation.id();
            let mut entry = AnnotationEntry::new(annotation);
            if let Some(reason) = stale_reasons.get(&id) {
                entry = entry.with_stale_reason(reason.clone());
            }
            if let Some(list) = warnings.get(&id)
                && !list.is_empty()
            {
                entry = entry.with_validation_warnings(list.clone());
            }
            entry
        })
        .collect();
    let selected_annotation =
        selected_annotation.filter(|id| entries.iter().any(|entry| entry.annotation.id() == *id));
    let mut version_labels = BTreeMap::new();
    for info in &infos {
        version_labels.insert(info.id, info.label.clone());
    }
    let mut data = ReviewPanelData::new();
    data.annotations = entries;
    data.relations = relations;
    data.current_file = current_file;
    data.current_version = current_review_version(left, right, selected_version);
    data.version_labels = version_labels;
    data.approval = approval;
    data.selected_annotation = selected_annotation;
    data.composer = composer;
    data
}

/// 当前对比的版本语境（优先右侧版本，其次左侧版本，否则回退版本栏选中版本）。
pub(crate) fn current_review_version(
    left: Side,
    right: Side,
    selected_version: Option<VersionId>,
) -> Option<VersionId> {
    match (left, right) {
        (_, Side::Version(id)) => Some(id),
        (Side::Version(id), _) => Some(id),
        _ => selected_version,
    }
}

/// 当前对比涉及的版本谱系（包含各版本侧及其祖先版本）；对比没有版本侧时返回 `None`
/// 表示不过滤。
pub(crate) fn version_scope(
    infos: &[VersionInfo],
    left: Side,
    right: Side,
) -> Option<BTreeSet<VersionId>> {
    let mut scope = BTreeSet::new();
    for side in [left, right] {
        let Side::Version(id) = side else {
            continue;
        };
        let mut current = Some(id);
        let mut guard = 0usize;
        while let Some(version_id) = current {
            if !scope.insert(version_id) {
                break;
            }
            guard += 1;
            if guard > infos.len() + 1 {
                break;
            }
            current = info_by_id(infos, version_id).and_then(|info| match info.parent {
                VersionParent::Base => None,
                VersionParent::Version { version_id } => Some(version_id),
            });
        }
    }
    if scope.is_empty() { None } else { Some(scope) }
}

/// 批注是否属于给定版本范围（按批注所属版本或锚点当前所属版本判断）。
pub(crate) fn annotation_in_scope(
    annotation: &Annotation,
    scope: Option<&BTreeSet<VersionId>>,
) -> bool {
    let Some(scope) = scope else {
        return true;
    };
    if scope.contains(&annotation.version_id()) {
        return true;
    }
    annotation
        .target()
        .anchor()
        .is_some_and(|anchor| scope.contains(&anchor.version_id))
}

/// 对比侧到批注锚点侧的映射；HEAD / 暂存区 / 当前工作区没有可锚定的私有快照。
pub(crate) fn side_to_anchor(side: Side) -> Option<AnchorSide> {
    match side {
        Side::Original => Some(AnchorSide::Original),
        Side::Version(_) => Some(AnchorSide::Version),
        Side::Head | Side::Index | Side::CurrentWorkspace => None,
    }
}

/// Diff 显示侧对应的当前对比侧。
pub(crate) fn diff_side_comparison_side(diff_side: DiffSide, left: Side, right: Side) -> Side {
    match diff_side {
        DiffSide::Left => left,
        DiffSide::Right => right,
    }
}

/// 批注侧到 Diff 显示侧的映射（用于证据导航与新建批注默认归属）。
///
/// `Original` 优先落到对比中的 Original 侧；`Version` 优先落到右侧版本（较新的一侧）。
pub(crate) fn anchor_side_to_diff_side(
    anchor_side: AnchorSide,
    left: Side,
    right: Side,
) -> DiffSide {
    match anchor_side {
        AnchorSide::Original => {
            if left == Side::Original {
                DiffSide::Left
            } else if right == Side::Original {
                DiffSide::Right
            } else {
                DiffSide::Left
            }
        }
        AnchorSide::Version => {
            if matches!(right, Side::Version(_)) {
                DiffSide::Right
            } else if matches!(left, Side::Version(_)) {
                DiffSide::Left
            } else {
                DiffSide::Right
            }
        }
    }
}

/// 一条已锚定批注在当前对比中应显示在 Diff 的哪一侧。
///
/// 锚点 `anchor.version_id` 优先（重定位后 `Moved` 会把锚点所属版本更新为新版本，而
/// `annotation.version_id` 仍保留最初版本），其次回退到批注所属版本；两者都不在当前对比
/// 的快照中时返回 `None`（不显示标记，避免把行号标到错误版本上）。
pub(crate) fn annotation_diff_side(
    annotation: &Annotation,
    left: Side,
    right: Side,
) -> Option<DiffSide> {
    let anchor = annotation.target().anchor()?;
    match anchor.side {
        AnchorSide::Original => {
            if left == Side::Original {
                Some(DiffSide::Left)
            } else if right == Side::Original {
                Some(DiffSide::Right)
            } else {
                None
            }
        }
        AnchorSide::Version => {
            let anchor_version = anchor.version_id;
            if matches!(left, Side::Version(id) if id == anchor_version) {
                return Some(DiffSide::Left);
            }
            if matches!(right, Side::Version(id) if id == anchor_version) {
                return Some(DiffSide::Right);
            }
            let annotated_version = annotation.version_id();
            if matches!(left, Side::Version(id) if id == annotated_version) {
                return Some(DiffSide::Left);
            }
            if matches!(right, Side::Version(id) if id == annotated_version) {
                return Some(DiffSide::Right);
            }
            None
        }
    }
}

/// 在 Diff 某一侧新建批注时，批注应归属于哪个版本。
///
/// 点击版本侧时归属该版本；点击 Original 侧时归属当前对比中的版本（优先右侧版本），
/// 否则回退到版本栏选中的版本。HEAD / 暂存区 / 当前工作区不支持锚定批注。
pub(crate) fn annotation_version_for_new(
    clicked_side: Side,
    left: Side,
    right: Side,
    selected_version: Option<VersionId>,
) -> Option<VersionId> {
    match clicked_side {
        Side::Version(id) => Some(id),
        Side::Original => current_review_version(left, right, selected_version),
        Side::Head | Side::Index | Side::CurrentWorkspace => None,
    }
}

/// 把 `rw-ui-diff` 的行范围转换为 `rw-ui-review` / `rw-annotation` 的行范围。
pub(crate) fn line_range_from_diff(range: rw_ui_diff::LineRange) -> ReviewLineRange {
    ReviewLineRange::new(range.start, range.end)
}

/// 把 `rw-ui-review` / `rw-annotation` 的行范围转换为 `rw-ui-diff` 的行范围。
#[allow(dead_code)]
pub(crate) fn line_range_to_diff(range: ReviewLineRange) -> rw_ui_diff::LineRange {
    rw_ui_diff::LineRange::new(range.start_line, range.end_line)
}

/// 为 Diff 行号栏构造当前文件的批注标记（每条批注按其行范围的每一行计数）。
pub(crate) fn build_line_markers(
    annotations: &[Annotation],
    infos: &[VersionInfo],
    file: &str,
    left: Side,
    right: Side,
) -> LineMarkers {
    let scope = version_scope(infos, left, right);
    let mut markers = LineMarkers::new();
    for annotation in annotations {
        if !annotation_in_scope(annotation, scope.as_ref()) {
            continue;
        }
        let Some(anchor) = annotation.target().anchor() else {
            continue;
        };
        if anchor.file != file {
            continue;
        }
        let Some(side) = annotation_diff_side(annotation, left, right) else {
            continue;
        };
        let start = anchor.start_line.max(1);
        for line in start..=anchor.end_line.max(start) {
            let count = markers.count(side, line) + 1;
            markers.set(side, line, count);
        }
    }
    markers
}

/// 在「查看批注」请求中找到最匹配的批注（文件、Diff 侧与行范围相交，取距离最近者）。
pub(crate) fn find_annotation_for_view(
    annotations: &[Annotation],
    infos: &[VersionInfo],
    file: &str,
    side: DiffSide,
    range: rw_ui_diff::LineRange,
    left: Side,
    right: Side,
) -> Option<AnnotationId> {
    let scope = version_scope(infos, left, right);
    annotations
        .iter()
        .filter(|annotation| annotation_in_scope(annotation, scope.as_ref()))
        .filter_map(|annotation| {
            let anchor = annotation.target().anchor()?;
            if anchor.file != file || annotation_diff_side(annotation, left, right) != Some(side) {
                return None;
            }
            if anchor.start_line > range.end || range.start > anchor.end_line {
                return None;
            }
            let distance =
                anchor.start_line.abs_diff(range.start) + anchor.end_line.abs_diff(range.end);
            Some((distance, annotation.id()))
        })
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.to_string().cmp(&b.1.to_string()))
        })
        .map(|(_, id)| id)
}

/// 由面板发出的新建批注事件构造服务层请求。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_add_annotation_request(
    kind: AnnotationKind,
    version_id: VersionId,
    file: Option<String>,
    side: Option<AnchorSide>,
    line_range: Option<ReviewLineRange>,
    body: String,
) -> Result<AddAnnotationRequest, String> {
    let require_file = |file: Option<String>| {
        file.filter(|path| !path.is_empty())
            .ok_or_else(|| "该批注类型需要目标文件".to_string())
    };
    let require_anchor = || -> Result<(String, AnchorSide, ReviewLineRange), String> {
        let file = require_file(file.clone())?;
        let side = side.ok_or_else(|| "锚定批注缺少代码侧".to_string())?;
        let range = line_range
            .filter(ReviewLineRange::is_valid)
            .ok_or_else(|| "锚定批注缺少有效的行范围".to_string())?;
        Ok((file, side, range))
    };
    match kind {
        AnnotationKind::Line => {
            let (file, side, range) = require_anchor()?;
            if range.line_count() != 1 {
                return Err("行级批注只能锚定单行".to_string());
            }
            Ok(AddAnnotationRequest::line(
                version_id,
                file,
                side,
                range.start_line,
                body,
            ))
        }
        AnnotationKind::MultiLine => {
            let (file, side, range) = require_anchor()?;
            if range.line_count() < 2 {
                return Err("多行批注至少需要两行".to_string());
            }
            Ok(AddAnnotationRequest::range(
                version_id,
                file,
                side,
                range.start_line,
                range.end_line,
                body,
            ))
        }
        AnnotationKind::Selection => {
            let (file, side, range) = require_anchor()?;
            Ok(AddAnnotationRequest::selection(
                version_id,
                file,
                side,
                range.start_line,
                range.end_line,
                body,
            ))
        }
        AnnotationKind::File => {
            let file = require_file(file)?;
            Ok(AddAnnotationRequest::file(version_id, file, body))
        }
        AnnotationKind::Global => Ok(AddAnnotationRequest::global(version_id, body)),
    }
}

/// 面板审批意图到服务层审批动作的映射。
///
/// 面板的「请求修改」在人工审查中映射为 `RequestChanges`，在已批准时映射为
/// `RevokeApproval`；「批准此版本」仅在人工审查中允许。
pub(crate) fn map_panel_approval_action(
    action: &PanelApprovalAction,
    state: &ApprovalState,
) -> Result<ServiceApprovalAction, String> {
    match action {
        PanelApprovalAction::RequestChanges => match state {
            ApprovalState::HumanReview => Ok(ServiceApprovalAction::RequestChanges),
            ApprovalState::Approved { .. } => Ok(ServiceApprovalAction::RevokeApproval),
            other => Err(format!(
                "当前审批状态（{}）不能请求修改",
                approval_state_label(other)
            )),
        },
        PanelApprovalAction::Approve { version_id } => match state {
            ApprovalState::HumanReview => Ok(ServiceApprovalAction::Approve {
                version_id: *version_id,
            }),
            other => Err(format!(
                "只有人工审查中才能批准版本（当前：{}）",
                approval_state_label(other)
            )),
        },
    }
}

/// 审批状态的中文标签。
pub(crate) fn approval_state_label(state: &ApprovalState) -> &'static str {
    match state {
        ApprovalState::Draft => "草稿",
        ApprovalState::AiAssessmentCompleted => "AI 评估已完成",
        ApprovalState::ImplementationCompleted => "修改已实现",
        ApprovalState::VerificationCompleted => "验证已完成",
        ApprovalState::HumanReview => "人工审查中",
        ApprovalState::RequestChanges => "要求修改",
        ApprovalState::Approved { .. } => "已批准",
    }
}

/// 当前审批状态下可由界面推进的下一阶段动作（按钮文本），无则返回 `None`。
///
/// 面板已经提供「请求修改 / 批准此版本」按钮；本函数补齐进入人工审查前的人工状态
/// 推进（标记 AI 评估 / 实现 / 验证完成 → 开始人工审查）。
pub(crate) fn approval_step_action(
    state: &ApprovalState,
) -> Option<(ServiceApprovalAction, &'static str)> {
    match state {
        ApprovalState::Draft => Some((
            ServiceApprovalAction::MarkAiAssessmentCompleted,
            "标记 AI 评估完成",
        )),
        ApprovalState::AiAssessmentCompleted => Some((
            ServiceApprovalAction::MarkImplementationCompleted,
            "标记修改已实现",
        )),
        ApprovalState::ImplementationCompleted => Some((
            ServiceApprovalAction::MarkVerificationCompleted,
            "标记验证已完成",
        )),
        ApprovalState::VerificationCompleted | ApprovalState::RequestChanges => {
            Some((ServiceApprovalAction::StartHumanReview, "开始人工审查"))
        }
        ApprovalState::HumanReview | ApprovalState::Approved { .. } => None,
    }
}

/// 服务层审批动作的简短中文描述（状态栏与日志）。
pub(crate) fn service_approval_action_label(action: &ServiceApprovalAction) -> &'static str {
    match action {
        ServiceApprovalAction::MarkAiAssessmentCompleted => "标记 AI 评估完成",
        ServiceApprovalAction::MarkImplementationCompleted => "标记修改已实现",
        ServiceApprovalAction::MarkVerificationCompleted => "标记验证已完成",
        ServiceApprovalAction::StartHumanReview => "开始人工审查",
        ServiceApprovalAction::RequestChanges => "请求修改",
        ServiceApprovalAction::RevokeApproval => "撤销批准",
        ServiceApprovalAction::Approve { .. } => "批准版本",
    }
}

/// 右侧对比端切换到同一版本谱系的更新轮次时返回 `(旧版本, 新版本)`。
///
/// 仅当新版本沿父版本链回溯能到达旧版本（即旧版本是更早的轮次）时成立；切换到更早轮次、
/// 其他方案或非版本侧均不触发重定位。
pub(crate) fn round_transition(
    previous_right: Option<VersionId>,
    new_right: Side,
    infos: &[VersionInfo],
) -> Option<(VersionId, VersionId)> {
    let old = previous_right?;
    let Side::Version(new_id) = new_right else {
        return None;
    };
    if old == new_id {
        return None;
    }
    let mut current = new_id;
    for _ in 0..=infos.len() {
        let info = info_by_id(infos, current)?;
        match info.parent {
            VersionParent::Base => return None,
            VersionParent::Version { version_id } => {
                if version_id == old {
                    return Some((old, new_id));
                }
                current = version_id;
            }
        }
    }
    None
}

/// 重定位结果计数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RelocationCounts {
    /// 位置未变（`Exact`）。
    pub exact: usize,
    /// 唯一确定地移动到新位置（`Moved`，锚点已更新）。
    pub moved: usize,
    /// 多候选无法唯一确定（`Ambiguous`，已标记失效且不改写锚点）。
    pub ambiguous: usize,
    /// 无法定位（`Stale`，已标记失效且不改写锚点）。
    pub stale: usize,
}

impl RelocationCounts {
    /// 结果总数。
    pub(crate) fn total(&self) -> usize {
        self.exact + self.moved + self.ambiguous + self.stale
    }

    /// 是否存在失效（模糊或 Stale）的批注。
    pub(crate) fn has_stale(&self) -> bool {
        self.ambiguous + self.stale > 0
    }
}

/// 统计重定位结果。
pub(crate) fn summarize_relocations(outcomes: &[RelocationOutcome]) -> RelocationCounts {
    let mut counts = RelocationCounts::default();
    for outcome in outcomes {
        match outcome.relocation {
            Relocation::Exact { .. } => counts.exact += 1,
            Relocation::Moved { .. } => counts.moved += 1,
            Relocation::Ambiguous { .. } => counts.ambiguous += 1,
            Relocation::Stale { .. } => counts.stale += 1,
        }
    }
    counts
}

/// 单个重定位结果的失效说明；`Exact` / `Moved` 返回 `None`。
pub(crate) fn relocation_stale_reason(relocation: &Relocation) -> Option<String> {
    match relocation {
        Relocation::Exact { .. } | Relocation::Moved { .. } => None,
        Relocation::Ambiguous { candidates } => {
            let list = candidates
                .iter()
                .map(|range| format!("{}-{}", range.start_line, range.end_line))
                .collect::<Vec<_>>()
                .join("、");
            Some(format!(
                "重定位时匹配到 {} 处候选（{list}），无法唯一确定；已标记失效且不改写锚点",
                candidates.len()
            ))
        }
        Relocation::Stale { reason, suggestion } => Some(match suggestion {
            Some(suggestion) => format!(
                "{}；可能的候选位于 {}-{}（相似度 {:.0}%，需人工确认，未自动绑定）",
                reason.message(),
                suggestion.start_line,
                suggestion.end_line,
                suggestion.similarity * 100.0
            ),
            None => format!("{}（已标记失效，未自动绑定）", reason.message()),
        }),
    }
}

/// 把一批重定位结果写入失效原因表（`Exact` / `Moved` 移除旧失效原因）。
pub(crate) fn apply_relocation_outcomes(
    outcomes: &[RelocationOutcome],
    stale_reasons: &mut BTreeMap<AnnotationId, String>,
) {
    for outcome in outcomes {
        match relocation_stale_reason(&outcome.relocation) {
            Some(reason) => {
                stale_reasons.insert(outcome.annotation_id, reason);
            }
            None => {
                stale_reasons.remove(&outcome.annotation_id);
            }
        }
    }
}

/// 重定位提示文本与级别（状态栏 / 面板提示）。
pub(crate) fn relocation_message(
    from_label: &str,
    to_label: &str,
    counts: RelocationCounts,
) -> (String, NoticeLevel) {
    if counts.total() == 0 {
        return (
            format!("重定位 {from_label} → {to_label}：来源版本没有可重定位的锚定批注"),
            NoticeLevel::Info,
        );
    }
    let level = if counts.has_stale() {
        NoticeLevel::Warning
    } else {
        NoticeLevel::Info
    };
    let text = format!(
        "重定位 {from_label} → {to_label}：精确 {}，移动 {}（已更新锚点），模糊 {}（已标记失效），失效 {}（保留并警告）",
        counts.exact, counts.moved, counts.ambiguous, counts.stale
    );
    (text, level)
}

/// 把评估校验报告格式化为界面提示文本与级别。
///
/// 错误会阻止导入（`NoticeLevel::Error`）；仅有警告时导入成功（`NoticeLevel::Warning`）；
/// 无错误无警告时为 `NoticeLevel::Info`。
pub(crate) fn format_validation_report(report: &ValidationReport) -> (String, NoticeLevel) {
    if report.errors.is_empty() && report.warnings.is_empty() {
        return ("校验通过：无错误、无警告".to_string(), NoticeLevel::Info);
    }
    if report.errors.is_empty() {
        let details = join_issue_messages(&report.warnings);
        return (
            format!(
                "校验通过，{} 条警告（已保存评估）：{details}",
                report.warnings.len()
            ),
            NoticeLevel::Warning,
        );
    }
    let details = join_issue_messages(&report.errors);
    let warnings = if report.warnings.is_empty() {
        String::new()
    } else {
        format!("；另有 {} 条警告", report.warnings.len())
    };
    (
        format!(
            "校验未通过（{} 个错误，导入已阻止）：{details}{warnings}",
            report.errors.len()
        ),
        NoticeLevel::Error,
    )
}

/// 拼接校验问题说明。
fn join_issue_messages(issues: &[ValidationIssue]) -> String {
    issues
        .iter()
        .map(|issue| issue.message.as_str())
        .collect::<Vec<_>>()
        .join("；")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_service::{
        Actor, AnnotationTarget, AnnotationTargetKind, CodeAnchor, RelocationOutcome, SessionId,
        Timestamp, ValidationCode, VersionSource, VersionStatus,
    };

    fn info(label: &str, parent: VersionParent) -> VersionInfo {
        VersionInfo {
            id: VersionId::new(),
            label: label.to_string(),
            description: String::new(),
            source: VersionSource::Human,
            parent,
            status: VersionStatus::Active,
        }
    }

    fn anchored(
        version_id: VersionId,
        anchor_version: VersionId,
        anchor_side: AnchorSide,
        file: &str,
        start: u32,
        end: u32,
    ) -> Annotation {
        let anchor = CodeAnchor {
            file: file.to_string(),
            side: anchor_side,
            start_line: start,
            end_line: end,
            original_line: start,
            selected_text: "code".to_string(),
            content_hash: "c".to_string(),
            context_hash: "ctx".to_string(),
            blob_hash: "b".to_string(),
            version_id: anchor_version,
        };
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::Line { anchor },
            "批注",
            &Actor::human("tester"),
            Timestamp::now(),
        )
        .expect("annotation")
    }

    fn file_annotation(version_id: VersionId, file: &str) -> Annotation {
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::File {
                file: file.to_string(),
            },
            "文件批注",
            &Actor::human("tester"),
            Timestamp::now(),
        )
        .expect("annotation")
    }

    fn global_annotation(version_id: VersionId) -> Annotation {
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::Global,
            "全局批注",
            &Actor::human("tester"),
            Timestamp::now(),
        )
        .expect("annotation")
    }

    fn issue(code: ValidationCode, message: &str) -> ValidationIssue {
        ValidationIssue {
            code,
            message: message.to_string(),
            field: None,
        }
    }

    #[test]
    fn side_and_range_mappings_cover_comparison_cases() {
        let version_id = VersionId::new();
        let a = Side::Version(version_id);
        assert_eq!(side_to_anchor(Side::Original), Some(AnchorSide::Original));
        assert_eq!(side_to_anchor(a), Some(AnchorSide::Version));
        assert_eq!(side_to_anchor(Side::Head), None);
        assert_eq!(side_to_anchor(Side::Index), None);
        assert_eq!(side_to_anchor(Side::CurrentWorkspace), None);

        assert_eq!(
            diff_side_comparison_side(DiffSide::Left, Side::Original, a),
            Side::Original
        );
        assert_eq!(
            diff_side_comparison_side(DiffSide::Right, Side::Original, a),
            a
        );

        assert_eq!(
            anchor_side_to_diff_side(AnchorSide::Original, Side::Original, a),
            DiffSide::Left
        );
        assert_eq!(
            anchor_side_to_diff_side(AnchorSide::Version, Side::Original, a),
            DiffSide::Right
        );
        assert_eq!(
            anchor_side_to_diff_side(AnchorSide::Version, a, Side::Original),
            DiffSide::Left
        );
        let b = Side::Version(VersionId::new());
        assert_eq!(
            anchor_side_to_diff_side(AnchorSide::Version, a, b),
            DiffSide::Right
        );

        assert_eq!(
            annotation_version_for_new(a, Side::Original, a, None),
            Some(version_id)
        );
        assert_eq!(
            annotation_version_for_new(Side::Original, Side::Original, a, None),
            Some(version_id)
        );
        assert_eq!(
            annotation_version_for_new(Side::Original, a, Side::Original, None),
            Some(version_id)
        );
        assert_eq!(
            annotation_version_for_new(
                Side::Original,
                Side::Original,
                Side::CurrentWorkspace,
                None
            ),
            None
        );
        assert_eq!(
            annotation_version_for_new(Side::Head, Side::Head, a, Some(version_id)),
            None
        );
        let selected = VersionId::new();
        assert_eq!(
            annotation_version_for_new(
                Side::Original,
                Side::Original,
                Side::CurrentWorkspace,
                Some(selected)
            ),
            Some(selected)
        );

        let diff_range = rw_ui_diff::LineRange::new(7, 12);
        let review_range = line_range_from_diff(diff_range);
        assert_eq!(review_range, ReviewLineRange::new(7, 12));
        assert_eq!(line_range_to_diff(review_range), diff_range);
    }

    #[test]
    fn annotation_diff_side_uses_anchor_snapshot_priority() {
        let a = info("A", VersionParent::Base);
        let a2 = info("A2", VersionParent::Version { version_id: a.id });
        let b = info("B", VersionParent::Base);

        let a2_annotated = anchored(a2.id, a2.id, AnchorSide::Version, "src/x.rs", 3, 3);
        assert_eq!(
            annotation_diff_side(&a2_annotated, Side::Original, Side::Version(a2.id)),
            Some(DiffSide::Right)
        );
        assert_eq!(
            annotation_diff_side(&a2_annotated, Side::Version(a.id), Side::Version(a2.id)),
            Some(DiffSide::Right)
        );
        assert_eq!(
            annotation_diff_side(&a2_annotated, Side::Version(a2.id), Side::Version(b.id)),
            Some(DiffSide::Left)
        );
        assert_eq!(
            annotation_diff_side(&a2_annotated, Side::Original, Side::CurrentWorkspace),
            None
        );

        // 在 Original 侧创建的批注只在对比包含 Original 时出现。
        let original_side = anchored(a2.id, a2.id, AnchorSide::Original, "src/x.rs", 3, 3);
        assert_eq!(
            annotation_diff_side(&original_side, Side::Original, Side::Version(a2.id)),
            Some(DiffSide::Left)
        );
        assert_eq!(
            annotation_diff_side(&original_side, Side::Version(a2.id), Side::CurrentWorkspace),
            None
        );

        // 重定位后 anchor.version_id 变为 A2，而 annotation.version_id 仍为 A：优先按锚点版本。
        let relocated = anchored(a.id, a2.id, AnchorSide::Version, "src/x.rs", 5, 5);
        assert_eq!(
            annotation_diff_side(&relocated, Side::Version(a.id), Side::Version(a2.id)),
            Some(DiffSide::Right)
        );
        let not_relocated = anchored(a.id, a.id, AnchorSide::Version, "src/x.rs", 5, 5);
        assert_eq!(
            annotation_diff_side(&not_relocated, Side::Version(a.id), Side::Version(a2.id)),
            Some(DiffSide::Left)
        );
    }

    #[test]
    fn version_scope_and_panel_data_filter_by_lineage() {
        let a = info("A", VersionParent::Base);
        let a2 = info("A2", VersionParent::Version { version_id: a.id });
        let b = info("B", VersionParent::Base);
        let infos = vec![a.clone(), a2.clone(), b.clone()];

        let scope_a2 = version_scope(&infos, Side::Original, Side::Version(a2.id)).expect("scope");
        assert!(scope_a2.contains(&a.id));
        assert!(scope_a2.contains(&a2.id));
        assert!(!scope_a2.contains(&b.id));
        assert!(version_scope(&infos, Side::Original, Side::CurrentWorkspace).is_none());

        let ann_a = anchored(a.id, a.id, AnchorSide::Version, "src/a.rs", 1, 1);
        let ann_a2 = anchored(a2.id, a2.id, AnchorSide::Version, "src/a.rs", 2, 2);
        let ann_b = anchored(b.id, b.id, AnchorSide::Version, "src/b.rs", 1, 1);
        let ann_global_b = global_annotation(b.id);
        let ann_a_id = ann_a.id();
        let ann_a2_id = ann_a2.id();
        let ann_b_id = ann_b.id();

        let mut warnings = BTreeMap::new();
        warnings.insert(
            ann_a2_id,
            vec![issue(ValidationCode::InferenceInEvidence, "推断证据")],
        );
        let mut stale_reasons = BTreeMap::new();
        stale_reasons.insert(ann_a_id, "锚点已失效".to_string());

        let data = build_review_panel_data(ReviewPanelInput {
            annotations: vec![
                ann_a.clone(),
                ann_a2.clone(),
                ann_b.clone(),
                ann_global_b.clone(),
            ],
            relations: Vec::new(),
            approval: ReviewApproval::new(),
            infos: infos.clone(),
            left: Side::Original,
            right: Side::Version(a2.id),
            selected_version: None,
            current_file: Some("src/a.rs".to_string()),
            selected_annotation: Some(ann_b_id),
            composer: None,
            warnings,
            stale_reasons,
        });
        let ids: BTreeSet<AnnotationId> = data
            .annotations
            .iter()
            .map(|entry| entry.annotation.id())
            .collect();
        assert_eq!(ids, BTreeSet::from([ann_a_id, ann_a2_id]));
        assert_eq!(
            data.selected_annotation, None,
            "selected outside scope is dropped"
        );
        assert_eq!(data.current_version, Some(a2.id));
        assert_eq!(data.current_file.as_deref(), Some("src/a.rs"));
        assert_eq!(
            data.version_labels.get(&a.id).map(String::as_str),
            Some("A")
        );
        assert_eq!(
            data.version_labels.get(&a2.id).map(String::as_str),
            Some("A2")
        );
        let entry_a = data
            .annotations
            .iter()
            .find(|entry| entry.annotation.id() == ann_a_id)
            .expect("entry A");
        assert_eq!(entry_a.stale_reason.as_deref(), Some("锚点已失效"));
        let entry_a2 = data
            .annotations
            .iter()
            .find(|entry| entry.annotation.id() == ann_a2_id)
            .expect("entry A2");
        assert_eq!(entry_a2.validation_warnings.len(), 1);

        // 包含两个方案时两者都进入面板；选中项保留。
        let data_ab = build_review_panel_data(ReviewPanelInput {
            annotations: vec![ann_a.clone(), ann_a2.clone(), ann_b.clone()],
            relations: Vec::new(),
            approval: ReviewApproval::new(),
            infos: infos.clone(),
            left: Side::Version(a.id),
            right: Side::Version(b.id),
            selected_version: None,
            current_file: None,
            selected_annotation: Some(ann_b_id),
            composer: None,
            warnings: BTreeMap::new(),
            stale_reasons: BTreeMap::new(),
        });
        let ids_ab: BTreeSet<AnnotationId> = data_ab
            .annotations
            .iter()
            .map(|entry| entry.annotation.id())
            .collect();
        assert_eq!(ids_ab, BTreeSet::from([ann_a_id, ann_b_id]));
        assert_eq!(data_ab.selected_annotation, Some(ann_b_id));
    }

    #[test]
    fn panel_data_without_version_side_keeps_all_annotations() {
        let a = info("A", VersionParent::Base);
        let a2 = info("A2", VersionParent::Version { version_id: a.id });
        let b = info("B", VersionParent::Base);
        let infos = vec![a.clone(), a2.clone(), b.clone()];
        let ann_a = anchored(a.id, a.id, AnchorSide::Version, "src/a.rs", 1, 1);
        let ann_a2 = anchored(a2.id, a2.id, AnchorSide::Version, "src/a.rs", 2, 2);
        let ann_b = anchored(b.id, b.id, AnchorSide::Version, "src/b.rs", 1, 1);
        let ann_file_b = file_annotation(b.id, "src/b.rs");
        let ann_global_b = global_annotation(b.id);

        // 对比没有版本侧时不过滤任何批注，当前版本回退到版本栏选中版本。
        let data_workspace = build_review_panel_data(ReviewPanelInput {
            annotations: vec![ann_a, ann_a2, ann_b, ann_file_b, ann_global_b],
            relations: Vec::new(),
            approval: ReviewApproval::new(),
            infos,
            left: Side::Original,
            right: Side::CurrentWorkspace,
            selected_version: Some(a.id),
            current_file: None,
            selected_annotation: None,
            composer: None,
            warnings: BTreeMap::new(),
            stale_reasons: BTreeMap::new(),
        });
        assert_eq!(data_workspace.annotations.len(), 5);
        assert_eq!(data_workspace.current_version, Some(a.id));
    }

    #[test]
    fn line_markers_and_view_lookup_find_annotations() {
        let a = info("A", VersionParent::Base);
        let a2 = info("A2", VersionParent::Version { version_id: a.id });
        let infos = vec![a.clone(), a2.clone()];
        let pricing = anchored(a2.id, a2.id, AnchorSide::Version, "src/pricing.rs", 14, 15);
        let order = anchored(a2.id, a2.id, AnchorSide::Version, "src/order.rs", 5, 5);
        let original_side = anchored(a2.id, a2.id, AnchorSide::Original, "src/pricing.rs", 10, 10);
        let annotations = vec![pricing.clone(), order, original_side];

        let markers = build_line_markers(
            &annotations,
            &infos,
            "src/pricing.rs",
            Side::Original,
            Side::Version(a2.id),
        );
        assert_eq!(markers.count(DiffSide::Right, 14), 1);
        assert_eq!(markers.count(DiffSide::Right, 15), 1);
        assert_eq!(markers.count(DiffSide::Right, 13), 0);
        assert_eq!(markers.count(DiffSide::Left, 10), 1);
        assert_eq!(markers.count(DiffSide::Left, 14), 0);

        let view_range = rw_ui_diff::LineRange::single(14);
        assert_eq!(
            find_annotation_for_view(
                &annotations,
                &infos,
                "src/pricing.rs",
                DiffSide::Right,
                view_range,
                Side::Original,
                Side::Version(a2.id),
            ),
            Some(pricing.id())
        );
        assert_eq!(
            find_annotation_for_view(
                &annotations,
                &infos,
                "src/pricing.rs",
                DiffSide::Left,
                view_range,
                Side::Original,
                Side::Version(a2.id),
            ),
            None
        );
        assert_eq!(
            find_annotation_for_view(
                &annotations,
                &infos,
                "src/pricing.rs",
                DiffSide::Right,
                rw_ui_diff::LineRange::new(20, 22),
                Side::Original,
                Side::Version(a2.id),
            ),
            None
        );
        assert_eq!(
            find_annotation_for_view(
                &annotations,
                &infos,
                "src/pricing.rs",
                DiffSide::Left,
                rw_ui_diff::LineRange::single(10),
                Side::Original,
                Side::Version(a2.id),
            ),
            Some(annotations[2].id())
        );
    }

    #[test]
    fn add_annotation_requests_support_all_kinds() {
        let version_id = VersionId::new();
        let file = Some("src/lib.rs".to_string());
        let range = Some(ReviewLineRange::new(3, 5));

        let line = build_add_annotation_request(
            AnnotationKind::Line,
            version_id,
            file.clone(),
            Some(AnchorSide::Version),
            Some(ReviewLineRange::new(4, 4)),
            "行批注".to_string(),
        )
        .expect("line request");
        assert_eq!(line.kind, AnnotationTargetKind::Line);
        assert_eq!(line.start_line, Some(4));
        assert_eq!(line.end_line, Some(4));
        assert_eq!(line.side, AnchorSide::Version);

        let multi = build_add_annotation_request(
            AnnotationKind::MultiLine,
            version_id,
            file.clone(),
            Some(AnchorSide::Original),
            range,
            "多行批注".to_string(),
        )
        .expect("range request");
        assert_eq!(multi.kind, AnnotationTargetKind::Range);
        assert_eq!(multi.start_line, Some(3));
        assert_eq!(multi.end_line, Some(5));
        assert_eq!(multi.side, AnchorSide::Original);

        let selection = build_add_annotation_request(
            AnnotationKind::Selection,
            version_id,
            file.clone(),
            Some(AnchorSide::Version),
            range,
            "选区批注".to_string(),
        )
        .expect("selection request");
        assert_eq!(selection.kind, AnnotationTargetKind::Selection);

        let file_request = build_add_annotation_request(
            AnnotationKind::File,
            version_id,
            file.clone(),
            None,
            None,
            "文件批注".to_string(),
        )
        .expect("file request");
        assert_eq!(file_request.kind, AnnotationTargetKind::File);
        assert_eq!(file_request.file.as_deref(), Some("src/lib.rs"));

        let global = build_add_annotation_request(
            AnnotationKind::Global,
            version_id,
            None,
            None,
            None,
            "全局批注".to_string(),
        )
        .expect("global request");
        assert_eq!(global.kind, AnnotationTargetKind::Global);
        assert_eq!(global.file, None);
    }

    #[test]
    fn add_annotation_requests_reject_invalid_inputs() {
        let version_id = VersionId::new();
        let file = Some("src/lib.rs".to_string());
        let invalid = [
            (
                AnnotationKind::Line,
                file.clone(),
                Some(AnchorSide::Version),
                Some(ReviewLineRange::new(1, 2)),
            ),
            (
                AnnotationKind::MultiLine,
                file.clone(),
                Some(AnchorSide::Version),
                Some(ReviewLineRange::new(1, 1)),
            ),
            (
                AnnotationKind::Line,
                None,
                Some(AnchorSide::Version),
                Some(ReviewLineRange::new(1, 1)),
            ),
            (
                AnnotationKind::Line,
                file.clone(),
                None,
                Some(ReviewLineRange::new(1, 1)),
            ),
            (AnnotationKind::File, Some(String::new()), None, None),
        ];
        for (kind, file, side, range) in invalid {
            assert!(
                build_add_annotation_request(kind, version_id, file, side, range, "x".to_string())
                    .is_err(),
                "kind={kind:?} should be rejected"
            );
        }
    }

    #[test]
    fn approval_actions_map_to_service_transitions() {
        let version_id = VersionId::new();
        let approve = PanelApprovalAction::Approve { version_id };

        assert_eq!(
            map_panel_approval_action(
                &PanelApprovalAction::RequestChanges,
                &ApprovalState::HumanReview
            ),
            Ok(ServiceApprovalAction::RequestChanges)
        );
        assert_eq!(
            map_panel_approval_action(
                &PanelApprovalAction::RequestChanges,
                &ApprovalState::Approved {
                    version_id,
                    by: Actor::human("tester"),
                    at: Timestamp::now(),
                }
            ),
            Ok(ServiceApprovalAction::RevokeApproval)
        );
        assert!(
            map_panel_approval_action(&PanelApprovalAction::RequestChanges, &ApprovalState::Draft)
                .is_err()
        );
        assert_eq!(
            map_panel_approval_action(&approve, &ApprovalState::HumanReview),
            Ok(ServiceApprovalAction::Approve { version_id })
        );
        assert!(map_panel_approval_action(&approve, &ApprovalState::Draft).is_err());
        assert!(
            map_panel_approval_action(&approve, &ApprovalState::VerificationCompleted).is_err()
        );

        assert_eq!(
            approval_step_action(&ApprovalState::Draft),
            Some((
                ServiceApprovalAction::MarkAiAssessmentCompleted,
                "标记 AI 评估完成"
            ))
        );
        assert_eq!(
            approval_step_action(&ApprovalState::AiAssessmentCompleted),
            Some((
                ServiceApprovalAction::MarkImplementationCompleted,
                "标记修改已实现"
            ))
        );
        assert_eq!(
            approval_step_action(&ApprovalState::ImplementationCompleted),
            Some((
                ServiceApprovalAction::MarkVerificationCompleted,
                "标记验证已完成"
            ))
        );
        assert_eq!(
            approval_step_action(&ApprovalState::VerificationCompleted),
            Some((ServiceApprovalAction::StartHumanReview, "开始人工审查"))
        );
        assert_eq!(
            approval_step_action(&ApprovalState::RequestChanges),
            Some((ServiceApprovalAction::StartHumanReview, "开始人工审查"))
        );
        assert_eq!(approval_step_action(&ApprovalState::HumanReview), None);
        assert_eq!(
            approval_step_action(&ApprovalState::Approved {
                version_id,
                by: Actor::human("tester"),
                at: Timestamp::now(),
            }),
            None
        );
        assert_eq!(
            approval_state_label(&ApprovalState::HumanReview),
            "人工审查中"
        );
        assert_eq!(
            service_approval_action_label(&ServiceApprovalAction::RevokeApproval),
            "撤销批准"
        );
    }

    #[test]
    fn round_transition_detects_only_newer_same_lineage_rounds() {
        let a = info("A", VersionParent::Base);
        let a2 = info("A2", VersionParent::Version { version_id: a.id });
        let a3 = info("A3", VersionParent::Version { version_id: a2.id });
        let b = info("B", VersionParent::Base);
        let b2 = info("B2", VersionParent::Version { version_id: b.id });
        let infos = vec![a.clone(), a2.clone(), a3.clone(), b.clone(), b2.clone()];

        assert_eq!(
            round_transition(Some(a.id), Side::Version(a2.id), &infos),
            Some((a.id, a2.id))
        );
        assert_eq!(
            round_transition(Some(a2.id), Side::Version(a3.id), &infos),
            Some((a2.id, a3.id))
        );
        assert_eq!(
            round_transition(Some(a.id), Side::Version(a3.id), &infos),
            Some((a.id, a3.id))
        );
        assert_eq!(
            round_transition(Some(a2.id), Side::Version(a.id), &infos),
            None
        );
        assert_eq!(
            round_transition(Some(a2.id), Side::Version(b2.id), &infos),
            None
        );
        assert_eq!(round_transition(Some(a.id), Side::Original, &infos), None);
        assert_eq!(round_transition(None, Side::Version(a2.id), &infos), None);
        assert_eq!(
            round_transition(Some(a.id), Side::Version(a.id), &infos),
            None
        );
    }

    #[test]
    fn relocation_results_build_stale_reasons_and_summary() {
        let version_id = VersionId::new();
        let extra = global_annotation(version_id);
        let make = |relocation: Relocation| RelocationOutcome {
            annotation_id: AnnotationId::new(),
            relocation,
            annotation: extra.clone(),
        };
        let exact = make(Relocation::Exact { start: 1, end: 1 });
        let moved = make(Relocation::Moved { start: 4, end: 5 });
        let ambiguous = make(Relocation::Ambiguous {
            candidates: vec![ReviewLineRange::new(2, 2), ReviewLineRange::new(9, 9)],
        });
        let stale = make(Relocation::Stale {
            reason: rw_service::StaleReason::ContentNotFound,
            suggestion: None,
        });
        let outcomes = vec![
            exact.clone(),
            moved.clone(),
            ambiguous.clone(),
            stale.clone(),
        ];
        let counts = summarize_relocations(&outcomes);
        assert_eq!(
            counts,
            RelocationCounts {
                exact: 1,
                moved: 1,
                ambiguous: 1,
                stale: 1,
            }
        );
        assert_eq!(counts.total(), 4);
        assert!(counts.has_stale());

        assert_eq!(relocation_stale_reason(&exact.relocation), None);
        assert_eq!(relocation_stale_reason(&moved.relocation), None);
        let ambiguous_reason = relocation_stale_reason(&ambiguous.relocation).expect("reason");
        assert!(ambiguous_reason.contains("2-2"));
        assert!(ambiguous_reason.contains("9-9"));
        let stale_reason = relocation_stale_reason(&stale.relocation).expect("reason");
        assert!(stale_reason.contains("找不到锚点内容"));

        let mut stale_reasons = BTreeMap::new();
        stale_reasons.insert(exact.annotation_id, "旧原因".to_string());
        stale_reasons.insert(moved.annotation_id, "旧原因".to_string());
        apply_relocation_outcomes(&outcomes, &mut stale_reasons);
        assert!(!stale_reasons.contains_key(&exact.annotation_id));
        assert!(!stale_reasons.contains_key(&moved.annotation_id));
        assert!(stale_reasons.contains_key(&ambiguous.annotation_id));
        assert!(stale_reasons.contains_key(&stale.annotation_id));

        let (warning_text, warning_level) = relocation_message("A", "A2", counts);
        assert_eq!(warning_level, NoticeLevel::Warning);
        assert!(warning_text.contains("重定位 A → A2"));
        assert!(warning_text.contains("移动 1"));

        let clean = summarize_relocations(&[exact]);
        let (clean_text, clean_level) = relocation_message("A", "A2", clean);
        assert_eq!(clean_level, NoticeLevel::Info);
        assert!(clean_text.contains("精确 1"));
        let empty = summarize_relocations(&[]);
        let (empty_text, empty_level) = relocation_message("A", "A2", empty);
        assert_eq!(empty_level, NoticeLevel::Info);
        assert!(empty_text.contains("没有可重定位"));
    }

    #[test]
    fn validation_report_formatting_separates_errors_and_warnings() {
        let clean = ValidationReport::default();
        let (text, level) = format_validation_report(&clean);
        assert_eq!(level, NoticeLevel::Info);
        assert!(text.contains("无错误、无警告"));

        let warnings_only = ValidationReport {
            errors: Vec::new(),
            warnings: vec![issue(
                ValidationCode::InferenceInEvidence,
                "证据标记为 inference",
            )],
        };
        let (text, level) = format_validation_report(&warnings_only);
        assert_eq!(level, NoticeLevel::Warning);
        assert!(text.contains("1 条警告"));
        assert!(text.contains("证据标记为 inference"));

        let invalid = ValidationReport {
            errors: vec![issue(
                ValidationCode::MissingEvidence,
                "该结论至少需要一条代码证据",
            )],
            warnings: vec![issue(
                ValidationCode::InferenceInEvidence,
                "证据标记为 inference",
            )],
        };
        let (text, level) = format_validation_report(&invalid);
        assert_eq!(level, NoticeLevel::Error);
        assert!(text.contains("导入已阻止"));
        assert!(text.contains("该结论至少需要一条代码证据"));
        assert!(text.contains("1 条警告"));
    }
}
