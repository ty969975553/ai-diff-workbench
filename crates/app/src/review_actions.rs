//! Review 面板接线：后台加载批注 / 评估 / 审批快照，处理 DiffView 与面板事件，
//! 把批注、人工决策、审批、AI 评估导入与版本轮次重定位通过 `rw-service` 在后台执行。
//!
//! 所有 `rw-service` 调用都在后台线程执行；UI 结果按会话纪元与 generation 校验后丢弃过期
//! 结果（DECISIONS D-011）。服务层错误一律写入状态栏、面板提示与日志，不静默吞掉。

use gpui::{AppContext as _, Context, PathPromptOptions, Window};

use rw_service::{
    AnchorSide, AnnotationId, ChangedKind, DecisionKind, ReviewService, SessionId, Side, VersionId,
};
use rw_ui_diff::{DiffSide, LineRange as DiffLineRange, format_location};
use rw_ui_review::{
    AnnotationKind, ApprovalAction as PanelApprovalAction, LineRange as ReviewLineRange,
    NewAnnotationContext, ReviewPanelEvent,
};

use crate::diff_job::JobError;
use crate::review_job;
use crate::review_model::{
    NoticeLevel, ReviewNavigation, ReviewNotice, ReviewPanelInput, ReviewSnapshot,
    ServiceApprovalAction, anchor_side_to_diff_side, annotation_version_for_new,
    apply_relocation_outcomes, approval_state_label, approval_step_action,
    build_add_annotation_request, build_line_markers, build_review_panel_data,
    current_review_version, diff_side_comparison_side, find_annotation_for_view,
    format_validation_report, line_range_from_diff, map_panel_approval_action, relocation_message,
    round_transition, service_approval_action_label, side_to_anchor, summarize_relocations,
};
use crate::session_model::info_by_id;
use crate::workbench::{DiffOrigin, SessionState, ToggleReviewPanel, Workbench, Workspace};

impl Workbench {
    // ---- 面板显示 / 刷新 --------------------------------------------------

    /// 展开 / 收起右侧 Review 面板（`Ctrl+Alt+R` 与顶栏按钮共用）。
    pub(crate) fn toggle_review_panel(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.workspace, Workspace::Session(_)) {
            self.set_status("仅在会话模式显示 Review 面板", true, cx);
            return;
        }
        self.review_panel_visible = !self.review_panel_visible;
        tracing::info!(
            target: "workbench",
            "review panel toggled: visible={}",
            self.review_panel_visible
        );
        let message = if self.review_panel_visible {
            "Review 面板已展开"
        } else {
            "Review 面板已收起（Ctrl+Alt+R 可重新展开）"
        };
        self.set_status(message, false, cx);
    }

    /// `Ctrl+Alt+R`：展开 / 收起 Review 面板。
    pub(crate) fn on_toggle_review_panel(
        &mut self,
        _: &ToggleReviewPanel,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_review_panel(cx);
    }

    /// 进入会话模式后初始化 Review 面板并请求首次快照。
    pub(crate) fn start_session_review(&mut self, cx: &mut Context<Self>) {
        self.push_review_panel_data(cx);
        self.refresh_review_panel(cx);
    }

    /// 在后台重新读取会话的批注、批注关系与审批状态。
    pub(crate) fn refresh_review_panel(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, _)) = self.current_session() else {
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.review_generation = self.session_jobs.review_generation.wrapping_add(1);
        let generation = self.session_jobs.review_generation;
        if let Some(state) = self.session_state_mut() {
            state.review.loading = true;
        }
        tracing::info!(
            target: "workbench",
            "review snapshot load started: gen={} session={} epoch={}",
            generation,
            session_id,
            epoch
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    review_job::load_review_snapshot_job(&service, session_id)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_review_snapshot_loaded(generation, epoch, session_id, result, cx);
            });
        })
        .detach();
    }

    /// Review 快照加载完成：校验 generation / 会话纪元后更新状态并推送到面板。
    fn on_review_snapshot_loaded(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        result: Result<ReviewSnapshot, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.review_generation
            || !self.session_active_epoch(session_id, epoch)
        {
            tracing::info!(
                target: "workbench",
                "review snapshot dropped (stale): gen={} current={} session={}",
                generation,
                self.session_jobs.review_generation,
                session_id
            );
            return;
        }
        match result {
            Ok(snapshot) => {
                let annotation_count = snapshot.annotations.len();
                let relation_count = snapshot.relations.len();
                if let Some(state) = self.session_state_mut() {
                    state.review.loading = false;
                    state.review.snapshot = Some(snapshot);
                }
                tracing::info!(
                    target: "workbench",
                    "review snapshot loaded: session={} annotations={} relations={}",
                    session_id,
                    annotation_count,
                    relation_count
                );
                self.push_review_panel_data(cx);
            }
            Err(JobError::Cancelled) => {
                if let Some(state) = self.session_state_mut() {
                    state.review.loading = false;
                }
            }
            Err(JobError::Message(message)) => {
                if let Some(state) = self.session_state_mut() {
                    state.review.loading = false;
                }
                tracing::warn!(
                    target: "workbench",
                    "review snapshot load failed: session={} error={}",
                    session_id,
                    message
                );
                self.show_review_notice(
                    format!("读取批注与审批失败：{message}"),
                    NoticeLevel::Error,
                    cx,
                );
                self.push_review_panel_data(cx);
            }
        }
    }

    /// 根据当前会话状态组装 [`ReviewPanelData`] 并推送到面板与 Diff 行标记。
    pub(crate) fn push_review_panel_data(&mut self, cx: &mut Context<Self>) {
        let Some((input, markers)) = self.collect_review_panel_input() else {
            return;
        };
        let data = build_review_panel_data(input);
        let selected = self.review_panel.update(cx, |panel, cx| {
            panel.set_data(data, cx);
            panel.model().selected_id()
        });
        if let Some(selected) = selected
            && let Some(state) = self.session_state_mut()
            && state.review.selected_annotation != Some(selected)
        {
            state.review.selected_annotation = Some(selected);
        }
        self.diff_view
            .update(cx, |view, cx| view.set_line_markers(markers, cx));
    }

    /// 收集面板数据输入与当前文件的批注行标记。
    fn collect_review_panel_input(&self) -> Option<(ReviewPanelInput, rw_ui_diff::LineMarkers)> {
        let Workspace::Session(state) = &self.workspace else {
            return None;
        };
        let snapshot = state.review.snapshot.clone().unwrap_or_default();
        let infos = state.version_model.infos().to_vec();
        let current_path = self
            .current
            .as_ref()
            .filter(|current| matches!(current.origin, DiffOrigin::Session))
            .map(|current| current.path.clone());
        let current_file = current_path.clone().or_else(|| state.selected_file.clone());
        let marker_file = current_path
            .or_else(|| state.selected_file.clone())
            .unwrap_or_default();
        let left = state.comparison.left();
        let right = state.comparison.right();
        let markers = build_line_markers(&snapshot.annotations, &infos, &marker_file, left, right);
        let input = ReviewPanelInput {
            annotations: snapshot.annotations,
            relations: snapshot.relations,
            approval: snapshot.approval,
            infos,
            left,
            right,
            selected_version: state.version_model.selected(),
            current_file,
            selected_annotation: state.review.selected_annotation,
            composer: state.review.composer.clone(),
            warnings: state.review.warnings.clone(),
            stale_reasons: state.review.stale_reasons.clone(),
        };
        Some((input, markers))
    }

    /// 设置面板提示并同步状态栏消息。
    pub(crate) fn show_review_notice(
        &mut self,
        text: impl Into<String>,
        level: NoticeLevel,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        if let Some(state) = self.session_state_mut() {
            state.review.notice = Some(ReviewNotice::new(text.clone(), level));
        }
        self.set_status(text, level == NoticeLevel::Error, cx);
    }

    /// 当前会话的 Review 状态（可变）。
    pub(crate) fn session_state_mut(&mut self) -> Option<&mut SessionState> {
        match &mut self.workspace {
            Workspace::Session(state) => Some(state),
            _ => None,
        }
    }

    /// 当前会话的 Review 状态（只读）。
    pub(crate) fn session_state_ref(&self) -> Option<&SessionState> {
        match &self.workspace {
            Workspace::Session(state) => Some(state),
            _ => None,
        }
    }

    /// 当前工作区是否为指定会话。
    pub(crate) fn workspace_is_session(&self, session_id: SessionId) -> bool {
        matches!(&self.workspace, Workspace::Session(state) if state.session.id() == session_id)
    }

    /// 会话纪元与当前会话是否同时匹配（丢弃旧会话的异步结果）。
    pub(crate) fn session_active_epoch(&self, session_id: SessionId, epoch: u64) -> bool {
        self.session_jobs.session_epoch == epoch && self.workspace_is_session(session_id)
    }

    // ---- DiffView 批注入口 -------------------------------------------------

    /// DiffView「添加批注」：打开 Review 面板的新建批注编辑器并聚焦输入框。
    pub(crate) fn on_add_annotation(
        &mut self,
        diff_side: DiffSide,
        range: DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.workspace, Workspace::Session(_)) {
            tracing::info!(
                target: "workbench",
                "add annotation ignored: not in session mode side={} lines={}..={}",
                diff_side.label(),
                range.start,
                range.end
            );
            self.set_status("批注仅在会话模式的 Review 面板中可用", true, cx);
            return;
        }
        let Some((file, left, right, selected_version, selected_text)) =
            self.annotation_entry_context(diff_side, range, cx)
        else {
            return;
        };
        let clicked_side = diff_side_comparison_side(diff_side, left, right);
        let Some(anchor_side) = side_to_anchor(clicked_side) else {
            tracing::info!(
                target: "workbench",
                "add annotation rejected: comparison side has no annotatable snapshot"
            );
            self.set_status(
                "当前对比侧（HEAD / 暂存区 / 当前工作区）不支持批注锚点；请切换到 Original 或版本侧",
                true,
                cx,
            );
            return;
        };
        let Some(version_id) =
            annotation_version_for_new(clicked_side, left, right, selected_version)
        else {
            tracing::info!(
                target: "workbench",
                "add annotation rejected: no version in current comparison"
            );
            self.set_status(
                "当前对比没有可关联的版本：请先选择 Original ↔ 版本 或 版本 ↔ 版本 对比",
                true,
                cx,
            );
            return;
        };
        let review_range = line_range_from_diff(range);
        let context = NewAnnotationContext {
            file: Some(file.clone()),
            side: Some(anchor_side),
            line_range: Some(review_range),
            selected_text,
        };
        tracing::info!(
            target: "workbench",
            "annotation composer opened: file={} side={:?} lines={}-{} version={} has_selection={}",
            file,
            anchor_side,
            review_range.start_line,
            review_range.end_line,
            version_id,
            context.selected_text.is_some()
        );
        self.open_composer_context(context, version_id, window, cx);
        self.set_status(
            format!(
                "已打开新建批注编辑器：{file} 第 {}-{} 行；输入内容后点击「创建批注」",
                review_range.start_line, review_range.end_line
            ),
            false,
            cx,
        );
    }

    /// 收集 DiffView 添加 / 查看批注所需的当前文件、对比端、版本与选中文本。
    #[allow(clippy::type_complexity)]
    fn annotation_entry_context(
        &mut self,
        diff_side: DiffSide,
        range: DiffLineRange,
        cx: &mut Context<Self>,
    ) -> Option<(String, Side, Side, Option<VersionId>, Option<String>)> {
        let (left, right, selected_version, selected_file) = {
            let state = self.session_state_ref()?;
            (
                state.comparison.left(),
                state.comparison.right(),
                state.version_model.selected(),
                state.selected_file.clone(),
            )
        };
        let file = self
            .current
            .as_ref()
            .filter(|current| matches!(current.origin, DiffOrigin::Session))
            .map(|current| current.path.clone())
            .or(selected_file)?;
        let selected_text = {
            let model = self.diff_view.read(cx).model();
            match model.selected_range() {
                Some((selection_side, selection_range))
                    if selection_side == diff_side && selection_range == range =>
                {
                    model.selected_text().filter(|text| !text.is_empty())
                }
                _ => None,
            }
        };
        Some((file, left, right, selected_version, selected_text))
    }

    /// 展开新建批注编辑器并聚焦输入框。
    fn open_composer_context(
        &mut self,
        context: NewAnnotationContext,
        version_id: VersionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.session_state_mut() {
            state.review.composer = Some(context.clone());
            state.review.composer_version = Some(version_id);
        }
        self.review_panel_visible = true;
        self.push_review_panel_data(cx);
        self.review_panel.update(cx, |panel, cx| {
            panel.set_composer(Some(context), window, cx);
        });
    }

    /// 工具栏「文件批注」：为当前文件打开文件级批注编辑器。
    pub(crate) fn open_file_annotation_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((file, version_id)) = self.composer_file_context(cx) else {
            return;
        };
        let context = NewAnnotationContext::for_file(file.clone());
        tracing::info!(
            target: "workbench",
            "file annotation composer opened: file={} version={}",
            file,
            version_id
        );
        self.open_composer_context(context, version_id, window, cx);
        self.set_status(format!("已打开文件级批注编辑器：{file}"), false, cx);
    }

    /// 工具栏「全局批注」：打开全局 Review 意见编辑器。
    pub(crate) fn open_global_annotation_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(version_id) = self.current_annotation_version(cx) else {
            return;
        };
        let context = NewAnnotationContext::global();
        tracing::info!(
            target: "workbench",
            "global annotation composer opened: version={}",
            version_id
        );
        self.open_composer_context(context, version_id, window, cx);
        self.set_status("已打开全局 Review 意见编辑器", false, cx);
    }

    /// 当前文件批注 / 文件级批注需要的文件与版本。
    fn composer_file_context(&mut self, cx: &mut Context<Self>) -> Option<(String, VersionId)> {
        let file = {
            let state = self.session_state_ref()?;
            self.current
                .as_ref()
                .filter(|current| matches!(current.origin, DiffOrigin::Session))
                .map(|current| current.path.clone())
                .or_else(|| state.selected_file.clone())
        };
        let Some(file) = file else {
            self.set_status("请先打开一个文件，再添加文件级批注", true, cx);
            return None;
        };
        let version_id = self.current_annotation_version(cx)?;
        Some((file, version_id))
    }

    /// 新建批注（文件级 / 全局）默认归属的版本。
    fn current_annotation_version(&mut self, cx: &mut Context<Self>) -> Option<VersionId> {
        let (left, right, selected) = match self.session_state_ref() {
            Some(state) => (
                state.comparison.left(),
                state.comparison.right(),
                state.version_model.selected(),
            ),
            None => {
                self.set_status("仅在会话模式支持批注", true, cx);
                return None;
            }
        };
        let version = current_review_version(left, right, selected);
        if version.is_none() {
            tracing::info!(
                target: "workbench",
                "annotation composer rejected: no version in current comparison"
            );
            self.set_status(
                "当前对比没有可关联的版本：请先选择 Original ↔ 版本 或 版本 ↔ 版本 对比",
                true,
                cx,
            );
        }
        version
    }

    /// DiffView「查看批注」：在 Review 面板中选中对应批注并展开面板。
    pub(crate) fn on_view_annotations(
        &mut self,
        diff_side: DiffSide,
        range: DiffLineRange,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((file, left, right, infos, annotations)) = self.collect_view_annotation_target()
        else {
            tracing::info!(
                target: "workbench",
                "view annotations ignored: no open session file"
            );
            self.set_status("没有可查看批注的文件", false, cx);
            return;
        };
        let found =
            find_annotation_for_view(&annotations, &infos, &file, diff_side, range, left, right);
        let Some(id) = found else {
            tracing::info!(
                target: "workbench",
                "view annotations: no annotation at file={} side={} lines={}..={}",
                file,
                diff_side.label(),
                range.start,
                range.end
            );
            self.set_status("该行范围没有可查看的批注", false, cx);
            return;
        };
        if let Some(state) = self.session_state_mut() {
            state.review.selected_annotation = Some(id);
        }
        self.review_panel_visible = true;
        self.push_review_panel_data(cx);
        self.review_panel
            .update(cx, |panel, cx| panel.select_annotation(id, cx));
        tracing::info!(
            target: "workbench",
            "view annotations: selected={} file={} side={} lines={}..={}",
            id,
            file,
            diff_side.label(),
            range.start,
            range.end
        );
        self.set_status(format!("已在 Review 面板中选中批注（{file}）"), false, cx);
    }

    /// 收集「查看批注」所需的当前文件与快照批注。
    #[allow(clippy::type_complexity)]
    fn collect_view_annotation_target(
        &self,
    ) -> Option<(
        String,
        Side,
        Side,
        Vec<crate::session_model::VersionInfo>,
        Vec<rw_service::Annotation>,
    )> {
        let state = self.session_state_ref()?;
        let file = self
            .current
            .as_ref()
            .filter(|current| matches!(current.origin, DiffOrigin::Session))
            .map(|current| current.path.clone())
            .or_else(|| state.selected_file.clone())?;
        let snapshot = state.review.snapshot.clone().unwrap_or_default();
        Some((
            file,
            state.comparison.left(),
            state.comparison.right(),
            state.version_model.infos().to_vec(),
            snapshot.annotations,
        ))
    }

    // ---- ReviewPanel 事件 -------------------------------------------------

    /// Review 面板事件入口：把用户意图转为后台服务层操作。
    pub(crate) fn on_review_event(
        &mut self,
        event: ReviewPanelEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ReviewPanelEvent::SelectAnnotation { annotation } => {
                if let Some(state) = self.session_state_mut() {
                    state.review.selected_annotation = Some(annotation);
                }
                tracing::info!(
                    target: "workbench",
                    "annotation selected in panel: id={}",
                    annotation
                );
                cx.notify();
            }
            ReviewPanelEvent::NavigateTo {
                file,
                side,
                line_range,
            } => self.navigate_to_evidence(file, side, line_range, cx),
            ReviewPanelEvent::CreateAnnotation {
                kind,
                file,
                side,
                line_range,
                body,
            } => self.create_annotation(kind, file, side, line_range, body, cx),
            ReviewPanelEvent::EditAnnotation {
                annotation,
                new_body,
            } => self.edit_annotation(annotation, new_body, cx),
            ReviewPanelEvent::DeleteAnnotation { annotation } => {
                self.delete_annotation(annotation, cx)
            }
            ReviewPanelEvent::Reply { annotation, body } => {
                self.reply_annotation(annotation, body, cx)
            }
            ReviewPanelEvent::Decide {
                annotation,
                decision,
            } => self.record_decision(annotation, decision, cx),
            ReviewPanelEvent::ApprovalAction { action } => self.handle_panel_approval(action, cx),
            ReviewPanelEvent::RequestAssessment { annotation } => {
                tracing::info!(
                    target: "workbench",
                    "assessment requested from panel: annotation={}",
                    annotation
                );
                self.open_assessment_picker(Some(annotation), cx);
            }
            ReviewPanelEvent::ExportPackage => {
                tracing::info!(
                    target: "workbench",
                    "panel export package clicked: opening export dialog"
                );
                self.open_export_dialog(cx);
            }
            ReviewPanelEvent::ImportResult => {
                tracing::info!(
                    target: "workbench",
                    "panel import result clicked: opening result picker"
                );
                self.start_import_result(cx);
            }
        }
    }

    /// 面板新建批注：构造服务层请求并在后台创建。
    fn create_annotation(
        &mut self,
        kind: AnnotationKind,
        file: Option<String>,
        side: Option<AnchorSide>,
        line_range: Option<ReviewLineRange>,
        body: String,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.session_state_ref() else {
            return;
        };
        let version_id = state.review.composer_version.or_else(|| {
            current_review_version(
                state.comparison.left(),
                state.comparison.right(),
                state.version_model.selected(),
            )
        });
        let Some(version_id) = version_id else {
            self.show_review_notice(
                "缺少批注所属版本：请重新从 Diff 行或工具栏打开新建批注",
                NoticeLevel::Error,
                cx,
            );
            return;
        };
        let location = describe_annotation_location(file.as_deref(), line_range);
        let kind_label = kind.label();
        let request =
            match build_add_annotation_request(kind, version_id, file, side, line_range, body) {
                Ok(request) => request,
                Err(message) => {
                    tracing::warn!(
                        target: "workbench",
                        "create annotation rejected: {}",
                        message
                    );
                    self.show_review_notice(
                        format!("无法创建批注：{message}"),
                        NoticeLevel::Error,
                        cx,
                    );
                    return;
                }
            };
        let success_message = format!("已创建批注：{location}（{kind_label}）");
        tracing::info!(
            target: "workbench",
            "create annotation requested: kind={} location={} version={}",
            kind.kind_name(),
            location,
            version_id
        );
        self.run_review_job(
            "新建批注",
            move |service, session_id| review_job::add_annotation_job(service, session_id, request),
            move |this, _session_id, result, cx| match result {
                Ok(annotation) => {
                    if let Some(state) = this.session_state_mut() {
                        state.review.clear_composer();
                        state.review.selected_annotation = Some(annotation.id());
                    }
                    tracing::info!(
                        target: "workbench",
                        "annotation created: id={} kind={} location={}",
                        annotation.id(),
                        kind.kind_name(),
                        location
                    );
                    this.show_review_notice(success_message, NoticeLevel::Info, cx);
                    this.push_review_panel_data(cx);
                    this.refresh_review_panel(cx);
                }
                Err(error) => this.report_review_job_error("创建批注", error, cx),
            },
            cx,
        );
    }

    /// 面板编辑批注正文。
    fn edit_annotation(
        &mut self,
        annotation: AnnotationId,
        new_body: String,
        cx: &mut Context<Self>,
    ) {
        tracing::info!(
            target: "workbench",
            "edit annotation requested: id={} len={}",
            annotation,
            new_body.chars().count()
        );
        self.run_review_job(
            "修改批注",
            move |service, _session_id| {
                review_job::edit_annotation_job(service, annotation, new_body)
            },
            move |this, _session_id, result, cx| match result {
                Ok(updated) => {
                    tracing::info!(
                        target: "workbench",
                        "annotation edited: id={}",
                        updated.id()
                    );
                    this.show_review_notice(
                        format!("已修改批注（{}）", updated.id()),
                        NoticeLevel::Info,
                        cx,
                    );
                    this.refresh_review_panel(cx);
                }
                Err(error) => this.report_review_job_error("修改批注", error, cx),
            },
            cx,
        );
    }

    /// 面板删除批注。
    fn delete_annotation(&mut self, annotation: AnnotationId, cx: &mut Context<Self>) {
        tracing::info!(
            target: "workbench",
            "delete annotation requested: id={}",
            annotation
        );
        self.run_review_job(
            "删除批注",
            move |service, _session_id| review_job::delete_annotation_job(service, annotation),
            move |this, _session_id, result, cx| match result {
                Ok(()) => {
                    if let Some(state) = this.session_state_mut() {
                        state.review.warnings.remove(&annotation);
                        state.review.stale_reasons.remove(&annotation);
                        if state.review.selected_annotation == Some(annotation) {
                            state.review.selected_annotation = None;
                        }
                    }
                    tracing::info!(
                        target: "workbench",
                        "annotation deleted: id={}",
                        annotation
                    );
                    this.show_review_notice(
                        format!("已删除批注（{annotation}）"),
                        NoticeLevel::Info,
                        cx,
                    );
                    this.refresh_review_panel(cx);
                }
                Err(error) => this.report_review_job_error("删除批注", error, cx),
            },
            cx,
        );
    }

    /// 面板回复批注。
    fn reply_annotation(&mut self, annotation: AnnotationId, body: String, cx: &mut Context<Self>) {
        tracing::info!(
            target: "workbench",
            "reply annotation requested: id={} len={}",
            annotation,
            body.chars().count()
        );
        self.run_review_job(
            "回复批注",
            move |service, _session_id| review_job::reply_job(service, annotation, body),
            move |this, _session_id, result, cx| match result {
                Ok(updated) => {
                    tracing::info!(
                        target: "workbench",
                        "annotation replied: id={} replies={}",
                        updated.id(),
                        updated.replies().len()
                    );
                    this.show_review_notice("已添加回复", NoticeLevel::Info, cx);
                    this.refresh_review_panel(cx);
                }
                Err(error) => this.report_review_job_error("回复批注", error, cx),
            },
            cx,
        );
    }

    /// 面板人工决策（接受 AI 建议 / Override / 要求重新评估 / 暂不处理）。
    fn record_decision(
        &mut self,
        annotation: AnnotationId,
        decision: DecisionKind,
        cx: &mut Context<Self>,
    ) {
        let label = decision_kind_label(&decision);
        tracing::info!(
            target: "workbench",
            "record decision requested: id={} decision={}",
            annotation,
            decision.as_str()
        );
        self.run_review_job(
            "记录人工决策",
            move |service, _session_id| {
                review_job::record_decision_job(service, annotation, decision)
            },
            move |this, _session_id, result, cx| match result {
                Ok(updated) => {
                    tracing::info!(
                        target: "workbench",
                        "decision recorded: id={} decision={} status={:?}",
                        updated.id(),
                        label,
                        updated.status()
                    );
                    this.show_review_notice(
                        format!("已记录人工决策：{label}"),
                        NoticeLevel::Info,
                        cx,
                    );
                    this.refresh_review_panel(cx);
                }
                Err(error) => this.report_review_job_error("记录人工决策", error, cx),
            },
            cx,
        );
    }

    // ---- 审批 -------------------------------------------------------------

    /// 把面板审批区意图映射为服务层审批转换并执行。
    fn handle_panel_approval(&mut self, action: PanelApprovalAction, cx: &mut Context<Self>) {
        let approval_state = self
            .session_state_ref()
            .and_then(|state| state.review.snapshot.as_ref())
            .map(|snapshot| snapshot.approval.state().clone());
        let Some(state) = approval_state else {
            self.show_review_notice(
                "批注与审批数据尚未加载完成，请稍后重试",
                NoticeLevel::Error,
                cx,
            );
            return;
        };
        match map_panel_approval_action(&action, &state) {
            Ok(service_action) => self.run_approval_action(service_action, cx),
            Err(message) => {
                tracing::warn!(
                    target: "workbench",
                    "approval action rejected: {}",
                    message
                );
                self.show_review_notice(message, NoticeLevel::Error, cx);
            }
        }
    }

    /// 推进审批状态机的下一阶段（标记评估 / 实现 / 验证完成、开始人工审查）。
    pub(crate) fn start_approval_step(&mut self, cx: &mut Context<Self>) {
        let approval_state = self
            .session_state_ref()
            .and_then(|state| state.review.snapshot.as_ref())
            .map(|snapshot| snapshot.approval.state().clone());
        let Some(state) = approval_state else {
            self.show_review_notice(
                "批注与审批数据尚未加载完成，请稍后重试",
                NoticeLevel::Error,
                cx,
            );
            return;
        };
        match approval_step_action(&state) {
            Some((action, _)) => self.run_approval_action(action, cx),
            None => self.show_review_notice(
                format!(
                    "当前审批状态（{}）没有可推进的阶段",
                    approval_state_label(&state)
                ),
                NoticeLevel::Info,
                cx,
            ),
        }
    }

    /// 后台执行审批状态转换；成功后直接更新快照中的审批状态并刷新面板。
    fn run_approval_action(&mut self, action: ServiceApprovalAction, cx: &mut Context<Self>) {
        let action_label = service_approval_action_label(&action);
        tracing::info!(target: "workbench", "approval action started: {}", action_label);
        self.run_review_job(
            "审批",
            move |service, session_id| review_job::update_approval_job(service, session_id, action),
            move |this, _session_id, result, cx| match result {
                Ok(approval) => {
                    let state_label = approval_state_label(approval.state());
                    if let Some(state) = this.session_state_mut() {
                        match state.review.snapshot.as_mut() {
                            Some(snapshot) => snapshot.approval = approval,
                            None => {
                                state.review.snapshot = Some(ReviewSnapshot {
                                    approval,
                                    ..ReviewSnapshot::default()
                                });
                            }
                        }
                    }
                    let message = format!("审批已更新：{action_label}（当前：{state_label}）");
                    tracing::info!(
                        target: "workbench",
                        "approval updated: action={} state={}",
                        action_label,
                        state_label
                    );
                    this.show_review_notice(message, NoticeLevel::Info, cx);
                    this.push_review_panel_data(cx);
                }
                Err(error) => this.report_review_job_error("审批", error, cx),
            },
            cx,
        );
    }

    // ---- AI 评估导入 -------------------------------------------------------

    /// 工具栏「导入 AI 评估」：为面板当前选中的批注打开文件选择框。
    pub(crate) fn import_selected_assessment(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .session_state_ref()
            .and_then(|state| state.review.selected_annotation)
            .or_else(|| self.review_panel.read(cx).model().selected_id());
        let Some(annotation) = selected else {
            self.show_review_notice(
                "请先在 Review 面板选择一条批注，再导入 AI 评估",
                NoticeLevel::Error,
                cx,
            );
            return;
        };
        self.open_assessment_picker(Some(annotation), cx);
    }

    /// 打开文件选择框并后台导入评估 JSON。
    fn open_assessment_picker(&mut self, annotation: Option<AnnotationId>, cx: &mut Context<Self>) {
        let Some(annotation_id) = annotation else {
            self.show_review_notice(
                "请先在 Review 面板选择一条批注，再导入 AI 评估",
                NoticeLevel::Error,
                cx,
            );
            return;
        };
        let Some((session_id, _)) = self.current_session() else {
            self.set_status("仅在会话模式导入 AI 评估", true, cx);
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 AI 技术评估 JSON 文件（rw.assessment/0.1）".into()),
        });
        tracing::info!(
            target: "workbench",
            "assessment import dialog opened: session={} annotation={}",
            session_id,
            annotation_id
        );
        self.set_status("正在选择 AI 评估 JSON 文件…", false, cx);
        cx.spawn(async move |this, cx| {
            let picked = receiver.await;
            let path = match picked {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => path,
                    None => {
                        let _ = this.update(cx, |this, cx| {
                            if this.session_active_epoch(session_id, epoch) {
                                this.set_status("已取消选择 AI 评估文件", false, cx);
                            }
                        });
                        return;
                    }
                },
                Ok(Ok(None)) | Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.session_active_epoch(session_id, epoch) {
                            tracing::info!(
                                target: "workbench",
                                "assessment import dialog cancelled"
                            );
                            this.set_status("已取消选择 AI 评估文件", false, cx);
                        }
                    });
                    return;
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.session_active_epoch(session_id, epoch) {
                            tracing::warn!(
                                target: "workbench",
                                "assessment import dialog failed: {error}"
                            );
                            this.set_status(format!("打开评估文件对话框失败：{error}"), true, cx);
                        }
                    });
                    return;
                }
            };
            let path_for_log = path.display().to_string();
            tracing::info!(
                target: "workbench",
                "assessment file picked: annotation={} path={}",
                annotation_id,
                path_for_log
            );
            let result = cx
                .background_spawn(async move {
                    review_job::import_assessment_job(&service, session_id, annotation_id, &path)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.session_active_epoch(session_id, epoch) {
                    tracing::info!(
                        target: "workbench",
                        "assessment import result dropped (stale session): session={}",
                        session_id
                    );
                    return;
                }
                this.on_assessment_imported(annotation_id, &path_for_log, result, cx);
            });
        })
        .detach();
    }

    /// AI 评估导入结果：展示 `ValidationReport`，错误阻止导入、警告随评估保存并展示。
    fn on_assessment_imported(
        &mut self,
        annotation_id: AnnotationId,
        path: &str,
        result: Result<rw_service::ValidationReport, JobError>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(report) => {
                let (text, level) = format_validation_report(&report);
                let errors = report.errors.len();
                let warnings = report.warnings.len();
                if report.is_valid() {
                    if let Some(state) = self.session_state_mut() {
                        if report.warnings.is_empty() {
                            state.review.warnings.remove(&annotation_id);
                        } else {
                            state.review.warnings.insert(annotation_id, report.warnings);
                        }
                    }
                    tracing::info!(
                        target: "workbench",
                        "assessment imported: annotation={} path={} errors={} warnings={} text={:?}",
                        annotation_id,
                        path,
                        errors,
                        warnings,
                        text
                    );
                    self.show_review_notice(text, level, cx);
                    self.push_review_panel_data(cx);
                    self.refresh_review_panel(cx);
                } else {
                    tracing::warn!(
                        target: "workbench",
                        "assessment rejected by validation: annotation={} path={} errors={} warnings={} text={:?}",
                        annotation_id,
                        path,
                        errors,
                        warnings,
                        text
                    );
                    self.show_review_notice(text, NoticeLevel::Error, cx);
                    self.push_review_panel_data(cx);
                }
            }
            Err(JobError::Cancelled) => {
                self.set_status("已取消导入 AI 评估", false, cx);
            }
            Err(JobError::Message(message)) => {
                tracing::warn!(
                    target: "workbench",
                    "assessment import failed: annotation={} path={} error={}",
                    annotation_id,
                    path,
                    message
                );
                self.show_review_notice(
                    format!("导入 AI 评估失败：{message}"),
                    NoticeLevel::Error,
                    cx,
                );
                self.push_review_panel_data(cx);
            }
        }
    }

    // ---- 证据定位 / 待处理导航 --------------------------------------------

    /// 面板证据链接：在 Diff 中打开目标文件并滚动到指定行。
    fn navigate_to_evidence(
        &mut self,
        file: String,
        side: AnchorSide,
        line_range: ReviewLineRange,
        cx: &mut Context<Self>,
    ) {
        let Some((left, right)) = self
            .session_state_ref()
            .map(|state| (state.comparison.left(), state.comparison.right()))
        else {
            return;
        };
        let diff_side = anchor_side_to_diff_side(side, left, right);
        let line = line_range.start_line;
        let end_line = line_range.end_line.max(line);
        let range = DiffLineRange::new(line, end_line);
        let location = format_location(&file, range);
        let same_ready = self.current.as_ref().is_some_and(|current| {
            current.path == file && matches!(current.origin, DiffOrigin::Session)
        }) && self.diff_view.read(cx).model().is_ready();
        if same_ready {
            let moved = self
                .diff_view
                .update(cx, |view, cx| view.reveal_range(diff_side, range, cx));
            tracing::info!(
                target: "workbench",
                "evidence navigation: file={} side={} line={} end_line={} moved={}",
                file,
                diff_side.label(),
                line,
                end_line,
                moved
            );
            if moved {
                self.set_status(
                    format!(
                        "已定位到证据：{location}（{}侧）",
                        diff_side_label(diff_side)
                    ),
                    false,
                    cx,
                );
            } else {
                self.set_status(format!("无法定位到 {location}"), true, cx);
            }
            return;
        }
        let Some(kind) = self.evidence_file_kind(&file) else {
            return;
        };
        if let Some(state) = self.session_state_mut() {
            state.selected_file = Some(file.clone());
            state.review.pending_navigation = Some(ReviewNavigation {
                path: file.clone(),
                side: diff_side,
                line,
                end_line,
            });
        }
        tracing::info!(
            target: "workbench",
            "evidence navigation pending: file={} side={} line={} end_line={} kind={:?}",
            file,
            diff_side.label(),
            line,
            end_line,
            kind
        );
        self.set_status(format!("正在打开 {file} 并定位到第 {line} 行…"), false, cx);
        self.push_review_panel_data(cx);
        self.start_session_file_diff(file, kind, false, cx);
    }

    /// 证据目标文件在变更列表中的类型；不在列表时按「修改」尝试加载快照文件对。
    fn evidence_file_kind(&self, file: &str) -> Option<ChangedKind> {
        let state = self.session_state_ref()?;
        Some(
            state
                .changed
                .iter()
                .find(|item| item.path == file)
                .map(|item| item.kind)
                .unwrap_or(ChangedKind::Modified),
        )
    }

    /// Diff 加载完成后执行待处理的证据定位。
    pub(crate) fn finish_pending_navigation(&mut self, path: &str, cx: &mut Context<Self>) {
        let pending = match &mut self.workspace {
            Workspace::Session(state) => match &state.review.pending_navigation {
                Some(navigation) if navigation.path == path => {
                    state.review.pending_navigation.take()
                }
                _ => None,
            },
            _ => None,
        };
        let Some(navigation) = pending else {
            return;
        };
        let moved = self.diff_view.update(cx, |view, cx| {
            view.reveal_range(
                navigation.side,
                DiffLineRange::new(navigation.line, navigation.end_line.max(navigation.line)),
                cx,
            )
        });
        let location = format_location(
            &navigation.path,
            DiffLineRange::new(navigation.line, navigation.end_line.max(navigation.line)),
        );
        tracing::info!(
            target: "workbench",
            "pending navigation finished: file={} side={} line={} end_line={} moved={}",
            path,
            navigation.side.label(),
            navigation.line,
            navigation.end_line,
            moved
        );
        if moved {
            self.set_status(
                format!(
                    "已定位到证据：{location}（{}侧）",
                    diff_side_label(navigation.side)
                ),
                false,
                cx,
            );
        } else {
            self.set_status(
                format!(
                    "已打开 {}，但无法定位到第 {} 行",
                    navigation.path, navigation.line
                ),
                true,
                cx,
            );
        }
    }

    /// Diff 加载取消 / 失败时清除同路径的待处理定位请求。
    pub(crate) fn clear_pending_navigation(&mut self, path: &str) {
        if let Workspace::Session(state) = &mut self.workspace
            && state
                .review
                .pending_navigation
                .as_ref()
                .is_some_and(|navigation| navigation.path == path)
        {
            state.review.pending_navigation = None;
        }
    }

    // ---- 版本轮次切换：批注重定位 ------------------------------------------

    /// 若对比右侧切换为同一版本谱系的更新轮次，则在后台重定位批注。
    ///
    /// 无论是否触发重定位都会更新「上次右侧版本」；旧版本 / 其他方案 / 非版本侧不触发。
    pub(crate) fn maybe_relocate_for_round_change(&mut self, cx: &mut Context<Self>) {
        let transition = {
            let Workspace::Session(state) = &mut self.workspace else {
                return;
            };
            let infos = state.version_model.infos().to_vec();
            let old = state.last_right_version;
            let new_right = state.comparison.right();
            state.last_right_version = match new_right {
                Side::Version(id) => Some(id),
                _ => None,
            };
            round_transition(old, new_right, &infos).map(|(from, to)| {
                let from_label = info_by_id(&infos, from)
                    .map(|info| info.label.clone())
                    .unwrap_or_else(|| from.to_string());
                let to_label = info_by_id(&infos, to)
                    .map(|info| info.label.clone())
                    .unwrap_or_else(|| to.to_string());
                (from, to, from_label, to_label, state.session.id())
            })
        };
        let Some((from, to, from_label, to_label, session_id)) = transition else {
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.relocation_generation =
            self.session_jobs.relocation_generation.wrapping_add(1);
        let generation = self.session_jobs.relocation_generation;
        tracing::info!(
            target: "workbench",
            "annotation relocation started: gen={} session={} from={} to={}",
            generation,
            session_id,
            from_label,
            to_label
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    review_job::relocate_annotations_job(&service, session_id, from, to)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_relocation_done(
                    generation,
                    epoch,
                    session_id,
                    &from_label,
                    &to_label,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 批注重定位完成：记录 Moved / Stale 结果与失效原因并刷新面板。
    #[allow(clippy::too_many_arguments)]
    fn on_relocation_done(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        from_label: &str,
        to_label: &str,
        result: Result<Vec<rw_service::RelocationOutcome>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.relocation_generation
            || !self.session_active_epoch(session_id, epoch)
        {
            tracing::info!(
                target: "workbench",
                "annotation relocation result dropped (stale): gen={} current={}",
                generation,
                self.session_jobs.relocation_generation
            );
            return;
        }
        match result {
            Ok(outcomes) => {
                let counts = summarize_relocations(&outcomes);
                if let Some(state) = self.session_state_mut() {
                    apply_relocation_outcomes(&outcomes, &mut state.review.stale_reasons);
                }
                for outcome in &outcomes {
                    tracing::info!(
                        target: "workbench",
                        "annotation relocation outcome: id={} relocation={:?}",
                        outcome.annotation_id,
                        outcome.relocation
                    );
                }
                let (text, level) = relocation_message(from_label, to_label, counts);
                tracing::info!(
                    target: "workbench",
                    "annotation relocation completed: session={} from={} to={} exact={} moved={} ambiguous={} stale={}",
                    session_id,
                    from_label,
                    to_label,
                    counts.exact,
                    counts.moved,
                    counts.ambiguous,
                    counts.stale
                );
                self.show_review_notice(text, level, cx);
                self.push_review_panel_data(cx);
                self.refresh_review_panel(cx);
            }
            Err(JobError::Cancelled) => {
                tracing::info!(target: "workbench", "annotation relocation cancelled");
            }
            Err(JobError::Message(message)) => {
                tracing::warn!(
                    target: "workbench",
                    "annotation relocation failed: session={} error={}",
                    session_id,
                    message
                );
                self.show_review_notice(
                    format!("重定位批注失败：{message}"),
                    NoticeLevel::Error,
                    cx,
                );
                self.push_review_panel_data(cx);
            }
        }
    }

    // ---- 通用后台任务辅助 --------------------------------------------------

    /// 在后台执行一次 Review 相关服务调用；结果回到 UI 线程时按会话纪元丢弃过期结果。
    fn run_review_job<T, F, G>(
        &mut self,
        task_label: &'static str,
        job: F,
        on_done: G,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        F: FnOnce(&ReviewService, SessionId) -> Result<T, JobError> + Send + 'static,
        G: FnOnce(&mut Self, SessionId, Result<T, JobError>, &mut Context<Self>) + 'static,
    {
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let Some((session_id, _)) = self.current_session() else {
            self.set_status("当前没有打开的会话", true, cx);
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        tracing::info!(
            target: "workbench",
            "review job started: task={} session={} epoch={}",
            task_label,
            session_id,
            epoch
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { job(&service, session_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.session_jobs.session_epoch != epoch
                    || !this.workspace_is_session(session_id)
                {
                    tracing::info!(
                        target: "workbench",
                        "review job result dropped (stale session): task={} session={}",
                        task_label,
                        session_id
                    );
                    return;
                }
                on_done(this, session_id, result, cx);
            });
        })
        .detach();
    }

    /// 统一处理 Review 后台任务错误（取消静默、其它错误显式提示并记录日志）。
    fn report_review_job_error(
        &mut self,
        task_label: &'static str,
        error: JobError,
        cx: &mut Context<Self>,
    ) {
        match error {
            JobError::Cancelled => {
                tracing::info!(target: "workbench", "review job cancelled: task={}", task_label);
                self.set_status(format!("已取消：{task_label}"), false, cx);
            }
            JobError::Message(message) => {
                tracing::warn!(
                    target: "workbench",
                    "review job failed: task={} error={}",
                    task_label,
                    message
                );
                self.show_review_notice(
                    format!("{task_label}失败：{message}"),
                    NoticeLevel::Error,
                    cx,
                );
                self.push_review_panel_data(cx);
            }
        }
    }
}

/// 批注类型 / 位置摘要（日志与状态提示）。
fn describe_annotation_location(file: Option<&str>, line_range: Option<ReviewLineRange>) -> String {
    match (file, line_range) {
        (Some(file), Some(range)) if range.start_line == range.end_line => {
            format!("{file}:{}", range.start_line)
        }
        (Some(file), Some(range)) => {
            format!("{file}:{}-{}", range.start_line, range.end_line)
        }
        (Some(file), None) => file.to_string(),
        (None, _) => "全局".to_string(),
    }
}

/// 人工决策类型的中文标签。
fn decision_kind_label(decision: &DecisionKind) -> &'static str {
    match decision {
        DecisionKind::AgreeWithAi => "接受 AI 建议",
        DecisionKind::Override { .. } => "坚持原始批注（Override）",
        DecisionKind::RequestReassessment { .. } => "要求重新评估",
        DecisionKind::EditAnnotation => "修改批注",
        DecisionKind::Defer => "暂不处理",
    }
}

/// Diff 侧的中文标签（状态栏定位提示）。
fn diff_side_label(side: DiffSide) -> &'static str {
    match side {
        DiffSide::Left => "左",
        DiffSide::Right => "右",
    }
}
