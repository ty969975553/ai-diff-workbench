//! Apply 动作：预览（`plan_apply`）、审批门禁、执行（`execute_apply_preview`）、
//! Apply 历史（`list_apply_history`）与撤销（`undo_apply`）。
//!
//! 所有服务调用都在后台线程执行，结果回到 UI 线程后按 generation 与
//! 会话纪元校验并丢弃过期结果（DECISIONS D-011）。执行 Apply 前界面会明确说明审批或
//! 预检缺失项，并允许一键跳转到 Review 面板完成人工审批。

use std::collections::BTreeMap;

use gpui::{App, AppContext as _, Context};

use rw_service::{ApplyScope, SessionId, Side, VersionId};
use rw_ui_diff::HunkDecision;

use crate::apply_job;
use crate::apply_model::{
    ApplyDialogState, ApplyHistoryState, ApplyOverlay, HistoryNotice, build_apply_preview,
    build_apply_result, build_apply_scope, build_history_rows, format_undo_result,
};
use crate::diff_job::JobError;
use crate::session_model::info_by_id;
use crate::workbench::{Workbench, Workspace};

impl Workbench {
    // ---- 左侧列表勾选 / Hunk 决策读取 -------------------------------------

    /// 当前会话对比是否为可用于 Apply Hunk 范围的 `Original ↔ 版本`。
    pub(crate) fn session_apply_version(&self) -> Option<VersionId> {
        let Workspace::Session(state) = &self.workspace else {
            return None;
        };
        match (state.comparison.left(), state.comparison.right()) {
            (Side::Original, Side::Version(id)) => Some(id),
            _ => None,
        }
    }

    /// 切换文件时恢复 Hunk 决策：会话 `Original ↔ 版本` 对比优先取按版本记录的决策。
    pub(crate) fn restored_hunk_decisions(&self, path: &str) -> Vec<(String, HunkDecision)> {
        match self.session_apply_version() {
            Some(version_id) => self.session_hunk_decisions(version_id, path),
            None => self.decision_memory.get(path).cloned().unwrap_or_default(),
        }
    }

    /// 读取会话中按 `(版本, 路径)` 记录的历史 Hunk 决策（用于切换文件时恢复决策）。
    pub(crate) fn session_hunk_decisions(
        &self,
        version_id: VersionId,
        path: &str,
    ) -> Vec<(String, HunkDecision)> {
        match &self.workspace {
            Workspace::Session(state) => state
                .apply_hunks
                .get(&(version_id, path.to_string()))
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// 收集指定版本当前「已接受」的 Hunk（`路径 -> 稳定 Hunk ID 列表`）。
    ///
    /// 包含本会话内在 `Original ↔ 版本` 对比中切换文件后保留的决策，以及当前 DiffView 中
    /// 未写回内存表的实时决策（实时结果优先覆盖当前文件）。
    pub(crate) fn collect_accepted_hunks_for_version(
        &self,
        version_id: VersionId,
        cx: &App,
    ) -> BTreeMap<String, Vec<String>> {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let Workspace::Session(state) = &self.workspace else {
            return map;
        };
        for ((recorded_version, path), entries) in &state.apply_hunks {
            if *recorded_version != version_id {
                continue;
            }
            let accepted: Vec<String> = entries
                .iter()
                .filter(|(_, decision)| *decision == HunkDecision::Accepted)
                .map(|(id, _)| id.clone())
                .collect();
            if !accepted.is_empty() {
                map.insert(path.clone(), accepted);
            }
        }
        let live_eligible = matches!(state.comparison.left(), Side::Original)
            && state.comparison.right() == Side::Version(version_id);
        if live_eligible
            && let Some(current) = self.current.as_ref()
            && matches!(current.origin, crate::workbench::DiffOrigin::Session)
        {
            let live: Vec<String> = self
                .diff_view
                .read(cx)
                .model()
                .decisions()
                .iter()
                .filter(|(_, decision)| *decision == HunkDecision::Accepted)
                .map(|(id, _)| id.to_string())
                .collect();
            if live.is_empty() {
                map.remove(&current.path);
            } else {
                map.insert(current.path.clone(), live);
            }
        }
        map
    }

    /// 统计某版本当前已接受的 Hunk 总数（供范围按钮显示计数）。
    pub(crate) fn accepted_hunk_count_for(&self, version_id: VersionId, cx: &App) -> usize {
        let map = self.collect_accepted_hunks_for_version(version_id, cx);
        crate::apply_model::accepted_hunk_count(&map)
    }

    /// 切换左侧变更文件列表的 Apply 勾选状态。
    pub(crate) fn toggle_apply_file(&mut self, path: String, cx: &mut Context<Self>) {
        let checked = match &mut self.workspace {
            Workspace::Session(state) => {
                if state.selected_apply_files.contains(&path) {
                    state.selected_apply_files.remove(&path);
                    false
                } else {
                    state.selected_apply_files.insert(path.clone());
                    true
                }
            }
            _ => return,
        };
        let count = self
            .session_state_ref()
            .map(|state| state.selected_apply_files.len())
            .unwrap_or(0);
        tracing::info!(
            target: "workbench",
            "apply file selection toggled: path={} checked={} count={}",
            path,
            checked,
            count
        );
        if self.apply_dialog_is_open() {
            self.set_status(
                format!("Apply 选中文件：已勾选 {count} 个（点击「重新生成预览」刷新）：{path}"),
                false,
                cx,
            );
        } else {
            self.set_status(
                format!("Apply 选中文件：已勾选 {count} 个：{path}"),
                false,
                cx,
            );
        }
        cx.notify();
    }

    /// 清空左侧列表中所有 Apply 勾选文件。
    pub(crate) fn clear_apply_files(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.session_state_mut() else {
            return;
        };
        let previous = state.selected_apply_files.len();
        state.selected_apply_files.clear();
        tracing::info!(target: "workbench", "apply file selection cleared: previous={previous}");
        self.set_status("已清空 Apply 选中文件", false, cx);
        cx.notify();
    }

    // ---- Apply 对话框打开 / 关闭 / 选项 ------------------------------------

    /// 打开「应用到工作区」对话框（默认选中版本栏当前版本或右侧版本，范围整个版本，自动生成预览）。
    pub(crate) fn open_apply_dialog(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.workspace, Workspace::Session(_)) {
            self.set_status("仅在会话模式可应用到工作区", true, cx);
            return;
        }
        let Some((version_id, version_label)) = self.default_apply_version() else {
            self.set_status("会话还没有版本：请先新建版本，再应用到工作区", true, cx);
            return;
        };
        self.close_other_overlays();
        self.apply_overlay = Some(ApplyOverlay::Dialog(Box::new(ApplyDialogState::new(
            version_id,
            version_label.clone(),
        ))));
        tracing::info!(
            target: "workbench",
            "apply dialog opened: version={} label={}",
            version_id,
            version_label
        );
        self.refresh_apply_preview(cx);
    }

    /// 关闭 Apply 预览 / 历史覆盖层并使在途结果失效。
    pub(crate) fn close_apply_overlay(&mut self, cx: &mut Context<Self>) {
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.apply_overlay = None;
        self.set_task("空闲", cx);
        cx.notify();
    }

    /// 切换 Apply 目标版本并重新生成预览。
    pub(crate) fn select_apply_version(&mut self, version_id: VersionId, cx: &mut Context<Self>) {
        let Some(label) = self
            .session_state_ref()
            .and_then(|state| info_by_id(state.version_model.infos(), version_id))
            .map(|info| info.label.clone())
        else {
            return;
        };
        let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() else {
            return;
        };
        if dialog.version_id == version_id {
            return;
        }
        dialog.version_id = version_id;
        dialog.version_label = label.clone();
        dialog.result = None;
        dialog.preview = None;
        dialog.raw_preview = None;
        tracing::info!(
            target: "workbench",
            "apply target changed: version={} label={}",
            version_id,
            label
        );
        self.refresh_apply_preview(cx);
    }

    /// 切换 Apply 范围（整个版本 / 选中文件 / 已接受的 Hunk）并重新生成预览。
    pub(crate) fn select_apply_scope(
        &mut self,
        scope: crate::apply_model::ApplyScopeKind,
        cx: &mut Context<Self>,
    ) {
        let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() else {
            return;
        };
        dialog.scope = scope;
        dialog.result = None;
        dialog.preview = None;
        dialog.raw_preview = None;
        tracing::info!(
            target: "workbench",
            "apply scope changed: scope={}",
            scope.label()
        );
        self.refresh_apply_preview(cx);
    }

    /// 切换 Apply 范围并重新生成预览（供界面按钮调用，带版本校验）。
    pub(crate) fn request_apply_preview(&mut self, cx: &mut Context<Self>) {
        self.refresh_apply_preview(cx);
    }

    /// 返回「去审批」跳转所需的目标版本是否仍存在。
    fn default_apply_version(&self) -> Option<(VersionId, String)> {
        let state = self.session_state_ref()?;
        if let Some(selected) = state.version_model.selected_info() {
            return Some((selected.id, selected.label.clone()));
        }
        if let Side::Version(id) = state.comparison.right()
            && let Some(info) = info_by_id(state.version_model.infos(), id)
        {
            return Some((info.id, info.label.clone()));
        }
        let last = state.version_model.infos().last()?;
        Some((last.id, last.label.clone()))
    }

    fn apply_dialog_is_open(&self) -> bool {
        matches!(self.apply_overlay, Some(ApplyOverlay::Dialog(_)))
    }

    pub(crate) fn version_label_map(&self) -> BTreeMap<VersionId, String> {
        let mut labels = BTreeMap::new();
        if let Some(state) = self.session_state_ref() {
            for info in state.version_model.infos() {
                labels.insert(info.id, info.label.clone());
            }
        }
        labels
    }

    fn apply_context(
        &self,
    ) -> Option<(
        SessionId,
        u64,
        VersionId,
        String,
        crate::apply_model::ApplyScopeKind,
    )> {
        let ApplyOverlay::Dialog(dialog) = self.apply_overlay.as_ref()? else {
            return None;
        };
        let (session_id, _) = self.current_session()?;
        Some((
            session_id,
            self.session_jobs.session_epoch,
            dialog.version_id,
            dialog.version_label.clone(),
            dialog.scope,
        ))
    }

    // ---- Apply 预览 / 执行 -------------------------------------------------

    /// 在后台生成 Apply 计划与预检报告（参数非法时直接展示中文说明，不调用服务层）。
    pub(crate) fn refresh_apply_preview(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, epoch, version_id, version_label, scope_kind)) = self.apply_context()
        else {
            return;
        };
        let selected = self
            .session_state_ref()
            .map(|state| state.selected_apply_files.clone())
            .unwrap_or_default();
        let accepted = self.collect_accepted_hunks_for_version(version_id, cx);
        let scope: ApplyScope = match build_apply_scope(scope_kind, &selected, &accepted) {
            Ok(scope) => scope,
            Err(message) => {
                tracing::info!(
                    target: "workbench",
                    "apply preview rejected before planning: scope={} reason={}",
                    scope_kind.label(),
                    message
                );
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.loading = false;
                    dialog.error = Some(message.clone());
                    dialog.preview = None;
                    dialog.raw_preview = None;
                }
                self.set_task("空闲", cx);
                self.set_status(format!("无法生成 Apply 预览：{message}"), true, cx);
                cx.notify();
                return;
            }
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        let generation = self.session_jobs.apply_generation;
        if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
            dialog.loading = true;
            dialog.executing = false;
            dialog.error = None;
            dialog.preview = None;
            dialog.raw_preview = None;
            dialog.result = None;
        }
        self.set_task("生成 Apply 预览…", cx);
        self.set_status(
            format!(
                "正在生成 Apply 预览（版本 {version_label} · {}）…",
                scope_kind.label()
            ),
            false,
            cx,
        );
        tracing::info!(
            target: "workbench",
            "apply preview started: gen={} session={} version={} scope={}",
            generation,
            session_id,
            version_label,
            scope_kind.label()
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    apply_job::plan_apply_job(&service, session_id, version_id, scope)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_apply_preview_loaded(
                    generation,
                    epoch,
                    session_id,
                    version_label,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// Apply 预览加载完成：校验 generation / 会话纪元后更新对话框。
    fn on_apply_preview_loaded(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        version_label: String,
        result: Result<(rw_service::ApplyPlanPreview, rw_service::ReviewApproval), JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.apply_generation
            || !self.session_active_epoch(session_id, epoch)
            || !matches!(self.apply_overlay, Some(ApplyOverlay::Dialog(_)))
        {
            tracing::info!(
                target: "workbench",
                "apply preview dropped (stale): gen={} current={} session={}",
                generation,
                self.session_jobs.apply_generation,
                session_id
            );
            return;
        }
        match result {
            Ok((preview, approval)) => {
                let labels = self.version_label_map();
                let model = build_apply_preview(&preview, &approval, &version_label, &labels);
                let summary = model.summary_text();
                let blocking = model.blocking_count;
                let approval_ready = model.approval.ready;
                let file_count = model.rows.len();
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.loading = false;
                    dialog.error = None;
                    dialog.preview = Some(model);
                    dialog.raw_preview = Some(preview);
                }
                self.set_task("空闲", cx);
                self.set_status(format!("Apply 预览：{summary}"), false, cx);
                tracing::info!(
                    target: "workbench",
                    "apply preview loaded: session={} version={} files={} blocking={} approval_ready={}",
                    session_id,
                    version_label,
                    file_count,
                    blocking,
                    approval_ready
                );
                cx.notify();
            }
            Err(JobError::Cancelled) => {
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.loading = false;
                }
                self.set_task("空闲", cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.loading = false;
                    dialog.error = Some(message.clone());
                }
                self.set_task("空闲", cx);
                tracing::warn!(
                    target: "workbench",
                    "apply preview failed: session={} version={} error={}",
                    session_id,
                    version_label,
                    message
                );
                self.set_status(format!("生成 Apply 预览失败：{message}"), true, cx);
                cx.notify();
            }
        }
    }

    /// 执行 Apply：要求预览可用、预检全部通过且审批状态批准了目标版本。
    pub(crate) fn execute_apply(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, epoch, version_id, version_label, _)) = self.apply_context() else {
            return;
        };
        enum Ready {
            Execute(rw_service::ApplyPlanPreview),
            Blocked(String),
            Busy,
        }
        let ready = match self.apply_overlay.as_ref() {
            Some(ApplyOverlay::Dialog(dialog)) => {
                if dialog.executing || dialog.loading {
                    Ready::Busy
                } else if let Some(preview) = dialog.preview.as_ref() {
                    if !preview.has_changes() {
                        Ready::Blocked("该范围没有可应用的文件变更".to_string())
                    } else if !preview.preflight_ok() {
                        Ready::Blocked(format!(
                            "无法执行 Apply：预检阻塞 {} 个文件（外部修改 / 冲突 / 只读 / 占用等），请解决后重新生成预览",
                            preview.blocking_count
                        ))
                    } else if !preview.approval.ready {
                        Ready::Blocked(format!(
                            "无法执行 Apply：{}",
                            preview
                                .approval
                                .explanation
                                .clone()
                                .unwrap_or_else(|| "该版本尚未获得人工批准".to_string())
                        ))
                    } else if let Some(raw) = dialog.raw_preview.clone() {
                        Ready::Execute(raw)
                    } else {
                        Ready::Blocked("Apply 预览已失效，请重新生成预览".to_string())
                    }
                } else {
                    Ready::Blocked("请先生成 Apply 预览，再执行应用到工作区".to_string())
                }
            }
            _ => return,
        };
        let raw_preview = match ready {
            Ready::Execute(raw) => raw,
            Ready::Blocked(message) => {
                self.set_status(message, true, cx);
                return;
            }
            Ready::Busy => return,
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        let generation = self.session_jobs.apply_generation;
        if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
            dialog.executing = true;
            dialog.error = None;
        }
        self.set_task("执行 Apply…", cx);
        self.set_status(
            format!("正在将版本 {version_label} 应用到工作区（事务写入，不会执行 Git 写操作）…"),
            false,
            cx,
        );
        tracing::info!(
            target: "workbench",
            "apply execute started: gen={} session={} version={} files={}",
            generation,
            session_id,
            version_label,
            raw_preview.plan.changes.len()
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { apply_job::execute_apply_job(&service, raw_preview) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_apply_executed(generation, epoch, session_id, version_id, result, cx);
            });
        })
        .detach();
    }

    /// Apply 执行完成：校验 generation / 会话纪元，展示结果并刷新版本状态。
    fn on_apply_executed(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        version_id: VersionId,
        result: Result<rw_service::ApplyOutcome, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.apply_generation
            || !self.session_active_epoch(session_id, epoch)
        {
            tracing::info!(
                target: "workbench",
                "apply execute result dropped (stale): gen={} current={} session={}",
                generation,
                self.session_jobs.apply_generation,
                session_id
            );
            return;
        }
        match result {
            Ok(outcome) => {
                let labels = self.version_label_map();
                let view = build_apply_result(&outcome, &labels);
                let message = view.message.clone();
                let history_id = view.history_id;
                let file_count = view.file_lines.len();
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.executing = false;
                    dialog.error = None;
                    dialog.result = Some(view);
                }
                self.set_task("空闲", cx);
                self.set_status(
                    format!("{message}（未执行 Commit / Push / Reset / Checkout；可在 Apply 历史中撤销）"),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "apply executed: session={} version={} history_id={} files={}",
                    session_id,
                    version_id,
                    history_id,
                    file_count
                );
                self.reload_versions(Some(version_id), None, false, cx);
                cx.notify();
            }
            Err(JobError::Cancelled) => {
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.executing = false;
                }
                self.set_task("空闲", cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                if let Some(ApplyOverlay::Dialog(dialog)) = self.apply_overlay.as_mut() {
                    dialog.executing = false;
                    dialog.error = Some(format!("执行 Apply 失败：{message}"));
                }
                self.set_task("空闲", cx);
                tracing::warn!(
                    target: "workbench",
                    "apply execute failed: session={} version={} error={}",
                    session_id,
                    version_id,
                    message
                );
                self.set_status(format!("执行 Apply 失败：{message}"), true, cx);
                cx.notify();
            }
        }
    }

    /// 关闭 Apply 对话框并跳到 Review 面板，选中目标版本以便人工推进审批与批准。
    pub(crate) fn open_approval_panel_for_apply(
        &mut self,
        version_id: VersionId,
        cx: &mut Context<Self>,
    ) {
        let label = self
            .session_state_ref()
            .and_then(|state| info_by_id(state.version_model.infos(), version_id))
            .map(|info| info.label.clone());
        let Some(label) = label else {
            self.set_status("目标版本已不存在，无法打开审批面板", true, cx);
            return;
        };
        self.close_apply_overlay(cx);
        self.review_panel_visible = true;
        self.select_version_chip(version_id, cx);
        tracing::info!(
            target: "workbench",
            "apply approval handoff: version={} label={}",
            version_id,
            label
        );
        self.set_status(
            format!(
                "已在 Review 面板选中版本 {label}：请推进审批到「人工审查中」并点击「批准此版本」，再重新打开「应用到工作区」"
            ),
            false,
            cx,
        );
        cx.notify();
    }

    // ---- Apply 历史与撤销 ---------------------------------------------------

    /// 打开 Apply 历史视图并读取会话历史记录。
    pub(crate) fn open_apply_history(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.workspace, Workspace::Session(_)) {
            self.set_status("仅在会话模式可查看 Apply 历史", true, cx);
            return;
        }
        self.close_other_overlays();
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.apply_overlay = Some(ApplyOverlay::History(Box::new(ApplyHistoryState {
            loading: true,
            ..ApplyHistoryState::default()
        })));
        tracing::info!(target: "workbench", "apply history opened");
        self.reload_apply_history(cx);
    }

    /// 在后台重新读取 Apply 历史（保持当前提示与确认状态）。
    pub(crate) fn reload_apply_history(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, _)) = self.current_session() else {
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        let generation = self.session_jobs.history_generation;
        if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
            history.loading = true;
            history.error = None;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { apply_job::list_apply_history_job(&service, session_id) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_apply_history_loaded(generation, epoch, session_id, result, cx);
            });
        })
        .detach();
    }

    /// Apply 历史加载完成。
    fn on_apply_history_loaded(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        result: Result<Vec<rw_service::StoredApplyRecord>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.history_generation
            || !self.session_active_epoch(session_id, epoch)
        {
            tracing::info!(
                target: "workbench",
                "apply history dropped (stale): gen={} current={} session={}",
                generation,
                self.session_jobs.history_generation,
                session_id
            );
            return;
        }
        match result {
            Ok(records) => {
                let labels = self.version_label_map();
                let rows = build_history_rows(&records, &labels);
                let count = rows.len();
                if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
                    history.rows = rows;
                    history.loading = false;
                    history.error = None;
                }
                tracing::info!(
                    target: "workbench",
                    "apply history loaded: session={} records={}",
                    session_id,
                    count
                );
                cx.notify();
            }
            Err(JobError::Cancelled) => {
                if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
                    history.loading = false;
                }
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
                    history.loading = false;
                    history.error = Some(message.clone());
                }
                tracing::warn!(
                    target: "workbench",
                    "apply history load failed: session={} error={}",
                    session_id,
                    message
                );
                self.set_status(format!("读取 Apply 历史失败：{message}"), true, cx);
                cx.notify();
            }
        }
    }

    /// 点击「撤销」：进入二次确认状态。
    pub(crate) fn request_undo_apply(&mut self, history_id: i64, cx: &mut Context<Self>) {
        if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
            history.confirm_undo = Some(history_id);
            history.notice = None;
            cx.notify();
        }
    }

    /// 取消撤销二次确认。
    pub(crate) fn cancel_undo_apply(&mut self, cx: &mut Context<Self>) {
        if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
            history.confirm_undo = None;
            cx.notify();
        }
    }

    /// 确认撤销：后台调用 `undo_apply`。
    pub(crate) fn confirm_undo_apply(&mut self, history_id: i64, cx: &mut Context<Self>) {
        let Some((session_id, _)) = self.current_session() else {
            return;
        };
        if !matches!(self.apply_overlay, Some(ApplyOverlay::History(_))) {
            return;
        }
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        let generation = self.session_jobs.history_generation;
        if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
            history.undoing = Some(history_id);
            history.confirm_undo = None;
            history.notice = None;
        }
        self.set_task("撤销 Apply…", cx);
        self.set_status(format!("正在撤销 Apply #{history_id}…"), false, cx);
        tracing::info!(
            target: "workbench",
            "apply undo started: gen={} session={} history_id={}",
            generation,
            session_id,
            history_id
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { apply_job::undo_apply_job(&service, history_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_apply_undone(generation, epoch, session_id, history_id, result, cx);
            });
        })
        .detach();
    }

    /// 撤销完成：展示恢复文件列表并刷新历史。
    fn on_apply_undone(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        history_id: i64,
        result: Result<rw_service::UndoOutcome, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.history_generation
            || !self.session_active_epoch(session_id, epoch)
        {
            tracing::info!(
                target: "workbench",
                "apply undo result dropped (stale): gen={} current={} session={}",
                generation,
                self.session_jobs.history_generation,
                session_id
            );
            return;
        }
        match result {
            Ok(outcome) => {
                let text = format_undo_result(&outcome);
                if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
                    history.undoing = None;
                    history.notice = Some(HistoryNotice {
                        text: text.clone(),
                        is_error: false,
                    });
                }
                self.set_task("空闲", cx);
                self.set_status(text.clone(), false, cx);
                tracing::info!(
                    target: "workbench",
                    "apply undone: session={} history_id={} restored={} text={:?}",
                    session_id,
                    history_id,
                    outcome.report.restored_files.len(),
                    text
                );
                self.reload_apply_history(cx);
            }
            Err(JobError::Cancelled) => {
                if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
                    history.undoing = None;
                }
                self.set_task("空闲", cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                let text = format!("撤销 Apply #{history_id} 失败：{message}");
                if let Some(ApplyOverlay::History(history)) = self.apply_overlay.as_mut() {
                    history.undoing = None;
                    history.notice = Some(HistoryNotice {
                        text: text.clone(),
                        is_error: true,
                    });
                }
                self.set_task("空闲", cx);
                self.set_status(text, true, cx);
                tracing::warn!(
                    target: "workbench",
                    "apply undo failed: session={} history_id={} error={}",
                    session_id,
                    history_id,
                    message
                );
                cx.notify();
            }
        }
    }

    /// 关闭其它覆盖层（打开 Apply / 导出 / 导入 / 命令面板前调用）。
    fn close_other_overlays(&mut self) {
        self.export_dialog = None;
        self.import_result = None;
        self.help_open = false;
        self.about_open = false;
        self.palette.open = false;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
    }
}
