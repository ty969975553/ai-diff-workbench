//! Agent 协议对话框渲染：导出 Review 包（配置 -> 修改计划确认 -> Prompt / 路径 / 复制与打开目录）
//! 与 Agent Result 导入摘要 / 错误。
//!
//! 本模块只读取状态并发出意图；所有服务调用与状态修改在 `agent_actions`。

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::component::h_flex;
use rw_service::PackageKind;

use crate::agent_model::{
    ExportDialogState, ExportPhase, ImportSummary, ImportTestRecordView, export_kind_description,
    export_kind_label,
};
use crate::dialog_ui::{
    dialog_banner, dialog_button, dialog_footer, dialog_header, dialog_kv_row, dialog_panel,
    dialog_scroll_box, dialog_section_title, modal_overlay, text_line,
};
use crate::render::UiPalette;
use crate::workbench::Workbench;

impl Workbench {
    /// 渲染导出 Review 包对话框（未打开时返回 `None`）。
    pub(crate) fn render_export_dialog(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.export_dialog.as_ref()?;
        let panel = dialog_panel(900.0, 800.0, palette);
        let header = dialog_header(
            "导出 Review 包",
            "Agent 无关文件协议（Review Package：manifest / annotations / plan / context / prompt.md）",
            palette,
            cx,
            Workbench::close_export_dialog,
        );
        let mut body = div()
            .id("export-dialog-body")
            .w_full()
            .max_h(px(640.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(12.0));
        if let Some(error) = &dialog.error {
            body = body.child(dialog_banner(error, palette.red));
        }
        body = match dialog.phase {
            ExportPhase::Config => body.child(self.render_export_config(dialog, palette, cx)),
            ExportPhase::PreparingPlan => body.child(loading_block(
                "正在创建占位目标版本并生成修改计划…",
                palette,
            )),
            ExportPhase::ConfirmPlan => body.child(self.render_export_confirm(dialog, palette, cx)),
            ExportPhase::Exporting => {
                body.child(loading_block("正在确认修改计划并导出 Review 包…", palette))
            }
            ExportPhase::Done => body.child(self.render_export_done(dialog, palette, cx)),
        };
        let footer = self.render_export_footer(dialog, palette, cx);
        Some(modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer)
                .into_any_element(),
        ))
    }

    /// 配置阶段：包类型、源版本与说明。
    fn render_export_config(
        &self,
        dialog: &ExportDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(dialog_section_title("包类型", palette));
        let mut kind_row = h_flex().gap(px(8.0)).items_center();
        for kind in [PackageKind::Modification, PackageKind::AssessmentRequest] {
            let active = dialog.kind == kind;
            let kind_index = if kind == PackageKind::Modification {
                0usize
            } else {
                1usize
            };
            kind_row = kind_row.child(dialog_button(
                ("export-kind", kind_index),
                format!("{}（{}）", export_kind_label(kind), kind.as_str()),
                active,
                true,
                palette,
                cx,
                move |this, _window, cx| this.select_export_kind(kind, cx),
            ));
        }
        column = column
            .child(kind_row)
            .child(text_line(
                export_kind_description(dialog.kind).to_string(),
                palette.muted_foreground,
                11.5,
            ))
            .child(dialog_section_title(
                "源版本（批注与上下文来自该版本）",
                palette,
            ));
        let infos = self
            .session_state_ref()
            .map(|state| state.version_model.infos().to_vec())
            .unwrap_or_default();
        let mut version_row = h_flex().gap(px(6.0)).flex_wrap().items_center();
        for (index, info) in infos.iter().enumerate() {
            let selected = dialog.source_version == Some(info.id);
            let id = info.id;
            version_row = version_row.child(dialog_button(
                ("export-source", index),
                format!("版本 {}", info.label),
                selected,
                true,
                palette,
                cx,
                move |this, _window, cx| this.select_export_source(id, cx),
            ));
        }
        if infos.is_empty() {
            version_row = version_row.child(text_line(
                "会话还没有版本：请先新建版本，再导出 Review 包".to_string(),
                palette.red,
                11.5,
            ));
        }
        column = column.child(version_row);
        if let Some(selected) = dialog
            .source_version
            .and_then(|id| infos.iter().find(|info| info.id == id))
            && !selected.description.trim().is_empty()
        {
            column = column.child(text_line(
                format!("版本 {} 说明：{}", selected.label, selected.description),
                palette.foreground,
                11.5,
            ));
        }
        let mut note = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(10.0))
            .rounded(px(5.0))
            .bg(palette.background)
            .border_1()
            .border_color(palette.border);
        for line in self.export_explanation_for_dialog(dialog) {
            note = note.child(text_line(
                format!("· {line}"),
                palette.muted_foreground,
                11.0,
            ));
        }
        column.child(note).into_any_element()
    }

    /// 修改计划确认阶段：展示任务列表并提示人工确认。
    fn render_export_confirm(
        &self,
        dialog: &ExportDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = div().w_full().flex().flex_col().gap(px(10.0));
        let Some(view) = dialog.plan_view.as_ref() else {
            column = column.child(text_line(
                "修改计划视图已失效，请返回配置阶段重新生成".to_string(),
                palette.red,
                11.5,
            ));
            return column.into_any_element();
        };
        column = column
            .child(dialog_kv_row(
                "源版本",
                format!("版本 {}（{}）", view.source_label, view.source_version),
                palette,
            ))
            .child(dialog_kv_row(
                "目标占位版本",
                format!(
                    "版本 {}（{}，自动创建）",
                    view.target_label, view.target_version
                ),
                palette,
            ))
            .child(dialog_kv_row(
                "计划记录",
                format!(
                    "#{}（保存后等待人工确认，批准动作记录当前人工身份）",
                    view.plan_id
                ),
                palette,
            ))
            .child(dialog_section_title(
                &format!("修改计划任务（{}）", view.tasks.len()),
                palette,
            ));
        if view.tasks.is_empty() {
            column = column.child(dialog_banner(
                "源版本没有可从批注推导的修改任务：仅当批注已有「人工决策」时才会生成 modify / skip / clarify 任务。仍可确认空计划导出（Agent 只收到上下文与提示），或返回调整人工决策。",
                palette.yellow,
            ));
        } else {
            let rows: Vec<AnyElement> = view
                .tasks
                .iter()
                .map(|task| {
                    let color = match task.action_label {
                        "修改" => palette.green,
                        "跳过" => palette.muted_foreground,
                        _ => palette.yellow,
                    };
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(color.opacity(0.18))
                                .text_size(px(10.5))
                                .text_color(color)
                                .child(task.action_label),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(10.5))
                                .text_color(palette.muted_foreground)
                                .child(format!("批注 {}", task.annotation)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_size(px(11.5))
                                .line_height(px(17.0))
                                .text_color(palette.foreground)
                                .child(task.description.clone()),
                        )
                        .into_any_element()
                })
                .collect();
            column = column.child(dialog_scroll_box("export-plan-tasks", 260.0, rows, palette));
        }
        column = column.child(text_line(
            "确认后：rw-service 会记录人工确认（confirm_plan），随后导出 packages/<package-id>/ 并展示 Prompt 与目录。ESC 或「返回修改」可回到上一步。"
                .to_string(),
            palette.muted_foreground,
            11.0,
        ));
        let _ = cx;
        column.into_any_element()
    }

    /// 导出完成阶段：包目录、Prompt 与操作入口。
    fn render_export_done(
        &self,
        dialog: &ExportDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = cx;
        let Some(done) = dialog.done.as_ref() else {
            return text_line("导出结果不可用".to_string(), palette.red, 11.5);
        };
        let mut column = div().w_full().flex().flex_col().gap(px(10.0));
        column = column
            .child(dialog_banner(
                &format!(
                    "已导出 Review 包：{}（{}）",
                    done.package_id,
                    export_kind_label(done.kind)
                ),
                palette.green,
            ))
            .child(dialog_kv_row("包标识", done.package_id.clone(), palette))
            .child(dialog_kv_row(
                "包目录",
                done.directory.display().to_string(),
                palette,
            ))
            .child(dialog_kv_row(
                "来源 / 目标",
                match &done.target_label {
                    Some(target) => format!(
                        "源版本 {} → 占位目标版本 {}",
                        done.source_label, target
                    ),
                    None => format!("源版本 {}（评估请求，无目标版本）", done.source_label),
                },
                palette,
            ))
            .child(dialog_kv_row(
                "包含内容",
                "manifest.json · annotations.json · prompt.md · context/ · review.md（修改任务另含 plan.json）"
                    .to_string(),
                palette,
            ))
            .child(dialog_section_title(
                &format!(
                    "Agent Prompt（{} 行，与 prompt.md 逐字节相同）",
                    done.prompt_line_count
                ),
                palette,
            ));
        let lines: Vec<AnyElement> = done
            .prompt
            .lines()
            .enumerate()
            .map(|(index, line)| {
                if line.is_empty() {
                    div().h(px(6.0)).into_any_element()
                } else {
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_none()
                                .w(px(26.0))
                                .text_size(px(10.0))
                                .text_color(palette.muted_foreground.opacity(0.7))
                                .child(format!("{:>3}", index + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_size(px(10.5))
                                .line_height(px(15.5))
                                .text_color(palette.foreground.opacity(0.92))
                                .child(line.to_string()),
                        )
                        .into_any_element()
                }
            })
            .collect();
        column
            .child(dialog_scroll_box("export-prompt", 300.0, lines, palette))
            .child(text_line(
                "下一步：点击「复制 Prompt」发给外部 Agent，其只可修改占位目标版本的物化目录；完成后在「导入 Agent 结果」选择 results/agent-result.json。"
                    .to_string(),
                palette.muted_foreground,
                11.0,
            ))
            .into_any_element()
    }

    /// 导出对话框页脚按钮（随阶段变化）。
    fn render_export_footer(
        &self,
        dialog: &ExportDialogState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match dialog.phase {
            ExportPhase::Config => render_export_footer_config(dialog, palette, cx),
            ExportPhase::PreparingPlan | ExportPhase::Exporting => {
                render_export_footer_busy(dialog, palette, cx)
            }
            ExportPhase::ConfirmPlan => render_export_footer_confirm(palette, cx),
            ExportPhase::Done => render_export_footer_done(dialog, palette, cx),
        }
    }

    // ---- 导入 Agent Result 摘要 ---------------------------------------------

    /// 渲染导入结果 / 失败对话框（未打开时返回 `None`）。
    pub(crate) fn render_import_result_dialog(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.import_result.as_ref()?;
        let panel = dialog_panel(860.0, 780.0, palette);
        let header = dialog_header(
            &dialog.title,
            "导入摘要：新版本轮次 / 实现更新 / AI 评估 / 测试记录（含未执行标记）/ 警告 / 重复导入",
            palette,
            cx,
            Workbench::close_import_result,
        );
        let mut body = div()
            .id("import-result-body")
            .w_full()
            .max_h(px(610.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(12.0));
        if let Some(error) = &dialog.error {
            body = body
                .child(dialog_banner(
                    "导入被拒绝：Agent Result 未通过协议校验或包清单校验，未修改任何数据",
                    palette.red,
                ))
                .child(dialog_scroll_box(
                    "import-error-detail",
                    260.0,
                    vec![text_line(error.clone(), palette.foreground, 11.5)],
                    palette,
                ));
        }
        if let Some(summary) = &dialog.summary {
            body = body.child(render_import_summary(summary, palette));
        }
        let footer = dialog_footer(palette)
            .child(text_line(
                "Esc 关闭".to_string(),
                palette.muted_foreground,
                10.5,
            ))
            .child(div().flex_1())
            .child(dialog_button(
                "import-result-close",
                "关闭",
                true,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_import_result(cx),
            ));
        Some(modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer.into_any_element())
                .into_any_element(),
        ))
    }
}

/// 渲染导入摘要的全部小节。
fn render_import_summary(summary: &ImportSummary, palette: UiPalette) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap(px(10.0));
    if let Some(notice) = &summary.duplicate_notice {
        column = column.child(dialog_banner(notice, palette.yellow));
    }
    column = column
        .child(dialog_kv_row("包标识", summary.package_id.clone(), palette))
        .child(dialog_kv_row(
            "结果摘要",
            format!("sha256:{}…", summary.result_hash_short),
            palette,
        ));
    if let Some(agent) = &summary.agent_label {
        column = column.child(dialog_kv_row("Agent 来源", agent.clone(), palette));
    }
    column = column.child(dialog_section_title("新版本轮次", palette));
    column = column.child(text_line(
        summary
            .version_round
            .clone()
            .unwrap_or_else(|| "未生成新版本（评估请求包或重复导入）".to_string()),
        palette.foreground,
        12.0,
    ));
    if !summary.changed_files.is_empty() {
        column = column.child(text_line(
            format!(
                "文件变更（{}）：{}",
                summary.changed_files.len(),
                summary.changed_files.join("、")
            ),
            palette.muted_foreground,
            11.0,
        ));
    }
    column = column
        .child(dialog_section_title(
            &format!("实现状态更新（{}）", summary.implementation_updates.len()),
            palette,
        ))
        .child(render_string_list(
            "import-implementation",
            &summary.implementation_updates,
            "无实现状态更新（重复导入或评估请求包不更新实现状态）",
            palette,
        ))
        .child(dialog_section_title(
            &format!("AI 技术评估（{}）", summary.assessments.len()),
            palette,
        ))
        .child(render_string_list(
            "import-assessments",
            &summary.assessments,
            "无新增 AI 评估",
            palette,
        ))
        .child(dialog_section_title(
            &format!("测试记录（{}）", summary.test_records.len()),
            palette,
        ))
        .child(render_test_records(&summary.test_records, palette))
        .child(dialog_section_title(
            &format!("警告（{}）", summary.warnings.len()),
            palette,
        ))
        .child(render_warning_list(&summary.warnings, palette));
    if !summary.unresolved_items.is_empty() {
        column = column
            .child(dialog_section_title(
                &format!("未解决事项（{}）", summary.unresolved_items.len()),
                palette,
            ))
            .child(render_string_list(
                "import-unresolved",
                &summary.unresolved_items,
                "无",
                palette,
            ));
    }
    column.into_any_element()
}

/// 字符串列表（空时显示说明文本）。
fn render_string_list(
    id: &'static str,
    items: &[String],
    empty_text: &str,
    palette: UiPalette,
) -> AnyElement {
    if items.is_empty() {
        return text_line(empty_text.to_string(), palette.muted_foreground, 11.0);
    }
    let rows: Vec<AnyElement> = items
        .iter()
        .map(|item| text_line(format!("· {item}"), palette.foreground, 11.5))
        .collect();
    dialog_scroll_box(id, 150.0, rows, palette)
}

/// 测试记录列表：突出显示被标记的未执行测试。
fn render_test_records(records: &[ImportTestRecordView], palette: UiPalette) -> AnyElement {
    if records.is_empty() {
        return text_line(
            "Agent 未报告测试记录（不会伪造测试结果）".to_string(),
            palette.muted_foreground,
            11.0,
        );
    }
    let rows: Vec<AnyElement> = records
        .iter()
        .map(|record| {
            let color = if record.flagged {
                palette.yellow
            } else if record.status_label == "失败" {
                palette.red
            } else if record.status_label == "通过" {
                palette.green
            } else {
                palette.muted_foreground
            };
            let prefix = if record.flagged { "⚠ " } else { "" };
            h_flex()
                .w_full()
                .items_start()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(color.opacity(0.2))
                        .text_size(px(10.5))
                        .text_color(color)
                        .child(format!("{prefix}{}", record.status_label)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .whitespace_normal()
                                .text_size(px(11.5))
                                .text_color(palette.foreground)
                                .child(record.command.clone()),
                        )
                        .child(
                            div()
                                .whitespace_normal()
                                .text_size(px(10.5))
                                .text_color(if record.flagged {
                                    palette.yellow
                                } else {
                                    palette.muted_foreground
                                })
                                .child(record.detail.clone()),
                        ),
                )
                .into_any_element()
        })
        .collect();
    dialog_scroll_box("import-tests", 180.0, rows, palette)
}

/// 警告列表。
fn render_warning_list(warnings: &[String], palette: UiPalette) -> AnyElement {
    if warnings.is_empty() {
        return text_line("无导入警告".to_string(), palette.muted_foreground, 11.0);
    }
    let rows: Vec<AnyElement> = warnings
        .iter()
        .map(|warning| text_line(format!("⚠ {warning}"), palette.yellow, 11.5))
        .collect();
    dialog_scroll_box("import-warnings", 130.0, rows, palette)
}

/// 配置阶段页脚。
fn render_export_footer_config(
    dialog: &ExportDialogState,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let enabled = dialog.source_version.is_some();
    let label = dialog.primary_label().unwrap_or("下一步");
    dialog_footer(palette)
        .child(text_line(
            "Enter 主操作 · Esc 关闭".to_string(),
            palette.muted_foreground,
            10.5,
        ))
        .child(div().flex_1())
        .child(dialog_button(
            "export-cancel",
            "取消",
            false,
            true,
            palette,
            cx,
            |this, _window, cx| this.close_export_dialog(cx),
        ))
        .child(dialog_button(
            "export-primary",
            label,
            true,
            enabled,
            palette,
            cx,
            |this, _window, cx| this.start_export_step(cx),
        ))
        .into_any_element()
}

/// 后台处理中页脚。
fn render_export_footer_busy(
    dialog: &ExportDialogState,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let hint = if dialog.phase == ExportPhase::PreparingPlan {
        "正在处理中：请稍候…"
    } else {
        "正在导出：请稍候…"
    };
    dialog_footer(palette)
        .child(text_line(hint.to_string(), palette.muted_foreground, 10.5))
        .child(div().flex_1())
        .child(dialog_button(
            "export-cancel",
            "取消",
            false,
            true,
            palette,
            cx,
            |this, _window, cx| this.close_export_dialog(cx),
        ))
        .into_any_element()
}

/// 修改计划确认页脚。
fn render_export_footer_confirm(palette: UiPalette, cx: &mut Context<Workbench>) -> AnyElement {
    dialog_footer(palette)
        .child(text_line(
            "Enter 确认并导出 · Esc 关闭".to_string(),
            palette.muted_foreground,
            10.5,
        ))
        .child(div().flex_1())
        .child(dialog_button(
            "export-back",
            "返回修改",
            false,
            true,
            palette,
            cx,
            |this, _window, cx| this.export_back_to_config(cx),
        ))
        .child(dialog_button(
            "export-confirm-plan",
            "确认修改计划并导出",
            true,
            true,
            palette,
            cx,
            |this, _window, cx| this.confirm_export_plan(cx),
        ))
        .into_any_element()
}

/// 导出完成页脚（复制 Prompt / 打开目录 / 完成）。
fn render_export_footer_done(
    dialog: &ExportDialogState,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let copied_label = if dialog.copied {
        "已复制 Prompt ✓"
    } else {
        "复制 Prompt"
    };
    dialog_footer(palette)
        .child(dialog_button(
            "export-copy-prompt",
            copied_label,
            !dialog.copied,
            true,
            palette,
            cx,
            |this, _window, cx| this.copy_export_prompt(cx),
        ))
        .child(dialog_button(
            "export-open-dir",
            "打开目录",
            false,
            true,
            palette,
            cx,
            |this, _window, cx| this.open_export_directory(cx),
        ))
        .child(div().flex_1())
        .child(dialog_button(
            "export-done-close",
            "完成",
            true,
            true,
            palette,
            cx,
            |this, _window, cx| this.close_export_dialog(cx),
        ))
        .into_any_element()
}

/// 加载 / 处理中提示块。
fn loading_block(text: &str, palette: UiPalette) -> AnyElement {
    div()
        .w_full()
        .py(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.muted_foreground)
                .child(text.to_string()),
        )
        .into_any_element()
}
