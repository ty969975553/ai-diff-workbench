//! 版本栏动作：新建版本（Original / 选中版本）、复制、删除（未应用 + 二次确认）、
//! 编辑说明、打开物化目录、回收物化目录修改为新轮次。
//!
//! 所有版本变更通过 `rw-service` 在后台执行；成功后重新读取版本列表并刷新对比。
//! 表单使用 `Workbench::version_input` 单行输入框（Enter 提交）。

use std::path::PathBuf;
use std::process::Command;

use gpui::{AppContext as _, ClipboardItem, Context, Window};

use rw_service::{
    ReviewService, ServiceError, SessionId, Side, Version, VersionId, VersionParent, VersionSource,
};

use crate::session_job;
use crate::session_model::{ComparisonChoice, version_infos};
use crate::workbench::{VersionForm, Workbench, Workspace};

/// 版本操作后台任务的结果。
enum VersionJobResult {
    /// 新建 / 复制 / 回收轮次创建的版本。
    Created(Version),
    /// 修改说明后的版本。
    Described(Version),
    /// 已删除的版本。
    Deleted(Version),
    /// 版本物化目录路径。
    Directory(PathBuf),
}

impl Workbench {
    // ---- 表单打开 / 取消 / 提交 -------------------------------------------

    /// 展开「基于 Original 新建版本」表单并聚焦说明输入框。
    pub(crate) fn open_new_version_from_original(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_version_form(VersionParent::Base, "Original".to_string(), window, cx);
    }

    /// 展开「基于选中版本新建版本」表单并聚焦说明输入框。
    pub(crate) fn open_new_version_from_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, label)) = self.selected_version() else {
            self.set_status("请先选中一个版本", true, cx);
            return;
        };
        self.open_new_version_form(
            VersionParent::Version { version_id: id },
            format!("版本 {label}"),
            window,
            cx,
        );
    }

    fn open_new_version_form(
        &mut self,
        parent: VersionParent,
        parent_label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_version_form(
            Some(VersionForm::NewVersion {
                parent,
                parent_label: parent_label.clone(),
            }),
            cx,
        );
        self.focus_version_input("", window, cx);
        tracing::info!(
            target: "workbench",
            "new version form opened: parent={}",
            parent_label
        );
    }

    /// 展开「编辑版本说明」表单并预填当前说明。
    pub(crate) fn open_version_description_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, label, description)) = self.selected_version_details() else {
            self.set_status("请先选中一个版本", true, cx);
            return;
        };
        self.set_version_form(
            Some(VersionForm::EditDescription {
                version_id: id,
                label: label.clone(),
            }),
            cx,
        );
        self.focus_version_input(&description, window, cx);
        tracing::info!(
            target: "workbench",
            "edit version description form opened: version={}",
            label
        );
    }

    /// 展开删除版本确认表单（仅未应用版本可删除）。
    pub(crate) fn open_version_delete_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(chip) = self
            .session_state()
            .and_then(|state| state.version_model.selected_chip().cloned())
        else {
            self.set_status("请先选中一个版本", true, cx);
            return;
        };
        if !chip.deletable {
            self.set_status(
                format!("版本 {} 已应用，不能删除（仅未应用版本可删除）", chip.label),
                true,
                cx,
            );
            return;
        }
        let label = chip.label.clone();
        self.set_version_form(
            Some(VersionForm::DeleteConfirm {
                version_id: chip.id,
                label: label.clone(),
            }),
            cx,
        );
        tracing::info!(
            target: "workbench",
            "delete version confirm opened: version={}",
            label
        );
    }

    /// 取消当前版本表单。
    pub(crate) fn cancel_version_form(&mut self, cx: &mut Context<Self>) {
        self.set_version_form(None, cx);
    }

    /// 提交当前版本表单（输入框 Enter 或表单按钮）。
    pub(crate) fn submit_version_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.session_state().and_then(|state| state.form.clone()) else {
            return;
        };
        let value = self.version_input.read(cx).value().trim().to_string();
        self.set_version_form(None, cx);
        match form {
            VersionForm::NewVersion { parent, .. } => {
                let description = if value.is_empty() {
                    "人工创建版本".to_string()
                } else {
                    value
                };
                self.run_version_job(
                    "新建版本",
                    move |service, session_id| {
                        session_job::create_version_job(service, session_id, parent, &description)
                            .map(VersionJobResult::Created)
                            .map_err(|error| to_service_error(error, "新建版本失败"))
                    },
                    cx,
                );
            }
            VersionForm::EditDescription { version_id, label } => {
                tracing::info!(
                    target: "workbench",
                    "editing version description: version={}",
                    label
                );
                self.run_version_job(
                    "编辑版本说明",
                    move |service, session_id| {
                        session_job::describe_version_job(service, session_id, version_id, &value)
                            .map(VersionJobResult::Described)
                            .map_err(|error| to_service_error(error, "编辑说明失败"))
                    },
                    cx,
                );
            }
            VersionForm::DeleteConfirm { version_id, label } => {
                tracing::info!(
                    target: "workbench",
                    "deleting version confirmed: version={}",
                    label
                );
                self.run_version_job(
                    "删除版本",
                    move |service, session_id| {
                        session_job::delete_version_job(service, session_id, version_id)
                            .map(VersionJobResult::Deleted)
                            .map_err(|error| to_service_error(error, "删除版本失败"))
                    },
                    cx,
                );
            }
        }
    }

    /// 复制选中的版本为新根版本。
    pub(crate) fn copy_selected_version(&mut self, cx: &mut Context<Self>) {
        let Some((id, label)) = self.selected_version() else {
            self.set_status("请先选中一个版本", true, cx);
            return;
        };
        tracing::info!(
            target: "workbench",
            "copying version: source={}",
            label
        );
        self.run_version_job(
            "复制版本",
            move |service, session_id| {
                session_job::copy_version_job(service, session_id, id, None)
                    .map(VersionJobResult::Created)
                    .map_err(|error| to_service_error(error, "复制版本失败"))
            },
            cx,
        );
    }

    /// 回收选中版本物化目录的修改为新轮次版本。
    pub(crate) fn ingest_selected_version(&mut self, cx: &mut Context<Self>) {
        let Some((id, label)) = self.selected_version() else {
            self.set_status("请先选中一个版本", true, cx);
            return;
        };
        tracing::info!(
            target: "workbench",
            "ingesting version directory: version={}",
            label
        );
        self.run_version_job(
            "回收目录修改",
            move |service, session_id| {
                session_job::ingest_round_job(service, session_id, id)
                    .map(VersionJobResult::Created)
                    .map_err(|error| to_service_error(error, "回收目录修改失败"))
            },
            cx,
        );
    }

    /// 在后台读取选中版本的物化目录，随后复制路径并打开资源管理器。
    pub(crate) fn open_selected_version_directory(&mut self, cx: &mut Context<Self>) {
        let Some((id, label)) = self.selected_version() else {
            self.set_status("请先选中一个版本", true, cx);
            return;
        };
        tracing::info!(
            target: "workbench",
            "opening version directory: version={}",
            label
        );
        self.run_version_job(
            "读取版本目录",
            move |service, session_id| {
                session_job::version_directory_job(service, session_id, id)
                    .map(VersionJobResult::Directory)
                    .map_err(|error| to_service_error(error, "读取版本目录失败"))
            },
            cx,
        );
    }

    // ---- 内部辅助 ---------------------------------------------------------

    /// 聚焦版本说明输入框并设置初值。
    fn focus_version_input(&mut self, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.version_input.clone();
        let value = initial.to_string();
        input.update(cx, |state, cx| {
            state.set_value(value.as_str(), window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    fn session_state(&self) -> Option<&crate::workbench::SessionState> {
        match &self.workspace {
            Workspace::Session(state) => Some(state),
            _ => None,
        }
    }

    fn selected_version(&self) -> Option<(VersionId, String)> {
        let state = self.session_state()?;
        let info = state.version_model.selected_info()?;
        Some((info.id, info.label.clone()))
    }

    fn selected_version_details(&self) -> Option<(VersionId, String, String)> {
        let state = self.session_state()?;
        let info = state.version_model.selected_info()?;
        Some((info.id, info.label.clone(), info.description.clone()))
    }

    /// 启动一个版本操作后台任务（带 generation 守卫）。
    fn run_version_job<F>(&mut self, task_label: &'static str, job: F, cx: &mut Context<Self>)
    where
        F: FnOnce(&ReviewService, SessionId) -> Result<VersionJobResult, ServiceError>
            + Send
            + 'static,
    {
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let Some((session_id, _)) = self.current_session() else {
            return;
        };
        let generation = self.next_session_action_generation();
        self.set_task(task_label, cx);
        self.set_status(format!("正在{task_label}…"), false, cx);
        tracing::info!(
            target: "workbench",
            "version job started: gen={} task={} session={}",
            generation,
            task_label,
            session_id
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { job(&service, session_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_version_job_done(generation, session_id, task_label, result, cx);
            });
        })
        .detach();
    }

    /// 版本操作完成：根据结果刷新版本列表与对比。
    fn on_version_job_done(
        &mut self,
        generation: u64,
        session_id: SessionId,
        task_label: &'static str,
        result: Result<VersionJobResult, ServiceError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.action_generation {
            tracing::info!(
                target: "workbench",
                "version job result dropped (stale generation): gen={} current={}",
                generation,
                self.session_jobs.action_generation
            );
            return;
        }
        let active = matches!(&self.workspace, Workspace::Session(state) if state.session.id() == session_id);
        if !active {
            return;
        }
        match result {
            Ok(VersionJobResult::Created(version)) => {
                let id = version.id();
                let label = version.label().to_string();
                let description = version.description().to_string();
                tracing::info!(
                    target: "workbench",
                    "version created: session={} label={} description={:?}",
                    session_id,
                    label,
                    description
                );
                self.set_status(format!("已创建版本 {label}：{description}"), false, cx);
                let comparison = comparison_for_new_version(&version);
                self.reload_versions(Some(id), Some(comparison), true, cx);
            }
            Ok(VersionJobResult::Described(version)) => {
                let id = version.id();
                let label = version.label().to_string();
                tracing::info!(
                    target: "workbench",
                    "version described: session={} label={}",
                    session_id,
                    label
                );
                self.set_status(format!("已更新版本 {label} 的说明"), false, cx);
                self.reload_versions(Some(id), None, false, cx);
            }
            Ok(VersionJobResult::Deleted(version)) => {
                let label = version.label().to_string();
                tracing::info!(
                    target: "workbench",
                    "version deleted: session={} label={}",
                    session_id,
                    label
                );
                self.set_status(format!("已删除版本 {label}"), false, cx);
                self.reload_versions(None, None, true, cx);
            }
            Ok(VersionJobResult::Directory(path)) => {
                self.on_version_directory_ready(&path, cx);
            }
            Err(ServiceError::Cancelled) => {
                self.set_task("空闲", cx);
            }
            Err(error) => {
                self.set_task("空闲", cx);
                tracing::warn!(
                    target: "workbench",
                    "version job failed: task={} error={}",
                    task_label,
                    error
                );
                self.set_status(format!("{task_label}失败：{error}"), true, cx);
            }
        }
    }

    /// 版本目录读取完成：复制路径到剪贴板并打开资源管理器。
    fn on_version_directory_ready(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let path_text = path.display().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(path_text.clone()));
        let opened = Command::new("explorer.exe").arg(path).spawn();
        self.set_task("空闲", cx);
        match opened {
            Ok(_) => {
                tracing::info!(
                    target: "workbench",
                    "version directory opened: path={}",
                    path_text
                );
                self.set_status(
                    format!("版本目录：{path_text}（路径已复制，已在资源管理器中打开）"),
                    false,
                    cx,
                );
            }
            Err(error) => {
                tracing::warn!(
                    target: "workbench",
                    "open explorer failed: path={} error={}",
                    path_text,
                    error
                );
                self.set_status(
                    format!("版本目录：{path_text}（路径已复制；无法打开资源管理器：{error}）"),
                    true,
                    cx,
                );
            }
        }
    }

    /// 后台重新读取版本列表；按需更新选中芯片、对比端与 Diff。
    pub(crate) fn reload_versions(
        &mut self,
        preferred_selection: Option<VersionId>,
        preferred_comparison: Option<(Side, Side)>,
        reload_diff: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((session_id, _)) = self.current_session() else {
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let generation = self.next_session_bundle_generation();
        self.set_task("刷新版本…", cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { session_job::load_versions(&service, session_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_versions_reloaded(
                    generation,
                    session_id,
                    preferred_selection,
                    preferred_comparison,
                    reload_diff,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 版本列表重新加载完成。
    #[allow(clippy::too_many_arguments)]
    fn on_versions_reloaded(
        &mut self,
        generation: u64,
        session_id: SessionId,
        preferred_selection: Option<VersionId>,
        preferred_comparison: Option<(Side, Side)>,
        reload_diff: bool,
        result: Result<Vec<Version>, crate::diff_job::JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.bundle_generation {
            return;
        }
        match result {
            Ok(versions) => {
                let count = versions.len();
                let current_file = match &mut self.workspace {
                    Workspace::Session(state) if state.session.id() == session_id => {
                        state.versions = versions;
                        let infos = version_infos(&state.versions);
                        state.version_model.reload(infos);
                        if let Some(selection) = preferred_selection {
                            state.version_model.select(Some(selection));
                        }
                        if let Some((left, right)) = preferred_comparison {
                            state.comparison = ComparisonChoice::new(left, right);
                        }
                        state.comparison.reconcile(state.version_model.infos());
                        state.form = None;
                        state.side_selector = None;
                        Some(state.selected_file.clone())
                    }
                    _ => None,
                };
                let Some(current_file) = current_file else {
                    return;
                };
                tracing::info!(
                    target: "workbench",
                    "versions reloaded: session={} count={}",
                    session_id,
                    count
                );
                self.maybe_relocate_for_round_change(cx);
                self.push_review_panel_data(cx);
                if reload_diff {
                    self.load_session_changed(current_file, true, cx);
                } else {
                    self.set_task("空闲", cx);
                    cx.notify();
                }
            }
            Err(crate::diff_job::JobError::Cancelled) => self.set_task("空闲", cx),
            Err(crate::diff_job::JobError::Message(message)) => {
                self.set_task("空闲", cx);
                tracing::warn!(target: "workbench", "reload versions failed: {}", message);
                self.set_status(format!("刷新版本列表失败：{message}"), true, cx);
            }
        }
    }
}

/// 新版本创建后的默认对比：复制版本对比 Original；其余对比其父版本（Base => Original）。
pub(crate) fn comparison_for_new_version(version: &Version) -> (Side, Side) {
    let right = Side::Version(version.id());
    if matches!(version.source(), VersionSource::Copy { .. }) {
        return (Side::Original, right);
    }
    let left = match version.parent() {
        VersionParent::Base => Side::Original,
        VersionParent::Version { version_id } => Side::Version(version_id),
    };
    (left, right)
}

/// 把版本任务错误转换为 `ServiceError`（保留中文错误消息；取消保持 Cancelled）。
fn to_service_error(error: crate::diff_job::JobError, context: &str) -> ServiceError {
    match error {
        crate::diff_job::JobError::Cancelled => ServiceError::Cancelled,
        crate::diff_job::JobError::Message(message) => {
            ServiceError::invalid(format!("{context}：{message}"))
        }
    }
}
