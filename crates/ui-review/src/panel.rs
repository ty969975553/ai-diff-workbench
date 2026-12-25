//! Review 面板的 GPUI 视图（[`ReviewPanel`]）。
//!
//! 视图保持薄层：所有筛选、排序、状态机按钮启用与显示字符串都来自
//! GPUI 无关的 [`ReviewPanelModel`]；本模块只负责排版、输入框中文编辑与转发用户意图。
//! 面板不访问服务层、持久化、Git 或用户工作区，所有状态变化通过
//! [`ReviewPanelEvent`] 交给宿主。

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, EventEmitter, FontWeight,
    Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Theme, h_flex,
    input::{InputEvent, Textarea, TextareaState},
    v_flex,
};
use rw_annotation::LineRange;
use rw_core::{AnchorSide, AnnotationId};

use crate::data::{
    AnnotationKind, NewAnnotationContext, ReviewPanelData, ReviewPanelEvent,
    ReviewPanelLifecycleEvent,
};
use crate::format;
use crate::model::{
    AnnotationDetailView, AnnotationFilter, AnnotationRowView, ApprovalView, BadgeTone,
    ComposerView, EvidenceView, FilterTabView, ImplementationUpdateKind, OverrideFormView,
    ReviewPanelModel,
};

/// 从 GPUI Kit 主题派生的面板调色板。
#[derive(Clone, Copy)]
struct Palette {
    background: Hsla,
    card: Hsla,
    card_border: Hsla,
    border: Hsla,
    text: Hsla,
    muted: Hsla,
    accent: Hsla,
    on_accent: Hsla,
    success: Hsla,
    warning: Hsla,
    danger: Hsla,
    info: Hsla,
    hover: Hsla,
    code_bg: Hsla,
}

impl Palette {
    fn from_theme(theme: &Theme) -> Self {
        Self {
            background: theme.background,
            card: theme.secondary.opacity(0.42),
            card_border: theme.border.opacity(0.75),
            border: theme.border,
            text: theme.foreground,
            muted: theme.muted_foreground,
            accent: theme.blue,
            on_accent: theme.primary_foreground,
            success: theme.green,
            warning: theme.yellow,
            danger: theme.red,
            info: theme.blue,
            hover: theme.list_hover,
            code_bg: theme.secondary.opacity(0.55),
        }
    }

    fn tone(&self, tone: BadgeTone) -> Hsla {
        match tone {
            BadgeTone::Neutral => self.muted,
            BadgeTone::Info => self.info,
            BadgeTone::Success => self.success,
            BadgeTone::Warning => self.warning,
            BadgeTone::Danger => self.danger,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonLook {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Review Panel（GPUI Entity）：展示宿主提供的数据并发出用户意图事件。
pub struct ReviewPanel {
    model: ReviewPanelModel,
    override_instruction: gpui::Entity<TextareaState>,
    reassess_question: gpui::Entity<TextareaState>,
    reply_input: gpui::Entity<TextareaState>,
    edit_body: gpui::Entity<TextareaState>,
    composer_body: gpui::Entity<TextareaState>,
    implementation_reason: gpui::Entity<TextareaState>,
    scroll_handle: ScrollHandle,
    edit_mode: bool,
    editing_id: Option<AnnotationId>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewPanel {
    /// 创建空面板（无数据、无选中项）。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let override_instruction = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder("说明为什么仍需坚持原始批注（AI 不得改写该指令）…")
        });
        let reassess_question = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder("向 AI 提出的问题或补充上下文…")
        });
        let reply_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder("输入回复（支持中文输入）…")
        });
        let edit_body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(2)
                .placeholder("修改批注正文…")
        });
        let composer_body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder("写下你的批注（支持中文输入）…")
        });
        let implementation_reason = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(1)
                .placeholder("标记失败 / 人工跳过时填写原因…")
        });
        let inputs = [
            override_instruction.clone(),
            reassess_question.clone(),
            reply_input.clone(),
            edit_body.clone(),
            composer_body.clone(),
            implementation_reason.clone(),
        ];
        let mut subscriptions = Vec::with_capacity(inputs.len());
        for input in &inputs {
            subscriptions.push(
                cx.subscribe(input, |_this, _input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
            );
        }
        Self {
            model: ReviewPanelModel::new(),
            override_instruction,
            reassess_question,
            reply_input,
            edit_body,
            composer_body,
            implementation_reason,
            scroll_handle: ScrollHandle::new(),
            edit_mode: false,
            editing_id: None,
            _subscriptions: subscriptions,
        }
    }

    /// 只读访问视图模型。
    pub fn model(&self) -> &ReviewPanelModel {
        &self.model
    }

    /// 可变访问视图模型；调用方修改后需自行 `cx.notify()`。
    pub fn model_mut(&mut self) -> &mut ReviewPanelModel {
        &mut self.model
    }

    /// 注入完整面板数据（批注、关系、当前文件 / 版本、审批状态、新建上下文）。
    pub fn set_data(&mut self, data: ReviewPanelData, cx: &mut Context<Self>) {
        self.apply_data(data, None, cx);
    }

    /// 注入完整面板数据并显式选中指定批注（不发出 [`ReviewPanelEvent::SelectAnnotation`]）。
    ///
    /// 用于新建批注后立即把列表高亮与详情卡切换到新批注；即使该批注尚未出现在 `data`
    /// 中也会记为待选，后续 `set_data` 包含它时自动选中并同步详情卡。
    pub fn set_data_and_select(
        &mut self,
        data: ReviewPanelData,
        selected: AnnotationId,
        cx: &mut Context<Self>,
    ) {
        self.apply_data(data, Some(selected), cx);
    }

    fn apply_data(
        &mut self,
        data: ReviewPanelData,
        selected: Option<AnnotationId>,
        cx: &mut Context<Self>,
    ) {
        let old_selected = self.model.selected_id();
        let composer_opened = self.model.data().composer.is_none() && data.composer.is_some();
        self.model.set_data(data);
        if let Some(id) = selected {
            let _ = self.model.request_selection(id);
        }
        if self.model.selected_id() != old_selected || !self.edit_mode_allowed() {
            self.edit_mode = false;
            self.editing_id = None;
        }
        if composer_opened {
            self.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
    }

    /// 设置或清除新建批注上下文，并清空 / 聚焦新建输入框。
    pub fn set_composer(
        &mut self,
        context: Option<NewAnnotationContext>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opened = context.is_some();
        self.model.set_composer(context);
        self.composer_body.update(cx, |state, cx| {
            state.set_value("", window, cx);
            if self.model.data().composer.is_some() {
                state.focus(window, cx);
            }
        });
        if opened {
            self.scroll_handle.scroll_to_bottom();
        }
        cx.notify();
    }

    /// 预填新建批注正文（例如恢复草稿）。
    pub fn set_composer_text(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.composer_body
            .update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    }

    /// 程序化选中一条批注（不发出 [`ReviewPanelEvent::SelectAnnotation`]）。
    ///
    /// 可在该批注尚未出现在当前面板数据中时调用（例如新建批注成功后）：此时记为待选，
    /// 旧详情卡立即让位（不会残留上一条批注），后续 `set_data` 包含它时自动选中并同步详情。
    pub fn select_annotation(&mut self, id: AnnotationId, cx: &mut Context<Self>) {
        let old_selected = self.model.selected_id();
        let _ = self.model.request_selection(id);
        if self.model.selected_id() != old_selected {
            self.edit_mode = false;
            self.editing_id = None;
        }
        cx.notify();
    }

    fn edit_mode_allowed(&self) -> bool {
        let Some(editing_id) = self.editing_id else {
            return false;
        };
        if self.model.selected_id() != Some(editing_id) {
            return false;
        }
        self.model
            .detail()
            .is_some_and(|detail| detail.actions.edit_annotation)
    }

    fn emit_event(&mut self, event: Option<ReviewPanelEvent>, cx: &mut Context<Self>) {
        if let Some(event) = event {
            cx.emit(event);
        }
        cx.notify();
    }

    fn emit_lifecycle_event(
        &mut self,
        event: Option<ReviewPanelLifecycleEvent>,
        cx: &mut Context<Self>,
    ) {
        if let Some(event) = event {
            cx.emit(event);
        }
        cx.notify();
    }

    // ---- 事件处理 --------------------------------------------------------

    fn handle_select(&mut self, id: AnnotationId, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.model.select(id);
        if changed {
            self.edit_mode = false;
            self.editing_id = None;
            self.clear_transient_inputs(window, cx);
        }
        cx.emit(ReviewPanelEvent::SelectAnnotation { annotation: id });
        cx.notify();
    }

    fn clear_transient_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in [
            &self.reply_input,
            &self.override_instruction,
            &self.reassess_question,
            &self.edit_body,
            &self.implementation_reason,
        ] {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }

    fn handle_filter(
        &mut self,
        filter: AnnotationFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.set_filter(filter) {
            self.edit_mode = false;
            self.editing_id = None;
            self.clear_transient_inputs(window, cx);
            if let Some(id) = self.model.selected_id() {
                cx.emit(ReviewPanelEvent::SelectAnnotation { annotation: id });
            }
        }
        cx.notify();
    }

    fn handle_navigate(
        &mut self,
        file: String,
        side: AnchorSide,
        line_range: LineRange,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ReviewPanelEvent::NavigateTo {
            file,
            side,
            line_range,
        });
    }

    fn handle_relation_select(&mut self, other_id: AnnotationId, cx: &mut Context<Self>) {
        if self.model.select(other_id) {
            self.edit_mode = false;
            self.editing_id = None;
        }
        cx.emit(ReviewPanelEvent::SelectAnnotation {
            annotation: other_id,
        });
        cx.notify();
    }

    fn handle_toggle_audit(&mut self, cx: &mut Context<Self>) {
        self.model.toggle_audit();
        cx.notify();
    }

    fn handle_agree(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_agree_event();
        self.emit_event(event, cx);
    }

    fn handle_defer(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_defer_event();
        self.emit_event(event, cx);
    }

    fn handle_toggle_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.toggle_override_form() {
            self.override_instruction.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn handle_toggle_risk(&mut self, index: usize, cx: &mut Context<Self>) {
        self.model.toggle_risk_ack(index);
        cx.notify();
    }

    fn handle_confirm_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let instruction = self.override_instruction.read(cx).value().to_string();
        if let Some(event) = self.model.build_override_event(&instruction) {
            self.model.close_decision_forms();
            self.override_instruction
                .update(cx, |state, cx| state.set_value("", window, cx));
            cx.emit(event);
        }
        cx.notify();
    }

    fn handle_toggle_reassess(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.toggle_reassess_form() {
            self.reassess_question.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn handle_confirm_reassess(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.reassess_question.read(cx).value().to_string();
        if let Some(event) = self.model.build_reassess_event(&question) {
            self.model.close_decision_forms();
            self.reassess_question
                .update(cx, |state, cx| state.set_value("", window, cx));
            cx.emit(event);
        }
        cx.notify();
    }

    fn handle_start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.model.detail() else {
            return;
        };
        if !detail.actions.edit_annotation {
            return;
        }
        let body = detail.body;
        self.editing_id = Some(detail.id);
        self.edit_mode = true;
        self.edit_body.update(cx, |state, cx| {
            state.set_value(body, window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    fn handle_save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.edit_body.read(cx).value().to_string();
        if let Some(event) = self.model.build_edit_event(&body) {
            self.edit_mode = false;
            self.editing_id = None;
            self.edit_body
                .update(cx, |state, cx| state.set_value("", window, cx));
            cx.emit(event);
        }
        cx.notify();
    }

    fn handle_cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.edit_mode = false;
        self.editing_id = None;
        cx.notify();
    }

    fn handle_delete(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_delete_event();
        self.edit_mode = false;
        self.editing_id = None;
        self.emit_event(event, cx);
    }

    fn handle_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.reply_input.read(cx).value().to_string();
        if let Some(event) = self.model.build_reply_event(&body) {
            self.reply_input
                .update(cx, |state, cx| state.set_value("", window, cx));
            cx.emit(event);
        }
        cx.notify();
    }

    fn handle_request_assessment(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_request_assessment_event();
        self.emit_event(event, cx);
    }

    fn handle_resolve(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_resolve_event();
        self.emit_lifecycle_event(event, cx);
    }

    fn handle_reopen(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_reopen_event();
        self.emit_lifecycle_event(event, cx);
    }

    fn handle_implementation_update(
        &mut self,
        kind: ImplementationUpdateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reason = self.implementation_reason.read(cx).value().to_string();
        let event = self.model.build_implementation_update_event(kind, &reason);
        if event.is_some() && kind.requires_reason() {
            self.implementation_reason
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.emit_lifecycle_event(event, cx);
    }

    fn handle_export(&mut self, cx: &mut Context<Self>) {
        self.emit_event(Some(ReviewPanelEvent::ExportPackage), cx);
    }

    fn handle_import(&mut self, cx: &mut Context<Self>) {
        self.emit_event(Some(ReviewPanelEvent::ImportResult), cx);
    }

    fn handle_request_changes(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_approval_request_changes_event();
        self.emit_event(event, cx);
    }

    fn handle_approve(&mut self, cx: &mut Context<Self>) {
        let event = self.model.build_approval_approve_event();
        self.emit_event(event, cx);
    }

    fn handle_composer_kind(&mut self, kind: AnnotationKind, cx: &mut Context<Self>) {
        self.model.set_composer_kind(kind);
        cx.notify();
    }

    fn handle_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.composer_body.read(cx).value().to_string();
        if let Some(event) = self.model.build_create_event(&body) {
            self.composer_body
                .update(cx, |state, cx| state.set_value("", window, cx));
            cx.emit(event);
        }
        cx.notify();
    }

    // ---- 渲染 ------------------------------------------------------------

    fn header_subtitle(&self) -> String {
        let data = self.model.data();
        let file = data
            .current_file
            .clone()
            .unwrap_or_else(|| "未打开文件".to_string());
        let version = match data.current_version {
            Some(version_id) => format::version_display_label(&data.version_labels, version_id),
            None => "未指定版本".to_string(),
        };
        format!(
            "当前文件 {file} · {version} · {} 条批注",
            data.annotations.len()
        )
    }

    fn render_header(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let title = v_flex()
            .gap(px(1.0))
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text)
                    .child("Review 面板"),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(palette.muted)
                    .child(self.header_subtitle()),
            );
        let actions = h_flex()
            .gap(px(6.0))
            .flex_none()
            .child(action_button(
                "rw-review-export",
                "导出 Review 包",
                ButtonLook::Secondary,
                true,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_export(cx)),
            ))
            .child(action_button(
                "rw-review-import",
                "导入结果",
                ButtonLook::Secondary,
                true,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_import(cx)),
            ));
        h_flex()
            .flex_none()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .bg(palette.card)
            .border_b_1()
            .border_color(palette.border)
            .child(title)
            .child(actions)
            .into_any_element()
    }

    fn render_filters(
        &self,
        tabs: &[FilterTabView],
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = h_flex().w_full().flex_wrap().gap(px(5.0));
        for tab in tabs {
            let filter = tab.filter;
            let active = tab.active;
            let label = format!("{} {}", tab.label, tab.count);
            let text_color = if active { palette.text } else { palette.muted };
            let bg = if active {
                palette.accent.opacity(0.22)
            } else {
                palette.card
            };
            let border = if active {
                palette.accent.opacity(0.75)
            } else {
                palette.card_border
            };
            // 激活的筛选标签悬停时保持强调色底与可读前景色。
            let hover_bg = if active {
                palette.accent.opacity(0.32)
            } else {
                palette.hover
            };
            let chip = h_flex()
                .id(SharedString::from(format!(
                    "rw-review-filter-{}",
                    filter.label()
                )))
                .flex_none()
                .items_center()
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(border)
                .bg(bg)
                .text_size(px(11.0))
                .line_height(px(22.0))
                .text_color(text_color)
                .cursor_pointer()
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.handle_filter(filter, window, cx);
                }))
                .child(label);
            row = row.child(chip);
        }
        row.into_any_element()
    }

    fn render_list(
        &self,
        rows: &[AnnotationRowView],
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if rows.is_empty() {
            return card(palette)
                .child(body_text("此筛选条件下没有批注。", palette))
                .into_any_element();
        }
        let mut list = v_flex().w_full().gap(px(4.0));
        for row in rows {
            list = list.child(self.render_row(row, palette, cx));
        }
        list.into_any_element()
    }

    fn render_row(
        &self,
        row: &AnnotationRowView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        let selected = row.selected;
        let bg = if selected {
            palette.accent.opacity(0.16)
        } else {
            palette.card
        };
        let border = if selected {
            palette.accent.opacity(0.80)
        } else {
            palette.card_border
        };
        // 选中行悬停时保留强调色底，避免「悬停即丢失选中高亮」。
        let hover_bg = if selected {
            palette.accent.opacity(0.26)
        } else {
            palette.hover
        };
        let location_el = row_location_el(row, palette, cx);
        let line_one = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(location_el),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(palette.muted)
                    .child(row.created_at.clone()),
            );
        let line_two = div()
            .w_full()
            .truncate()
            .text_size(px(11.0))
            .line_height(px(15.0))
            .text_color(palette.muted)
            .child(row.body_preview.clone());
        let mut badges = h_flex().w_full().flex_wrap().gap(px(4.0));
        badges = badges
            .child(pill(
                row.assessment.display_text(),
                row.assessment.tone,
                palette,
            ))
            .child(pill(
                row.decision.display_text(),
                row.decision.tone,
                palette,
            ))
            .child(pill(
                row.implementation.display_text(),
                row.implementation.tone,
                palette,
            ));
        if let Some(stale) = &row.stale {
            badges = badges.child(pill(stale.text.clone(), stale.tone, palette));
        }
        v_flex()
            .id(SharedString::from(format!("rw-review-row-{}", row.id)))
            .w_full()
            .gap(px(3.0))
            .p(px(7.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(border)
            .bg(bg)
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.handle_select(id, window, cx);
            }))
            .child(line_one)
            .child(line_two)
            .child(badges)
            .into_any_element()
    }

    fn render_content(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.model.filter_tabs();
        let rows = self.model.list_rows();
        let mut col = v_flex().w_full().gap(px(5.0)).p(px(8.0));
        col = col.child(self.render_filters(&tabs, palette, cx));
        col = col.child(self.render_list(&rows, palette, cx));
        if let Some(detail) = self.model.detail() {
            col = col.child(self.render_annotation_card(&detail, palette, cx));
            col = col.child(self.render_assessment_card(&detail, palette, cx));
            col = col.child(self.render_decision_card(&detail, palette, cx));
            col = col.child(self.render_audit_card(&detail, palette, cx));
            col = col.child(self.render_replies_card(&detail, palette, cx));
            if detail.relations.is_empty() {
                col = col.child(self.render_implementation_card(&detail, palette, cx));
            } else {
                col = col.child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(self.render_implementation_card(&detail, palette, cx)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(self.render_relations_card(&detail, palette, cx)),
                        ),
                );
            }
        } else {
            col = col.child(card(palette).child(body_text("请选择一条批注查看详情。", palette)));
        }
        let approval = self.model.approval_view();
        col = col.child(self.render_approval_card(&approval, palette, cx));
        if let Some(composer) = self.model.composer_view() {
            col = col.child(self.render_composer_card(&composer, palette, cx));
        }
        col.into_any_element()
    }
}

impl EventEmitter<ReviewPanelEvent> for ReviewPanel {}

impl EventEmitter<ReviewPanelLifecycleEvent> for ReviewPanel {}

fn implementation_button_id(kind: ImplementationUpdateKind) -> &'static str {
    match kind {
        ImplementationUpdateKind::Planned => "rw-review-impl-plan",
        ImplementationUpdateKind::StartProgress => "rw-review-impl-start",
        ImplementationUpdateKind::MarkImplemented => "rw-review-impl-implemented",
        ImplementationUpdateKind::MarkVerified => "rw-review-impl-verified",
        ImplementationUpdateKind::MarkFailed => "rw-review-impl-failed",
        ImplementationUpdateKind::Skip => "rw-review-impl-skip",
    }
}

impl Render for ReviewPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::from_theme(cx.theme());
        let header = self.render_header(&palette, cx);
        let content = self.render_content(&palette, cx);
        v_flex()
            .size_full()
            .bg(palette.background)
            .text_color(palette.text)
            .border_l_1()
            .border_color(palette.border)
            .child(header)
            .child(
                div()
                    .id("rw-review-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .child(content),
            )
    }
}

// ---- 渲染辅助 ------------------------------------------------------------

fn card(palette: &Palette) -> gpui::Div {
    v_flex()
        .w_full()
        .gap(px(3.0))
        .p(px(6.0))
        .rounded(px(7.0))
        .bg(palette.card)
        .border_1()
        .border_color(palette.card_border)
}

fn selected_snippet_box(text: &str, palette: &Palette) -> Option<AnyElement> {
    if text.is_empty() {
        return None;
    }
    Some(
        div()
            .w_full()
            .truncate()
            .px(px(5.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .bg(palette.code_bg)
            .text_size(px(10.5))
            .line_height(px(15.0))
            .text_color(palette.muted)
            .child(format::preview_text(text, 110))
            .into_any_element(),
    )
}

fn stale_warning_row(reason: Option<&str>, palette: &Palette) -> AnyElement {
    let reason = reason
        .map(str::to_string)
        .unwrap_or_else(|| "锚点无法准确定位".to_string());
    h_flex()
        .w_full()
        .items_center()
        .gap(px(5.0))
        .child(pill("已失效", BadgeTone::Warning, palette))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(10.5))
                .text_color(palette.warning)
                .child(reason),
        )
        .into_any_element()
}

fn section_title(text: impl Into<SharedString>, palette: &Palette) -> AnyElement {
    div()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text)
        .child(text.into())
        .into_any_element()
}

fn body_text(text: impl Into<SharedString>, palette: &Palette) -> AnyElement {
    div()
        .text_size(px(11.5))
        .line_height(px(17.0))
        .text_color(palette.text)
        .child(text.into())
        .into_any_element()
}

fn small_text(text: impl Into<SharedString>, palette: &Palette) -> AnyElement {
    div()
        .text_size(px(10.5))
        .line_height(px(15.0))
        .text_color(palette.muted)
        .child(text.into())
        .into_any_element()
}

fn label_text(text: impl Into<SharedString>, palette: &Palette) -> AnyElement {
    div()
        .text_size(px(10.0))
        .line_height(px(14.0))
        .text_color(palette.muted)
        .child(text.into())
        .into_any_element()
}

fn pill(text: impl Into<SharedString>, tone: BadgeTone, palette: &Palette) -> AnyElement {
    let color = palette.tone(tone);
    h_flex()
        .flex_none()
        .items_center()
        .h(px(18.0))
        .px(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color.opacity(0.45))
        .bg(color.opacity(0.14))
        .text_size(px(10.0))
        .line_height(px(16.0))
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    look: ButtonLook,
    enabled: bool,
    palette: &Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (bg, fg, border, hover_bg) = button_colors(look, enabled, palette);
    let mut el = h_flex()
        .id(id)
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(25.0))
        .px(px(8.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(px(11.0))
        .line_height(px(23.0))
        .text_color(fg)
        .child(label.into());
    if enabled {
        el = el
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                on_click(event, window, cx);
            });
    }
    el.into_any_element()
}

fn button_colors(look: ButtonLook, enabled: bool, palette: &Palette) -> (Hsla, Hsla, Hsla, Hsla) {
    if !enabled {
        return (
            palette.muted.opacity(0.08),
            palette.muted.opacity(0.45),
            palette.border.opacity(0.45),
            palette.muted.opacity(0.08),
        );
    }
    match look {
        ButtonLook::Primary => (
            palette.accent,
            palette.on_accent,
            palette.accent,
            palette.accent.opacity(0.88),
        ),
        ButtonLook::Secondary => (palette.card, palette.text, palette.border, palette.hover),
        ButtonLook::Ghost => (
            palette.background.opacity(0.0),
            palette.muted,
            palette.border.opacity(0.0),
            palette.hover,
        ),
        ButtonLook::Danger => (
            palette.danger.opacity(0.14),
            palette.danger,
            palette.danger.opacity(0.45),
            palette.danger.opacity(0.26),
        ),
    }
}

fn link_text(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: &Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = palette.hover;
    h_flex()
        .id(id)
        .flex_none()
        .items_center()
        .rounded(px(3.0))
        .px(px(3.0))
        .text_size(px(11.0))
        .line_height(px(16.0))
        .text_color(palette.accent)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .child(label.into())
        .into_any_element()
}

/// 批注列表行的位置：锚点完整时渲染为可点击链接（跳转到 Diff 对应行范围），
/// 否则退回普通文本。
fn row_location_el(
    row: &AnnotationRowView,
    palette: &Palette,
    cx: &mut Context<ReviewPanel>,
) -> AnyElement {
    match (&row.target_file, row.anchor_side, row.anchor_range) {
        (Some(file), Some(side), Some(range)) => {
            let file = file.clone();
            link_text(
                SharedString::from(format!("rw-review-row-location-{}", row.id)),
                row.location.clone(),
                palette,
                cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.handle_navigate(file.clone(), side, range, cx);
                }),
            )
        }
        _ => div()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.text)
            .child(row.location.clone())
            .into_any_element(),
    }
}

impl ReviewPanel {
    fn render_annotation_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut title = h_flex().w_full().items_center().gap(px(6.0));
        title = title
            .child(section_title("人工批注", palette))
            .child(pill(
                detail.status.text.clone(),
                detail.status.tone,
                palette,
            ))
            .child(small_text(detail.kind_label, palette))
            .child(div().flex_1());
        let edit_enabled = detail.actions.edit_annotation && !self.edit_mode;
        title = title
            .child(action_button(
                "rw-review-edit",
                "编辑",
                ButtonLook::Secondary,
                edit_enabled,
                palette,
                cx.listener(|this, _: &ClickEvent, window, cx| this.handle_start_edit(window, cx)),
            ))
            .child(action_button(
                "rw-review-delete",
                "删除",
                ButtonLook::Danger,
                detail.actions.delete,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_delete(cx)),
            ));
        let mut content = v_flex().w_full().gap(px(4.0)).child(title);
        let meta = match &detail.edited_at {
            Some(edited) => format!(
                "{} · 创建 {} · 编辑 {}",
                detail.author, detail.created_at, edited
            ),
            None => format!("{} · 创建 {}", detail.author, detail.created_at),
        };
        let loc_row = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child({
                let location_el: AnyElement =
                    match (&detail.target_file, detail.anchor_side, detail.anchor_range) {
                        (Some(file), Some(side), Some(range)) => {
                            let file = file.clone();
                            link_text(
                                SharedString::from(format!("rw-review-location-{}", detail.id)),
                                detail.location.clone(),
                                palette,
                                cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                    this.handle_navigate(file.clone(), side, range, cx);
                                }),
                            )
                        }
                        _ => div()
                            .text_size(px(11.5))
                            .text_color(palette.accent)
                            .child(detail.location.clone())
                            .into_any_element(),
                    };
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(location_el)
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(palette.muted)
                    .child(meta),
            );
        content = content.child(loc_row);
        if let Some(selected) = &detail.selected_text
            && let Some(snippet) = selected_snippet_box(selected, palette)
        {
            content = content.child(snippet);
        }
        content = content.child(
            div()
                .w_full()
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(palette.text)
                .child(detail.body.clone()),
        );
        if detail.is_stale {
            content = content.child(stale_warning_row(detail.stale_reason.as_deref(), palette));
        }
        if self.edit_mode && self.editing_id == Some(detail.id) {
            content = content.child(self.render_edit_form(palette, cx));
        }
        card(palette).child(content).into_any_element()
    }

    fn render_edit_form(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let body = self.edit_body.read(cx).value().to_string();
        let can_save = self.model.build_edit_event(&body).is_some();
        let actions = h_flex()
            .w_full()
            .gap(px(6.0))
            .justify_end()
            .child(action_button(
                "rw-review-edit-save",
                "保存修改",
                ButtonLook::Primary,
                can_save,
                palette,
                cx.listener(|this, _: &ClickEvent, window, cx| this.handle_save_edit(window, cx)),
            ))
            .child(action_button(
                "rw-review-edit-cancel",
                "取消",
                ButtonLook::Ghost,
                true,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_cancel_edit(cx)),
            ));
        v_flex()
            .w_full()
            .gap(px(4.0))
            .pt(px(2.0))
            .child(
                Textarea::new(&self.edit_body)
                    .h(px(52.0))
                    .w_full()
                    .aria_label("修改批注正文"),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_assessment_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut title = h_flex().w_full().items_center().gap(px(6.0));
        title = title.child(section_title("AI 技术评估", palette));
        if let Some(assessment) = &detail.assessment {
            title = title
                .child(pill(
                    assessment.verdict.text.clone(),
                    assessment.verdict.tone,
                    palette,
                ))
                .child(small_text(assessment.index_label.clone(), palette));
        } else {
            title = title.child(pill("未评估", BadgeTone::Neutral, palette));
        }
        title = title.child(div().flex_1()).child(action_button(
            "rw-review-request-assessment",
            "请求 AI 评估",
            ButtonLook::Secondary,
            detail.actions.request_assessment,
            palette,
            cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_request_assessment(cx)),
        ));
        let mut content = v_flex().w_full().gap(px(4.0)).child(title);
        let Some(assessment) = &detail.assessment else {
            content = content.child(small_text(
                "尚未有 AI 技术评估；可先请求评估，再作人工决策。",
                palette,
            ));
            return card(palette).child(content).into_any_element();
        };
        let confidence = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.accent)
                    .child(format!("自评置信度 {}%", assessment.confidence_percent)),
            )
            .child(small_text(assessment.confidence_disclaimer, palette));
        content = content.child(confidence);
        content = content.child(labelled_line("修改意图", &assessment.intent, palette));
        content = content.child(labelled_line(
            "AI 意见",
            &assessment.reasoning_summary,
            palette,
        ));
        if !assessment.evidence.is_empty() {
            content = content
                .child(label_text("技术依据（点击定位）", palette))
                .child(self.render_evidence_list(&detail.id, &assessment.evidence, palette, cx));
        }
        if !assessment.risks.is_empty() {
            content = content.child(risk_block(&assessment.risks, palette));
        }
        if let Some(alternative) = &assessment.alternative {
            content = content.child(labelled_line("替代方案", alternative, palette));
        } else if assessment.verdict_code == "rejected" {
            content = content.child(small_text("替代方案：无（AI 未提出替代方案）", palette));
        }
        if !assessment.questions.is_empty() {
            content = content
                .child(label_text("澄清问题", palette))
                .child(numbered_list(&assessment.questions, palette));
        }
        if !assessment.validation_warnings.is_empty() {
            content = content
                .child(label_text("AI 评估校验提示（rw-ai-review）", palette))
                .child(validation_list(assessment, palette));
        }
        content = content.child(small_text(
            format!(
                "评估来源：{} · 评估时间：{}",
                assessment.assessor, assessment.assessed_at
            ),
            palette,
        ));
        card(palette).child(content).into_any_element()
    }

    fn render_evidence_list(
        &self,
        annotation_id: &AnnotationId,
        evidence: &[EvidenceView],
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = v_flex().w_full().gap(px(2.0));
        for (index, item) in evidence.iter().enumerate() {
            let file = item.file.clone();
            let side = item.side;
            let range = item.line_range;
            let link = link_text(
                SharedString::from(format!("rw-review-evidence-{annotation_id}-{index}")),
                item.label.clone(),
                palette,
                cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.handle_navigate(file.clone(), side, range, cx);
                }),
            );
            let row = h_flex()
                .w_full()
                .items_center()
                .gap(px(5.0))
                .child(pill(item.kind_label, item.tone, palette))
                .child(link)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(10.5))
                        .text_color(palette.muted)
                        .child(item.description.clone()),
                );
            list = list.child(row);
        }
        list.into_any_element()
    }

    fn render_decision_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut title = h_flex().w_full().items_center().gap(px(6.0));
        title = title.child(section_title("人工决策", palette));
        if let Some(decision) = &detail.decision {
            title = title.child(pill(
                decision.badge.text.clone(),
                decision.badge.tone,
                palette,
            ));
        } else {
            title = title.child(pill("待决策", BadgeTone::Neutral, palette));
        }
        let mut content = v_flex().w_full().gap(px(4.0)).child(title);
        if let Some(decision) = &detail.decision {
            let mut info = v_flex().w_full().gap(px(2.0)).child(body_text(
                format!("当前决策：{}", decision.summary),
                palette,
            ));
            if !decision.risks_acknowledged.is_empty() {
                info = info.child(small_text(
                    format!("已确认风险：{}", decision.risks_acknowledged.join("；")),
                    palette,
                ));
            }
            if let Some(note) = &decision.note {
                info = info.child(small_text(format!("补充说明：{note}"), palette));
            }
            let mut meta = format!("决策人：{} · {}", decision.decided_by, decision.decided_at);
            if let Some(basis) = &decision.based_on_assessment {
                meta = format!("{basis} · {meta}");
            }
            info = info.child(small_text(meta, palette));
            content = content.child(info);
        }
        content = content.child(self.render_decision_buttons(detail, palette, cx));
        content = content.child(small_text(detail.decision_hint.clone(), palette));
        if detail.override_open
            && let Some(form) = &detail.override_form
        {
            content = content.child(self.render_override_form(form, palette, cx));
        }
        if detail.reassess_open {
            content = content.child(self.render_reassess_form(palette, cx));
        }
        card(palette).child(content).into_any_element()
    }

    fn render_decision_buttons(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions = detail.actions;
        let override_look = if detail.override_open {
            ButtonLook::Primary
        } else {
            ButtonLook::Secondary
        };
        let reassess_look = if detail.reassess_open {
            ButtonLook::Primary
        } else {
            ButtonLook::Secondary
        };
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(5.0))
            .child(action_button(
                "rw-review-agree",
                "接受 AI 建议",
                ButtonLook::Primary,
                actions.agree_with_ai,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_agree(cx)),
            ))
            .child(action_button(
                "rw-review-override",
                "坚持原始批注",
                override_look,
                actions.override_original,
                palette,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.handle_toggle_override(window, cx)
                }),
            ))
            .child(action_button(
                "rw-review-reassess",
                "要求进一步解释",
                reassess_look,
                actions.request_reassessment,
                palette,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.handle_toggle_reassess(window, cx)
                }),
            ))
            .child(action_button(
                "rw-review-edit-decision",
                "修改批注",
                ButtonLook::Ghost,
                actions.edit_annotation,
                palette,
                cx.listener(|this, _: &ClickEvent, window, cx| this.handle_start_edit(window, cx)),
            ))
            .child(action_button(
                "rw-review-defer",
                "暂不处理",
                ButtonLook::Ghost,
                actions.defer,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_defer(cx)),
            ))
            .child(action_button(
                "rw-review-resolve",
                "人工解决",
                ButtonLook::Primary,
                actions.resolve,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_resolve(cx)),
            ))
            .child(action_button(
                "rw-review-reopen",
                "重新打开",
                ButtonLook::Secondary,
                actions.reopen,
                palette,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_reopen(cx)),
            ))
            .into_any_element()
    }

    fn render_override_form(
        &self,
        form: &OverrideFormView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let instruction = self.override_instruction.read(cx).value().to_string();
        let can_confirm = self.model.build_override_event(&instruction).is_some();
        let mut box_el = v_flex()
            .w_full()
            .gap(px(4.0))
            .p(px(7.0))
            .rounded(px(5.0))
            .bg(palette.warning.opacity(0.08))
            .border_1()
            .border_color(palette.warning.opacity(0.45))
            .child(label_text(
                "Override 指令（人工最终确认，AI 不得改写）",
                palette,
            ))
            .child(
                Textarea::new(&self.override_instruction)
                    .h(px(46.0))
                    .w_full()
                    .aria_label("Override 指令"),
            )
            .child(label_text(
                if form.risks.is_empty() {
                    "AI 未列出风险；本次 Override 仍会被记录。".to_string()
                } else {
                    format!(
                        "风险确认（已确认 {}/{}）：必须逐项确认后方可 Override",
                        form.acknowledged_count,
                        form.risks.len()
                    )
                },
                palette,
            ));
        for (index, risk) in form.risks.iter().enumerate() {
            box_el = box_el.child(self.render_risk_row(
                index,
                &risk.text,
                risk.acknowledged,
                palette,
                cx,
            ));
        }
        box_el
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(5.0))
                    .child(action_button(
                        "rw-review-override-cancel",
                        "取消",
                        ButtonLook::Ghost,
                        true,
                        palette,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.handle_toggle_override(window, cx);
                        }),
                    ))
                    .child(action_button(
                        "rw-review-override-confirm",
                        "确认坚持原始批注",
                        ButtonLook::Primary,
                        can_confirm,
                        palette,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.handle_confirm_override(window, cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_risk_row(
        &self,
        index: usize,
        text: &str,
        acknowledged: bool,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = palette.hover;
        let check_color = if acknowledged {
            palette.warning
        } else {
            palette.muted
        };
        let mark = if acknowledged { "✓" } else { "" };
        h_flex()
            .id(SharedString::from(format!("rw-review-risk-{index}")))
            .w_full()
            .items_center()
            .gap(px(5.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.handle_toggle_risk(index, cx);
            }))
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(14.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(check_color)
                    .text_size(px(10.0))
                    .text_color(check_color)
                    .child(mark),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(palette.text)
                    .child(text.to_string()),
            )
            .into_any_element()
    }

    fn render_reassess_form(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let question = self.reassess_question.read(cx).value().to_string();
        let can_send = self.model.build_reassess_event(&question).is_some();
        v_flex()
            .w_full()
            .gap(px(4.0))
            .p(px(7.0))
            .rounded(px(5.0))
            .bg(palette.info.opacity(0.08))
            .border_1()
            .border_color(palette.info.opacity(0.45))
            .child(label_text("向 AI 提出的问题 / 需要补充的上下文", palette))
            .child(
                Textarea::new(&self.reassess_question)
                    .h(px(46.0))
                    .w_full()
                    .aria_label("要求进一步解释的问题"),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(5.0))
                    .child(action_button(
                        "rw-review-reassess-cancel",
                        "取消",
                        ButtonLook::Ghost,
                        true,
                        palette,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.handle_toggle_reassess(window, cx);
                        }),
                    ))
                    .child(action_button(
                        "rw-review-reassess-send",
                        "发送问题",
                        ButtonLook::Primary,
                        can_send,
                        palette,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.handle_confirm_reassess(window, cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_audit_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toggle_hint = if detail.audit_expanded {
            "收起"
        } else {
            "展开"
        };
        let header = h_flex()
            .id(SharedString::from(format!("rw-review-audit-{}", detail.id)))
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_toggle_audit(cx)))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(section_title("决策历史与审计记录", palette))
                    .child(pill(
                        detail.audit.len().to_string(),
                        BadgeTone::Neutral,
                        palette,
                    )),
            )
            .child(small_text(toggle_hint, palette));
        let mut content = v_flex().w_full().gap(px(4.0)).child(header);
        if detail.audit_expanded {
            content = content
                .child(label_text("决策历史", palette))
                .child(render_audit_entries(
                    &detail.decision_history,
                    "暂无历史决策记录。",
                    palette,
                ))
                .child(label_text("审计记录（按时间顺序）", palette))
                .child(render_audit_entries(
                    &detail.audit,
                    "暂无审计记录。",
                    palette,
                ));
        }
        card(palette).child(content).into_any_element()
    }

    fn render_replies_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = h_flex()
            .w_full()
            .items_center()
            .gap(px(5.0))
            .child(section_title(
                format!("回复（{}）", detail.replies.len()),
                palette,
            ));
        let mut content = v_flex().w_full().gap(px(4.0)).child(title);
        for reply in &detail.replies {
            let author_color = if reply.is_agent {
                palette.accent
            } else {
                palette.text
            };
            content = content.child(
                v_flex()
                    .w_full()
                    .gap(px(1.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(author_color)
                                    .child(reply.author.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(palette.muted)
                                    .child(reply.time.clone()),
                            ),
                    )
                    .child(body_text(reply.body.clone(), palette)),
            );
        }
        let reply_text = self.reply_input.read(cx).value().to_string();
        let can_send = self.model.build_reply_event(&reply_text).is_some();
        let input_row = h_flex()
            .w_full()
            .items_end()
            .gap(px(6.0))
            .child(
                div().flex_1().min_w(px(0.0)).child(
                    Textarea::new(&self.reply_input)
                        .h(px(36.0))
                        .w_full()
                        .aria_label("回复内容"),
                ),
            )
            .child(action_button(
                "rw-review-reply-send",
                "发送回复",
                ButtonLook::Secondary,
                can_send,
                palette,
                cx.listener(|this, _: &ClickEvent, window, cx| this.handle_reply(window, cx)),
            ));
        content = content.child(input_row);
        card(palette).child(content).into_any_element()
    }

    fn render_implementation_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let implementation = &detail.implementation;
        let title = h_flex()
            .w_full()
            .items_center()
            .gap(px(5.0))
            .child(section_title("实现状态", palette))
            .child(pill(
                implementation.badge.text.clone(),
                implementation.badge.tone,
                palette,
            ));
        let mut content = v_flex()
            .w_full()
            .gap(px(3.0))
            .child(title)
            .child(body_text(implementation.detail.clone(), palette));
        for record in &implementation.modifications {
            let label = record.version_label.clone().map_or_else(
                || record.time.clone(),
                |label| format!("{label} · {}", record.time),
            );
            content = content.child(small_text(
                format!(
                    "修改记录：{} · {} · {}",
                    record.actor, label, record.summary
                ),
                palette,
            ));
        }
        content = content.child(self.render_implementation_actions(detail, palette, cx));
        card(palette).child(content).into_any_element()
    }

    fn render_implementation_actions(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions = detail.implementation_actions;
        let reason = self.implementation_reason.read(cx).value().to_string();
        let mut content = v_flex()
            .w_full()
            .gap(px(4.0))
            .child(small_text(detail.implementation_hint.clone(), palette));
        let mut buttons = h_flex().w_full().flex_wrap().gap(px(5.0));
        for kind in [
            ImplementationUpdateKind::Planned,
            ImplementationUpdateKind::StartProgress,
            ImplementationUpdateKind::MarkImplemented,
            ImplementationUpdateKind::MarkVerified,
        ] {
            let enabled = actions.allows(kind)
                && self
                    .model
                    .build_implementation_update_event(kind, &reason)
                    .is_some();
            buttons = buttons.child(action_button(
                implementation_button_id(kind),
                kind.label(),
                ButtonLook::Secondary,
                enabled,
                palette,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.handle_implementation_update(kind, window, cx);
                }),
            ));
        }
        content = content.child(buttons);
        if actions.mark_failed || actions.skip {
            let failed_enabled = self
                .model
                .build_implementation_update_event(ImplementationUpdateKind::MarkFailed, &reason)
                .is_some();
            let skip_enabled = self
                .model
                .build_implementation_update_event(ImplementationUpdateKind::Skip, &reason)
                .is_some();
            content = content
                .child(label_text("失败 / 跳过原因（必填）", palette))
                .child(
                    Textarea::new(&self.implementation_reason)
                        .h(px(28.0))
                        .w_full()
                        .aria_label("失败或跳过原因"),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(5.0))
                        .child(action_button(
                            "rw-review-impl-failed",
                            ImplementationUpdateKind::MarkFailed.label(),
                            ButtonLook::Danger,
                            failed_enabled,
                            palette,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.handle_implementation_update(
                                    ImplementationUpdateKind::MarkFailed,
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(action_button(
                            "rw-review-impl-skip",
                            ImplementationUpdateKind::Skip.label(),
                            ButtonLook::Ghost,
                            skip_enabled,
                            palette,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.handle_implementation_update(
                                    ImplementationUpdateKind::Skip,
                                    window,
                                    cx,
                                );
                            }),
                        )),
                );
        }
        content.into_any_element()
    }

    fn render_relations_card(
        &self,
        detail: &AnnotationDetailView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut content = v_flex()
            .w_full()
            .gap(px(3.0))
            .child(section_title("关联批注", palette));
        for (index, relation) in detail.relations.iter().enumerate() {
            let other_id = relation.other_id;
            let hover_bg = palette.hover;
            let reason = match relation.conflicting_terms.is_empty() {
                true => relation.reason.clone(),
                false => format!(
                    "{}（{}）",
                    relation.reason,
                    relation.conflicting_terms.join("、")
                ),
            };
            let row = v_flex()
                .id(SharedString::from(format!(
                    "rw-review-relation-{}-{index}",
                    detail.id
                )))
                .w_full()
                .items_start()
                .gap(px(2.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.handle_relation_select(other_id, cx);
                }))
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(5.0))
                        .child(pill(relation.kind_label, relation.tone, palette))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.accent)
                                .child(relation.other_location.clone()),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(10.5))
                        .line_height(px(15.0))
                        .text_color(palette.muted)
                        .child(reason),
                );
            content = content.child(row);
        }
        card(palette).child(content).into_any_element()
    }

    fn render_approval_card(
        &self,
        view: &ApprovalView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = h_flex()
            .w_full()
            .items_center()
            .gap(px(5.0))
            .child(section_title("最终审批（人工）", palette))
            .child(pill(view.state.text.clone(), view.state.tone, palette));
        let mut content = v_flex().w_full().gap(px(4.0)).child(title);
        let mut status_line = format!(
            "当前版本：{}",
            view.current_version_label
                .clone()
                .unwrap_or_else(|| "未指定".to_string())
        );
        status_line.push_str(" · ");
        status_line.push_str(&view.hint);
        content = content.child(body_text(status_line, palette));
        if view.approved {
            let by = view
                .approved_by
                .clone()
                .unwrap_or_else(|| "未知".to_string());
            let at = view.approved_at.clone().unwrap_or_default();
            content = content.child(small_text(
                format!(
                    "已批准：{} · 批准人 {} · {}",
                    view.approved_version_label.clone().unwrap_or_default(),
                    by,
                    at
                ),
                palette,
            ));
        }
        content = content.child(
            div()
                .w_full()
                .text_size(px(10.5))
                .line_height(px(15.0))
                .text_color(palette.warning)
                .child(view.never_automatic_note),
        );
        let approve_label = match &view.approve_version_label {
            Some(label) if view.can_approve => format!("批准此版本（{label}）"),
            _ => "批准此版本".to_string(),
        };
        content = content.child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(px(5.0))
                .child(action_button(
                    "rw-review-request-changes",
                    "请求修改",
                    ButtonLook::Secondary,
                    view.can_request_changes,
                    palette,
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.handle_request_changes(cx)
                    }),
                ))
                .child(action_button(
                    "rw-review-approve",
                    approve_label,
                    ButtonLook::Primary,
                    view.can_approve,
                    palette,
                    cx.listener(|this, _: &ClickEvent, _window, cx| this.handle_approve(cx)),
                )),
        );
        card(palette).child(content).into_any_element()
    }

    fn render_composer_card(
        &self,
        view: &ComposerView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = h_flex()
            .w_full()
            .items_center()
            .gap(px(6.0))
            .child(section_title("新建批注", palette))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(palette.accent)
                    .child(view.context_label.clone()),
            );
        let mut content = v_flex().w_full().gap(px(4.0)).child(title);
        if let Some(preview) = &view.selected_text_preview {
            content = content.child(
                div()
                    .w_full()
                    .truncate()
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(palette.code_bg)
                    .text_size(px(10.5))
                    .text_color(palette.muted)
                    .child(preview.clone()),
            );
        }
        let body = self.composer_body.read(cx).value().to_string();
        let can_create = self.model.build_create_event(&body).is_some();
        let type_selector = self.render_composer_types(view, palette, cx);
        content = content.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(type_selector)
                .child(action_button(
                    "rw-review-create",
                    "创建批注",
                    ButtonLook::Primary,
                    can_create,
                    palette,
                    cx.listener(|this, _: &ClickEvent, window, cx| this.handle_create(window, cx)),
                )),
        );
        content = content.child(
            Textarea::new(&self.composer_body)
                .h(px(46.0))
                .w_full()
                .aria_label("新批注内容"),
        );
        card(palette).child(content).into_any_element()
    }

    fn render_composer_types(
        &self,
        view: &ComposerView,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = h_flex().items_center().flex_wrap().gap(px(4.0));
        row = row.child(label_text("类型", palette));
        for option in &view.options {
            let kind = option.kind;
            let enabled = option.enabled;
            let selected = option.selected;
            let bg = if !enabled {
                palette.muted.opacity(0.08)
            } else if selected {
                palette.accent.opacity(0.25)
            } else {
                palette.card
            };
            let border = if selected && enabled {
                palette.accent.opacity(0.8)
            } else {
                palette.border.opacity(if enabled { 0.7 } else { 0.35 })
            };
            let fg = if !enabled {
                palette.muted.opacity(0.4)
            } else if selected {
                palette.text
            } else {
                palette.muted
            };
            // 已选中的类型标签悬停时不丢失强调色底。
            let hover_bg = if selected {
                palette.accent.opacity(0.34)
            } else {
                palette.hover
            };
            let mut chip = h_flex()
                .id(SharedString::from(format!(
                    "rw-review-composer-kind-{}",
                    kind.kind_name()
                )))
                .flex_none()
                .items_center()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(border)
                .bg(bg)
                .text_size(px(10.5))
                .line_height(px(20.0))
                .text_color(fg)
                .child(option.label);
            if enabled {
                chip = chip
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.handle_composer_kind(kind, cx);
                    }));
            }
            row = row.child(chip);
        }
        row.into_any_element()
    }
}

fn labelled_line(label: &str, value: &str, palette: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(5.0))
        .child(
            div()
                .flex_none()
                .text_size(px(10.0))
                .line_height(px(17.0))
                .text_color(palette.muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(palette.text)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn risk_block(items: &[String], palette: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(5.0))
        .child(
            div()
                .flex_none()
                .text_size(px(10.0))
                .line_height(px(16.0))
                .text_color(palette.muted)
                .child("潜在风险"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(bullet_list(items, palette.warning, palette)),
        )
        .into_any_element()
}

fn bullet_list(items: &[String], bullet_color: Hsla, palette: &Palette) -> AnyElement {
    let mut list = v_flex().w_full().gap(px(1.0));
    for item in items {
        list = list.child(
            h_flex()
                .w_full()
                .gap(px(5.0))
                .items_start()
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .text_color(bullet_color)
                        .child("•"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(palette.text)
                        .child(item.clone()),
                ),
        );
    }
    list.into_any_element()
}

fn numbered_list(items: &[String], palette: &Palette) -> AnyElement {
    let mut list = v_flex().w_full().gap(px(1.0));
    for (index, item) in items.iter().enumerate() {
        list = list.child(
            h_flex()
                .w_full()
                .gap(px(4.0))
                .items_start()
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .text_color(palette.accent)
                        .child(format!("{}.", index + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(palette.text)
                        .child(item.clone()),
                ),
        );
    }
    list.into_any_element()
}

fn validation_list(assessment: &crate::model::AssessmentView, palette: &Palette) -> AnyElement {
    let mut list = v_flex().w_full().gap(px(1.0));
    for issue in &assessment.validation_warnings {
        list = list.child(
            div()
                .w_full()
                .text_size(px(10.5))
                .line_height(px(15.0))
                .text_color(palette.warning)
                .child(format!("! {}（{}）", issue.message, issue.code)),
        );
    }
    list.into_any_element()
}

fn render_audit_entries(
    entries: &[crate::model::AuditEntryView],
    empty_text: &str,
    palette: &Palette,
) -> AnyElement {
    if entries.is_empty() {
        return small_text(empty_text.to_string(), palette);
    }
    let mut list = v_flex().w_full().gap(px(1.0));
    for entry in entries {
        list = list.child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.0))
                        .text_color(palette.muted)
                        .child(entry.time.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .text_color(palette.accent)
                        .child(entry.actor.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text)
                        .child(entry.action_label.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.0))
                        .text_color(palette.muted)
                        .child(entry.details.clone()),
                ),
        );
    }
    list.into_any_element()
}
