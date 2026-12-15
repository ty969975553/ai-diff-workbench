//! 会话模式的界面渲染：会话 / 版本栏（Project | Session | Original | Version A | Version B…）、
//! 版本动作与说明、对比栏（预设与左右对比端选择器）、版本表单、会话选择器面板与左侧变更文件列表。
//!
//! 渲染只读取状态并发出意图；所有状态修改与后台任务都在 `session_actions` / `version_actions`。

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::component::h_flex;
use gpui_kit::component::input::Input;
use rw_service::{ReviewSession, SessionStatus};

use crate::render::{
    UiPalette, badge_color, list_row, note_text, section_header, toolbar_button_window, top_badge,
    v_sep,
};
use crate::session_model::{
    SideSlot, available_sides, changed_badge, comparison_presets, side_label,
};
use crate::workbench::{SessionState, VersionForm, Workbench, Workspace};

impl Workbench {
    // ---- 会话 / 版本栏 ----------------------------------------------------

    /// 会话模式顶栏：项目 / 会话 / 版本芯片 + 版本动作 + 说明副标题 + 对比栏（含按需展开的行）。
    pub(crate) fn render_session_top_bar(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(palette.title_bar)
            .border_b_1()
            .border_color(palette.border);
        column = column.child(self.render_session_bar_row1(state, palette, cx));
        column = column.child(self.render_session_bar_row2(state, palette, cx));
        column = column.child(self.render_session_workflow_bar(palette, cx));
        column = column.child(self.render_session_comparison_bar(state, palette, cx));
        if let Some(slot) = state.side_selector {
            column = column.child(self.render_side_chooser_row(state, slot, palette, cx));
        }
        if let Some(form) = state.form.clone() {
            column = column.child(self.render_version_form_row(&form, palette, cx));
        }
        column.into_any_element()
    }

    fn render_session_bar_row1(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let repo_root = state.repo_root.clone();
        let picker_label = format!("会话：{} ▾", truncate_title(state.session.title(), 16));
        let mut row = h_flex()
            .h(px(38.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(6.0))
            .items_center()
            .child(self.title_text(&state.project_name, palette))
            .child(top_badge("会话", palette))
            .child(v_sep(palette))
            .child(toolbar_button_window(
                "session-picker-toggle",
                picker_label,
                self.picker.open,
                true,
                palette,
                cx,
                |this, _window, cx| this.toggle_session_picker(cx),
            ))
            .child(v_sep(palette))
            .child(toolbar_button_window(
                "chip-original",
                "Original",
                state.version_model.selected().is_none(),
                true,
                palette,
                cx,
                |this, _window, cx| this.select_original_chip(cx),
            ));
        for (index, chip) in state.version_model.chips().iter().enumerate() {
            let selected = state.version_model.selected() == Some(chip.id);
            let label = if chip.applied {
                format!("版本 {} ✓", chip.label)
            } else {
                format!("版本 {}", chip.label)
            };
            let id = chip.id;
            row = row.child(toolbar_button_window(
                ("chip-version", index),
                label,
                selected,
                true,
                palette,
                cx,
                move |this, _window, cx| this.select_version_chip(id, cx),
            ));
        }
        row.child(div().flex_1())
            .child(toolbar_button_window(
                "session-back-repo",
                "返回仓库",
                false,
                true,
                palette,
                cx,
                move |this, _window, cx| this.open_repository(repo_root.clone(), cx),
            ))
            .child(toolbar_button_window(
                "top-refresh",
                "刷新 F5",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.refresh(cx),
            ))
            .child(toolbar_button_window(
                "top-open-compare",
                "比较文件",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.prompt_compare_files(cx),
            ))
            .child(toolbar_button_window(
                "session-review-toggle",
                "Review 面板",
                self.review_panel_visible,
                true,
                palette,
                cx,
                |this, _window, cx| this.toggle_review_panel(cx),
            ))
            .child(self.panel_toggle_button(palette, cx))
            .into_any_element()
    }

    fn render_session_bar_row2(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = session_status_label(state.session.status());
        let subtitle = format!("{} · 会话状态：{status}", state.version_model.subtitle());
        let model = &state.version_model;
        h_flex()
            .h(px(30.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(5.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(palette.muted_foreground)
                    .child(subtitle),
            )
            .child(toolbar_button_window(
                "version-new-original",
                "新建版本(Original)",
                matches!(
                    state.form,
                    Some(VersionForm::NewVersion {
                        parent: rw_service::VersionParent::Base,
                        ..
                    })
                ),
                true,
                palette,
                cx,
                |this, window, cx| this.open_new_version_from_original(window, cx),
            ))
            .child(toolbar_button_window(
                "version-new-selected",
                "新建版本(选中)",
                matches!(
                    state.form,
                    Some(VersionForm::NewVersion {
                        parent: rw_service::VersionParent::Version { .. },
                        ..
                    })
                ),
                model.can_create_from_selected(),
                palette,
                cx,
                |this, window, cx| this.open_new_version_from_selected(window, cx),
            ))
            .child(toolbar_button_window(
                "version-copy",
                "复制",
                false,
                model.can_copy(),
                palette,
                cx,
                |this, _window, cx| this.copy_selected_version(cx),
            ))
            .child(toolbar_button_window(
                "version-delete",
                "删除",
                matches!(state.form, Some(VersionForm::DeleteConfirm { .. })),
                model.can_delete(),
                palette,
                cx,
                |this, _window, cx| this.open_version_delete_confirm(cx),
            ))
            .child(toolbar_button_window(
                "version-edit-description",
                "编辑说明",
                matches!(state.form, Some(VersionForm::EditDescription { .. })),
                model.can_edit_description(),
                palette,
                cx,
                |this, window, cx| this.open_version_description_edit(window, cx),
            ))
            .child(toolbar_button_window(
                "version-open-dir",
                "打开目录",
                false,
                model.can_open_directory(),
                palette,
                cx,
                |this, _window, cx| this.open_selected_version_directory(cx),
            ))
            .child(toolbar_button_window(
                "version-ingest",
                "回收目录修改",
                false,
                model.can_ingest_round(),
                palette,
                cx,
                |this, _window, cx| this.ingest_selected_version(cx),
            ))
            .into_any_element()
    }

    /// Agent 协作与 Apply 流程操作条（导出 / 导入 / 应用到工作区 / Apply 历史）。
    fn render_session_workflow_bar(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .h(px(30.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(5.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child("Agent 协作"),
            )
            .child(toolbar_button_window(
                "workflow-export-package",
                "导出 Review 包",
                self.export_dialog.is_some(),
                true,
                palette,
                cx,
                |this, _window, cx| this.open_export_dialog(cx),
            ))
            .child(toolbar_button_window(
                "workflow-import-result",
                "导入 Agent 结果",
                self.import_result.is_some(),
                true,
                palette,
                cx,
                |this, _window, cx| this.start_import_result(cx),
            ))
            .child(v_sep(palette))
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child("Apply"),
            )
            .child(toolbar_button_window(
                "workflow-apply",
                "应用到工作区",
                matches!(
                    self.apply_overlay,
                    Some(crate::apply_model::ApplyOverlay::Dialog(_))
                ),
                true,
                palette,
                cx,
                |this, _window, cx| this.open_apply_dialog(cx),
            ))
            .child(toolbar_button_window(
                "workflow-apply-history",
                "Apply 历史",
                matches!(
                    self.apply_overlay,
                    Some(crate::apply_model::ApplyOverlay::History(_))
                ),
                true,
                palette,
                cx,
                |this, _window, cx| this.open_apply_history(cx),
            ))
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child("Ctrl+Shift+P 命令面板 · 审批在右侧 Review 面板人工完成"),
            )
            .into_any_element()
    }

    fn render_session_comparison_bar(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let infos = state.version_model.infos();
        let mut row = h_flex()
            .h(px(32.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(5.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border)
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child("对比"),
            );
        for (index, preset) in comparison_presets(infos).into_iter().enumerate() {
            let active = state.comparison.matches(preset.left, preset.right);
            let label = preset.label.clone();
            row = row.child(toolbar_button_window(
                ("comparison-preset", index),
                label,
                active,
                true,
                palette,
                cx,
                move |this, _window, cx| this.on_preset_clicked(preset.clone(), cx),
            ));
        }
        row = row
            .child(v_sep(palette))
            .child(toolbar_button_window(
                "side-selector-left",
                format!("左: {}", side_label(state.comparison.left(), infos)),
                state.side_selector == Some(SideSlot::Left),
                true,
                palette,
                cx,
                |this, _window, cx| this.toggle_side_selector(SideSlot::Left, cx),
            ))
            .child(toolbar_button_window(
                "side-selector-right",
                format!("右: {}", side_label(state.comparison.right(), infos)),
                state.side_selector == Some(SideSlot::Right),
                true,
                palette,
                cx,
                |this, _window, cx| this.toggle_side_selector(SideSlot::Right, cx),
            ))
            .child(toolbar_button_window(
                "comparison-swap",
                "⇄ 交换",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.swap_comparison(cx),
            ));
        row.into_any_element()
    }

    fn render_side_chooser_row(
        &self,
        state: &SessionState,
        slot: SideSlot,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let infos = state.version_model.infos();
        let current = match slot {
            SideSlot::Left => state.comparison.left(),
            SideSlot::Right => state.comparison.right(),
        };
        let mut row = h_flex()
            .h(px(32.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(5.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child(format!("选择{}侧对比端：", slot.label())),
            );
        for (index, side) in available_sides(infos).into_iter().enumerate() {
            let label = side_label(side, infos);
            row = row.child(toolbar_button_window(
                ("side-choice", index),
                label,
                current == side,
                true,
                palette,
                cx,
                move |this, _window, cx| this.set_comparison_side(slot, side, cx),
            ));
        }
        row.child(toolbar_button_window(
            "side-choice-cancel",
            "取消",
            false,
            true,
            palette,
            cx,
            move |this, _window, cx| this.toggle_side_selector(slot, cx),
        ))
        .into_any_element()
    }

    fn render_version_form_row(
        &self,
        form: &VersionForm,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = h_flex()
            .h(px(38.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(8.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border);
        match form {
            VersionForm::NewVersion { parent_label, .. } => row
                .child(form_label(
                    format!("新建版本（基于 {parent_label}）："),
                    palette.foreground,
                ))
                .child(self.version_form_input())
                .child(form_submit_button("创建", palette, cx))
                .child(form_cancel_button(palette, cx))
                .into_any_element(),
            VersionForm::EditDescription { label, .. } => row
                .child(form_label(
                    format!("编辑版本 {label} 说明："),
                    palette.foreground,
                ))
                .child(self.version_form_input())
                .child(form_submit_button("保存", palette, cx))
                .child(form_cancel_button(palette, cx))
                .into_any_element(),
            VersionForm::DeleteConfirm { label, .. } => row
                .child(form_label(
                    format!("确认删除版本 {label}？仅未应用版本可删除，删除后不可恢复。"),
                    palette.yellow,
                ))
                .child(form_submit_button("确认删除", palette, cx))
                .child(form_cancel_button(palette, cx))
                .into_any_element(),
        }
    }

    fn version_form_input(&self) -> AnyElement {
        div()
            .w(px(360.0))
            .flex_none()
            .child(Input::new(&self.version_input).w_full().h(px(26.0)))
            .into_any_element()
    }

    // ---- 左侧面板：对比变更文件 -------------------------------------------

    pub(crate) fn render_session_left_panel(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let comparison_label = state.comparison.label(state.version_model.infos());
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(section_header(
            format!("变更文件（{}）", state.changed.len()),
            palette,
        ));
        children.push(note_text(format!("对比：{comparison_label}"), palette));
        let checked_count = state.selected_apply_files.len();
        if checked_count > 0 {
            children.push(
                h_flex()
                    .w_full()
                    .px(px(10.0))
                    .py(px(2.0))
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(palette.blue)
                            .child(format!(
                                "Apply 已勾选 {checked_count} / {} 个文件",
                                state.changed.len()
                            )),
                    )
                    .child(toolbar_button_window(
                        "apply-clear-checked",
                        "清空",
                        false,
                        true,
                        palette,
                        cx,
                        |this, _window, cx| this.clear_apply_files(cx),
                    ))
                    .into_any_element(),
            );
        } else {
            children.push(note_text("勾选文件可用于 Apply「选中文件」范围", palette));
        }
        if state.changed_loading {
            children.push(note_text("正在读取变更文件…", palette));
        }
        if state.changed.is_empty() && !state.changed_loading {
            children.push(note_text("该对比下没有文件变更", palette));
        } else {
            for (index, item) in state.changed.iter().enumerate() {
                children.push(render_session_change_row(
                    index,
                    item,
                    state.selected_file.as_deref() == Some(item.path.as_str()),
                    state.selected_apply_files.contains(&item.path),
                    palette,
                    cx,
                ));
            }
        }
        div()
            .id("session-changes-scroll")
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .py(px(2.0))
            .children(children)
            .into_any_element()
    }

    // ---- 会话选择器面板（仓库模式 / 会话模式共用） -----------------------

    /// 展开的会话选择器面板；未展开或当前模式不适用时返回 `None`。
    pub(crate) fn render_session_picker_panel(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.picker.open
            || !matches!(self.workspace, Workspace::Repo(_) | Workspace::Session(_))
        {
            return None;
        }
        let current_session_id = match &self.workspace {
            Workspace::Session(state) => Some(state.session.id()),
            _ => None,
        };
        let mut column = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(palette.sidebar)
            .border_b_1()
            .border_color(palette.border);
        column = column.child(self.render_picker_header(current_session_id, palette, cx));
        if self.picker.new_form_open {
            column = column.child(self.render_picker_new_session_row(palette, cx));
        }
        if let Some(progress) = &self.session_jobs.progress {
            column = column.child(note_text(format!("进度：{progress}"), palette));
        }
        column = column.child(self.render_picker_list(current_session_id, palette, cx));
        Some(column.into_any_element())
    }

    fn render_picker_header(
        &self,
        current_session_id: Option<rw_service::SessionId>,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current_closed = matches!(
            &self.workspace,
            Workspace::Session(state) if state.session.status() == SessionStatus::Closed
        );
        h_flex()
            .h(px(32.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(6.0))
            .items_center()
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.foreground)
                    .child(format!("会话（{}）", self.picker.sessions.len())),
            )
            .child(toolbar_button_window(
                "picker-new-session",
                "新建会话",
                self.picker.new_form_open,
                true,
                palette,
                cx,
                |this, window, cx| this.open_new_session_form(window, cx),
            ))
            .child(picker_hint(
                if self.picker.loading {
                    "正在读取会话…"
                } else {
                    ""
                },
                palette,
            ))
            .child(div().flex_1())
            .child(toolbar_button_window(
                "picker-close-session",
                "关闭会话",
                false,
                current_session_id.is_some() && !current_closed,
                palette,
                cx,
                |this, _window, cx| this.close_current_session(cx),
            ))
            .child(toolbar_button_window(
                "picker-refresh",
                "刷新",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.request_repo_sessions(cx),
            ))
            .child(toolbar_button_window(
                "picker-collapse",
                "收起",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_session_picker(cx),
            ))
            .into_any_element()
    }

    fn render_picker_new_session_row(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .h(px(36.0))
            .w_full()
            .flex_none()
            .px(px(12.0))
            .gap(px(6.0))
            .items_center()
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(palette.muted_foreground)
                    .child("会话标题："),
            )
            .child(
                div()
                    .w(px(320.0))
                    .flex_none()
                    .child(Input::new(&self.session_title_input).w_full().h(px(26.0))),
            )
            .child(toolbar_button_window(
                "picker-create-session",
                "创建",
                true,
                true,
                palette,
                cx,
                |this, _window, cx| this.submit_new_session(cx),
            ))
            .child(toolbar_button_window(
                "picker-cancel-new-session",
                "取消",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.cancel_new_session_form(cx),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child("在后台捕获 HEAD / 暂存区 / 工作区作为 Original 基准快照"),
            )
            .into_any_element()
    }

    fn render_picker_list(
        &self,
        current_session_id: Option<rw_service::SessionId>,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.picker.sessions.is_empty() {
            return note_text(
                "该仓库还没有会话：点击「新建会话」输入标题即可创建。",
                palette,
            );
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, session) in self.picker.sessions.iter().enumerate() {
            rows.push(self.render_picker_session_row(
                session,
                index,
                current_session_id,
                palette,
                cx,
            ));
        }
        div()
            .id("session-picker-list")
            .w_full()
            .max_h(px(200.0))
            .overflow_y_scroll()
            .py(px(2.0))
            .children(rows)
            .into_any_element()
    }

    fn render_picker_session_row(
        &self,
        session: &ReviewSession,
        index: usize,
        current_session_id: Option<rw_service::SessionId>,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = session.status() == SessionStatus::Active;
        let selected = current_session_id == Some(session.id());
        let badge = if active { "活" } else { "闭" };
        let badge_color_value = if active {
            palette.green
        } else {
            palette.muted_foreground
        };
        let created = session.created_at().to_rfc3339();
        let date: String = created.chars().take(10).collect();
        let subtitle = format!("{} · {}", session_status_label(session.status()), date);
        let id = session.id();
        list_row(
            ("picker-session-row", index),
            badge,
            badge_color_value,
            session.title().to_string(),
            Some(subtitle),
            selected,
            palette,
            cx,
            move |this, cx| this.open_session_by_id(id, None, cx),
        )
    }
}

/// 会话左侧变更文件行：Apply 勾选框 + 状态徽标 + 路径 + 变更类型（点击行打开 Diff）。
fn render_session_change_row(
    index: usize,
    item: &rw_service::ChangedPath,
    selected: bool,
    checked: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let badge = changed_badge(item.kind);
    let row_bg = if selected {
        palette.blue.opacity(0.22)
    } else {
        palette.sidebar
    };
    let hover_bg = palette.list_hover;
    let path_for_row = item.path.clone();
    let kind = item.kind;
    let on_row_click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
        cx.stop_propagation();
        this.on_session_file_clicked(path_for_row.clone(), kind, cx);
    });
    let path_for_check = item.path.clone();
    let on_check_click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
        cx.stop_propagation();
        this.toggle_apply_file(path_for_check.clone(), cx);
    });
    let check_bg = if checked {
        palette.blue.opacity(0.85)
    } else {
        palette.background
    };
    let check_border = if checked {
        palette.blue
    } else {
        palette.border
    };
    let mut check = div()
        .id(("session-apply-check", index))
        .flex_none()
        .w(px(15.0))
        .h(px(15.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(check_border)
        .bg(check_bg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.0))
        .text_color(palette.foreground)
        .cursor_pointer()
        .hover(move |style| style.border_color(palette.blue))
        .on_click(on_check_click);
    if checked {
        check = check.child("✓");
    }
    div()
        .id(("session-change-row", index))
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(8.0))
        .bg(row_bg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(on_row_click)
        .child(check)
        .child(
            div()
                .flex_none()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(3.0))
                .bg(badge_color(badge, palette).opacity(0.2))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .text_color(badge_color(badge, palette))
                .child(badge),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(if selected {
                    palette.foreground
                } else {
                    palette.foreground.opacity(0.9)
                })
                .child(item.path.clone()),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(70.0))
                .truncate()
                .text_size(px(10.0))
                .text_color(palette.muted_foreground)
                .child(changed_kind_label(item.kind)),
        )
        .into_any_element()
}

/// 表单左侧说明文本。
fn form_label(text: String, color: gpui::Hsla) -> AnyElement {
    div()
        .flex_none()
        .text_size(px(11.5))
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// 版本表单提交按钮。
fn form_submit_button(
    label: &'static str,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    toolbar_button_window(
        "version-form-submit",
        label,
        true,
        true,
        palette,
        cx,
        |this, _window, cx| this.submit_version_form(cx),
    )
}

/// 版本表单取消按钮。
fn form_cancel_button(palette: UiPalette, cx: &mut Context<Workbench>) -> AnyElement {
    toolbar_button_window(
        "version-form-cancel",
        "取消",
        false,
        true,
        palette,
        cx,
        |this, _window, cx| this.cancel_version_form(cx),
    )
}

/// 会话选择器标题行的提示文本（为空时占位）。
fn picker_hint(text: &str, palette: UiPalette) -> AnyElement {
    div()
        .flex_none()
        .text_size(px(10.5))
        .text_color(palette.muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

/// 会话状态的界面标签。
fn session_status_label(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Active => "进行中",
        SessionStatus::Closed => "已关闭",
    }
}

/// 变更类型的中文说明（左侧列表副文本）。
fn changed_kind_label(kind: rw_service::ChangedKind) -> &'static str {
    match kind {
        rw_service::ChangedKind::Added => "新增",
        rw_service::ChangedKind::Deleted => "删除",
        rw_service::ChangedKind::Modified => "修改",
    }
}

/// 截断过长标题（按字符数，追加省略号）。
fn truncate_title(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}
