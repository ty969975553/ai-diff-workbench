//! Files 标签页与单文件阅读 / Blame 的交互逻辑：
//! 文件树点击（目录折叠 / 打开文件）、阅读内容后台装载、Blame 后台装载、筛选输入与视口语法请求。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::{AppContext as _, Context};
use rw_service::{CommitInfo, FileBlame};
use rw_ui_diff::{BlameRow, DiffSide, FileSyntaxRangeRequested, FileViewEvent};

use crate::diff_job::JobError;
use crate::repo_job::{self, RepoFileContent};
use crate::repo_model::{FileTreeRow, LeftTab, StatusFile, StatusGroup};
use crate::settings::{SYNTAX_THEME_DARK, SYNTAX_THEME_LIGHT, ThemePreference};
use crate::workbench::{BlameCommitMenu, FileViewMode, OpenFileState, Workbench, Workspace};

impl Workbench {
    /// 当前是否处于「文件」标签页的单文件阅读视图。
    pub(crate) fn reader_active(&self) -> bool {
        match &self.workspace {
            Workspace::Repo(state) => state.tab == LeftTab::Files && state.open_file.is_some(),
            _ => false,
        }
    }

    /// 当前可见的文件树行（折叠 / 筛选后）；渲染与「筛选回车打开首个文件」共用。
    ///
    /// 筛选文本非空时切换为按匹配度排序的扁平结果列表（快速打开），清空后恢复目录树。
    pub(crate) fn visible_file_rows(&self) -> Vec<FileTreeRow> {
        match &self.workspace {
            Workspace::Repo(state) => {
                if state.file_filter.trim().is_empty() {
                    crate::repo_model::flatten_file_tree(
                        &state.file_tree,
                        &state.expanded_dirs,
                        "",
                        state.changed_only,
                    )
                } else {
                    crate::repo_model::search_file_rows(
                        &state.file_entries,
                        &state.file_filter,
                        state.changed_only,
                    )
                }
            }
            _ => Vec::new(),
        }
    }

    /// 切换文件树中目录的展开状态（默认全部折叠）。
    pub(crate) fn on_file_tree_dir_clicked(&mut self, path: String, cx: &mut Context<Self>) {
        let expanded = if let Workspace::Repo(state) = &mut self.workspace {
            if state.expanded_dirs.remove(&path) {
                false
            } else {
                state.expanded_dirs.insert(path.clone());
                true
            }
        } else {
            return;
        };
        tracing::info!(target: "workbench", "file tree dir toggled: path={path} expanded={expanded}");
        cx.notify();
    }

    /// 设置文件树键盘游标并重绘（同时把游标行滚动到视口内）。
    pub(crate) fn set_tree_cursor(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let changed = if let Workspace::Repo(state) = &mut self.workspace {
            if state.tree_cursor != index {
                state.tree_cursor = index;
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            if let Some(index) = index {
                let handle = self.file_tree_scroll.clone();
                handle.scroll_to_item_strict(index, gpui::ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    /// 展开或折叠目录（不切换：`expanded` 指定目标状态）。
    fn set_dir_expanded(&mut self, path: String, expanded: bool, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace {
            if expanded {
                state.expanded_dirs.insert(path.clone());
            } else {
                state.expanded_dirs.remove(&path);
            }
            tracing::info!(target: "workbench", "file tree dir expanded={expanded}: path={path}");
            cx.notify();
        }
    }

    /// 「文件」标签页键盘导航（焦点在左侧面板时由根视图按键捕获调用）。
    ///
    /// `↑` / `↓` 移动游标，`Home` / `End` 跳到首尾，`PageUp` / `PageDown` 翻 10 行，
    /// `→` 展开目录，`←` 折叠目录，`Enter` 切换目录或打开文件。
    pub(crate) fn handle_file_tree_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let rows = self.visible_file_rows();
        if rows.is_empty() {
            return false;
        }
        let in_files_tab =
            matches!(&self.workspace, Workspace::Repo(state) if state.tab == LeftTab::Files);
        if !in_files_tab {
            return false;
        }
        const TREE_PAGE_ROWS: usize = 10;
        let current = match &self.workspace {
            Workspace::Repo(state) => state.tree_cursor,
            _ => None,
        };
        let index = current.unwrap_or(0).min(rows.len() - 1);
        match key {
            "down" => {
                let next = match current {
                    Some(current) => (current + 1).min(rows.len() - 1),
                    None => 0,
                };
                self.set_tree_cursor(Some(next), cx);
                true
            }
            "home" => {
                self.set_tree_cursor(Some(0), cx);
                true
            }
            "end" => {
                self.set_tree_cursor(Some(rows.len() - 1), cx);
                true
            }
            "pageup" => {
                self.set_tree_cursor(Some(index.saturating_sub(TREE_PAGE_ROWS)), cx);
                true
            }
            "pagedown" => {
                self.set_tree_cursor(Some((index + TREE_PAGE_ROWS).min(rows.len() - 1)), cx);
                true
            }
            "up" => {
                self.set_tree_cursor(Some(index.saturating_sub(1)), cx);
                true
            }
            "right" => {
                if let FileTreeRow::Dir {
                    path,
                    collapsed: true,
                    ..
                } = &rows[index]
                {
                    let path = path.clone();
                    self.set_dir_expanded(path, true, cx);
                }
                true
            }
            "left" => {
                if let FileTreeRow::Dir {
                    path,
                    collapsed: false,
                    ..
                } = &rows[index]
                {
                    let path = path.clone();
                    self.set_dir_expanded(path, false, cx);
                }
                true
            }
            "enter" => {
                match rows[index].clone() {
                    FileTreeRow::Dir { path, .. } => self.on_file_tree_dir_clicked(path, cx),
                    FileTreeRow::File { path, .. } | FileTreeRow::SearchFile { path, .. } => {
                        let mode = match &self.workspace {
                            Workspace::Repo(state) => state
                                .open_file
                                .as_ref()
                                .map_or(FileViewMode::Read, |open| open.mode),
                            _ => FileViewMode::Read,
                        };
                        self.open_repo_file(path, mode, cx);
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// 点击文件树中的文件：打开阅读视图（沿用当前阅读 / Blame 模式）。
    pub(crate) fn on_file_tree_file_clicked(&mut self, path: String, cx: &mut Context<Self>) {
        let mode = match &self.workspace {
            Workspace::Repo(state) => state
                .open_file
                .as_ref()
                .map_or(FileViewMode::Read, |open| open.mode),
            _ => return,
        };
        self.open_repo_file(path, mode, cx);
    }

    /// 打开仓库文件：切到文件标签页并在后台读取内容（优先工作区，缺失回退 HEAD）。
    ///
    /// 若该文件之前打开过，会恢复上次离开时的视口顶部行。
    pub(crate) fn open_repo_file(
        &mut self,
        path: String,
        mode: FileViewMode,
        cx: &mut Context<Self>,
    ) {
        self.blame_commit_menu = None;
        self.remember_reader_scroll(cx);
        let restore_line = self.reader_scroll_lines.get(&path).copied();
        self.start_open_repo_file(path, mode, true, false, restore_line, cx);
    }

    /// 记录当前阅读文件离开时的视口顶部行（供切回该文件时恢复）。
    fn remember_reader_scroll(&mut self, cx: &mut Context<Self>) {
        let current_path = match &self.workspace {
            Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.path.clone()),
            _ => None,
        };
        let Some(current_path) = current_path else {
            return;
        };
        let line = {
            let view = self.file_view.read(cx);
            if view.is_ready() && view.path() == current_path {
                Some(view.top_line())
            } else {
                None
            }
        };
        if let Some(line) = line {
            self.reader_scroll_lines.insert(current_path, line);
        }
    }

    /// 静默重载当前阅读文件（保持所在标签页与状态栏提示不变，并恢复视口位置）。
    pub(crate) fn reload_open_file_silent(
        &mut self,
        path: String,
        mode: FileViewMode,
        cx: &mut Context<Self>,
    ) {
        let restore_line = {
            let view = self.file_view.read(cx);
            if view.is_ready() && view.path() == path {
                Some(view.top_line())
            } else {
                None
            }
        };
        self.start_open_repo_file(path, mode, false, true, restore_line, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn start_open_repo_file(
        &mut self,
        path: String,
        mode: FileViewMode,
        switch_tab: bool,
        silent: bool,
        restore_line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let repo = match &mut self.workspace {
            Workspace::Repo(state) => {
                if switch_tab {
                    state.tab = LeftTab::Files;
                    // 展开祖先目录，清空筛选回到树视图时能定位到刚打开的文件。
                    for dir in crate::repo_model::ancestor_dirs(&path) {
                        state.expanded_dirs.insert(dir);
                    }
                }
                state.open_file = Some(OpenFileState {
                    path: path.clone(),
                    mode,
                    from_head: false,
                    error: None,
                    silent,
                    restore_line,
                });
                state.repo.clone()
            }
            _ => return,
        };
        // 取消上一份文件的读取、Blame 与语法高亮任务。
        self.next_blame_generation();
        let generation = self.next_file_generation();
        if silent {
            // 静默重载取代了在途的读取 / Blame 任务：其完成回调会按代次被丢弃，这里复位任务标签。
            self.clear_task_if_superseded(&["读取文件…", "计算 Blame…"], cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.file_cancel = Some(cancel.clone());
        self.file_view.update(cx, |view, cx| {
            view.set_show_blame(mode == FileViewMode::Blame, cx);
            view.set_error(format!("正在加载 {path}…"), cx);
        });
        if !silent {
            self.set_task("读取文件…", cx);
            self.set_status(format!("正在打开文件 {path}…"), false, cx);
        }
        tracing::info!(
            target: "workbench",
            "file open started: gen={generation} path={path} mode={} silent={silent}",
            mode.label()
        );
        let path_for_job = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { repo_job::read_repo_file(&repo, &path_for_job, &cancel) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_repo_file_loaded(generation, path, result, cx);
            });
        })
        .detach();
    }

    /// 文件读取完成：注入阅读视图；Blame 模式下随即开始加载 Blame。
    fn on_repo_file_loaded(
        &mut self,
        generation: u64,
        path: String,
        result: Result<RepoFileContent, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.file_generation {
            tracing::info!(
                target: "workbench",
                "file open result dropped (stale generation): gen={generation} current={}",
                self.file_generation
            );
            return;
        }
        self.file_cancel = None;
        let (still_open, silent) = match &self.workspace {
            Workspace::Repo(state) => match state.open_file.as_ref() {
                Some(open) if open.path == path => (true, open.silent),
                _ => (false, false),
            },
            _ => (false, false),
        };
        if !still_open {
            return;
        }
        match result {
            Ok(content) => {
                let from_head = content.from_head;
                self.file_view.update(cx, |view, cx| {
                    view.set_file(Arc::new(content.document), path.clone(), path.clone(), cx);
                });
                let mut restore_line = None;
                if let Workspace::Repo(state) = &mut self.workspace
                    && let Some(open) = state.open_file.as_mut()
                {
                    open.from_head = from_head;
                    open.error = None;
                    restore_line = open.restore_line.take();
                }
                if let Some(line) = restore_line
                    && let Ok(line) = u32::try_from(line.saturating_add(1))
                {
                    self.file_view
                        .update(cx, |view, cx| view.scroll_to_line(line, cx));
                }
                if !silent {
                    self.set_task("空闲", cx);
                    if from_head {
                        self.set_status(
                            format!("已打开 {path}（工作区文件不存在，显示 HEAD 版本）"),
                            false,
                            cx,
                        );
                    } else {
                        self.set_status(format!("已打开 {path}"), false, cx);
                    }
                }
                tracing::info!(target: "workbench", "file opened: path={path} from_head={from_head} silent={silent}");
                self.ensure_blame_if_needed(cx);
            }
            Err(JobError::Cancelled) => {}
            Err(JobError::Message(message)) => {
                if let Workspace::Repo(state) = &mut self.workspace
                    && let Some(open) = state.open_file.as_mut()
                {
                    open.error = Some(message.clone());
                    open.from_head = false;
                }
                self.file_view.update(cx, |view, cx| {
                    view.set_error(message.clone(), cx);
                });
                if !silent {
                    self.set_task("空闲", cx);
                    self.set_status(format!("打开文件失败：{message}"), true, cx);
                }
                tracing::warn!(target: "workbench", "file open failed: path={path} error={message}");
            }
        }
    }

    /// 切换阅读视图模式（阅读 / Blame）；进入 Blame 时按需加载 Blame。
    pub(crate) fn set_open_file_mode(&mut self, mode: FileViewMode, cx: &mut Context<Self>) {
        let Some((path, current)) = (match &self.workspace {
            Workspace::Repo(state) => state
                .open_file
                .as_ref()
                .map(|open| (open.path.clone(), open.mode)),
            _ => None,
        }) else {
            return;
        };
        if current == mode {
            return;
        }
        if let Workspace::Repo(state) = &mut self.workspace
            && let Some(open) = state.open_file.as_mut()
        {
            open.mode = mode;
        }
        // 从 Blame 切回阅读：取消在途 Blame 加载并复位加载态，避免状态栏任务卡在「计算 Blame…」。
        if current == FileViewMode::Blame && mode == FileViewMode::Read {
            self.next_blame_generation();
            self.blame_cancel = None;
            let has_blame = self.file_view.read(cx).has_blame();
            self.file_view.update(cx, |view, cx| {
                if !has_blame {
                    view.clear_blame(cx);
                }
            });
            if self.task_state.starts_with("计算 Blame…") {
                self.set_task("空闲", cx);
            }
        }
        self.file_view.update(cx, |view, cx| {
            view.set_show_blame(mode == FileViewMode::Blame, cx);
        });
        tracing::info!(
            target: "workbench",
            "file view mode changed: path={path} mode={}",
            mode.label()
        );
        if mode == FileViewMode::Blame && !self.file_view.read(cx).has_blame() {
            self.ensure_blame_loaded(path, true, cx);
        }
        cx.notify();
    }

    /// 关闭当前打开的阅读文件（连同取消在途读取 / Blame）。
    pub(crate) fn close_open_file(&mut self, cx: &mut Context<Self>) {
        self.blame_commit_menu = None;
        self.remember_reader_scroll(cx);
        if let Workspace::Repo(state) = &mut self.workspace {
            state.open_file = None;
        }
        self.next_file_generation();
        self.next_blame_generation();
        self.file_cancel = None;
        self.blame_cancel = None;
        self.file_view.update(cx, |view, cx| view.clear(cx));
        // 关闭时取消的在途读取 / Blame 不会再回报完成，这里复位任务提示。
        if self.task_state.starts_with("读取文件…") || self.task_state.starts_with("计算 Blame…")
        {
            self.set_task("空闲", cx);
        }
        tracing::info!(target: "workbench", "file view closed");
        // 阅读期间刷新过仓库时，关闭后展示的 Diff 需要重载为最新内容。
        self.reload_stale_repo_diff(cx);
        cx.notify();
    }

    /// 为当前阅读文件打开对应差异（切到「更改」标签页并打开差异）。
    pub(crate) fn open_diff_for_open_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = (match &self.workspace {
            Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.path.clone()),
            _ => None,
        }) else {
            return;
        };
        let file = match &self.workspace {
            Workspace::Repo(state) => find_status_file(&state.groups, &path),
            _ => None,
        };
        match file {
            Some(file) => self.on_change_file_clicked(file, cx),
            None => {
                self.set_status(format!("{path} 没有已记录的变更，无法打开差异"), true, cx);
            }
        }
    }

    // ---- Blame -------------------------------------------------------------

    /// 文件读取完成后：若当前为 Blame 模式且尚未加载 Blame，则开始加载。
    fn ensure_blame_if_needed(&mut self, cx: &mut Context<Self>) {
        let Some((path, mode, silent)) = (match &self.workspace {
            Workspace::Repo(state) => state
                .open_file
                .as_ref()
                .map(|open| (open.path.clone(), open.mode, open.silent)),
            _ => None,
        }) else {
            return;
        };
        if mode == FileViewMode::Blame && self.file_view.read(cx).is_ready() {
            // 静默重载（F5 / 主题切换）触发的 Blame 同样不抢状态栏与任务提示。
            self.ensure_blame_loaded(path, !silent, cx);
        }
    }

    /// 优先命中逐文件 Blame 缓存（即时显示），否则启动后台加载。
    fn ensure_blame_loaded(&mut self, path: String, announce: bool, cx: &mut Context<Self>) {
        if let Some(rows) = self.blame_cache.get(&path) {
            let count = rows.len();
            let cached_files = self.blame_cache.len();
            self.file_view
                .update(cx, |view, cx| view.set_blame_shared(rows, cx));
            tracing::info!(
                target: "workbench",
                "blame cache hit: path={path} lines={count} cached_files={cached_files}"
            );
            if announce {
                self.set_status(format!("已加载 Blame：{path}（{count} 行）"), false, cx);
            }
            return;
        }
        self.start_blame_load(path, announce, cx);
    }

    fn start_blame_load(&mut self, path: String, announce: bool, cx: &mut Context<Self>) {
        let repo = match &self.workspace {
            Workspace::Repo(state) => state.repo.clone(),
            _ => return,
        };
        if !self.file_view.read(cx).is_ready() {
            return;
        }
        let generation = self.next_blame_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.blame_cancel = Some(cancel.clone());
        self.file_view
            .update(cx, |view, cx| view.set_blame_loading(cx));
        if announce {
            self.set_task("计算 Blame…", cx);
        } else {
            self.clear_task_if_superseded(&["计算 Blame…"], cx);
        }
        tracing::info!(
            target: "workbench",
            "blame load started: gen={generation} path={path} announce={announce}"
        );
        let path_for_job = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { repo_job::load_blame(&repo, &path_for_job, &cancel) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_blame_loaded(generation, path, announce, result, cx);
            });
        })
        .detach();
    }

    fn on_blame_loaded(
        &mut self,
        generation: u64,
        path: String,
        announce: bool,
        result: Result<FileBlame, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.blame_generation {
            tracing::info!(
                target: "workbench",
                "blame result dropped (stale generation): gen={generation} current={}",
                self.blame_generation
            );
            return;
        }
        self.blame_cancel = None;
        let still_blame = matches!(
            &self.workspace,
            Workspace::Repo(state)
                if state.open_file.as_ref().is_some_and(|open| open.path == path && open.mode == FileViewMode::Blame)
        );
        if !still_blame {
            if announce {
                self.set_task("空闲", cx);
            }
            return;
        }
        if announce {
            self.set_task("空闲", cx);
        }
        match result {
            Ok(blame) => {
                let count = blame.lines.len();
                let rows = Arc::new(blame_rows_from_service(&blame));
                self.blame_cache.insert(path.clone(), rows.clone());
                let cached_files = self.blame_cache.len();
                self.file_view
                    .update(cx, |view, cx| view.set_blame_shared(rows, cx));
                if announce {
                    self.set_status(format!("已加载 Blame：{path}（{count} 行）"), false, cx);
                }
                tracing::info!(
                    target: "workbench",
                    "blame loaded: path={path} lines={count} cached_files={cached_files}"
                );
            }
            Err(JobError::Cancelled) => {}
            Err(JobError::Message(message)) => {
                self.file_view.update(cx, |view, cx| {
                    view.set_blame_error(message.clone(), cx);
                });
                if announce {
                    self.set_status(format!("Blame 失败：{message}"), true, cx);
                }
                tracing::warn!(target: "workbench", "blame failed: path={path} error={message}");
            }
        }
    }

    /// 复制当前阅读文件的仓库相对路径到剪贴板。
    pub(crate) fn copy_open_file_path(&mut self, cx: &mut Context<Self>) {
        let Some(path) = (match &self.workspace {
            Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.path.clone()),
            _ => None,
        }) else {
            self.set_status("当前没有打开的文件", true, cx);
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
        tracing::info!(target: "workbench", "reader path copied: path={path}");
        self.set_status(format!("已复制文件路径：{path}"), false, cx);
    }

    /// 为当前阅读文件打开「历史」标签页的文件历史。
    pub(crate) fn open_file_history_for_reader(&mut self, cx: &mut Context<Self>) {
        let Some(path) = (match &self.workspace {
            Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.path.clone()),
            _ => None,
        }) else {
            self.set_status("文件历史：请先在「文件」标签页打开一个文件", true, cx);
            return;
        };
        self.request_file_history_for(path, cx);
    }

    /// `FileView` 事件：复制选区成功时在状态栏给出反馈。
    pub(crate) fn on_file_view_event(
        &mut self,
        event: &FileViewEvent,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FileViewEvent::Copied { lines } => {
                tracing::info!(target: "workbench", "file lines copied: lines={lines}");
                self.set_status(format!("已复制 {lines} 行代码"), false, cx);
            }
            FileViewEvent::CloseRequested => {
                tracing::info!(target: "workbench", "file view close requested (Esc)");
                self.close_open_file(cx);
            }
            FileViewEvent::BlameLineSelected {
                short_commit,
                author,
                summary,
                uncommitted,
            } => {
                let text = if *uncommitted {
                    "未提交的本地改动".to_string()
                } else {
                    format!(
                        "{short_commit} · {author} · {}",
                        truncate_summary(summary, 72)
                    )
                };
                self.set_status(text, false, cx);
            }
            FileViewEvent::BlameCommitMenuRequested {
                commit_id,
                short_commit,
                author,
                summary,
                x,
                y,
            } => {
                if commit_id.is_empty() {
                    return;
                }
                self.blame_commit_menu = Some(BlameCommitMenu {
                    commit_id: commit_id.clone(),
                    short_commit: short_commit.clone(),
                    author: author.clone(),
                    summary: summary.clone(),
                    x: *x as f32,
                    y: *y as f32,
                });
                tracing::info!(
                    target: "workbench",
                    "blame commit menu opened: commit={short_commit} pos={x},{y}"
                );
                // 把焦点移到根视图：Esc 由根视图处理为「关闭菜单」，不会触发阅读视图的 Esc 关闭。
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
        }
    }

    /// 关闭 Blame 提交右键菜单并把焦点还给阅读视图（仍在阅读模式时）。
    pub(crate) fn close_blame_commit_menu_with_focus(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.blame_commit_menu.take().is_some() {
            if self.reader_active() {
                self.file_view.update(cx, |view, cx| view.focus(window, cx));
            }
            cx.notify();
        }
    }

    /// 读取右键菜单所指提交的真实元数据，再打开历史（`file_only` 为假）或该提交中当前文件的 Diff。
    pub(crate) fn activate_blame_commit_menu(
        &mut self,
        file_only: bool,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.blame_commit_menu.take() else {
            return;
        };
        let repo = match &self.workspace {
            Workspace::Repo(state) => state.repo.clone(),
            _ => return,
        };
        let path = if file_only {
            match &self.workspace {
                Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.path.clone()),
                _ => None,
            }
        } else {
            None
        };
        if file_only && path.is_none() {
            if self.reader_active() {
                self.file_view.update(cx, |view, cx| view.focus(window, cx));
            }
            self.set_status("当前没有打开的文件", true, cx);
            return;
        }
        let generation = self.next_commit_generation();
        self.set_task("读取提交信息…", cx);
        self.set_status(format!("正在读取提交 {}…", menu.short_commit), false, cx);
        let commit_id = menu.commit_id.clone();
        tracing::info!(
            target: "workbench",
            "blame commit menu action: commit={} file_only={file_only}",
            menu.short_commit
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { repo_job::load_commit_info(&repo, &commit_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_blame_commit_loaded(generation, path, result, cx);
            });
        })
        .detach();
    }

    fn on_blame_commit_loaded(
        &mut self,
        generation: u64,
        pending_file: Option<String>,
        result: Result<CommitInfo, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.commit_generation {
            return;
        }
        self.set_task("空闲", cx);
        match result {
            Ok(commit) => {
                if let Workspace::Repo(state) = &mut self.workspace {
                    state.pending_commit_file = pending_file;
                    state.selection = None;
                }
                self.select_commit(commit, cx);
            }
            Err(JobError::Cancelled) => {}
            Err(JobError::Message(message)) => {
                self.set_status(format!("读取提交失败：{message}"), true, cx);
            }
        }
    }

    /// 复制 Blame 提交右键菜单对应的完整提交 ID。
    pub(crate) fn copy_blame_commit_id(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.blame_commit_menu.take() else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(menu.commit_id.clone()));
        tracing::info!(
            target: "workbench",
            "blame commit id copied: {}",
            menu.commit_id
        );
        if self.reader_active() {
            self.file_view.update(cx, |view, cx| view.focus(window, cx));
        }
        self.set_status(format!("已复制提交 ID：{}", menu.commit_id), false, cx);
    }

    // ---- 快速打开与命令入口 ----------------------------------------------------

    /// `Ctrl+P`：仓库模式切到文件标签页并聚焦筛选框。
    pub(crate) fn on_quick_open(
        &mut self,
        _: &crate::workbench::QuickOpen,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_file_picker(window, cx);
    }

    /// 快速打开文件：切到文件标签页、清空并聚焦筛选框。
    pub(crate) fn open_quick_file_picker(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.workspace, Workspace::Repo(_)) {
            self.set_status("快速打开文件仅在仓库模式可用", true, cx);
            return;
        }
        self.blame_commit_menu = None;
        self.switch_tab(LeftTab::Files, cx);
        if let Workspace::Repo(state) = &mut self.workspace {
            state.changed_only = false;
            state.file_filter.clear();
            state.tree_cursor = None;
            cx.notify();
        }
        self.reset_file_tree_scroll();
        let input = self.file_filter_input.clone();
        input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        tracing::info!(target: "workbench", "quick open focused");
        self.set_status(
            "快速打开：输入文件名或路径（子序列模糊匹配，文件名优先），回车打开首个",
            false,
            cx,
        );
    }

    /// 以阅读视图打开当前仓库文件（当前 Diff 对应的文件，或当前已打开的阅读文件）。
    pub(crate) fn open_reader_for_current(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.workspace, Workspace::Repo(_)) {
            self.set_status("阅读视图仅在仓库模式可用", true, cx);
            return;
        }
        let path = match &self.workspace {
            Workspace::Repo(state) => state
                .open_file
                .as_ref()
                .map(|open| open.path.clone())
                .or_else(|| self.current.as_ref().map(|current| current.path.clone())),
            _ => None,
        };
        match path {
            Some(path) => self.open_repo_file(path, FileViewMode::Read, cx),
            None => self.set_status("当前没有可查看的文件（先打开一个文件或差异）", true, cx),
        }
    }

    /// 切换当前阅读文件的 Blame 显示。
    pub(crate) fn toggle_blame_view(&mut self, cx: &mut Context<Self>) {
        let mode = match &self.workspace {
            Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.mode),
            _ => None,
        };
        let Some(mode) = mode else {
            self.set_status(
                "请先在「文件」标签页打开一个文件，再切换 Blame 显示",
                true,
                cx,
            );
            return;
        };
        let next = match mode {
            FileViewMode::Read => FileViewMode::Blame,
            FileViewMode::Blame => FileViewMode::Read,
        };
        self.set_open_file_mode(next, cx);
    }

    // ---- 筛选输入 -----------------------------------------------------------

    /// 切换文件树的「仅改动」筛选（开启时自动展开包含变更文件的目录，之后仍可手动折叠）。
    pub(crate) fn toggle_changed_only_filter(&mut self, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.changed_only = !state.changed_only;
            let changed_only = state.changed_only;
            if changed_only {
                for dir in crate::repo_model::changed_dir_paths(&state.file_entries) {
                    state.expanded_dirs.insert(dir);
                }
            }
            tracing::info!(target: "workbench", "file tree changed-only filter: {changed_only}");
            cx.notify();
        }
    }

    /// 把文件树列表滚回顶部（筛选内容变化 / 快速打开时避免沿用旧滚动位置）。
    pub(crate) fn reset_file_tree_scroll(&mut self) {
        let handle = self.file_tree_scroll.clone();
        handle.scroll_to_item_strict(0, gpui::ScrollStrategy::Top);
    }

    /// 文件筛选输入框内容变化：更新筛选文本并重绘树，同时在状态栏提示匹配数量。
    pub(crate) fn on_file_filter_changed(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.workspace, Workspace::Repo(_)) {
            return;
        }
        let text = self.file_filter_input.read(cx).value().to_string();
        let changed = if let Workspace::Repo(state) = &mut self.workspace
            && state.file_filter != text
        {
            state.file_filter = text.clone();
            state.tree_cursor = None;
            cx.notify();
            true
        } else {
            false
        };
        if changed {
            self.reset_file_tree_scroll();
            if !text.trim().is_empty() {
                let count = self.visible_file_rows().len();
                self.set_status(
                    format!("快速打开：{count} 个匹配 · Enter 打开首个 · Esc 清空"),
                    false,
                    cx,
                );
            } else {
                self.set_status("文件树：显示全部文件", false, cx);
            }
        }
    }

    /// 筛选输入框按 Enter：打开筛选结果中的第一个文件（快速打开）。
    pub(crate) fn on_file_filter_enter(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let filter_empty = match &self.workspace {
            Workspace::Repo(state) => state.file_filter.trim().is_empty(),
            _ => true,
        };
        if filter_empty {
            // 输入为空时回车不做静默打开，避免误开树中第一个无关文件。
            self.set_status(
                "快速打开：请输入文件名或路径，再按回车打开首个匹配",
                false,
                cx,
            );
            return;
        }
        let first = self
            .visible_file_rows()
            .into_iter()
            .find_map(|row| match row {
                FileTreeRow::File { path, .. } | FileTreeRow::SearchFile { path, .. } => Some(path),
                FileTreeRow::Dir { .. } => None,
            });
        match first {
            Some(path) => {
                let mode = match &self.workspace {
                    Workspace::Repo(state) => state
                        .open_file
                        .as_ref()
                        .map_or(FileViewMode::Read, |open| open.mode),
                    _ => FileViewMode::Read,
                };
                self.open_repo_file(path.clone(), mode, cx);
                // 快速打开确认后清空筛选并回到目录树（祖先目录已展开），把游标定位到该文件。
                if let Workspace::Repo(state) = &mut self.workspace {
                    state.file_filter.clear();
                    state.tree_cursor = None;
                }
                let input = self.file_filter_input.clone();
                input.update(cx, |state, cx| state.set_value("", window, cx));
                let index = self.visible_file_rows().iter().position(|row| {
                    matches!(row, FileTreeRow::File { path: row_path, .. } if *row_path == path)
                });
                if let Some(index) = index {
                    self.set_tree_cursor(Some(index), cx);
                }
                cx.notify();
                // 把焦点交给阅读视图，避免 Ctrl+C 等快捷键继续被筛选框截获。
                self.file_view.update(cx, |view, cx| view.focus(window, cx));
            }
            None => self.set_status("筛选条件下没有匹配的文件", true, cx),
        }
    }

    // ---- 阅读视图查找 ---------------------------------------------------------

    /// 在当前阅读视图中执行查找（`forward` 为真取下一个，否则上一个）。
    pub(crate) fn run_file_find(&mut self, query: &str, forward: bool, cx: &mut Context<Self>) {
        if !self.file_view.read(cx).is_ready() {
            self.set_status("当前没有打开的文件", true, cx);
            return;
        }
        let same_query = self.file_view.read(cx).find_query() == query;
        if !same_query {
            self.file_view
                .update(cx, |view, cx| view.set_query(query, cx));
        }
        let hit = self.file_view.update(cx, |view, cx| {
            if forward {
                view.find_next(cx)
            } else {
                view.find_previous(cx)
            }
        });
        let (current, total) = {
            let find = self.file_view.read(cx).find();
            (find.current_index(), find.total())
        };
        match (hit, current, total) {
            (Some(_), Some(index), total) if total > 0 => {
                let position = index + 1;
                tracing::info!(
                    target: "workbench",
                    "file find match: query={query:?} position={position}/{total} forward={forward} query_changed={}",
                    !same_query
                );
                self.set_status(
                    crate::status::find_progress_text(query, position, total),
                    false,
                    cx,
                );
            }
            _ => {
                tracing::info!(
                    target: "workbench",
                    "file find no match: query={query:?} total={total} forward={forward}"
                );
                self.set_status(crate::status::find_missing_text(query), true, cx);
            }
        }
    }

    // ---- 视口懒语法高亮（阅读视图） ------------------------------------------

    /// `FileView` 请求一段连续行的语法高亮：在后台用 `IncrementalHighlighter` 计算后回传。
    pub(crate) fn on_file_syntax_range_requested(
        &mut self,
        event: &FileSyntaxRangeRequested,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.file_view.read(cx).document().cloned() else {
            return;
        };
        let path = self.file_view.read(cx).path().to_string();
        if path.is_empty() {
            return;
        }
        let theme = match self.settings.theme {
            ThemePreference::Dark => SYNTAX_THEME_DARK,
            ThemePreference::Light => SYNTAX_THEME_LIGHT,
        };
        let slot = self.active_syntax_slot();
        let cache = self.file_syntax_cache.clone();
        let cancel = self.file_syntax_cancel.clone();
        let epoch = self.file_generation;
        let start = event.start_line;
        let end = event.end_line;
        tracing::debug!(
            target: "workbench",
            "file syntax range requested: lines={start}..{end} path={path}"
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::syntax_job::highlight_range(crate::syntax_job::RangeRequest {
                        slot: &slot,
                        cache: &cache,
                        side: DiffSide::Right,
                        theme,
                        path: &path,
                        document: &document,
                        start_line: start,
                        end_line: end,
                        cancel: &cancel,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.file_generation != epoch {
                    return;
                }
                match result {
                    Ok(spans) => {
                        this.file_view.update(cx, |view, cx| {
                            view.set_syntax_spans(start, spans, cx);
                        });
                    }
                    Err(rw_diff_engine::SyntaxError::Cancelled) => {}
                    Err(error) => {
                        tracing::warn!(
                            target: "workbench",
                            "file syntax range highlight failed: lines={start}..{end} {error}"
                        );
                    }
                }
            });
        })
        .detach();
    }
}

/// 截断提交摘要（按字符数，超出加 `…`）。
fn truncate_summary(summary: &str, max_chars: usize) -> String {
    let count = summary.chars().count();
    if count <= max_chars {
        return summary.to_string();
    }
    let mut out: String = summary.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 把 `rw-service` 的逐行 blame 转换为阅读视图的行数组（下标 = 行号 - 1）。
fn blame_rows_from_service(blame: &FileBlame) -> Vec<BlameRow> {
    let max_line = blame
        .lines
        .iter()
        .map(|line| line.line as usize)
        .max()
        .unwrap_or(0);
    let mut rows = vec![
        BlameRow {
            commit_id: String::new(),
            short_commit: "—".to_string(),
            author: String::new(),
            author_time: 0,
            summary: String::new(),
            uncommitted: false,
        };
        max_line
    ];
    for line in &blame.lines {
        let Some(index) = (line.line as usize).checked_sub(1) else {
            continue;
        };
        if index >= rows.len() {
            continue;
        }
        rows[index] = BlameRow {
            commit_id: line.commit.clone().unwrap_or_default(),
            short_commit: line.short_commit.clone(),
            author: line.author.clone(),
            author_time: line.author_time,
            summary: line.summary.clone(),
            uncommitted: line.commit.is_none(),
        };
    }
    rows
}

/// 在更改分组中查找某路径对应的状态文件（优先 冲突 > 未跟踪 > 未暂存 > 已暂存）。
pub(crate) fn find_status_file(groups: &[StatusGroup], path: &str) -> Option<StatusFile> {
    let priority = |group: crate::repo_model::ChangeGroup| match group {
        crate::repo_model::ChangeGroup::Conflicted => 0,
        crate::repo_model::ChangeGroup::Untracked => 1,
        crate::repo_model::ChangeGroup::Unstaged => 2,
        crate::repo_model::ChangeGroup::Staged => 3,
    };
    groups
        .iter()
        .filter_map(|group| {
            group
                .files
                .iter()
                .find(|file| file.path == path)
                .map(|file| (priority(group.group), file.clone()))
        })
        .min_by_key(|(priority, _)| *priority)
        .map(|(_, file)| file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_service::BlameLine;

    #[test]
    fn blame_rows_map_line_numbers_to_zero_based_indices() {
        let blame = FileBlame {
            path: "a.rs".to_string(),
            lines: vec![
                BlameLine {
                    line: 1,
                    commit: Some("1111111111111111111111111111111111111111".into()),
                    short_commit: "1111111".into(),
                    author: "A".into(),
                    author_time: 100,
                    summary: "one".into(),
                },
                BlameLine {
                    line: 2,
                    commit: None,
                    short_commit: String::new(),
                    author: "Not Committed Yet".into(),
                    author_time: 200,
                    summary: "local".into(),
                },
                BlameLine {
                    line: 4,
                    commit: Some("2222222222222222222222222222222222222222".into()),
                    short_commit: "2222222".into(),
                    author: "B".into(),
                    author_time: 300,
                    summary: "two".into(),
                },
            ],
        };
        let rows = blame_rows_from_service(&blame);
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0].commit_id,
            "1111111111111111111111111111111111111111"
        );
        assert_eq!(rows[0].short_commit, "1111111");
        assert!(!rows[0].uncommitted);
        assert!(rows[1].commit_id.is_empty());
        assert!(rows[1].uncommitted);
        assert_eq!(rows[1].author, "Not Committed Yet");
        assert_eq!(rows[2].short_commit, "—");
        assert_eq!(rows[3].short_commit, "2222222");
        assert_eq!(rows[3].author_time, 300);
    }
}
