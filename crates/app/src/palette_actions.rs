//! 命令面板（`Ctrl+Shift+P`）、帮助覆盖层（`F1`）与全局对话框按键处理。
//!
//! 命令注册表与模糊过滤在 GPUI 无关的 [`crate::palette_model`]；本模块只负责把选中的
//! [`PaletteCommand`] 映射到已有的 Workbench 动作（会话 / 版本 / 对比 / 视图 / 字号 / 查找 /
//! Agent 协作 / Apply / 帮助），并在根视图捕获方向键（面板内选择）与 Esc（关闭当前覆盖层）。

use gpui::{Context, KeyDownEvent, Window};
use gpui_kit::component::input::InputEvent;

use crate::input_bar::InputMode;
use crate::palette_model::{
    PaletteCommand, PaletteContext, PaletteEntry, build_palette_entries, filter_palette,
};
use crate::repo_model::LeftTab;
use crate::session_model::ComparisonChoice;
use crate::workbench::{FontOp, OpenHelp, OpenPalette, Workbench, Workspace};

impl Workbench {
    // ---- 面板状态与输入事件 -------------------------------------------------

    /// 命令面板输入框事件：文本变化重置选中下标；Enter 执行选中命令。
    pub(crate) fn on_palette_input_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.palette.open {
            return;
        }
        match event {
            InputEvent::Change => {
                self.palette.selected = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.confirm_palette(window, cx),
            _ => {}
        }
    }

    /// 当前命令面板上下文（是否会话模式与版本摘要）。
    pub(crate) fn palette_context(&self) -> PaletteContext {
        match &self.workspace {
            Workspace::Session(state) => PaletteContext {
                in_session: true,
                infos: state.version_model.infos().to_vec(),
            },
            _ => PaletteContext::default(),
        }
    }

    /// 按当前查询过滤后的命令条目（渲染与键盘选择共用）。
    pub(crate) fn filtered_palette_entries(&self, cx: &gpui::App) -> Vec<PaletteEntry> {
        let entries = build_palette_entries(&self.palette_context());
        let query = self.palette_input.read(cx).value();
        filter_palette(&entries, query.as_ref())
    }

    /// 展开命令面板并聚焦输入框（清空旧查询与选中下标）。
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blame_commit_menu = None;
        self.palette.open = true;
        self.palette.selected = 0;
        let input = self.palette_input.clone();
        input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        tracing::info!(target: "workbench", "command palette opened");
        self.set_status(
            "命令面板：输入关键词（中文 / 英文），↑↓ 选择，Enter 执行，Esc 关闭",
            false,
            cx,
        );
        cx.notify();
    }

    /// 关闭命令面板并把焦点还给根视图。
    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette.open {
            return;
        }
        self.palette.open = false;
        self.palette.selected = 0;
        self.focus_handle.focus(window, cx);
        tracing::info!(target: "workbench", "command palette closed");
        cx.notify();
    }

    /// 移动命令面板的选中下标（循环）。
    pub(crate) fn move_palette_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        let len = self.filtered_palette_entries(cx).len();
        if len == 0 {
            self.palette.selected = 0;
        } else {
            let current = self.palette.selected.min(len - 1) as i32;
            let next = (current + delta).rem_euclid(len as i32);
            self.palette.selected = next as usize;
        }
        cx.notify();
    }

    /// 执行当前选中的命令（Enter 或点击行）。
    pub(crate) fn confirm_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette.open {
            return;
        }
        let entries = self.filtered_palette_entries(cx);
        let query = self.palette_input.read(cx).value().to_string();
        tracing::info!(
            target: "workbench",
            "palette confirm: query={:?} matched={}",
            query,
            entries.len()
        );
        if entries.is_empty() {
            self.set_status("没有匹配的命令：请修改关键词", false, cx);
            return;
        }
        let index = self.palette.selected.min(entries.len() - 1);
        let command = entries[index].command.clone();
        self.close_palette(window, cx);
        self.execute_palette_command(command, window, cx);
    }

    /// 点击命令面板行：关闭面板并执行该命令。
    pub(crate) fn activate_palette_entry(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        self.execute_palette_command(command, window, cx);
    }

    // ---- 命令分发 -----------------------------------------------------------

    /// 执行命令面板选中的命令。
    pub(crate) fn execute_palette_command(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::info!(
            target: "workbench",
            "palette command executed: {:?}",
            command
        );
        match command {
            PaletteCommand::OpenRepository => self.prompt_repository(cx),
            PaletteCommand::OpenCompare => self.prompt_compare_files(cx),
            PaletteCommand::OpenSamples => self.open_samples(cx),
            PaletteCommand::Refresh => self.refresh(cx),
            PaletteCommand::Quit => {
                tracing::info!(target: "workbench", "quit requested from command palette");
                cx.quit();
            }
            PaletteCommand::OpenPalette => self.open_palette(window, cx),
            PaletteCommand::OpenSettings => self.open_settings(cx),
            PaletteCommand::OpenFilesTab => {
                if matches!(self.workspace, Workspace::Repo(_)) {
                    self.switch_tab(LeftTab::Files, cx);
                } else {
                    self.set_status("文件标签页仅在仓库模式可用", true, cx);
                }
            }
            PaletteCommand::OpenCommitLog => self.open_commit_log(cx),
            PaletteCommand::QuickOpenFiles => self.open_quick_file_picker(window, cx),
            PaletteCommand::OpenReaderForCurrent => self.open_reader_for_current(cx),
            PaletteCommand::ToggleBlameView => self.toggle_blame_view(cx),
            PaletteCommand::CopyReaderPath => self.copy_open_file_path(cx),
            PaletteCommand::OpenHelp => self.open_help(cx),
            PaletteCommand::ExportPackage => self.open_export_dialog(cx),
            PaletteCommand::ImportResult => self.start_import_result(cx),
            PaletteCommand::ApplyToWorkspace => self.open_apply_dialog(cx),
            PaletteCommand::ApplyHistory => self.open_apply_history(cx),
            other => {
                if self.execute_palette_session_command(other.clone(), window, cx) {
                    return;
                }
                self.execute_palette_view_command(other, window, cx);
            }
        }
    }

    /// 会话 / 版本 / 对比 / 批注命令；返回 `false` 表示不属于本组。
    fn execute_palette_session_command(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match command {
            PaletteCommand::ToggleSessionPicker => {
                if matches!(self.workspace, Workspace::Repo(_) | Workspace::Session(_)) {
                    self.toggle_session_picker(cx);
                } else {
                    self.set_status("会话选择器仅在仓库或会话模式可用", true, cx);
                }
            }
            PaletteCommand::NewSession => self.palette_new_session(window, cx),
            PaletteCommand::CloseSession => {
                if self.require_session_action("关闭会话", cx) {
                    self.close_current_session(cx);
                }
            }
            PaletteCommand::NewVersionFromOriginal => {
                if self.require_session_action("新建版本", cx) {
                    self.open_new_version_from_original(window, cx);
                }
            }
            PaletteCommand::NewVersionFromSelected => {
                if self.require_session_action("新建版本", cx) {
                    self.open_new_version_from_selected(window, cx);
                }
            }
            PaletteCommand::CopyVersion => {
                if self.require_session_action("复制版本", cx) {
                    self.copy_selected_version(cx);
                }
            }
            PaletteCommand::EditVersionDescription => {
                if self.require_session_action("编辑版本说明", cx) {
                    self.open_version_description_edit(window, cx);
                }
            }
            PaletteCommand::DeleteVersion => {
                if self.require_session_action("删除版本", cx) {
                    self.open_version_delete_confirm(cx);
                }
            }
            PaletteCommand::IngestVersionRound => {
                if self.require_session_action("回收目录修改", cx) {
                    self.ingest_selected_version(cx);
                }
            }
            PaletteCommand::OpenVersionDirectory => {
                if self.require_session_action("打开版本目录", cx) {
                    self.open_selected_version_directory(cx);
                }
            }
            PaletteCommand::SwapComparison => {
                if self.require_session_action("交换对比端", cx) {
                    self.swap_comparison(cx);
                }
            }
            PaletteCommand::ApplyPreset { left, right, label } => {
                if self.require_session_action("切换对比预设", cx) {
                    self.apply_palette_preset(left, right, &label, cx);
                }
            }
            PaletteCommand::SelectOriginal => {
                if self.require_session_action("选择 Original", cx) {
                    self.select_original_chip(cx);
                }
            }
            PaletteCommand::SelectVersion(id) => {
                if self.require_session_action("选择版本", cx) {
                    self.select_version_chip(id, cx);
                }
            }
            PaletteCommand::ImportAssessment => {
                if self.require_session_action("导入 AI 评估", cx) {
                    self.import_selected_assessment(cx);
                }
            }
            PaletteCommand::NewFileAnnotation => {
                if self.require_session_action("新建文件批注", cx) {
                    self.open_file_annotation_composer(window, cx);
                }
            }
            PaletteCommand::NewGlobalAnnotation => {
                if self.require_session_action("新建全局批注", cx) {
                    self.open_global_annotation_composer(window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// 视图 / Diff / 字号 / 查找导航命令。
    fn execute_palette_view_command(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            PaletteCommand::ToggleLeftPanel => self.toggle_left_panel(cx),
            PaletteCommand::ToggleReviewPanel => self.toggle_review_panel(cx),
            PaletteCommand::FocusLeftPanel => {
                self.panel_focus.focus(window, cx);
                tracing::info!(target: "workbench", "focus: panel (palette)");
                cx.notify();
            }
            PaletteCommand::FocusDiff => {
                self.diff_view.update(cx, |view, cx| view.focus(window, cx));
                tracing::info!(target: "workbench", "focus: diff (palette)");
                cx.notify();
            }
            PaletteCommand::ToggleUnified => {
                self.diff_view
                    .update(cx, |view, cx| view.toggle_unified(cx));
                self.set_status("Diff 显示模式已切换（双栏 / 独立 / Unified）", false, cx);
            }
            PaletteCommand::ToggleSyncMode => {
                self.diff_view
                    .update(cx, |view, cx| view.toggle_sync_mode(cx));
                self.set_status("Diff 滚动模式已切换（同步 / 独立）", false, cx);
            }
            PaletteCommand::ToggleWhitespace => {
                self.diff_view.update(cx, |view, cx| {
                    view.toggle_whitespace_display(cx);
                });
                self.set_status("空白字符显示已切换", false, cx);
            }
            PaletteCommand::CycleInlineMode => {
                self.diff_view.update(cx, |view, cx| {
                    view.cycle_inline_mode(cx);
                });
                self.set_status("行内高亮模式已切换（Word → Char → Off）", false, cx);
            }
            PaletteCommand::ToggleIgnoreWhitespace => {
                self.diff_view.update(cx, |view, cx| {
                    view.toggle_ignore_whitespace(cx);
                });
                self.set_status("忽略空白差异已切换", false, cx);
            }
            PaletteCommand::NextHunk => {
                self.diff_view.update(cx, |view, cx| view.next_hunk(cx));
                self.set_status("已跳到下一个变更块", false, cx);
            }
            PaletteCommand::PreviousHunk => {
                self.diff_view.update(cx, |view, cx| view.previous_hunk(cx));
                self.set_status("已跳到上一个变更块", false, cx);
            }
            PaletteCommand::UndoHunkDecision => {
                self.diff_view
                    .update(cx, |view, cx| view.undo_hunk_decision(cx));
                self.set_status("已撤销最近一次变更块决策", false, cx);
            }
            PaletteCommand::RedoHunkDecision => {
                self.diff_view
                    .update(cx, |view, cx| view.redo_hunk_decision(cx));
                self.set_status("已重做被撤销的变更块决策", false, cx);
            }
            PaletteCommand::IncreaseFont => self.change_font(FontOp::Increase, cx),
            PaletteCommand::DecreaseFont => self.change_font(FontOp::Decrease, cx),
            PaletteCommand::ResetFont => self.change_font(FontOp::Reset, cx),
            PaletteCommand::OpenFind => self.open_palette_input_bar(InputMode::Find, window, cx),
            PaletteCommand::FindNext => self.find_step(true, cx),
            PaletteCommand::FindPrevious => self.find_step(false, cx),
            PaletteCommand::OpenGoToLine => {
                self.open_palette_input_bar(InputMode::GoToLine, window, cx)
            }
            _ => {}
        }
    }

    /// 打开命令面板触发的「新建会话」表单（需要当前仓库上下文）。
    fn palette_new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_repo_root().is_none() {
            self.set_status("请先打开 Git 仓库（Ctrl+Shift+O），再新建会话", true, cx);
            return;
        }
        if !self.picker.open {
            self.picker.open = true;
            self.request_repo_sessions(cx);
        }
        self.open_new_session_form(window, cx);
        tracing::info!(target: "workbench", "new session form opened from palette");
    }

    /// 应用命令面板选择的对比预设。
    fn apply_palette_preset(
        &mut self,
        left: rw_service::Side,
        right: rw_service::Side,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let changed = match &mut self.workspace {
            Workspace::Session(state) => {
                if state.comparison.matches(left, right) {
                    false
                } else {
                    state.comparison = ComparisonChoice::new(left, right);
                    state.side_selector = None;
                    state.form = None;
                    true
                }
            }
            _ => false,
        };
        if !changed {
            return;
        }
        tracing::info!(
            target: "workbench",
            "comparison preset applied from palette: {}",
            label
        );
        self.after_comparison_changed(cx);
    }

    /// 打开查找 / 跳转到行输入栏（与快捷键处理一致的提示）。
    fn open_palette_input_bar(
        &mut self,
        mode: InputMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = if mode == InputMode::Find {
            self.current_find_query(cx)
        } else {
            String::new()
        };
        self.input_bar.open_with_value(mode, &value, window, cx);
        match mode {
            InputMode::Find => {
                tracing::info!(target: "workbench", "input bar opened from palette: mode=find");
                self.set_status(
                    "查找：输入文本即时高亮，Enter / F3 下一个命中，Esc 关闭",
                    false,
                    cx,
                );
            }
            InputMode::GoToLine => {
                tracing::info!(
                    target: "workbench",
                    "input bar opened from palette: mode=go-to-line"
                );
                self.set_status("跳转到行：输入行号后按 Enter，Esc 取消", false, cx);
            }
        }
    }

    fn require_session_action(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        if matches!(self.workspace, Workspace::Session(_)) {
            true
        } else {
            self.set_status(format!("{action} 仅在会话模式可用"), true, cx);
            false
        }
    }

    // ---- 帮助覆盖层 ---------------------------------------------------------

    /// 打开帮助覆盖层（键位与完整工作流程）。
    pub(crate) fn open_help(&mut self, cx: &mut Context<Self>) {
        self.blame_commit_menu = None;
        self.close_dialogs_for_help();
        self.help_open = true;
        tracing::info!(target: "workbench", "help overlay opened");
        self.set_status("帮助：键位与完整工作流程（F1 或 Esc 关闭）", false, cx);
        cx.notify();
    }

    /// 关闭帮助覆盖层。
    pub(crate) fn close_help(&mut self, cx: &mut Context<Self>) {
        if !self.help_open {
            return;
        }
        self.help_open = false;
        tracing::info!(target: "workbench", "help overlay closed");
        cx.notify();
    }

    /// 关闭其他覆盖层/使在途任务失效，避免帮助层下叠加对话框。
    fn close_dialogs_for_help(&mut self) {
        self.palette.open = false;
        self.about_open = false;
        self.export_dialog = None;
        self.import_result = None;
        self.apply_overlay = None;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
    }

    // ---- 快捷键动作与根视图按键捕获 -----------------------------------------

    /// `Ctrl+Shift+P`：展开 / 收起命令面板。
    pub(crate) fn on_open_palette_shortcut(
        &mut self,
        _: &OpenPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.open {
            self.close_palette(window, cx);
        } else {
            self.open_palette(window, cx);
        }
    }

    /// `F1`：打开 / 关闭帮助覆盖层。
    pub(crate) fn on_open_help_shortcut(
        &mut self,
        _: &OpenHelp,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.help_open {
            self.close_help(cx);
        } else {
            self.open_help(cx);
        }
    }

    /// 根视图捕获阶段按键：命令面板内 ↑↓ 选择；覆盖层打开时 Esc 关闭、导出对话框 Enter 主操作。
    pub(crate) fn on_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let plain = !event.keystroke.modifiers.modified();
        if self.palette.open {
            if plain && (key == "down" || key == "up") {
                let delta = if key == "down" { 1 } else { -1 };
                self.move_palette_selection(delta, cx);
                cx.stop_propagation();
            } else if key == "escape" {
                self.close_palette(window, cx);
                cx.stop_propagation();
            } else if plain && key == "enter" {
                self.confirm_palette(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // 左侧面板聚焦时「文件」标签页的树键盘导航（↑↓ 移动、←→ 折叠展开、Enter 打开、Home/End 首尾、PageUp/PageDown 翻页）。
        if plain
            && matches!(
                key,
                "up" | "down" | "left" | "right" | "enter" | "home" | "end" | "pageup" | "pagedown"
            )
            && matches!(&self.workspace, Workspace::Repo(state) if state.tab == LeftTab::Files)
            && self.panel_focus.is_focused(window)
            && self.handle_file_tree_key(key, cx)
        {
            cx.stop_propagation();
            return;
        }
        if key == "escape" {
            if self.blame_commit_menu.is_some() {
                self.close_blame_commit_menu_with_focus(window, cx);
                cx.stop_propagation();
                return;
            }
            self.close_top_overlay(cx);
            return;
        }
        if plain && key == "enter" && self.export_dialog.is_some() {
            self.handle_export_enter(cx);
            cx.stop_propagation();
        }
    }

    /// Esc：按优先级关闭最上层覆盖层。
    fn close_top_overlay(&mut self, cx: &mut Context<Self>) {
        if self.settings_open {
            self.close_settings(cx);
            cx.stop_propagation();
        } else if self.about_open {
            self.close_about(cx);
            cx.stop_propagation();
        } else if self.help_open {
            self.close_help(cx);
            cx.stop_propagation();
        } else if self.feedback_open {
            self.close_feedback(cx);
            cx.stop_propagation();
        } else if self.export_dialog.is_some() {
            self.close_export_dialog(cx);
            cx.stop_propagation();
        } else if self.import_result.is_some() {
            self.close_import_result(cx);
            cx.stop_propagation();
        } else if self.apply_overlay.is_some() {
            self.close_apply_overlay(cx);
            cx.stop_propagation();
        }
    }
}
