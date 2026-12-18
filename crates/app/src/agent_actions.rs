//! Agent 文件协议动作：导出 Review 包（包类型 / 源版本选择 -> 自动创建占位目标版本 ->
//! 人工确认修改计划 -> `export_package` -> 目录 / Prompt / 复制与打开目录）与
//! 导入 Agent Result（文件选择 -> `import_agent_result` -> 摘要对话框 -> 刷新版本栏与面板）。
//!
//! 所有 `rw-service` 调用都在后台线程执行，结果回到 UI 线程后按 generation 与会话纪元
//! 校验并丢弃过期结果（DECISIONS D-011）。

use std::path::PathBuf;
use std::process::Command;

use gpui::{AppContext as _, ClipboardItem, Context, PathPromptOptions};

use rw_service::{PackageKind, ReviewService, SessionId, Side, VersionId};

use crate::agent_job;
use crate::agent_model::{
    ExportDialogState, ExportDone, ExportPhase, ImportResultDialog, build_plan_view,
    export_explanation_lines, export_kind_label, prompt_line_count,
};
use crate::diff_job::JobError;
use crate::session_model::info_by_id;
use crate::version_actions::comparison_for_new_version;
use crate::workbench::{Workbench, Workspace};

impl Workbench {
    // ---- 导出 Review 包 -----------------------------------------------------

    /// 打开「导出 Review 包」对话框（默认修改任务包，源版本为当前选中版本）。
    pub(crate) fn open_export_dialog(&mut self, cx: &mut Context<Self>) {
        if let Err(message) = self.session_requirement() {
            self.set_status(message, true, cx);
            return;
        }
        let default_source = self
            .session_state_ref()
            .and_then(|state| {
                state
                    .version_model
                    .selected()
                    .or_else(|| match state.comparison.right() {
                        Side::Version(id) => Some(id),
                        _ => None,
                    })
            })
            .or_else(|| {
                self.session_state_ref()
                    .and_then(|state| state.version_model.infos().last())
                    .map(|info| info.id)
            });
        if default_source.is_none() {
            self.set_status("会话还没有版本：请先新建版本，再导出 Review 包", true, cx);
            return;
        }
        self.reset_extension_overlays();
        self.export_dialog = Some(ExportDialogState::new(default_source));
        tracing::info!(
            target: "workbench",
            "export dialog opened: source={:?}",
            default_source
        );
        cx.notify();
    }

    /// 关闭导出对话框并使在途导出任务失效。
    pub(crate) fn close_export_dialog(&mut self, cx: &mut Context<Self>) {
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.export_dialog = None;
        self.set_task("空闲", cx);
        tracing::info!(target: "workbench", "export dialog closed");
        cx.notify();
    }

    /// 切换导出包类型并回到配置阶段。
    pub(crate) fn select_export_kind(&mut self, kind: PackageKind, cx: &mut Context<Self>) {
        let Some(dialog) = self.export_dialog.as_mut() else {
            return;
        };
        if dialog.kind == kind {
            return;
        }
        dialog.select_kind(kind);
        tracing::info!(
            target: "workbench",
            "export kind changed: kind={}",
            export_kind_label(kind)
        );
        cx.notify();
    }

    /// 选择导出源版本（切换源版本会重置占位目标与旧计划）。
    pub(crate) fn select_export_source(&mut self, version_id: VersionId, cx: &mut Context<Self>) {
        let Some(dialog) = self.export_dialog.as_mut() else {
            return;
        };
        dialog.select_source(version_id);
        tracing::info!(
            target: "workbench",
            "export source changed: version={}",
            version_id
        );
        cx.notify();
    }

    /// 配置阶段主操作（按钮或 Enter）：修改任务先生成计划，评估请求直接导出。
    pub(crate) fn start_export_step(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.export_dialog.as_ref() else {
            return;
        };
        if dialog.phase != ExportPhase::Config {
            return;
        }
        let kind = dialog.kind;
        let Some(source_id) = dialog.source_version else {
            self.set_export_error("请选择导出源版本", cx);
            return;
        };
        let Some(source_label) = self.version_label_for(source_id) else {
            self.set_export_error("源版本不存在（可能已删除），请重新选择源版本", cx);
            return;
        };
        let placeholder = dialog.target_placeholder.clone();
        let (Some(session_id), Some(service)) =
            (self.current_session_id(), self.require_service(cx))
        else {
            return;
        };
        match kind {
            PackageKind::AssessmentRequest => {
                self.start_export_assessment_job(service, session_id, source_id, source_label, cx);
            }
            PackageKind::Modification => match placeholder {
                Some((target_id, target_label)) => {
                    self.start_build_plan_job(
                        service,
                        session_id,
                        source_id,
                        source_label,
                        target_id,
                        target_label,
                        cx,
                    );
                }
                None => {
                    self.start_create_placeholder_job(
                        service,
                        session_id,
                        source_id,
                        source_label,
                        cx,
                    );
                }
            },
        }
    }

    /// 修改任务：后台创建下一轮占位目标版本。
    fn start_create_placeholder_job(
        &mut self,
        service: ReviewService,
        session_id: SessionId,
        source_id: VersionId,
        source_label: String,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        let generation = self.session_jobs.export_generation;
        if let Some(dialog) = self.export_dialog.as_mut() {
            dialog.phase = ExportPhase::PreparingPlan;
            dialog.error = None;
        }
        self.set_task("创建占位版本…", cx);
        self.set_status(
            format!("正在为源版本 {source_label} 创建下一轮占位目标版本…"),
            false,
            cx,
        );
        tracing::info!(
            target: "workbench",
            "export placeholder create started: gen={} session={} source={}",
            generation,
            session_id,
            source_label
        );
        let label_for_job = source_label.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    agent_job::create_export_placeholder_job(
                        &service,
                        session_id,
                        source_id,
                        &label_for_job,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_export_placeholder_created(
                    generation,
                    epoch,
                    session_id,
                    source_id,
                    source_label,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 占位目标版本创建完成：保存占位版本、刷新版本栏并生成修改计划。
    #[allow(clippy::too_many_arguments)]
    fn on_export_placeholder_created(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        source_id: VersionId,
        source_label: String,
        result: Result<rw_service::Version, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.export_generation
            || !self.session_active_epoch(session_id, epoch)
            || self.export_dialog.is_none()
        {
            tracing::info!(
                target: "workbench",
                "export placeholder result dropped (stale): gen={} current={}",
                generation,
                self.session_jobs.export_generation
            );
            return;
        }
        match result {
            Ok(version) => {
                let target_id = version.id();
                let target_label = version.label().to_string();
                if let Some(dialog) = self.export_dialog.as_mut() {
                    dialog.target_placeholder = Some((target_id, target_label.clone()));
                    dialog.phase = ExportPhase::PreparingPlan;
                    dialog.error = None;
                }
                tracing::info!(
                    target: "workbench",
                    "export placeholder created: session={} source={} target={} label={}",
                    session_id,
                    source_label,
                    target_id,
                    target_label
                );
                self.reload_versions(Some(target_id), None, false, cx);
                let Some(service) = self.require_service(cx) else {
                    return;
                };
                self.start_build_plan_job(
                    service,
                    session_id,
                    source_id,
                    source_label,
                    target_id,
                    target_label,
                    cx,
                );
            }
            Err(JobError::Cancelled) => {
                self.restore_export_phase(ExportPhase::Config);
                self.set_task("空闲", cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                self.restore_export_phase(ExportPhase::Config);
                let text = format!("创建占位目标版本失败：{message}");
                self.set_export_error(&text, cx);
                tracing::warn!(
                    target: "workbench",
                    "export placeholder create failed: session={} error={}",
                    session_id,
                    message
                );
            }
        }
    }

    /// 修改任务：后台生成并保存修改计划（未确认）。
    #[allow(clippy::too_many_arguments)]
    fn start_build_plan_job(
        &mut self,
        service: ReviewService,
        session_id: SessionId,
        source_id: VersionId,
        source_label: String,
        target_id: VersionId,
        target_label: String,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        let generation = self.session_jobs.export_generation;
        if let Some(dialog) = self.export_dialog.as_mut() {
            dialog.phase = ExportPhase::PreparingPlan;
            dialog.error = None;
        }
        self.set_task("生成修改计划…", cx);
        self.set_status(
            format!("正在生成修改计划（版本 {source_label} → {target_label}）…"),
            false,
            cx,
        );
        tracing::info!(
            target: "workbench",
            "export plan build started: gen={} session={} source={} target={}",
            generation,
            session_id,
            source_label,
            target_label
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    agent_job::build_export_plan_job(&service, session_id, source_id, target_id)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_export_plan_built(
                    generation,
                    epoch,
                    session_id,
                    source_id,
                    source_label,
                    target_id,
                    target_label,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 修改计划生成完成：展示任务列表等待人工确认。
    #[allow(clippy::too_many_arguments)]
    fn on_export_plan_built(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        source_id: VersionId,
        source_label: String,
        target_id: VersionId,
        target_label: String,
        result: Result<rw_service::StoredPlan, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.export_generation
            || !self.session_active_epoch(session_id, epoch)
            || self.export_dialog.is_none()
        {
            tracing::info!(
                target: "workbench",
                "export plan result dropped (stale): gen={} current={}",
                generation,
                self.session_jobs.export_generation
            );
            return;
        }
        match result {
            Ok(stored) => {
                let plan_id = stored.id;
                let task_count = stored.plan.tasks().len();
                let view =
                    build_plan_view(&stored, source_id, &source_label, target_id, &target_label);
                if let Some(dialog) = self.export_dialog.as_mut() {
                    dialog.plan_view = Some(view);
                    dialog.phase = ExportPhase::ConfirmPlan;
                    dialog.error = None;
                }
                self.set_task("空闲", cx);
                self.set_status(
                    format!("修改计划已生成：{task_count} 个任务，请人工确认后导出"),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "export plan built: session={} plan_id={} source={} target={} tasks={}",
                    session_id,
                    plan_id,
                    source_label,
                    target_label,
                    task_count
                );
                cx.notify();
            }
            Err(JobError::Cancelled) => {
                self.restore_export_phase(ExportPhase::Config);
                self.set_task("空闲", cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                self.restore_export_phase(ExportPhase::Config);
                let text = format!("生成修改计划失败：{message}");
                self.set_export_error(&text, cx);
                tracing::warn!(
                    target: "workbench",
                    "export plan build failed: session={} error={}",
                    session_id,
                    message
                );
            }
        }
    }

    /// 评估请求包：后台直接导出。
    fn start_export_assessment_job(
        &mut self,
        service: ReviewService,
        session_id: SessionId,
        source_id: VersionId,
        source_label: String,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        let generation = self.session_jobs.export_generation;
        if let Some(dialog) = self.export_dialog.as_mut() {
            dialog.phase = ExportPhase::Exporting;
            dialog.error = None;
        }
        self.set_task("导出评估请求包…", cx);
        self.set_status("正在导出评估请求 Review 包…", false, cx);
        tracing::info!(
            target: "workbench",
            "export assessment package started: gen={} session={} source={}",
            generation,
            session_id,
            source_label
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    agent_job::export_assessment_package_job(&service, session_id, source_id)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_export_package_done(
                    generation,
                    epoch,
                    session_id,
                    PackageKind::AssessmentRequest,
                    source_label,
                    None,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 确认修改计划并由人工触发导出修改任务包。
    pub(crate) fn confirm_export_plan(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.export_dialog.as_ref() else {
            return;
        };
        if dialog.phase != ExportPhase::ConfirmPlan {
            return;
        }
        let Some(plan_view) = dialog.plan_view.clone() else {
            self.set_export_error("修改计划视图已失效，请返回重新生成", cx);
            return;
        };
        let Some(session_id) = self.current_session_id() else {
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        let generation = self.session_jobs.export_generation;
        if let Some(dialog) = self.export_dialog.as_mut() {
            dialog.phase = ExportPhase::Exporting;
            dialog.error = None;
            dialog.copied = false;
        }
        self.set_task("确认计划并导出…", cx);
        self.set_status(
            format!(
                "正在确认修改计划 #{} 并导出 Review 包（版本 {} → {}）…",
                plan_view.plan_id, plan_view.source_label, plan_view.target_label
            ),
            false,
            cx,
        );
        tracing::info!(
            target: "workbench",
            "export plan confirm started: gen={} session={} plan_id={} source={} target={}",
            generation,
            session_id,
            plan_view.plan_id,
            plan_view.source_label,
            plan_view.target_label
        );
        let source_label = plan_view.source_label.clone();
        let target_label = plan_view.target_label.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    agent_job::confirm_and_export_job(
                        &service,
                        session_id,
                        plan_view.plan_id,
                        plan_view.source_version,
                        plan_view.target_version,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_export_package_done(
                    generation,
                    epoch,
                    session_id,
                    PackageKind::Modification,
                    source_label,
                    Some(target_label),
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 导出完成（或失败）：更新对话框阶段并刷新状态。
    #[allow(clippy::too_many_arguments)]
    fn on_export_package_done(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        kind: PackageKind,
        source_label: String,
        target_label: Option<String>,
        result: Result<rw_service::ExportedReviewPackage, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.export_generation
            || !self.session_active_epoch(session_id, epoch)
            || self.export_dialog.is_none()
        {
            tracing::info!(
                target: "workbench",
                "export package result dropped (stale): gen={} current={}",
                generation,
                self.session_jobs.export_generation
            );
            return;
        }
        match result {
            Ok(package) => {
                let line_count = prompt_line_count(&package.prompt);
                let done = ExportDone {
                    package_id: package.package_id.clone(),
                    directory: package.directory.clone(),
                    prompt: package.prompt,
                    prompt_line_count: line_count,
                    kind,
                    source_label,
                    target_label,
                };
                let directory = package.directory.display().to_string();
                if let Some(dialog) = self.export_dialog.as_mut() {
                    dialog.phase = ExportPhase::Done;
                    dialog.done = Some(done);
                    dialog.plan_view = None;
                    dialog.error = None;
                    dialog.copied = false;
                }
                self.set_task("空闲", cx);
                self.set_status(
                    format!(
                        "已导出 Review 包：{}（{} 行 Prompt）→ {directory}",
                        package.package_id, line_count
                    ),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "export package done: session={} kind={} package_id={} directory={} prompt_lines={}",
                    session_id,
                    export_kind_label(kind),
                    package.package_id,
                    directory,
                    line_count
                );
                cx.notify();
            }
            Err(JobError::Cancelled) => {
                let back = if kind == PackageKind::Modification {
                    ExportPhase::ConfirmPlan
                } else {
                    ExportPhase::Config
                };
                self.restore_export_phase(back);
                self.set_task("空闲", cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                let back = if kind == PackageKind::Modification {
                    ExportPhase::ConfirmPlan
                } else {
                    ExportPhase::Config
                };
                self.restore_export_phase(back);
                let text = format!("导出 Review 包失败：{message}");
                self.set_export_error(&text, cx);
                tracing::warn!(
                    target: "workbench",
                    "export package failed: session={} kind={} error={}",
                    session_id,
                    export_kind_label(kind),
                    message
                );
            }
        }
    }

    /// 从修改计划确认阶段返回配置阶段（保留已创建的占位目标版本，重试时复用）。
    pub(crate) fn export_back_to_config(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.export_dialog.as_mut() else {
            return;
        };
        dialog.phase = ExportPhase::Config;
        dialog.error = None;
        tracing::info!(
            target: "workbench",
            "export dialog returned to config: placeholder={:?}",
            dialog.target_placeholder.as_ref().map(|(_, label)| label.clone())
        );
        cx.notify();
    }

    /// 导出对话框内按 Enter：执行当前阶段的主操作。
    pub(crate) fn handle_export_enter(&mut self, cx: &mut Context<Self>) {
        let phase = self.export_dialog.as_ref().map(|dialog| dialog.phase);
        match phase {
            Some(ExportPhase::Config) => self.start_export_step(cx),
            Some(ExportPhase::ConfirmPlan) => self.confirm_export_plan(cx),
            _ => {}
        }
    }

    /// 复制 Agent Prompt 到剪贴板（GPUI 剪贴板 API；与 prompt.md 逐字节相同）。
    pub(crate) fn copy_export_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self
            .export_dialog
            .as_ref()
            .and_then(|dialog| dialog.done.as_ref())
        else {
            return;
        };
        let prompt = done.prompt.clone();
        let package_id = done.package_id.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(prompt));
        if let Some(dialog) = self.export_dialog.as_mut() {
            dialog.copied = true;
        }
        tracing::info!(
            target: "workbench",
            "export prompt copied: package_id={}",
            package_id
        );
        self.set_status(
            format!("已复制 Agent Prompt 到剪贴板（包 {package_id}，与 prompt.md 相同）"),
            false,
            cx,
        );
        cx.notify();
    }

    /// 在资源管理器中打开导出的 Review 包目录。
    pub(crate) fn open_export_directory(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self
            .export_dialog
            .as_ref()
            .and_then(|dialog| dialog.done.as_ref())
        else {
            return;
        };
        let path = done.directory.clone();
        let displayed = path.display().to_string();
        match Command::new("explorer.exe").arg(&path).spawn() {
            Ok(_) => {
                tracing::info!(target: "workbench", "export directory opened: path={}", displayed);
                self.set_status(format!("已在资源管理器中打开：{displayed}"), false, cx);
            }
            Err(error) => {
                tracing::warn!(
                    target: "workbench",
                    "open export directory failed: path={} error={}",
                    displayed,
                    error
                );
                self.set_status(
                    format!("无法打开资源管理器：{error}（目录：{displayed}）"),
                    true,
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// 配置阶段展示的说明文本（供界面渲染使用）。
    pub(crate) fn export_explanation_for_dialog(&self, dialog: &ExportDialogState) -> Vec<String> {
        let source_label = dialog
            .source_version
            .and_then(|id| self.version_label_for(id))
            .unwrap_or_else(|| "（未选择）".to_string());
        let placeholder = dialog
            .target_placeholder
            .as_ref()
            .map(|(_, label)| label.as_str());
        export_explanation_lines(dialog.kind, &source_label, placeholder)
    }

    // ---- 导入 Agent Result --------------------------------------------------

    /// 打开文件选择框并在后台导入 Agent Result JSON。
    pub(crate) fn start_import_result(&mut self, cx: &mut Context<Self>) {
        if let Err(message) = self.session_requirement() {
            self.set_status(message, true, cx);
            return;
        }
        let Some(session_id) = self.current_session_id() else {
            return;
        };
        let epoch = self.session_jobs.session_epoch;
        self.reset_extension_overlays();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 Agent Result JSON 文件（results/agent-result.json）".into()),
        });
        tracing::info!(
            target: "workbench",
            "agent result import dialog opened: session={}",
            session_id
        );
        self.set_status("正在选择 Agent Result JSON 文件…", false, cx);
        cx.spawn(async move |this, cx| {
            let picked = receiver.await;
            let path = match picked {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => path,
                    None => {
                        let _ = this.update(cx, |this, cx| {
                            if this.session_active_epoch(session_id, epoch) {
                                this.set_status("已取消选择 Agent Result 文件", false, cx);
                            }
                        });
                        return;
                    }
                },
                Ok(Ok(None)) | Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.session_active_epoch(session_id, epoch) {
                            tracing::info!(target: "workbench", "agent result dialog cancelled");
                            this.set_status("已取消选择 Agent Result 文件", false, cx);
                        }
                    });
                    return;
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.session_active_epoch(session_id, epoch) {
                            tracing::warn!(
                                target: "workbench",
                                "agent result dialog failed: {error}"
                            );
                            this.set_status(format!("打开结果文件对话框失败：{error}"), true, cx);
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if !this.session_active_epoch(session_id, epoch) {
                    tracing::info!(
                        target: "workbench",
                        "agent result picked path dropped (stale session): session={}",
                        session_id
                    );
                    return;
                }
                this.import_result_from_path(path, epoch, cx);
            });
        })
        .detach();
    }

    /// 在后台导入指定路径的 Agent Result。
    fn import_result_from_path(&mut self, path: PathBuf, epoch: u64, cx: &mut Context<Self>) {
        let Some(session_id) = self.current_session_id() else {
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        let generation = self.session_jobs.import_generation;
        self.set_task("导入 Agent 结果…", cx);
        self.set_status(
            format!("正在导入 Agent 结果：{}…", path.display()),
            false,
            cx,
        );
        let path_for_log = path.display().to_string();
        tracing::info!(
            target: "workbench",
            "agent result import started: gen={} session={} path={}",
            generation,
            session_id,
            path_for_log
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    agent_job::import_agent_result_job(&service, session_id, &path)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_import_result_loaded(
                    generation,
                    epoch,
                    session_id,
                    &path_for_log,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 导入完成：展示摘要对话框并刷新版本栏 / Review 面板。
    fn on_import_result_loaded(
        &mut self,
        generation: u64,
        epoch: u64,
        session_id: SessionId,
        path: &str,
        result: Result<rw_service::AgentImportOutcome, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.import_generation
            || !self.session_active_epoch(session_id, epoch)
        {
            tracing::info!(
                target: "workbench",
                "agent result import dropped (stale): gen={} current={} session={}",
                generation,
                self.session_jobs.import_generation,
                session_id
            );
            return;
        }
        match result {
            Ok(outcome) => {
                let labels = self.current_version_label_map();
                let duplicate = outcome.duplicate;
                let package_id = outcome.package_id.clone();
                let version = outcome.version.clone();
                let warning_count = outcome.warnings.len();
                let dialog = ImportResultDialog::success(&outcome, &labels);
                self.import_result = Some(dialog);
                self.set_task("空闲", cx);
                let message = if duplicate {
                    format!("重复导入：包 {package_id} 的相同结果已存在，未重复应用")
                } else if let Some(version) = &version {
                    format!(
                        "已导入 Agent 结果：版本 {} 已更新（包 {package_id}，{warning_count} 条警告）",
                        version.label()
                    )
                } else {
                    format!("已导入 Agent 结果（包 {package_id}，{warning_count} 条警告）")
                };
                self.set_status(message.clone(), false, cx);
                tracing::info!(
                    target: "workbench",
                    "agent result imported: session={} path={} package_id={} duplicate={} version={:?} warnings={}",
                    session_id,
                    path,
                    package_id,
                    duplicate,
                    version.as_ref().map(|version| version.label().to_string()),
                    warning_count
                );
                if duplicate {
                    self.reload_versions(None, None, false, cx);
                    self.refresh_review_panel(cx);
                } else if let Some(version) = version {
                    let comparison = comparison_for_new_version(&version);
                    self.reload_versions(Some(version.id()), Some(comparison), true, cx);
                    self.refresh_review_panel(cx);
                } else {
                    self.refresh_review_panel(cx);
                }
                cx.notify();
            }
            Err(JobError::Cancelled) => {
                self.set_task("空闲", cx);
                self.set_status("已取消导入 Agent 结果", false, cx);
                cx.notify();
            }
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                tracing::warn!(
                    target: "workbench",
                    "agent result import failed: session={} path={} error={}",
                    session_id,
                    path,
                    message
                );
                self.import_result = Some(ImportResultDialog::failure(
                    std::path::Path::new(path),
                    &message,
                ));
                self.set_status(format!("导入 Agent 结果失败：{message}"), true, cx);
                cx.notify();
            }
        }
    }

    /// 关闭导入结果对话框。
    pub(crate) fn close_import_result(&mut self, cx: &mut Context<Self>) {
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.import_result = None;
        self.set_task("空闲", cx);
        tracing::info!(target: "workbench", "import result dialog closed");
        cx.notify();
    }

    // ---- 内部辅助 -----------------------------------------------------------

    /// 当前是否为会话模式（返回中文错误说明）。
    fn session_requirement(&self) -> Result<(), &'static str> {
        if matches!(self.workspace, Workspace::Session(_)) {
            Ok(())
        } else {
            Err("仅在会话模式可用（请先打开或新建 Review 会话）")
        }
    }

    fn current_session_id(&self) -> Option<SessionId> {
        self.current_session().map(|(id, _)| id)
    }

    fn version_label_for(&self, id: VersionId) -> Option<String> {
        self.session_state_ref()
            .and_then(|state| info_by_id(state.version_model.infos(), id))
            .map(|info| info.label.clone())
    }

    fn current_version_label_map(&self) -> std::collections::BTreeMap<VersionId, String> {
        self.version_label_map()
    }

    fn restore_export_phase(&mut self, phase: ExportPhase) {
        if let Some(dialog) = self.export_dialog.as_mut() {
            dialog.phase = phase;
        }
    }

    fn set_export_error(&mut self, message: &str, cx: &mut Context<Self>) {
        if let Some(dialog) = self.export_dialog.as_mut() {
            if dialog.phase != ExportPhase::ConfirmPlan {
                dialog.phase = ExportPhase::Config;
            }
            dialog.error = Some(message.to_string());
        }
        self.set_task("空闲", cx);
        self.set_status(message.to_string(), true, cx);
        cx.notify();
    }

    /// 关闭其他覆盖层并递增其代次（打开导出 / 导入对话框前调用）。
    fn reset_extension_overlays(&mut self) {
        self.help_open = false;
        self.about_open = false;
        self.palette.open = false;
        self.apply_overlay = None;
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.export_dialog = None;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.import_result = None;
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
    }
}
