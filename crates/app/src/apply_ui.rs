//! Apply 覆盖层渲染：预览 / 执行对话框（版本与范围选择、审批门禁、逐文件预检表、写入摘要、
//! 执行结果）与 Apply 历史 / 撤销视图。
//!
//! 本模块只读取状态并发出意图；所有服务调用与状态修改在 `apply_actions`。

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::component::{StyledExt as _, h_flex};

use crate::apply_model::{
    ApplyDialogState, ApplyHistoryState, ApplyOverlay, ApplyPreviewModel, ApplyScopeKind,
    HistoryNotice,
};
use crate::dialog_ui::{
    dialog_banner, dialog_button, dialog_footer, dialog_header, dialog_kv_row, dialog_panel,
    dialog_scroll_box, dialog_section_title, modal_overlay, text_line,
};
use crate::render::UiPalette;
use crate::workbench::Workbench;

impl Workbench {
    /// 渲染 Apply 覆盖层（预览 / 执行或历史；未打开时返回 `None`）。
    pub(crate) fn render_apply_overlay(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.apply_overlay.as_ref()? {
            ApplyOverlay::Dialog(dialog) => Some(self.render_apply_dialog(dialog, palette, cx)),
            ApplyOverlay::History(history) => Some(self.render_apply_history(history, palette, cx)),
        }
    }

    /// 预览 / 执行对话框。
    fn render_apply_dialog(
        &self,
        dialog: &ApplyDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = dialog_panel(940.0, 820.0, palette);
        let header = dialog_header(
            "应用到工作区",
            "逐文件预检 · 需人工批准该版本 · 事务写入与撤销 · 不执行 Commit / Push / Reset / Checkout",
            palette,
            cx,
            Workbench::close_apply_overlay,
        );
        let mut body = div()
            .id("apply-dialog-body")
            .w_full()
            .max_h(px(650.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(12.0));
        if let Some(error) = &dialog.error {
            body = body.child(dialog_banner(error, palette.red));
        }
        body = body
            .child(self.render_apply_selectors(dialog, palette, cx))
            .child(text_line(
                format!("当前范围说明：{}", dialog.scope.hint()),
                palette.muted_foreground,
                11.0,
            ));
        if let Some(result) = &dialog.result {
            body = body.child(render_apply_result(result, palette, cx));
        } else if dialog.loading {
            body = body.child(loading_line("正在生成 Apply 计划并预检工作区…", palette));
        } else if let Some(preview) = &dialog.preview {
            body = body.child(self.render_apply_preview(dialog, preview, palette, cx));
        } else {
            body = body.child(text_line(
                "尚未生成 Apply 预览：请选择范围后点击「重新生成预览」。".to_string(),
                palette.muted_foreground,
                11.5,
            ));
        }
        let footer = self.render_apply_dialog_footer(dialog, palette, cx);
        modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer)
                .into_any_element(),
        )
    }

    /// 版本与范围选择行。
    fn render_apply_selectors(
        &self,
        dialog: &ApplyDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let infos = self
            .session_state_ref()
            .map(|state| state.version_model.infos().to_vec())
            .unwrap_or_default();
        let selected_files = self
            .session_state_ref()
            .map(|state| state.selected_apply_files.len())
            .unwrap_or(0);
        let accepted_hunks = self.accepted_hunk_count_for(dialog.version_id, cx);
        let mut column = div().w_full().flex().flex_col().gap(px(8.0));
        column = column.child(dialog_section_title(
            "目标版本（从 Original 基准到该版本的变更）",
            palette,
        ));
        let mut version_row = h_flex().gap(px(6.0)).flex_wrap().items_center();
        for (index, info) in infos.iter().enumerate() {
            let selected = dialog.version_id == info.id;
            let id = info.id;
            version_row = version_row.child(dialog_button(
                ("apply-version", index),
                format!("版本 {}", info.label),
                selected,
                true,
                palette,
                cx,
                move |this, _window, cx| this.select_apply_version(id, cx),
            ));
        }
        if infos.is_empty() {
            version_row =
                version_row.child(text_line("会话还没有版本".to_string(), palette.red, 11.0));
        }
        column = column
            .child(version_row)
            .child(dialog_section_title("应用范围", palette));
        let mut scope_row = h_flex().gap(px(6.0)).flex_wrap().items_center();
        for (index, kind) in ApplyScopeKind::ALL.into_iter().enumerate() {
            let label = match kind {
                ApplyScopeKind::Entire => kind.label().to_string(),
                ApplyScopeKind::Files => format!("{}（已勾选 {selected_files}）", kind.label()),
                ApplyScopeKind::Hunks => {
                    format!("{}（已接受 {accepted_hunks}）", kind.label())
                }
            };
            scope_row = scope_row.child(dialog_button(
                ("apply-scope", index),
                label,
                dialog.scope == kind,
                true,
                palette,
                cx,
                move |this, _window, cx| this.select_apply_scope(kind, cx),
            ));
        }
        column.child(scope_row).into_any_element()
    }

    /// 预览内容：审批门禁、写入摘要、逐文件预检表。
    fn render_apply_preview(
        &self,
        dialog: &ApplyDialogState,
        preview: &ApplyPreviewModel,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = div().w_full().flex().flex_col().gap(px(8.0));
        column = column.child(self.render_approval_gate(dialog, preview, palette, cx));
        column = column.child(text_line(preview.summary_text(), palette.foreground, 11.5));
        if preview.blocking_count > 0 {
            column = column.child(dialog_banner(
                &format!(
                    "预检未通过：{} 个文件被阻塞（禁止静默覆盖 / 写入），请先解决冲突、只读或占用问题，再点击「重新生成预览」。",
                    preview.blocking_count
                ),
                palette.red,
            ));
        } else if !preview.has_changes() {
            column = column.child(dialog_banner(
                "该版本相对 Original 在当前范围下没有可应用的文件变更。",
                palette.yellow,
            ));
        }
        if dialog.executing {
            column = column.child(loading_line(
                "正在执行 Apply（事务写入 + 失败回滚），请稍候…",
                palette,
            ));
        }
        column = column.child(render_apply_table(preview, palette));
        column.into_any_element()
    }

    /// 审批门禁提示条（未批准时提供「打开审批面板」按钮）。
    fn render_approval_gate(
        &self,
        dialog: &ApplyDialogState,
        preview: &ApplyPreviewModel,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if preview.approval.ready {
            return dialog_banner(&preview.approval.header, palette.green);
        }
        let version_id = dialog.version_id;
        let mut text = preview.approval.header.clone();
        if let Some(explanation) = &preview.approval.explanation {
            text.push('：');
            text.push_str(explanation);
        }
        h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(dialog_banner(&text, palette.yellow)),
            )
            .child(dialog_button(
                "apply-open-approval",
                "打开审批面板",
                false,
                true,
                palette,
                cx,
                move |this, _window, cx| this.open_approval_panel_for_apply(version_id, cx),
            ))
            .into_any_element()
    }

    /// 对话框页脚（随结果 / 预览状态变化）。
    fn render_apply_dialog_footer(
        &self,
        dialog: &ApplyDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut footer = dialog_footer(palette);
        if dialog.result.is_some() {
            footer = footer
                .child(text_line(
                    "Apply 已完成：未执行 Commit / Push / Reset / Checkout；可在 Apply 历史中核对并撤销"
                        .to_string(),
                    palette.muted_foreground,
                    10.5,
                ))
                .child(div().flex_1())
                .child(dialog_button(
                    "apply-view-history",
                    "查看 Apply 历史",
                    false,
                    true,
                    palette,
                    cx,
                    |this, _window, cx| this.open_apply_history(cx),
                ))
                .child(dialog_button(
                    "apply-close-done",
                    "关闭",
                    true,
                    true,
                    palette,
                    cx,
                    |this, _window, cx| this.close_apply_overlay(cx),
                ));
            return footer.into_any_element();
        }
        let can_execute = dialog
            .preview
            .as_ref()
            .is_some_and(ApplyPreviewModel::can_execute)
            && !dialog.loading
            && !dialog.executing;
        let busy = dialog.loading || dialog.executing;
        footer = footer.child(text_line(
            "Esc 关闭 · 执行前必须已人工批准目标版本且预检全部通过".to_string(),
            palette.muted_foreground,
            10.5,
        ));
        if let Some(preview) = &dialog.preview
            && !preview.approval.ready
        {
            let version_id = dialog.version_id;
            footer = footer.child(dialog_button(
                "apply-open-approval-footer",
                "打开审批面板",
                false,
                !busy,
                palette,
                cx,
                move |this, _window, cx| this.open_approval_panel_for_apply(version_id, cx),
            ));
        }
        footer = footer
            .child(div().flex_1())
            .child(dialog_button(
                "apply-refresh-preview",
                "重新生成预览",
                false,
                !busy,
                palette,
                cx,
                |this, _window, cx| this.request_apply_preview(cx),
            ))
            .child(dialog_button(
                "apply-execute",
                "执行应用",
                true,
                can_execute,
                palette,
                cx,
                |this, _window, cx| this.execute_apply(cx),
            ))
            .child(dialog_button(
                "apply-close",
                "关闭",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_apply_overlay(cx),
            ));
        footer.into_any_element()
    }

    /// Apply 历史与撤销视图。
    fn render_apply_history(
        &self,
        history: &ApplyHistoryState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = dialog_panel(920.0, 760.0, palette);
        let header = dialog_header(
            "Apply 历史",
            "记录每次 Apply 的事务、版本、模式与状态；撤销前校验文件当前哈希，存在外部修改时拒绝撤销",
            palette,
            cx,
            Workbench::close_apply_overlay,
        );
        let mut body = div()
            .id("apply-history-body")
            .w_full()
            .max_h(px(560.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0));
        if let Some(error) = &history.error {
            body = body.child(dialog_banner(error, palette.red));
        }
        if let Some(notice) = &history.notice {
            body = body.child(render_history_notice(notice, palette));
        }
        if history.loading {
            body = body.child(loading_line("正在读取 Apply 历史…", palette));
        }
        if history.rows.is_empty() && !history.loading {
            body = body.child(text_line(
                "该会话还没有 Apply 记录。".to_string(),
                palette.muted_foreground,
                11.5,
            ));
        }
        for row in &history.rows {
            body = body.child(render_history_row(row, history, palette, cx));
        }
        let footer = dialog_footer(palette)
            .child(text_line(
                "Esc 关闭 · 撤销仅恢复 Apply 之前的文件内容与元数据".to_string(),
                palette.muted_foreground,
                10.5,
            ))
            .child(div().flex_1())
            .child(dialog_button(
                "apply-history-refresh",
                "刷新",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.reload_apply_history(cx),
            ))
            .child(dialog_button(
                "apply-history-close",
                "关闭",
                true,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_apply_overlay(cx),
            ));
        modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer.into_any_element())
                .into_any_element(),
        )
    }
}

/// 逐文件预检表（表头 + 可滚动行）。
fn render_apply_table(preview: &ApplyPreviewModel, palette: UiPalette) -> AnyElement {
    if preview.rows.is_empty() {
        return text_line("没有文件变更。".to_string(), palette.muted_foreground, 11.5);
    }
    let mut rows: Vec<AnyElement> = Vec::new();
    rows.push(
        h_flex()
            .w_full()
            .gap(px(8.0))
            .px(px(4.0))
            .pb(px(4.0))
            .border_b_1()
            .border_color(palette.border)
            .text_size(px(10.5))
            .text_color(palette.muted_foreground)
            .child(div().flex_none().w(px(220.0)).child("文件"))
            .child(div().flex_none().w(px(44.0)).child("操作"))
            .child(div().flex_none().w(px(92.0)).child("预检结论"))
            .child(div().flex_1().min_w(px(0.0)).child("说明"))
            .into_any_element(),
    );
    for row in &preview.rows {
        let verdict_color = if row.ok { palette.green } else { palette.red };
        rows.push(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(8.0))
                .px(px(4.0))
                .py(px(3.0))
                .rounded(px(3.0))
                .when(!row.ok, |this| this.bg(palette.red.opacity(0.08)))
                .child(
                    div()
                        .flex_none()
                        .w(px(220.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(palette.foreground)
                        .child(row.rel_path.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(44.0))
                        .text_size(px(11.0))
                        .text_color(palette.foreground)
                        .child(row.action_label),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(92.0))
                        .text_size(px(11.0))
                        .text_color(verdict_color)
                        .child(row.verdict_label.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(if row.ok {
                            palette.muted_foreground
                        } else {
                            palette.foreground
                        })
                        .child(format!("{} · {}", row.change_detail, row.verdict_detail)),
                )
                .into_any_element(),
        );
    }
    dialog_scroll_box("apply-preview-table", 320.0, rows, palette)
}

/// 执行结果面板。
fn render_apply_result(
    result: &crate::apply_model::ApplyResultView,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap(px(8.0));
    column = column
        .child(dialog_banner(&result.message, palette.green))
        .child(dialog_kv_row(
            "历史记录",
            format!("#{}", result.history_id),
            palette,
        ))
        .child(dialog_kv_row(
            "版本 / 模式",
            format!("版本 {} · {}", result.version_label, result.mode_label),
            palette,
        ))
        .child(dialog_kv_row(
            "事务状态",
            result.state_label.to_string(),
            palette,
        ))
        .child(dialog_section_title(
            &format!("写入结果（{} 个文件）", result.file_lines.len()),
            palette,
        ));
    let lines: Vec<AnyElement> = result
        .file_lines
        .iter()
        .map(|line| text_line(format!("· {line}"), palette.foreground, 11.5))
        .collect();
    column = column.child(dialog_scroll_box(
        "apply-result-files",
        160.0,
        lines,
        palette,
    ));
    column = column.child(dialog_button(
        "apply-result-history",
        "查看 Apply 历史",
        false,
        true,
        palette,
        cx,
        |this, _window, cx| this.open_apply_history(cx),
    ));
    column.into_any_element()
}

/// 历史列表中的单行。
fn render_history_row(
    row: &crate::apply_model::ApplyHistoryRow,
    history: &ApplyHistoryState,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let state_color = match row.state_key {
        "committed" => palette.green,
        "undone" => palette.yellow,
        "rolled_back" => palette.red,
        _ => palette.muted_foreground,
    };
    h_flex()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .bg(palette.background)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .flex_none()
                .text_size(px(11.5))
                .font_semibold()
                .text_color(palette.foreground)
                .child(format!("#{}", row.id)),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .text_color(palette.foreground)
                .child(row.version_label.clone()),
        )
        .child(history_badge(
            row.mode_label,
            palette.secondary,
            palette.muted_foreground,
        ))
        .child(history_badge(
            row.state_label,
            state_color.opacity(0.16),
            state_color,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(palette.muted_foreground)
                        .child(format!("{} · tx {}", row.created_text, row.tx_id)),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(palette.muted_foreground.opacity(0.75))
                        .child("撤销只恢复 Apply 前的原文件；不会执行 Git 写操作"),
                ),
        )
        .child(render_history_trailing(row, history, palette, cx))
        .into_any_element()
}

/// 历史行的状态 / 模式小徽标。
fn history_badge(label: &str, background: gpui::Hsla, color: gpui::Hsla) -> AnyElement {
    div()
        .flex_none()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(3.0))
        .bg(background)
        .text_size(px(10.0))
        .text_color(color)
        .child(label.to_string())
        .into_any_element()
}

/// 历史行右侧操作区（撤销 / 二次确认 / 不可撤销提示）。
fn render_history_trailing(
    row: &crate::apply_model::ApplyHistoryRow,
    history: &ApplyHistoryState,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let id = row.id;
    let row_key = usize::try_from(id).unwrap_or(0);
    let mut trailing = h_flex().flex_none().gap(px(6.0)).items_center();
    if history.undoing == Some(id) {
        trailing = trailing.child(text_line(
            "撤销中…".to_string(),
            palette.muted_foreground,
            10.5,
        ));
    } else if history.confirm_undo == Some(id) {
        trailing = trailing
            .child(dialog_button(
                ("apply-undo-confirm", row_key),
                "确认撤销",
                true,
                true,
                palette,
                cx,
                move |this, _window, cx| this.confirm_undo_apply(id, cx),
            ))
            .child(dialog_button(
                ("apply-undo-cancel", row_key),
                "取消",
                false,
                true,
                palette,
                cx,
                move |this, _window, cx| this.cancel_undo_apply(cx),
            ));
    } else if row.can_undo {
        trailing = trailing.child(dialog_button(
            ("apply-undo", row_key),
            "撤销",
            false,
            true,
            palette,
            cx,
            move |this, _window, cx| this.request_undo_apply(id, cx),
        ));
    } else {
        trailing = trailing.child(text_line(
            format!("{}（不可撤销）", row.state_label),
            palette.muted_foreground.opacity(0.8),
            10.5,
        ));
    }
    trailing.into_any_element()
}

/// 撤销结果提示条。
fn render_history_notice(notice: &HistoryNotice, palette: UiPalette) -> AnyElement {
    let color = if notice.is_error {
        palette.red
    } else {
        palette.green
    };
    dialog_banner(&notice.text, color)
}

/// 单行加载提示。
fn loading_line(text: &str, palette: UiPalette) -> AnyElement {
    div()
        .w_full()
        .py(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.5))
        .text_color(palette.muted_foreground)
        .child(text.to_string())
        .into_any_element()
}
