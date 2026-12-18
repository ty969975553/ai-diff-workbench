//! 会话相关动作：启动服务、启动恢复报告、会话选择器、新建 / 打开 / 关闭会话、
//! 对比端切换、对比变更列表与文件对 Diff 加载。
//!
//! 所有 `rw-service` 调用都通过 `cx.background_spawn` 在后台线程执行；
//! 每个任务带 generation 编号，结果回到 UI 线程时若已过期就直接丢弃（DECISIONS D-011）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{AppContext as _, Context, Window};

use rw_service::{
    RecoveryAction, ReviewService, SessionId, Side, StartupRecoveryReport, VersionId,
};

use crate::cli::LaunchMode;
use crate::diff_job::JobError;
use crate::review_model::ReviewState;
use crate::session_job::{self, SessionBundle, StartupLoaded};
use crate::session_model::{
    ComparisonChoice, ComparisonPreset, SideSlot, VersionModel, side_label, version_infos,
};
use crate::workbench::{
    ApplyPrepared, DiffOrigin, SessionState, VersionForm, Workbench, Workspace,
};
use rw_service::ChangedKind;

impl Workbench {
    // ---- 应用服务启动 -----------------------------------------------------

    /// 在后台打开 `ReviewService`（必要时继续生成 `--demo-review` 演示数据），
    /// 并通过频道轮询把进度显示在状态栏 / 任务状态中。
    pub(crate) fn start_service_task(&mut self, cx: &mut Context<Self>) {
        let generation = self.app.service_generation;
        let data_dir = self.app.data_dir.clone();
        let launch = self.app.launch.clone();
        let demo_dir = match &self.app.launch {
            LaunchMode::DemoReview(dir) => Some(dir.clone()),
            _ => None,
        };
        let (tx, rx) = mpsc::channel::<String>();
        cx.spawn(async move |this, cx| {
            let job = cx.background_spawn(async move {
                // git config 解析放在后台：窗口先出现，且 git.exe 隐藏控制台窗口不闪黑框。
                let human_name = crate::app_env::resolve_human_name_for_launch(&launch);
                let progress = move |message: &str| {
                    let _ = tx.send(message.to_string());
                };
                session_job::open_service(&data_dir, &human_name, demo_dir.as_deref(), &progress)
            });
            loop {
                while let Ok(message) = rx.try_recv() {
                    let _ = this.update(cx, |this, cx| {
                        this.on_startup_progress(&message, cx);
                    });
                }
                if job.is_ready() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
            }
            let result = job.await;
            let _ = this.update(cx, |this, cx| this.on_service_ready(generation, result, cx));
        })
        .detach();
    }

    /// 启动阶段进度（演示数据生成）。
    fn on_startup_progress(&mut self, message: &str, cx: &mut Context<Self>) {
        tracing::info!(target: "workbench", "startup progress: {}", message);
        self.session_jobs.progress = Some(message.to_string());
        self.task_state = format!("演示数据：{message}");
        self.status_message = format!("正在生成演示数据：{message}");
        self.status_is_error = false;
        cx.notify();
    }

    /// 应用服务打开完成：记录恢复报告、显示启动状态并继续启动流程。
    fn on_service_ready(
        &mut self,
        generation: u64,
        result: Result<StartupLoaded, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.app.service_generation {
            tracing::info!(
                target: "workbench",
                "service open result dropped (stale generation): gen={} current={}",
                generation,
                self.app.service_generation
            );
            return;
        }
        match result {
            Ok(loaded) => {
                let StartupLoaded {
                    service,
                    data_dir,
                    human_name,
                    recovery,
                    demo,
                } = loaded;
                let summary = recovery_summary(&recovery);
                log_recovery(&data_dir, &human_name, &recovery, &summary);
                self.app.service = Some(service);
                self.app.data_dir = data_dir.clone();
                self.app.human_name = human_name;
                self.app.recovery_badge = recovery_badge(&recovery);
                self.app.startup_recovery_summary = summary.clone();
                self.session_jobs.progress = None;
                self.set_task("空闲", cx);
                self.continue_after_service_ready(demo, &summary, cx);
            }
            Err(message) => {
                tracing::warn!(target: "workbench", "service open failed: {}", message);
                self.app.service_error = Some(message.clone());
                self.session_jobs.progress = None;
                self.set_task("空闲", cx);
                self.set_status(message, true, cx);
            }
        }
    }

    /// 服务就绪后按启动模式继续（演示会话 / 仓库 / 欢迎页）。
    fn continue_after_service_ready(
        &mut self,
        demo: Option<Result<crate::demo_seed::DemoSeedReport, String>>,
        summary: &str,
        cx: &mut Context<Self>,
    ) {
        let launch = self.app.launch.clone();
        if let Some(demo_result) = demo {
            match demo_result {
                Ok(report) => {
                    tracing::info!(
                        target: "workbench",
                        "demo data seeded: repo={} session={} versions=A,A2,B,B2 annotations={} assessments=1 assessment_warnings={} ids={:?}",
                        report.repo_root.display(),
                        report.session_id,
                        report.annotation_count,
                        report.assessment_warnings.len(),
                        (report.version_a, report.version_b, report.version_b_round)
                    );
                    self.pending_session_file = report.preferred_file.clone();
                    self.pending_selected_annotation = Some(report.pricing_annotation);
                    self.pending_review_warnings = report
                        .assessment_warnings
                        .iter()
                        .cloned()
                        .collect::<std::collections::BTreeMap<_, _>>();
                    self.set_status(
                        format!(
                            "演示数据已生成：4 个版本、{} 条批注、1 条 AI 评估（含 {} 条校验警告），正在打开会话…",
                            report.annotation_count,
                            report.assessment_warnings.len()
                        ),
                        false,
                        cx,
                    );
                    let preferred = (Side::Original, Side::Version(report.version_a_round));
                    self.open_session_by_id(report.session_id, Some(preferred), cx);
                }
                Err(message) => {
                    tracing::warn!(target: "workbench", "demo seed failed: {}", message);
                    self.set_status(message, true, cx);
                }
            }
            return;
        }
        if let LaunchMode::OpenFile { path, mode } = launch {
            self.open_file_from_external(path, mode, cx);
            return;
        }
        if let LaunchMode::Repo(path) = launch {
            self.open_repository(path, cx);
            return;
        }
        if matches!(self.workspace, Workspace::Welcome) {
            self.set_status(
                format!(
                    "就绪 · 数据目录 {} · {summary}",
                    self.app.data_dir.display()
                ),
                false,
                cx,
            );
        }
    }

    // ---- 通用服务访问 -----------------------------------------------------

    /// 取得应用服务句柄；服务不可用时在状态栏显示错误并返回 `None`。
    pub(crate) fn require_service(&mut self, cx: &mut Context<Self>) -> Option<ReviewService> {
        if let Some(service) = self.app.service.clone() {
            return Some(service);
        }
        let message = self
            .app
            .service_error
            .clone()
            .unwrap_or_else(|| "应用服务尚未就绪".to_string());
        tracing::warn!(target: "workbench", "service unavailable: {}", message);
        self.set_status(format!("应用服务不可用：{message}"), true, cx);
        None
    }

    /// 取消并作废所有会话相关后台任务。
    pub(crate) fn cancel_session_jobs(&mut self) {
        self.session_jobs.bundle_generation = self.session_jobs.bundle_generation.wrapping_add(1);
        self.session_jobs.compare_generation = self.session_jobs.compare_generation.wrapping_add(1);
        self.session_jobs.action_generation = self.session_jobs.action_generation.wrapping_add(1);
        self.session_jobs.create_generation = self.session_jobs.create_generation.wrapping_add(1);
        if let Some(flag) = self.session_jobs.create_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.session_jobs.progress = None;
        self.session_jobs.session_epoch = self.session_jobs.session_epoch.wrapping_add(1);
        self.session_jobs.review_generation = self.session_jobs.review_generation.wrapping_add(1);
        self.session_jobs.relocation_generation =
            self.session_jobs.relocation_generation.wrapping_add(1);
        self.picker.generation = self.picker.generation.wrapping_add(1);
        self.picker.loading = false;
    }

    pub(crate) fn next_session_bundle_generation(&mut self) -> u64 {
        self.session_jobs.bundle_generation = self.session_jobs.bundle_generation.wrapping_add(1);
        self.session_jobs.bundle_generation
    }

    pub(crate) fn next_session_compare_generation(&mut self) -> u64 {
        self.session_jobs.compare_generation = self.session_jobs.compare_generation.wrapping_add(1);
        self.session_jobs.compare_generation
    }

    pub(crate) fn next_session_action_generation(&mut self) -> u64 {
        self.session_jobs.action_generation = self.session_jobs.action_generation.wrapping_add(1);
        self.session_jobs.action_generation
    }

    /// 当前工作区所属仓库根目录（仓库模式 / 会话模式）。
    pub(crate) fn current_repo_root(&self) -> Option<PathBuf> {
        match &self.workspace {
            Workspace::Repo(state) => state.repo.workdir().map(Path::to_path_buf),
            Workspace::Session(state) => Some(state.repo_root.clone()),
            Workspace::Welcome | Workspace::Compare(_) => None,
        }
    }

    /// 当前会话（会话模式）。
    pub(crate) fn current_session(&self) -> Option<(SessionId, String)> {
        match &self.workspace {
            Workspace::Session(state) => {
                Some((state.session.id(), state.session.title().to_string()))
            }
            _ => None,
        }
    }

    // ---- 会话选择器 -------------------------------------------------------

    /// 展开 / 收起会话选择器面板；打开时在后台读取当前仓库的会话列表。
    pub(crate) fn toggle_session_picker(&mut self, cx: &mut Context<Self>) {
        self.picker.open = !self.picker.open;
        if self.picker.open {
            self.picker.new_form_open = false;
            self.request_repo_sessions(cx);
        } else {
            self.picker.new_form_open = false;
        }
        cx.notify();
    }

    /// 关闭会话选择器面板。
    pub(crate) fn close_session_picker(&mut self, cx: &mut Context<Self>) {
        self.picker.open = false;
        self.picker.new_form_open = false;
        cx.notify();
    }

    /// 后台读取当前仓库的会话列表。
    pub(crate) fn request_repo_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(repo_root) = self.current_repo_root() else {
            self.set_status("当前没有打开的仓库", true, cx);
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        self.picker.generation = self.picker.generation.wrapping_add(1);
        let generation = self.picker.generation;
        self.picker.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { session_job::list_sessions_for(&service, &repo_root) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_repo_sessions_loaded(generation, result, cx);
            });
        })
        .detach();
    }

    /// 会话列表加载完成。
    fn on_repo_sessions_loaded(
        &mut self,
        generation: u64,
        result: Result<Vec<rw_service::ReviewSession>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.picker.generation {
            return;
        }
        self.picker.loading = false;
        match result {
            Ok(sessions) => {
                let count = sessions.len();
                self.picker.sessions = sessions;
                tracing::info!(target: "workbench", "repo sessions loaded: count={}", count);
                cx.notify();
            }
            Err(JobError::Cancelled) => cx.notify(),
            Err(JobError::Message(message)) => {
                tracing::warn!(target: "workbench", "load sessions failed: {}", message);
                self.set_status(format!("读取会话列表失败：{message}"), true, cx);
            }
        }
    }

    /// 展开 / 收起「新建会话」标题表单并聚焦输入框。
    pub(crate) fn open_new_session_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.open = true;
        self.picker.new_form_open = true;
        let input = self.session_title_input.clone();
        input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        tracing::info!(target: "workbench", "new session form opened");
        cx.notify();
    }

    /// 关闭「新建会话」表单。
    pub(crate) fn cancel_new_session_form(&mut self, cx: &mut Context<Self>) {
        self.picker.new_form_open = false;
        cx.notify();
    }

    /// 提交新建会话（标题输入框 Enter 或「创建」按钮）。
    pub(crate) fn submit_new_session(&mut self, cx: &mut Context<Self>) {
        if !self.picker.new_form_open {
            return;
        }
        let title = self.session_title_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            tracing::info!(target: "workbench", "new session rejected: empty title");
            self.set_status("请输入会话标题", true, cx);
            return;
        }
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let Some(repo_root) = self.current_repo_root() else {
            self.set_status("当前没有打开的仓库，无法新建会话", true, cx);
            return;
        };
        self.session_jobs.create_generation = self.session_jobs.create_generation.wrapping_add(1);
        let generation = self.session_jobs.create_generation;
        if let Some(flag) = self.session_jobs.create_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.session_jobs.create_cancel = Some(cancel.clone());
        self.picker.new_form_open = false;
        self.session_jobs.progress = Some("准备创建会话…".to_string());
        self.set_task("创建会话…", cx);
        self.set_status(format!("正在创建会话「{title}」…"), false, cx);
        tracing::info!(
            target: "workbench",
            "session create started: gen={} repo={} title={:?}",
            generation,
            repo_root.display(),
            title
        );
        let (tx, rx) = mpsc::channel::<String>();
        cx.spawn(async move |this, cx| {
            let job = cx.background_spawn(async move {
                let progress = |event: rw_service::ProgressEvent| {
                    let total = event
                        .total
                        .map(|total| format!("/{total}"))
                        .unwrap_or_default();
                    let _ = tx.send(format!("{}（{}{}）", event.message, event.current, total));
                };
                session_job::create_session_job(
                    &service,
                    &repo_root,
                    &title,
                    &cancel,
                    Some(&progress),
                )
            });
            loop {
                while let Ok(message) = rx.try_recv() {
                    let _ = this.update(cx, |this, cx| {
                        this.on_session_create_progress(generation, &message, cx);
                    });
                }
                if job.is_ready() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.on_session_created(generation, result, cx);
            });
        })
        .detach();
    }

    /// 新建会话进度。
    fn on_session_create_progress(
        &mut self,
        generation: u64,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.create_generation {
            return;
        }
        self.session_jobs.progress = Some(message.to_string());
        self.task_state = format!("创建会话：{message}");
        self.status_message = format!("正在创建会话：{message}");
        self.status_is_error = false;
        cx.notify();
    }

    /// 新建会话完成：打开新会话。
    fn on_session_created(
        &mut self,
        generation: u64,
        result: Result<rw_service::ReviewSession, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.create_generation {
            tracing::info!(
                target: "workbench",
                "session create result dropped (stale generation): gen={} current={}",
                generation,
                self.session_jobs.create_generation
            );
            return;
        }
        self.session_jobs.create_cancel = None;
        self.session_jobs.progress = None;
        match result {
            Ok(session) => {
                let title = session.title().to_string();
                let id = session.id();
                tracing::info!(
                    target: "workbench",
                    "session created: id={} title={:?}",
                    id,
                    title
                );
                self.open_session_by_id(id, None, cx);
            }
            Err(JobError::Cancelled) => {
                self.set_task("空闲", cx);
                self.set_status("已取消创建会话", false, cx);
            }
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                tracing::warn!(target: "workbench", "session create failed: {}", message);
                self.set_status(format!("创建会话失败：{message}"), true, cx);
            }
        }
    }

    /// 关闭当前会话（人工 `Active -> Closed`）。
    pub(crate) fn close_current_session(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, title)) = self.current_session() else {
            self.set_status("当前没有打开的会话", true, cx);
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let generation = self.next_session_action_generation();
        self.set_task("关闭会话…", cx);
        self.set_status(format!("正在关闭会话「{title}」…"), false, cx);
        tracing::info!(target: "workbench", "session close started: id={}", session_id);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { session_job::close_session_job(&service, session_id) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_session_closed(generation, session_id, result, cx);
            });
        })
        .detach();
    }

    /// 关闭会话完成。
    fn on_session_closed(
        &mut self,
        generation: u64,
        session_id: SessionId,
        result: Result<rw_service::ReviewSession, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.action_generation {
            return;
        }
        let active_matches = matches!(&self.workspace, Workspace::Session(state) if state.session.id() == session_id);
        match result {
            Ok(closed) => {
                if active_matches {
                    if let Workspace::Session(state) = &mut self.workspace {
                        state.session = closed.clone();
                    }
                    if let Some(entry) = self
                        .picker
                        .sessions
                        .iter_mut()
                        .find(|session| session.id() == session_id)
                    {
                        *entry = closed.clone();
                    }
                }
                self.set_task("空闲", cx);
                self.set_status(
                    format!("已关闭会话：{}（状态：已关闭）", closed.title()),
                    false,
                    cx,
                );
                tracing::info!(target: "workbench", "session closed: id={}", session_id);
                cx.notify();
            }
            Err(JobError::Cancelled) => self.set_task("空闲", cx),
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                tracing::warn!(target: "workbench", "session close failed: {}", message);
                self.set_status(format!("关闭会话失败：{message}"), true, cx);
            }
        }
    }

    // ---- 打开 / 刷新会话 --------------------------------------------------

    /// 后台加载会话数据束并进入会话模式。
    pub(crate) fn open_session_by_id(
        &mut self,
        session_id: SessionId,
        preferred: Option<(Side, Side)>,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.require_service(cx) else {
            return;
        };
        self.cancel_repo_jobs();
        self.cancel_diff_job();
        let generation = self.next_session_bundle_generation();
        self.picker.open = false;
        self.picker.new_form_open = false;
        self.set_task("加载会话…", cx);
        self.set_status("正在加载会话…", false, cx);
        tracing::info!(
            target: "workbench",
            "session open started: gen={} session={}",
            generation,
            session_id
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { session_job::open_session_bundle(&service, session_id) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_session_bundle_loaded(generation, preferred, result, cx);
            });
        })
        .detach();
    }

    /// 会话数据束加载完成。
    fn on_session_bundle_loaded(
        &mut self,
        generation: u64,
        preferred: Option<(Side, Side)>,
        result: Result<SessionBundle, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.bundle_generation {
            tracing::info!(
                target: "workbench",
                "session bundle dropped (stale generation): gen={} current={}",
                generation,
                self.session_jobs.bundle_generation
            );
            return;
        }
        match result {
            Ok(bundle) => self.enter_session_bundle(bundle, preferred, cx),
            Err(JobError::Cancelled) => {
                self.clear_pending_session_preferences();
                self.set_task("空闲", cx);
            }
            Err(JobError::Message(message)) => {
                self.clear_pending_session_preferences();
                self.set_task("空闲", cx);
                tracing::warn!(target: "workbench", "session open failed: {}", message);
                self.set_status(format!("加载会话失败：{message}"), true, cx);
            }
        }
    }

    /// 清理为下一次打开会话预留的演示偏好（打开失败时）。
    fn clear_pending_session_preferences(&mut self) {
        self.pending_session_file = None;
        self.pending_selected_annotation = None;
        self.pending_review_warnings.clear();
    }

    /// 用加载好的数据束进入会话模式并开始对比。
    fn enter_session_bundle(
        &mut self,
        bundle: SessionBundle,
        preferred: Option<(Side, Side)>,
        cx: &mut Context<Self>,
    ) {
        let SessionBundle {
            session,
            versions,
            sessions,
            repo,
            head,
            project_name,
        } = bundle;
        let repo_root = session_job::session_repo_root(&repo, &session);
        let infos = version_infos(&versions);
        let mut version_model = VersionModel::from_versions(&versions);
        let mut comparison = match preferred {
            Some((left, right)) => ComparisonChoice::new(left, right),
            None => ComparisonChoice::default_for(&infos),
        };
        comparison.reconcile(version_model.infos());
        let selected_chip = match comparison.right() {
            Side::Version(id) => Some(id),
            _ => None,
        };
        version_model.select(selected_chip);
        let version_count = versions.len();
        let title = session.title().to_string();
        let session_id = session.id();
        let review = ReviewState {
            selected_annotation: self.pending_selected_annotation.take(),
            warnings: std::mem::take(&mut self.pending_review_warnings),
            ..ReviewState::default()
        };
        let selected_file = self.pending_session_file.take();
        let last_right_version = match comparison.right() {
            Side::Version(id) => Some(id),
            _ => None,
        };
        self.session_jobs.session_epoch = self.session_jobs.session_epoch.wrapping_add(1);
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.export_dialog = None;
        self.import_result = None;
        self.apply_overlay = None;
        self.help_open = false;
        self.about_open = false;
        self.palette.open = false;
        let state = SessionState {
            repo_root: repo_root.clone(),
            project_name,
            head,
            session,
            versions,
            version_model,
            comparison,
            changed: Vec::new(),
            changed_loading: false,
            selected_file,
            side_selector: None,
            form: None,
            review,
            last_right_version,
            selected_apply_files: BTreeSet::new(),
            apply_hunks: BTreeMap::new(),
        };
        self.picker.sessions = sessions;
        self.picker.open = false;
        self.picker.new_form_open = false;
        self.picker.loading = false;
        self.workspace = Workspace::Session(Box::new(state));
        self.cancel_diff_job();
        self.decision_memory.clear();
        self.current = None;
        self.diff_view.update(cx, |view, cx| view.clear(cx));
        self.set_task("空闲", cx);
        self.set_status(
            format!("已打开会话：{title}（{version_count} 个版本）"),
            false,
            cx,
        );
        tracing::info!(
            target: "workbench",
            "session opened: id={} title={:?} repo={} versions={}",
            session_id,
            title,
            repo_root.display(),
            version_count
        );
        self.start_session_review(cx);
        self.load_session_changed(None, true, cx);
    }

    /// 刷新当前会话（F5）：重新读取会话、版本、HEAD、会话列表，再刷新对比与当前文件。
    pub(crate) fn refresh_session(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, _)) = self.current_session() else {
            self.set_status("当前没有打开的会话", true, cx);
            return;
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let generation = self.next_session_bundle_generation();
        self.session_jobs.compare_generation = self.session_jobs.compare_generation.wrapping_add(1);
        self.cancel_diff_job();
        self.set_task("刷新会话…", cx);
        self.set_status("正在刷新会话…", false, cx);
        tracing::info!(
            target: "workbench",
            "session refresh started: gen={} session={}",
            generation,
            session_id
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { session_job::refresh_session_job(&service, session_id) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_session_refreshed(generation, session_id, result, cx);
            });
        })
        .detach();
    }

    /// 会话刷新完成。
    fn on_session_refreshed(
        &mut self,
        generation: u64,
        session_id: SessionId,
        result: Result<session_job::SessionRefresh, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.bundle_generation {
            return;
        }
        match result {
            Ok(refresh) => {
                let version_count = refresh.versions.len();
                let title = refresh.session.title().to_string();
                let current_file = match &mut self.workspace {
                    Workspace::Session(state) if state.session.id() == session_id => {
                        state.session = refresh.session;
                        state.head = refresh.head;
                        state.versions = refresh.versions;
                        let infos = version_infos(&state.versions);
                        state.version_model.reload(infos.clone());
                        state.comparison.reconcile(state.version_model.infos());
                        Some(state.selected_file.clone())
                    }
                    _ => None,
                };
                let Some(current_file) = current_file else {
                    return;
                };
                self.picker.sessions = refresh.sessions;
                self.set_task("空闲", cx);
                self.set_status(
                    format!("已刷新会话：{title}（{version_count} 个版本）"),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "session refreshed: id={} versions={}",
                    session_id,
                    version_count
                );
                self.maybe_relocate_for_round_change(cx);
                self.refresh_review_panel(cx);
                self.load_session_changed(current_file, true, cx);
            }
            Err(JobError::Cancelled) => self.set_task("空闲", cx),
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                tracing::warn!(target: "workbench", "session refresh failed: {}", message);
                self.set_status(format!("刷新会话失败：{message}"), true, cx);
            }
        }
    }

    // ---- 对比端与变更文件 -------------------------------------------------

    /// 点击预设按钮：切换左右对比端并重新加载变更列表与当前文件。
    pub(crate) fn on_preset_clicked(&mut self, preset: ComparisonPreset, cx: &mut Context<Self>) {
        let changed = match &mut self.workspace {
            Workspace::Session(state) => {
                state.comparison.apply_preset(&preset);
                state.side_selector = None;
                true
            }
            _ => false,
        };
        if !changed {
            return;
        }
        tracing::info!(
            target: "workbench",
            "comparison preset clicked: label={}",
            preset.label
        );
        self.after_comparison_changed(cx);
    }

    /// 展开 / 收起某一侧的对比端选择器。
    pub(crate) fn toggle_side_selector(&mut self, slot: SideSlot, cx: &mut Context<Self>) {
        if let Workspace::Session(state) = &mut self.workspace {
            state.side_selector = if state.side_selector == Some(slot) {
                None
            } else {
                Some(slot)
            };
        }
        cx.notify();
    }

    /// 选择某一侧的对比端。
    pub(crate) fn set_comparison_side(
        &mut self,
        slot: SideSlot,
        side: Side,
        cx: &mut Context<Self>,
    ) {
        let changed = match &mut self.workspace {
            Workspace::Session(state) => {
                state.comparison.set_side(slot, side);
                state.side_selector = None;
                true
            }
            _ => false,
        };
        if !changed {
            return;
        }
        tracing::info!(
            target: "workbench",
            "comparison side chosen: slot={} side={:?}",
            slot.label(),
            side
        );
        self.after_comparison_changed(cx);
    }

    /// 交换左右对比端。
    pub(crate) fn swap_comparison(&mut self, cx: &mut Context<Self>) {
        if let Workspace::Session(state) = &mut self.workspace {
            state.comparison.swap();
            state.side_selector = None;
        } else {
            return;
        }
        tracing::info!(target: "workbench", "comparison sides swapped");
        self.after_comparison_changed(cx);
    }

    /// 对比端变化后清理旧编辑器状态、按需触发轮次批注重定位，并重新读取变更列表。
    pub(crate) fn after_comparison_changed(&mut self, cx: &mut Context<Self>) {
        let preserve = match &mut self.workspace {
            Workspace::Session(state) => {
                state.review.clear_composer();
                state.review.pending_navigation = None;
                state.selected_file.clone()
            }
            _ => return,
        };
        self.maybe_relocate_for_round_change(cx);
        self.load_session_changed(preserve, true, cx);
    }

    /// 在后台读取当前对比的变更文件列表。
    pub(crate) fn load_session_changed(
        &mut self,
        preserve_file: Option<String>,
        keep_scroll: bool,
        cx: &mut Context<Self>,
    ) {
        let (session_id, left, right, label) = match &mut self.workspace {
            Workspace::Session(state) => {
                state.changed_loading = true;
                (
                    state.session.id(),
                    state.comparison.left(),
                    state.comparison.right(),
                    state.comparison.label(state.version_model.infos()),
                )
            }
            _ => return,
        };
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let generation = self.next_session_compare_generation();
        self.set_task("读取对比变更…", cx);
        self.set_status(format!("正在比较 {label}…"), false, cx);
        tracing::info!(
            target: "workbench",
            "session compare started: gen={} session={} comparison={}",
            generation,
            session_id,
            label
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    session_job::load_changed_job(&service, session_id, left, right)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_session_changed_loaded(
                    generation,
                    session_id,
                    left,
                    right,
                    preserve_file,
                    keep_scroll,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    /// 对比变更列表加载完成：保留仍在列表中的当前文件并加载其文件对。
    #[allow(clippy::too_many_arguments)]
    fn on_session_changed_loaded(
        &mut self,
        generation: u64,
        session_id: SessionId,
        left: Side,
        right: Side,
        preserve_file: Option<String>,
        keep_scroll: bool,
        result: Result<Vec<rw_service::ChangedPath>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.session_jobs.compare_generation {
            tracing::info!(
                target: "workbench",
                "session compare result dropped (stale generation): gen={} current={}",
                generation,
                self.session_jobs.compare_generation
            );
            return;
        }
        match result {
            Ok(changed) => {
                let next_target = {
                    let Workspace::Session(state) = &mut self.workspace else {
                        return;
                    };
                    if state.session.id() != session_id || !state.comparison.matches(left, right) {
                        return;
                    }
                    state.changed_loading = false;
                    state.changed = changed;
                    prune_apply_selection(state);
                    let candidate = preserve_file
                        .filter(|path| state.changed.iter().any(|item| &item.path == path))
                        .or_else(|| {
                            state
                                .selected_file
                                .clone()
                                .filter(|path| state.changed.iter().any(|item| &item.path == path))
                        })
                        .or_else(|| state.changed.first().map(|item| item.path.clone()));
                    let kind = candidate.as_ref().and_then(|path| {
                        state
                            .changed
                            .iter()
                            .find(|item| &item.path == path)
                            .map(|item| item.kind)
                    });
                    state.selected_file = candidate.clone();
                    let label = state.comparison.label(state.version_model.infos());
                    (candidate, kind, label, state.changed.len())
                };
                let (target, kind, label, count) = next_target;
                tracing::info!(
                    target: "workbench",
                    "session compare loaded: session={} comparison={} changed={} selected={:?}",
                    session_id,
                    label,
                    count,
                    target
                );
                self.push_review_panel_data(cx);
                match (target, kind) {
                    (Some(path), Some(kind)) => {
                        self.set_status(format!("{label}：{count} 个文件变更"), false, cx);
                        let same_as_current = keep_scroll
                            && self
                                .current
                                .as_ref()
                                .is_some_and(|current| current.path == path);
                        self.start_session_file_diff(path, kind, same_as_current, cx);
                    }
                    _ => {
                        let Workspace::Session(state) = &mut self.workspace else {
                            return;
                        };
                        state.selected_file = None;
                        state.review.pending_navigation = None;
                        self.current = None;
                        self.cancel_diff_job();
                        self.diff_view.update(cx, |view, cx| view.clear(cx));
                        self.set_task("空闲", cx);
                        self.set_status(format!("{label}：没有文件变更"), false, cx);
                        self.push_review_panel_data(cx);
                    }
                }
            }
            Err(JobError::Cancelled) => {
                if let Workspace::Session(state) = &mut self.workspace {
                    state.changed_loading = false;
                }
                self.set_task("空闲", cx);
            }
            Err(JobError::Message(message)) => {
                if let Workspace::Session(state) = &mut self.workspace {
                    state.changed_loading = false;
                    state.changed.clear();
                    state.selected_file = None;
                    state.review.pending_navigation = None;
                }
                self.current = None;
                self.diff_view.update(cx, |view, cx| view.clear(cx));
                self.set_task("空闲", cx);
                tracing::warn!(target: "workbench", "session compare failed: {}", message);
                self.set_status(format!("读取对比变更失败：{message}"), true, cx);
                self.push_review_panel_data(cx);
            }
        }
    }

    /// 左侧面板点击变更文件：在后台读取文件对并计算 Diff。
    pub(crate) fn on_session_file_clicked(
        &mut self,
        path: String,
        kind: ChangedKind,
        cx: &mut Context<Self>,
    ) {
        if let Workspace::Session(state) = &mut self.workspace {
            state.selected_file = Some(path.clone());
            state.review.clear_composer();
            state.review.pending_navigation = None;
        } else {
            return;
        }
        let same_as_current = self
            .current
            .as_ref()
            .is_some_and(|current| current.path == path);
        tracing::info!(
            target: "workbench",
            "session file selected: path={} kind={:?}",
            path,
            kind
        );
        self.start_session_file_diff(path, kind, same_as_current, cx);
        self.push_review_panel_data(cx);
    }

    /// 后台加载会话文件对并计算 Diff（`keep_scroll` 时保留旧 Diff 以维持滚动锚点）。
    pub(crate) fn start_session_file_diff(
        &mut self,
        path: String,
        kind: ChangedKind,
        keep_scroll: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.require_service(cx) else {
            return;
        };
        let (session_id, left, right, left_title, right_title) = match &self.workspace {
            Workspace::Session(state) => {
                let infos = state.version_model.infos();
                (
                    state.session.id(),
                    state.comparison.left(),
                    state.comparison.right(),
                    side_label(state.comparison.left(), infos),
                    side_label(state.comparison.right(), infos),
                )
            }
            _ => return,
        };
        let base_options = self.diff_view.read(cx).model().options().clone();
        let generation = self.next_diff_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.diff_cancel = Some(cancel.clone());
        if !keep_scroll {
            self.current = None;
            self.diff_view.update(cx, |view, cx| view.set_loading(cx));
        }
        self.set_task("计算 Diff…", cx);
        self.set_status(format!("正在加载 {path}…"), false, cx);
        tracing::info!(
            target: "workbench",
            "session diff started: gen={} session={} left={:?} right={:?} path={} kind={:?} keep_scroll={}",
            generation,
            session_id,
            left,
            right,
            path,
            kind,
            keep_scroll
        );
        let path_for_job = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    session_job::run_session_pair(
                        &service,
                        session_id,
                        left,
                        right,
                        &path_for_job,
                        kind,
                        &base_options,
                        &cancel,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_session_pair_loaded(generation, path, left_title, right_title, result, cx);
            });
        })
        .detach();
    }

    /// 会话文件对 Diff 加载完成。
    #[allow(clippy::too_many_arguments)]
    fn on_session_pair_loaded(
        &mut self,
        generation: u64,
        path: String,
        left_title: String,
        right_title: String,
        result: Result<session_job::SessionPairPrepared, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.diff_generation {
            tracing::info!(
                target: "workbench",
                "session diff dropped (stale generation): gen={} current={}",
                generation,
                self.diff_generation
            );
            return;
        }
        self.diff_cancel = None;
        match result {
            Ok(pair) => {
                if let Some(note) = &pair.eol_note {
                    tracing::info!(
                        target: "workbench",
                        "session diff eol note: path={} ignore_eol=true note={}",
                        path,
                        note
                    );
                }
                self.apply_prepared(
                    pair.prepared,
                    ApplyPrepared {
                        left_title,
                        right_title,
                        origin: DiffOrigin::Session,
                        options: Some(pair.options),
                        eol_note: pair.eol_note,
                    },
                    cx,
                );
                self.finish_pending_navigation(&path, cx);
            }
            Err(JobError::Cancelled) => {
                self.clear_pending_navigation(&path);
                self.set_task("空闲", cx);
            }
            Err(JobError::Message(message)) => {
                self.clear_pending_navigation(&path);
                self.on_diff_failed(&message, cx);
            }
        }
    }

    /// 打开版本说明 / 删除确认表单时更新状态（供 version_actions 使用）。
    pub(crate) fn set_version_form(&mut self, form: Option<VersionForm>, cx: &mut Context<Self>) {
        if let Workspace::Session(state) = &mut self.workspace {
            state.form = form;
        }
        cx.notify();
    }

    /// 点击「Original」芯片：选中 Original，并把对比切换为 Original ↔ 当前工作区。
    pub(crate) fn select_original_chip(&mut self, cx: &mut Context<Self>) {
        let changed = match &mut self.workspace {
            Workspace::Session(state) => {
                let selection_changed = state.version_model.select(None);
                let comparison_changed = !state
                    .comparison
                    .matches(Side::Original, Side::CurrentWorkspace);
                state.comparison = ComparisonChoice::new(Side::Original, Side::CurrentWorkspace);
                state.form = None;
                state.side_selector = None;
                selection_changed || comparison_changed
            }
            _ => false,
        };
        if changed {
            tracing::info!(target: "workbench", "version chip selected: Original");
            self.after_comparison_changed(cx);
        }
        cx.notify();
    }

    /// 点击版本芯片：选中该版本（用于版本动作），并把对比切换为 Original ↔ 该版本。
    pub(crate) fn select_version_chip(&mut self, id: VersionId, cx: &mut Context<Self>) {
        let changed = match &mut self.workspace {
            Workspace::Session(state) => {
                if !state.version_model.infos().iter().any(|info| info.id == id) {
                    return;
                }
                let selection_changed = state.version_model.select(Some(id));
                let target = (Side::Original, Side::Version(id));
                let comparison_changed = !state.comparison.matches(target.0, target.1);
                state.comparison = ComparisonChoice::new(target.0, target.1);
                state.form = None;
                state.side_selector = None;
                selection_changed || comparison_changed
            }
            _ => false,
        };
        if changed {
            let label = match &self.workspace {
                Workspace::Session(state) => state.version_model.selected_label(),
                _ => "Original".to_string(),
            };
            tracing::info!(
                target: "workbench",
                "version chip selected: {}",
                label
            );
            self.after_comparison_changed(cx);
        }
        cx.notify();
    }
}

/// 把 Apply 勾选文件裁剪到当前对比变更列表仍包含的路径。
fn prune_apply_selection(state: &mut SessionState) {
    let visible: BTreeSet<&str> = state
        .changed
        .iter()
        .map(|item| item.path.as_str())
        .collect();
    state
        .selected_apply_files
        .retain(|path| visible.contains(path.as_str()));
}

/// 启动恢复摘要文本（状态栏 / 日志）。
pub(crate) fn recovery_summary(report: &StartupRecoveryReport) -> String {
    if report.recovered.is_empty() && report.errors.is_empty() {
        return "启动恢复：无待恢复的 Apply 事务".to_string();
    }
    let rolled_back = report
        .recovered
        .iter()
        .filter(|entry| entry.action == RecoveryAction::RolledBack)
        .count();
    let finished = report.recovered.len().saturating_sub(rolled_back);
    let mut text = format!(
        "启动恢复：已恢复 {} 个 Apply 事务（回滚 {rolled_back}，补记完成 {finished}）",
        report.recovered.len()
    );
    if !report.errors.is_empty() {
        text.push_str(&format!("，{} 个恢复失败", report.errors.len()));
    }
    text
}

/// 状态栏持久显示的恢复徽标（仅当确有恢复动作或错误时）。
fn recovery_badge(report: &StartupRecoveryReport) -> Option<String> {
    if report.recovered.is_empty() && report.errors.is_empty() {
        None
    } else if report.errors.is_empty() {
        Some(format!("恢复 {}", report.recovered.len()))
    } else {
        Some(format!(
            "恢复 {}（{} 失败）",
            report.recovered.len(),
            report.errors.len()
        ))
    }
}

/// 记录启动与恢复报告到日志。
fn log_recovery(data_dir: &Path, human_name: &str, report: &StartupRecoveryReport, summary: &str) {
    tracing::info!(
        target: "workbench",
        "service ready: data_dir={} human={} recovered={} recovery_errors={} summary={:?}",
        data_dir.display(),
        human_name,
        report.recovered.len(),
        report.errors.len(),
        summary
    );
    for entry in &report.recovered {
        let action = match entry.action {
            RecoveryAction::RolledBack => "rolled_back",
            RecoveryAction::Finished => "finished",
        };
        tracing::info!(
            target: "workbench",
            "startup recovery: tx={} action={} directory={}",
            entry.tx_id,
            action,
            entry.directory.display()
        );
    }
    for error in &report.errors {
        tracing::warn!(target: "workbench", "startup recovery error: {}", error);
    }
}
