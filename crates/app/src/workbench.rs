//! 工作台根视图：顶栏、可折叠的左侧面板（更改 / 历史）、中间 DiffView、输入栏与状态栏。
//!
//! 负责：
//! - 全局快捷键（`Ctrl+Q`、`Ctrl+O`、`Ctrl+Shift+O`、`F5`、`Ctrl+B`、`Ctrl+1/2`、
//!   `Ctrl+G`、`Ctrl+F`、`F3` / `Shift+F3`、`Esc`、字号）；DiffView 自身快捷键由
//!   `rw_ui_diff::bind_keys` 注册；
//! - 后台任务编排（文件读取、解码、Diff、语法高亮、Git 状态 / 日志 / 提交差异 / 文件历史），
//!   每个任务带 generation 编号丢弃过期结果（DECISIONS D-011）；
//! - 比较模式（两个文件 / 内置示例 / 演示文档）与仓库模式（更改分组、历史浏览、提交比较）状态机；
//! - DiffView 事件处理（重算 Diff、批注入口占位、Hunk 决策内存状态）；
//! - 用户可见状态变化的 INFO 日志与错误日志。

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, KeyBinding, PathPromptOptions,
    Subscription, UniformListScrollHandle, Window,
};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::resizable::ResizableState;
use rw_diff_engine::{DiffOptions, FileStatus, SyntaxError, TextDocument};
use rw_service::{
    AnnotationId, ChangedPath, CommitInfo, GitHeadInfo, RepoHandle, ReviewService, ReviewSession,
    TreeChange, ValidationIssue, Version, VersionId, VersionParent,
};
use rw_ui_diff::{
    CopyKind, DiffSide, DiffView, DiffViewEvent, FileSyntaxRangeRequested, FileView, FileViewEvent,
    HunkDecision, SyntaxRangeRequested,
};
use rw_ui_review::{ReviewPanel, ReviewPanelEvent};

use crate::agent_model::{ExportDialogState, ImportResultDialog};
use crate::app_env::StartupConfig;
use crate::apply_model::ApplyOverlay;
use crate::cli::{APP_NAME, FileOpenMode, LaunchMode};
use crate::diff_job::{
    self, CompareInputs, JobError, PreparedDiff, SourceSpec, SyntaxSlot, new_syntax_slot,
    new_syntax_slot_with_theme,
};
use crate::input_bar::{InputBar, InputMode};
use crate::repo_job::{self, RepoSnapshot};
use crate::repo_model::{
    CommitRef, CompareScope, ComparisonModel, DiffTarget, FileTreeNode, LeftSelection, LeftTab,
    RepoFileEntry, StatusFile, StatusGroup, build_file_tree, build_repo_file_entries, group_status,
    target_for_commit_change, target_for_compare_change, target_for_status_file,
};
use crate::review_model::ReviewState;
use crate::samples::{DemoVariant, SampleKind};
use crate::session_model::{ComparisonChoice, SideSlot, VersionModel};
use crate::settings::{SYNTAX_THEME_DARK, SYNTAX_THEME_LIGHT, Settings, ThemePreference};
use crate::status;

gpui_kit::actions!(
    workbench,
    [
        Quit,
        OpenCompare,
        OpenRepository,
        OpenSamples,
        Refresh,
        ToggleLeftPanel,
        FocusPanel,
        FocusDiff,
        OpenGoToLine,
        OpenFind,
        FindNextMatch,
        FindPreviousMatch,
        CloseInput,
        IncreaseFont,
        DecreaseFont,
        ResetFont,
        ToggleReviewPanel,
        OpenPalette,
        OpenHelp,
        OpenSettings,
        QuickOpen,
    ]
);

/// 在应用启动时注册全部工作台快捷键（上下文为 `"Workbench"`）。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, Some("Workbench")),
        KeyBinding::new("ctrl-o", OpenCompare, Some("Workbench")),
        KeyBinding::new("ctrl-shift-o", OpenRepository, Some("Workbench")),
        KeyBinding::new("f5", Refresh, Some("Workbench")),
        KeyBinding::new("ctrl-b", ToggleLeftPanel, Some("Workbench")),
        KeyBinding::new("ctrl-1", FocusPanel, Some("Workbench")),
        KeyBinding::new("ctrl-2", FocusDiff, Some("Workbench")),
        KeyBinding::new("ctrl-g", OpenGoToLine, Some("Workbench")),
        KeyBinding::new("ctrl-f", OpenFind, Some("Workbench")),
        KeyBinding::new("f3", FindNextMatch, Some("Workbench")),
        KeyBinding::new("shift-f3", FindPreviousMatch, Some("Workbench")),
        KeyBinding::new("escape", CloseInput, Some("Workbench")),
        KeyBinding::new("ctrl-=", IncreaseFont, Some("Workbench")),
        KeyBinding::new("ctrl-+", IncreaseFont, Some("Workbench")),
        KeyBinding::new("ctrl--", DecreaseFont, Some("Workbench")),
        KeyBinding::new("ctrl-0", ResetFont, Some("Workbench")),
        KeyBinding::new("ctrl-alt-r", ToggleReviewPanel, Some("Workbench")),
        KeyBinding::new("ctrl-shift-p", OpenPalette, Some("Workbench")),
        KeyBinding::new("f1", OpenHelp, Some("Workbench")),
        KeyBinding::new("ctrl-,", OpenSettings, Some("Workbench")),
        KeyBinding::new("ctrl-p", QuickOpen, Some("Workbench")),
    ]);
}

/// 当前工作区模式。
pub(crate) enum Workspace {
    /// 欢迎页（无参数启动）。
    Welcome,
    /// 比较两个文件 / 示例 / 演示文档。
    Compare(CompareState),
    /// Git 仓库浏览。
    Repo(Box<RepoState>),
    /// Review Session（Original / 版本对比）。
    Session(Box<SessionState>),
}

/// 比较模式状态。
pub(crate) struct CompareState {
    /// 两侧来源（用于 F5 刷新）。
    pub inputs: CompareInputs,
    /// 左侧标题。
    pub left_title: String,
    /// 右侧标题。
    pub right_title: String,
}

/// 当前显示 Diff 的来源。
pub(crate) enum DiffOrigin {
    /// 比较模式（F5 重新读取来源）。
    Compare,
    /// 仓库模式的 Diff 目标（F5 按目标重新读取）。
    Repo(DiffTarget),
    /// 会话模式（F5 重新读取会话对比与当前文件）。
    Session,
}

/// 当前显示的 Diff 的元数据（重算、状态栏与跳转行使用）。
pub(crate) struct CurrentDiff {
    /// 左侧文档。
    pub left: Arc<TextDocument>,
    /// 右侧文档。
    pub right: Arc<TextDocument>,
    /// 左侧标题。
    pub left_title: String,
    /// 右侧标题。
    pub right_title: String,
    /// Diff 路径（Hunk ID 与状态栏使用）。
    pub path: String,
    /// 重命名来源路径。
    pub old_path: Option<String>,
    /// 文件状态。
    pub status: FileStatus,
    /// 是否为二进制文件。
    pub binary: bool,
    /// 来源。
    pub origin: DiffOrigin,
    /// 服务层给出的换行符形式提示（存在时已启用 ignore_eol）。
    pub eol_note: Option<String>,
}

/// 把准备好的 Diff 注入 DiffView 时的附加上下文。
pub(crate) struct ApplyPrepared {
    /// 左侧标题。
    pub left_title: String,
    /// 右侧标题。
    pub right_title: String,
    /// 来源。
    pub origin: DiffOrigin,
    /// 需要同步写入模型的 Diff 选项（例如会话对比的 ignore_eol）。
    pub options: Option<DiffOptions>,
    /// 换行符形式提示。
    pub eol_note: Option<String>,
}

/// 文件历史面板状态。
pub(crate) struct FileHistoryView {
    /// 目标文件路径。
    pub path: String,
    /// 提交列表。
    pub commits: Vec<CommitInfo>,
    /// 是否正在加载。
    pub loading: bool,
}

/// 仓库模式状态。
pub(crate) struct RepoState {
    /// 只读仓库服务句柄。
    pub repo: RepoHandle,
    /// 项目显示名。
    pub project_name: String,
    /// HEAD 信息。
    pub head: GitHeadInfo,
    /// 按分组整理的工作区状态。
    pub groups: Vec<StatusGroup>,
    /// 提交日志。
    pub log: Vec<CommitInfo>,
    /// 提交日志范围：`true` 仅当前分支第一父链，`false` 为 HEAD 可达全部提交。
    pub history_first_parent: bool,
    /// 历史标签页是否展开提交详情（提交文件列表）；`false` 显示提交日志列表。
    pub commit_detail_open: bool,
    /// 比较选择模型。
    pub comparison: ComparisonModel,
    /// 当前标签页。
    pub tab: LeftTab,
    /// 历史中选中的提交。
    pub selected_commit: Option<CommitInfo>,
    /// 选中提交的变更文件列表。
    pub commit_changes: Vec<TreeChange>,
    /// 提交变更是否正在加载。
    pub commit_changes_loading: bool,
    /// 提交 A ↔ 提交 B 的变更文件列表。
    pub compare_changes: Vec<TreeChange>,
    /// 提交对变更是否正在加载。
    pub compare_changes_loading: bool,
    /// 已加载的提交对（`a.id`, `b.id`）。
    pub compare_changes_for: Option<(String, String)>,
    /// 文件历史视图。
    pub file_history: Option<FileHistoryView>,
    /// 左侧面板高亮的行。
    pub selection: Option<LeftSelection>,
    /// 从文件历史点击提交后，待打开的路径。
    pub pending_commit_file: Option<String>,
    /// Files 标签页：全部文件条目（HEAD 树 + 状态 + 未跟踪）。
    pub file_entries: Vec<RepoFileEntry>,
    /// Files 标签页：有变更徽标的文件数量（含重命名旧路径）。
    pub changed_file_count: usize,
    /// Files 标签页：文件树（目录 + 文件 + 变更徽标）。
    pub file_tree: Vec<FileTreeNode>,
    /// Files 标签页：已展开的目录路径（默认全部折叠，大仓库只显示顶层）。
    pub expanded_dirs: BTreeSet<String>,
    /// Files 标签页：筛选文本（空 = 不过滤）。
    pub file_filter: String,
    /// Files 标签页：「仅显示有改动的文件」开关。
    pub changed_only: bool,
    /// 更改 / 历史文件列表：树形结构显示开关（默认开启）。
    pub changes_tree: bool,
    /// Files 标签页键盘导航游标（当前可见行下标）。
    pub tree_cursor: Option<usize>,
    /// Files 标签页：当前打开的文件（阅读 / Blame）。
    pub open_file: Option<OpenFileState>,
}

impl RepoState {
    /// Files 标签页：某个路径的变更徽标（未变更 / 未知为 `None`）。
    pub(crate) fn file_badge(&self, path: &str) -> Option<&'static str> {
        self.file_entries
            .binary_search_by(|entry| entry.path.as_str().cmp(path))
            .ok()
            .and_then(|index| self.file_entries[index].badge)
    }

    /// 由打开的仓库与初始快照构造状态。
    fn from_snapshot(
        repo: RepoHandle,
        project_name: String,
        snapshot: RepoSnapshot,
    ) -> (Self, Option<StatusFile>) {
        let groups = group_status(&snapshot.status);
        let first_change = groups
            .first()
            .and_then(|group| group.files.first())
            .cloned();
        let file_entries = build_repo_file_entries(&snapshot.head_paths, &snapshot.status);
        let file_tree = build_file_tree(&file_entries);
        let changed_file_count = file_entries.iter().filter(|e| e.badge.is_some()).count();
        let state = Self {
            repo,
            project_name,
            head: snapshot.head,
            groups,
            log: snapshot.log,
            history_first_parent: true,
            commit_detail_open: false,
            comparison: ComparisonModel::new(),
            tab: LeftTab::Changes,
            selected_commit: None,
            commit_changes: Vec::new(),
            commit_changes_loading: false,
            compare_changes: Vec::new(),
            compare_changes_loading: false,
            compare_changes_for: None,
            file_history: None,
            selection: None,
            pending_commit_file: None,
            file_entries,
            changed_file_count,
            file_tree,
            expanded_dirs: BTreeSet::new(),
            file_filter: String::new(),
            changed_only: false,
            changes_tree: true,
            tree_cursor: None,
            open_file: None,
        };
        (state, first_change)
    }

    /// 用新快照更新状态（保留标签页、选中文件与历史选择）。
    fn apply_snapshot(&mut self, snapshot: RepoSnapshot) {
        self.head = snapshot.head;
        self.groups = group_status(&snapshot.status);
        let previous_changed_paths: BTreeSet<String> = if self.changed_only {
            self.file_entries
                .iter()
                .filter(|entry| entry.badge.is_some())
                .map(|entry| entry.path.clone())
                .collect()
        } else {
            BTreeSet::new()
        };
        self.file_entries = build_repo_file_entries(&snapshot.head_paths, &snapshot.status);
        self.changed_file_count = self
            .file_entries
            .iter()
            .filter(|entry| entry.badge.is_some())
            .count();
        self.file_tree = build_file_tree(&self.file_entries);
        if self.changed_only {
            // 只为「新出现变更的文件」展开祖先目录；用户手动折叠、变更集合未变化的目录保持折叠。
            for entry in &self.file_entries {
                if entry.badge.is_some() && !previous_changed_paths.contains(&entry.path) {
                    for dir in crate::repo_model::ancestor_dirs(&entry.path) {
                        self.expanded_dirs.insert(dir);
                    }
                }
            }
        }
        self.log = snapshot.log;
    }
}

/// 单文件阅读视图模式（Files 标签页）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileViewMode {
    /// 阅读模式（仅代码与行号）。
    Read,
    /// Blame 模式（左侧显示逐行提交 / 作者 / 日期）。
    Blame,
}

impl FileViewMode {
    /// 界面按钮标签。
    pub(crate) fn label(self) -> &'static str {
        match self {
            FileViewMode::Read => "阅读",
            FileViewMode::Blame => "Blame",
        }
    }
}

/// Files 标签页当前打开的文件阅读状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenFileState {
    /// 仓库相对路径。
    pub path: String,
    /// 阅读 / Blame 模式。
    pub mode: FileViewMode,
    /// 文档内容来自 HEAD（工作区文件不存在，如已删除）。
    pub from_head: bool,
    /// 读取失败 / 二进制等错误说明。
    pub error: Option<String>,
    /// 静默重载（仓库刷新 / 主题切换触发）：不切标签页、不覆盖状态栏提示。
    pub silent: bool,
    /// 静默重载后要恢复的视口顶部行号（0 起始）。
    pub restore_line: Option<usize>,
}

/// 逐文件 Blame 结果缓存上限（按最近最少使用淘汰）。
pub(crate) const BLAME_CACHE_CAPACITY: usize = 20;

/// 有界 LRU 缓存的逐文件 Blame 结果：最多保留 [`BLAME_CACHE_CAPACITY`] 个文件。
#[derive(Default)]
pub(crate) struct BlameCache {
    entries: HashMap<String, Arc<Vec<rw_ui_diff::BlameRow>>>,
    /// 使用顺序：队首最久未使用，队尾最近使用。
    order: VecDeque<String>,
}

impl BlameCache {
    /// 读取缓存并标记为最近使用；未命中返回 `None`。
    pub(crate) fn get(&mut self, path: &str) -> Option<Arc<Vec<rw_ui_diff::BlameRow>>> {
        let rows = self.entries.get(path).cloned()?;
        self.touch(path);
        Some(rows)
    }

    /// 写入缓存并按需淘汰最久未使用的条目。
    pub(crate) fn insert(&mut self, path: String, rows: Arc<Vec<rw_ui_diff::BlameRow>>) {
        self.entries.insert(path.clone(), rows);
        self.touch(&path);
        while self.entries.len() > BLAME_CACHE_CAPACITY {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// 清空缓存（F5 / 打开新仓库时调用）。
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn touch(&mut self, path: &str) {
        self.order.retain(|existing| existing != path);
        self.order.push_back(path.to_string());
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// 轻量 Toast 提示（自动消失）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToastState {
    /// 提示文本。
    pub text: String,
}

/// Toast 自动消失时长（毫秒）。
const TOAST_DURATION_MS: u64 = 2200;

/// Blame 列右键菜单状态（针对某一行的提交）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BlameCommitMenu {
    /// 完整提交 ID。
    pub commit_id: String,
    /// 缩写提交 ID。
    pub short_commit: String,
    /// 作者名。
    pub author: String,
    /// 提交摘要。
    pub summary: String,
    /// 鼠标窗口坐标 X（逻辑像素）。
    pub x: f32,
    /// 鼠标窗口坐标 Y（逻辑像素）。
    pub y: f32,
}

/// 历史提交 A / B 槽位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickSlot {
    /// 提交 A（旧）。
    A,
    /// 提交 B（新）。
    B,
}

/// 会话模式下的版本操作内联表单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VersionForm {
    /// 新建版本（基于 Original 或选中的版本）。
    NewVersion {
        /// 父级。
        parent: VersionParent,
        /// 父级显示说明（`Original` 或 `版本 A`）。
        parent_label: String,
    },
    /// 编辑版本说明。
    EditDescription {
        /// 目标版本。
        version_id: VersionId,
        /// 版本标签。
        label: String,
    },
    /// 删除未应用版本的二次确认。
    DeleteConfirm {
        /// 目标版本。
        version_id: VersionId,
        /// 版本标签。
        label: String,
    },
}

/// 会话模式状态：当前会话、版本模型、对比端与变更文件列表。
pub(crate) struct SessionState {
    /// 仓库工作区根目录。
    pub repo_root: PathBuf,
    /// 项目显示名。
    pub project_name: String,
    /// 仓库 HEAD 信息。
    pub head: GitHeadInfo,
    /// 当前会话。
    pub session: ReviewSession,
    /// 版本列表（服务顺序）。
    pub versions: Vec<Version>,
    /// 版本栏模型（芯片与选中项）。
    pub version_model: VersionModel,
    /// 左右对比端。
    pub comparison: ComparisonChoice,
    /// 当前对比下的变更文件列表。
    pub changed: Vec<ChangedPath>,
    /// 变更文件列表是否正在加载。
    pub changed_loading: bool,
    /// 左侧面板选中的文件路径。
    pub selected_file: Option<String>,
    /// 正在展开的左右对比端选择器。
    pub side_selector: Option<SideSlot>,
    /// 当前打开的版本操作表单。
    pub form: Option<VersionForm>,
    /// 右侧 Review 面板状态（快照、新建编辑器、提示、待定位请求等）。
    pub review: ReviewState,
    /// 上一次对比右侧的版本（用于检测切换到更新轮次时重定位批注）。
    pub last_right_version: Option<VersionId>,
    /// Apply「选中文件」范围在左侧列表中勾选的文件路径。
    pub selected_apply_files: BTreeSet<String>,
    /// 当前会话已记录的 Hunk 决策（按 `(版本, 路径)`；仅 Original ↔ 版本 对比可用于 Apply Hunk 范围）。
    pub apply_hunks: BTreeMap<(VersionId, String), Vec<(String, HunkDecision)>>,
}

/// 会话选择器状态（仓库模式与会话模式共用）。
#[derive(Default)]
pub(crate) struct SessionPickerState {
    /// 选择器面板是否展开。
    pub open: bool,
    /// 当前仓库的会话列表。
    pub sessions: Vec<ReviewSession>,
    /// 是否正在读取会话列表。
    pub loading: bool,
    /// 列表请求代次。
    pub generation: u64,
    /// 「新建会话」标题表单是否展开。
    pub new_form_open: bool,
}

/// 命令面板状态（查询文本保存在 `palette_input` 中，过滤结果每帧计算）。
#[derive(Default)]
pub(crate) struct PaletteState {
    /// 是否展开命令面板覆盖层。
    pub open: bool,
    /// 当前选中的过滤结果下标。
    pub selected: usize,
}

/// 运行时环境：启动模式、应用数据目录、人工身份与服务句柄。
pub(crate) struct AppRuntime {
    /// 启动模式。
    pub launch: LaunchMode,
    /// 应用数据目录。
    pub data_dir: PathBuf,
    /// 人工身份名称。
    pub human_name: String,
    /// 已打开的应用服务句柄。
    pub service: Option<ReviewService>,
    /// 打开应用服务失败时的错误说明。
    pub service_error: Option<String>,
    /// 启动恢复（Apply journal）摘要文本。
    pub startup_recovery_summary: String,
    /// 状态栏持久显示的恢复徽标（确有恢复动作 / 错误时）。
    pub recovery_badge: Option<String>,
    /// 启动阶段任务代次。
    pub service_generation: u64,
}

impl AppRuntime {
    /// 由启动配置构造运行时环境（服务尚未打开）。
    fn new(config: &StartupConfig, service_generation: u64) -> Self {
        Self {
            launch: config.launch.clone(),
            data_dir: config.data_dir.clone(),
            human_name: config.human_name.clone(),
            service: None,
            service_error: None,
            startup_recovery_summary: String::new(),
            recovery_badge: None,
            service_generation,
        }
    }
}

/// 会话相关后台任务的代次与进度状态。
#[derive(Default)]
pub(crate) struct SessionJobs {
    /// 会话数据束（打开 / 刷新版本）代次。
    pub bundle_generation: u64,
    /// 会话对比变更列表代次。
    pub compare_generation: u64,
    /// 会话 / 版本操作代次。
    pub action_generation: u64,
    /// 新建会话代次与取消标志。
    pub create_generation: u64,
    pub create_cancel: Option<Arc<AtomicBool>>,
    /// 新建会话 / 演示生成进度文本。
    pub progress: Option<String>,
    /// 会话纪元：进入新会话时递增，用于丢弃旧会话的异步结果。
    pub session_epoch: u64,
    /// Review 面板快照刷新代次。
    pub review_generation: u64,
    /// 批注重定位任务代次。
    pub relocation_generation: u64,
    /// Review 包导出任务代次。
    pub export_generation: u64,
    /// Agent Result 导入任务代次。
    pub import_generation: u64,
    /// Apply 预览 / 执行任务代次。
    pub apply_generation: u64,
    /// Apply 历史 / 撤销任务代次。
    pub history_generation: u64,
}

/// 工作台根视图。
pub(crate) struct Workbench {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) panel_focus: FocusHandle,
    pub(crate) diff_view: Entity<DiffView>,
    /// 单文件阅读视图（Files 标签页点击文件）。
    pub(crate) file_view: Entity<FileView>,
    /// Files 标签页筛选输入框。
    pub(crate) file_filter_input: Entity<InputState>,
    /// Files 标签页文件树列表的滚动句柄（虚拟化列表跨重绘保持位置）。
    pub(crate) file_tree_scroll: UniformListScrollHandle,
    /// 阅读视图打开期间执行过仓库刷新：记录需要延后重载的仓库 Diff 目标，离开阅读视图时重载。
    pub(crate) stale_repo_target: Option<DiffTarget>,
    /// 文件阅读内容加载代次与取消标志。
    pub(crate) file_generation: u64,
    pub(crate) file_cancel: Option<Arc<AtomicBool>>,
    /// Blame 加载代次与取消标志。
    pub(crate) blame_generation: u64,
    pub(crate) blame_cancel: Option<Arc<AtomicBool>>,
    /// 阅读视图的增量语法高亮缓存（与 DiffView 的分开，避免互相顶替缓存槽位）。
    pub(crate) file_syntax_cache: Arc<Mutex<crate::syntax_job::SyntaxCache>>,
    /// 阅读视图语法任务的取消标志（切换文件 / 关闭时置位并替换）。
    pub(crate) file_syntax_cancel: Arc<AtomicBool>,
    /// 打开新仓库后需要清空文件筛选输入框（渲染时拿到 window 再重置）。
    pub(crate) file_filter_reset_pending: bool,
    /// 每个阅读文件上次离开时的视口顶部行（0 起始），切回该文件时恢复阅读位置。
    pub(crate) reader_scroll_lines: BTreeMap<String, usize>,
    /// Blame 结果缓存（F5 / 打开新仓库时清空），切回文件或再次切换 Blame 时即时显示。
    pub(crate) blame_cache: BlameCache,
    /// Blame 列右键提交菜单状态。
    pub(crate) blame_commit_menu: Option<BlameCommitMenu>,
    /// 从资源管理器 / `--read` / `--blame` 请求打开的文件（仓库打开完成后定位并打开）。
    pub(crate) pending_shell_open: Option<(PathBuf, FileViewMode)>,
    /// Windows 资源管理器右键菜单是否已注册（设置覆盖层展示状态用）。
    pub(crate) shell_integration_installed: bool,
    pub(crate) input_bar: InputBar,
    pub(crate) gpu_name: Arc<Mutex<Option<String>>>,
    pub(crate) last_scale_factor: f32,
    pub(crate) workspace: Workspace,
    pub(crate) left_collapsed: bool,
    pub(crate) status_message: String,
    pub(crate) status_is_error: bool,
    /// 当前显示的 Toast 提示（自动消失）。
    pub(crate) toast: Option<ToastState>,
    /// Toast 代次：新 Toast 让旧定时器失效。
    pub(crate) toast_generation: u64,
    /// 反馈对话框是否展开。
    pub(crate) feedback_open: bool,
    /// 反馈截图是否正在后台截取。
    pub(crate) feedback_capture_pending: bool,
    /// 反馈分类（缺陷 / 体验 / 建议）。
    pub(crate) feedback_category: crate::feedback::FeedbackCategory,
    /// 反馈问题描述输入框。
    pub(crate) feedback_body: Entity<TextareaState>,
    /// 已截取的反馈截图（路径 + PNG 字节）。
    pub(crate) feedback_screenshot: Option<crate::feedback::CapturedScreenshot>,
    /// 反馈是否附带截图（默认开启；截图失败时关闭）。
    pub(crate) feedback_screenshot_enabled: bool,
    /// 反馈截图失败说明。
    pub(crate) feedback_screenshot_error: Option<String>,
    /// 反馈对话框提示（文本，是否错误）。
    pub(crate) feedback_notice: Option<(String, bool)>,
    /// 反馈截图代次（丢弃过期结果）。
    pub(crate) feedback_generation: u64,
    /// 下次渲染时清空反馈输入框（需要 window）。
    pub(crate) feedback_reset_pending: bool,
    /// 是否正在执行 GitHub 点赞请求。
    pub(crate) github_like_busy: bool,
    /// 点赞任务代次（丢弃过期结果）。
    pub(crate) github_like_generation: u64,
    /// 点赞结果提示（文本，是否错误 / 部分失败）。
    pub(crate) github_like_notice: Option<(String, bool)>,
    pub(crate) task_state: String,
    pub(crate) current: Option<CurrentDiff>,
    /// 正在后台加载的仓库 Diff 目标（`current` 在加载完成前为空，刷新时需要据此取消 / 重载）。
    pub(crate) in_flight_repo_target: Option<DiffTarget>,
    pub(crate) diff_generation: u64,
    pub(crate) diff_cancel: Option<Arc<AtomicBool>>,
    pub(crate) repo_generation: u64,
    pub(crate) repo_cancel: Option<Arc<AtomicBool>>,
    pub(crate) commit_generation: u64,
    pub(crate) compare_generation: u64,
    pub(crate) history_generation: u64,
    pub(crate) syntax_slot: SyntaxSlot,
    /// 浅色主题使用的语法高亮器槽（与 [`Self::syntax_slot`] 分开缓存）。
    pub(crate) syntax_slot_light: SyntaxSlot,
    /// 视口懒语法高亮的增量高亮器缓存（每侧一个，按主题 / 路径 / 文档实例复用）。
    pub(crate) syntax_cache: Arc<Mutex<crate::syntax_job::SyntaxCache>>,
    /// 当前 Diff 的语法任务取消标志（切换文件 / 重新加载时置位）。
    pub(crate) syntax_cancel: Arc<AtomicBool>,
    /// Diff 重载代次：过期的语法高亮结果一律丢弃。
    pub(crate) syntax_epoch: u64,
    /// 本轮内存中的逐文件 Hunk 决策（路径 → 已决定的 `(hunk_id, decision)` 列表）。
    pub(crate) decision_memory: BTreeMap<String, Vec<(String, HunkDecision)>>,
    /// 提交后本地审核状态（已审阅标记与已查看文件，持久化在应用数据目录）。
    pub(crate) commit_reviews: crate::commit_review::CommitReviewStore,
    /// 启动环境、应用服务与恢复摘要。
    pub(crate) app: AppRuntime,
    /// 会话任务代次与进度。
    pub(crate) session_jobs: SessionJobs,
    /// 仓库 / 会话模式共用的会话选择器状态。
    pub(crate) picker: SessionPickerState,
    /// 新建会话标题输入框。
    pub(crate) session_title_input: Entity<InputState>,
    /// 版本说明 / 新建版本说明输入框。
    pub(crate) version_input: Entity<InputState>,
    /// 右侧 Review 面板实体（rw-ui-review）。
    pub(crate) review_panel: Entity<ReviewPanel>,
    /// 三栏可拖动布局的持久状态（应用会话内保留左右面板宽度）。
    pub(crate) split_state: Entity<ResizableState>,
    /// Review 面板是否展开（仅会话模式生效，`Ctrl+Alt+R` / 工具栏切换）。
    pub(crate) review_panel_visible: bool,
    /// 下一次打开会话时优先选中的文件（演示数据入口）。
    pub(crate) pending_session_file: Option<String>,
    /// 下一次打开会话时优先选中的批注（演示数据入口）。
    pub(crate) pending_selected_annotation: Option<AnnotationId>,
    /// 下一次打开会话时预先注入的评估校验警告（演示数据入口）。
    pub(crate) pending_review_warnings: BTreeMap<AnnotationId, Vec<ValidationIssue>>,
    /// 命令面板输入框（查询文本）。
    pub(crate) palette_input: Entity<InputState>,
    /// 命令面板展开状态与选中下标。
    pub(crate) palette: PaletteState,
    /// 帮助覆盖层是否展开。
    pub(crate) help_open: bool,
    /// 设置覆盖层是否展开。
    pub(crate) settings_open: bool,
    /// 关于覆盖层是否展开。
    pub(crate) about_open: bool,
    /// 设置覆盖层当前选中的左侧导航页签。
    pub(crate) settings_tab: crate::settings_ui::SettingsTab,
    /// 用户偏好设置（主题 / 强调色 / 代码字体与字号 / 自动更新），保存在 `settings.json`。
    pub(crate) settings: Settings,
    /// 自动更新状态（空闲 / 检查中 / 下载中 / 待重启 / 失败）。
    pub(crate) update_state: crate::update_actions::UpdateUiState,
    /// 自动更新任务代次（丢弃过期的检查 / 下载结果）。
    pub(crate) update_generation: u64,
    /// 最近一次检查到的最新版本号（例如 `0.2.0`）。
    pub(crate) update_latest_version: Option<String>,
    /// 最近一次检查到的最新 Release 说明（GitHub 自动生成的版本差异文案）。
    pub(crate) update_release_notes: Option<String>,
    /// 导出 Review 包对话框状态。
    pub(crate) export_dialog: Option<ExportDialogState>,
    /// 导入 Agent 结果摘要 / 错误对话框。
    pub(crate) import_result: Option<ImportResultDialog>,
    /// Apply 预览 / 执行对话框或 Apply 历史覆盖层。
    pub(crate) apply_overlay: Option<ApplyOverlay>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

/// 注册 DiffView、Review 面板与各输入框事件订阅。
#[allow(clippy::too_many_arguments)]
fn subscribe_events(
    window: &mut Window,
    cx: &mut Context<Workbench>,
    diff_view: &Entity<DiffView>,
    file_view: &Entity<FileView>,
    file_filter_input: &Entity<InputState>,
    review_panel: &Entity<ReviewPanel>,
    input_state: &Entity<InputState>,
    session_title_input: &Entity<InputState>,
    version_input: &Entity<InputState>,
    palette_input: &Entity<InputState>,
    feedback_body: &Entity<TextareaState>,
) -> Vec<Subscription> {
    let mut subscriptions = Vec::new();
    subscriptions.push(cx.subscribe_in(
        diff_view,
        &*window,
        |this, _view, event: &DiffViewEvent, window, cx| {
            this.on_diff_event(event, window, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        diff_view,
        &*window,
        |this, _view, event: &SyntaxRangeRequested, _window, cx| {
            this.on_syntax_range_requested(event, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        file_view,
        &*window,
        |this, _view, event: &FileSyntaxRangeRequested, _window, cx| {
            this.on_file_syntax_range_requested(event, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        file_filter_input,
        &*window,
        |this, _input, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.on_file_filter_changed(cx),
            InputEvent::PressEnter { .. } => this.on_file_filter_enter(window, cx),
            _ => {}
        },
    ));
    subscriptions.push(cx.subscribe_in(
        file_view,
        &*window,
        |this, _view, event: &FileViewEvent, window, cx| {
            this.on_file_view_event(event, window, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        review_panel,
        &*window,
        |this, _panel, event: &ReviewPanelEvent, window, cx| {
            this.on_review_event(event.clone(), window, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        input_state,
        &*window,
        |this, _input, event: &InputEvent, window, cx| {
            this.on_input_event(event, window, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        session_title_input,
        &*window,
        |this, _input, event: &InputEvent, _window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit_new_session(cx);
            }
        },
    ));
    subscriptions.push(cx.subscribe_in(
        version_input,
        &*window,
        |this, _input, event: &InputEvent, _window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit_version_form(cx);
            }
        },
    ));
    subscriptions.push(cx.subscribe_in(
        palette_input,
        &*window,
        |this, _input, event: &InputEvent, window, cx| {
            this.on_palette_input_event(event, window, cx);
        },
    ));
    subscriptions.push(cx.subscribe_in(
        feedback_body,
        &*window,
        |_this, _input, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        },
    ));
    subscriptions
}

impl Workbench {
    /// 创建工作台：初始化主题、DiffView、输入栏、事件订阅并启动初始加载。
    #[allow(clippy::too_many_lines)]
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        config: StartupConfig,
        gpu_name: Arc<Mutex<Option<String>>>,
    ) -> Self {
        window.set_window_title(APP_NAME);
        let (settings, settings_warning) = Settings::load(&config.data_dir);
        let (commit_reviews, review_warning) =
            crate::commit_review::CommitReviewStore::load(&config.data_dir);
        crate::settings_ui::apply_theme_preferences(&settings, Some(window), cx);

        let focus_handle = cx.focus_handle();
        let panel_focus = cx.focus_handle();
        let diff_view = cx.new(|cx| DiffView::new(window, cx));
        diff_view.update(cx, |view, cx| {
            view.set_font_family(&settings.editor_font_family, cx);
            view.set_font_size(settings.editor_font_size_px, cx);
        });
        let file_view = cx.new(|cx| FileView::new(window, cx));
        file_view.update(cx, |view, cx| {
            view.set_font_family(&settings.editor_font_family, cx);
            view.set_font_size(settings.editor_font_size_px, cx);
        });
        let file_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("筛选 / 快速打开文件")
                .clean_on_escape()
        });
        let input_state =
            cx.new(|cx| InputState::new(window, cx).placeholder(InputMode::Find.placeholder()));
        let session_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入会话标题（支持中文）"));
        let version_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入版本说明（可留空）"));
        let palette_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入命令（支持中文与英文关键词，例如：导出 / apply / 字号）")
        });
        let review_panel = cx.new(|cx| ReviewPanel::new(window, cx));
        let feedback_body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(6)
                .placeholder("请描述遇到的问题、复现步骤或建议（支持中文与粘贴）…")
        });
        let split_state = cx.new(|_| ResizableState::default());

        let subscriptions = subscribe_events(
            window,
            cx,
            &diff_view,
            &file_view,
            &file_filter_input,
            &review_panel,
            &input_state,
            &session_title_input,
            &version_input,
            &palette_input,
            &feedback_body,
        );

        let scale = window.scale_factor();
        tracing::info!(
            target: "workbench",
            "window opened: title={:?} scale_factor={:.2}",
            APP_NAME,
            scale
        );
        tracing::info!(
            target: "workbench",
            "workbench initialized: mode={} data_dir={} human={}",
            launch_description(&config.launch),
            config.data_dir.display(),
            config.human_name
        );

        let mut workbench = Self {
            focus_handle,
            panel_focus,
            diff_view,
            file_view,
            file_filter_input,
            file_tree_scroll: UniformListScrollHandle::new(),
            stale_repo_target: None,
            file_generation: 0,
            file_cancel: None,
            blame_generation: 0,
            blame_cancel: None,
            file_syntax_cache: Arc::new(Mutex::new(crate::syntax_job::SyntaxCache::default())),
            file_syntax_cancel: Arc::new(AtomicBool::new(false)),
            file_filter_reset_pending: false,
            reader_scroll_lines: BTreeMap::new(),
            blame_cache: BlameCache::default(),
            blame_commit_menu: None,
            pending_shell_open: None,
            shell_integration_installed: false,
            input_bar: InputBar::new(input_state),
            gpu_name,
            last_scale_factor: scale,
            workspace: Workspace::Welcome,
            left_collapsed: false,
            status_message: "就绪".to_string(),
            status_is_error: false,
            toast: None,
            toast_generation: 0,
            feedback_open: false,
            feedback_capture_pending: false,
            feedback_category: crate::feedback::FeedbackCategory::Bug,
            feedback_body,
            feedback_screenshot: None,
            feedback_screenshot_enabled: false,
            feedback_screenshot_error: None,
            feedback_notice: None,
            feedback_generation: 0,
            feedback_reset_pending: false,
            github_like_busy: false,
            github_like_generation: 0,
            github_like_notice: None,
            task_state: "空闲".to_string(),
            current: None,
            in_flight_repo_target: None,
            diff_generation: 0,
            diff_cancel: None,
            repo_generation: 0,
            repo_cancel: None,
            commit_generation: 0,
            compare_generation: 0,
            history_generation: 0,
            syntax_slot: new_syntax_slot(),
            syntax_slot_light: new_syntax_slot_with_theme(SYNTAX_THEME_LIGHT),
            syntax_cache: Arc::new(Mutex::new(crate::syntax_job::SyntaxCache::default())),
            syntax_cancel: Arc::new(AtomicBool::new(false)),
            syntax_epoch: 0,
            decision_memory: BTreeMap::new(),
            commit_reviews,
            app: AppRuntime::new(&config, 1),
            session_jobs: SessionJobs::default(),
            picker: SessionPickerState::default(),
            session_title_input,
            version_input,
            review_panel,
            split_state,
            review_panel_visible: true,
            pending_session_file: None,
            pending_selected_annotation: None,
            pending_review_warnings: BTreeMap::new(),
            palette_input,
            palette: PaletteState::default(),
            help_open: false,
            settings_open: false,
            about_open: false,
            settings_tab: crate::settings_ui::SettingsTab::default(),
            settings,
            update_state: crate::update_actions::UpdateUiState::Idle,
            update_generation: 0,
            update_latest_version: None,
            update_release_notes: None,
            export_dialog: None,
            import_result: None,
            apply_overlay: None,
            _subscriptions: subscriptions,
        };
        workbench.start_launch(config.launch, cx);
        if let Some(warning) = settings_warning {
            tracing::warn!(target: "workbench", "settings warning: {warning}");
            workbench.set_status(format!("设置告警：{warning}"), true, cx);
        }
        if let Some(warning) = review_warning {
            tracing::warn!(target: "workbench", "commit review store warning: {warning}");
        }
        workbench.start_service_task(cx);
        workbench.maybe_schedule_daily_update_check(cx);
        // 默认聚焦根视图（上下文 `Workbench`）：欢迎页无 DiffView 可聚焦；
        // 需要 DiffView 快捷键时按 Ctrl+2 或点击代码行聚焦 DiffView。
        workbench.focus_handle.focus(window, cx);
        workbench
    }

    /// 按启动模式开始初始任务。
    fn start_launch(&mut self, launch: LaunchMode, cx: &mut Context<Self>) {
        match launch {
            LaunchMode::Welcome => {
                self.workspace = Workspace::Welcome;
                self.status_message =
                    "就绪 · 打开仓库（Ctrl+Shift+O）· 比较两个文件（Ctrl+O）".to_string();
                cx.notify();
            }
            LaunchMode::Samples | LaunchMode::Compare { .. } | LaunchMode::Demo { .. } => {
                let inputs = compare_inputs_for_launch(launch);
                self.start_compare(inputs, cx);
            }
            LaunchMode::Repo(_) | LaunchMode::DemoReview(_) | LaunchMode::OpenFile { .. } => {
                self.workspace = Workspace::Welcome;
                self.status_message = "正在打开应用数据…".to_string();
                self.task_state = "打开应用数据…".to_string();
                cx.notify();
            }
        }
    }

    // ---- 通用状态 ---------------------------------------------------------

    /// 设置状态栏最后一条消息。
    pub(crate) fn set_status(
        &mut self,
        text: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.status_message = text.into();
        self.status_is_error = is_error;
        cx.notify();
    }

    /// 显示一条自动消失的 Toast 提示（约 2.2 秒）；新提示会让旧提示的定时器失效。
    pub(crate) fn show_toast(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        tracing::info!(target: "workbench", "toast: {text}");
        self.toast = Some(ToastState { text });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TOAST_DURATION_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_generation == generation {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 设置后台任务状态文本。
    pub(crate) fn set_task(&mut self, label: &str, cx: &mut Context<Self>) {
        self.task_state = label.to_string();
        cx.notify();
    }

    /// 取消正在进行的 Diff 任务并使旧 generation 失效。
    pub(crate) fn cancel_diff_job(&mut self) {
        if let Some(flag) = self.diff_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.diff_generation = self.diff_generation.wrapping_add(1);
        self.in_flight_repo_target = None;
    }

    /// 静默替换在途任务时，复位被取代任务的任务栏标签。
    pub(crate) fn clear_task_if_superseded(&mut self, prefixes: &[&str], cx: &mut Context<Self>) {
        if prefixes
            .iter()
            .any(|prefix| self.task_state.starts_with(prefix))
        {
            self.set_task("空闲", cx);
        }
    }

    pub(crate) fn next_diff_generation(&mut self) -> u64 {
        self.cancel_diff_job();
        self.diff_generation
    }

    /// 当前主题对应的语法高亮器槽：深色用 `base16-ocean.dark`，浅色用 `InspiredGitHub`。
    pub(crate) fn active_syntax_slot(&self) -> SyntaxSlot {
        match self.settings.theme {
            ThemePreference::Dark => self.syntax_slot.clone(),
            ThemePreference::Light => self.syntax_slot_light.clone(),
        }
    }

    /// 取消在途的文件读取并推进代次；返回新代次。
    pub(crate) fn next_file_generation(&mut self) -> u64 {
        if let Some(flag) = self.file_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        // 切换 / 关闭文件时中止在途的视口语法高亮，避免旧文件继续占用 CPU 或写缓存槽。
        self.file_syntax_cancel.store(true, Ordering::Relaxed);
        self.file_syntax_cancel = Arc::new(AtomicBool::new(false));
        self.file_generation = self.file_generation.wrapping_add(1);
        self.file_generation
    }

    /// 取消在途的 Blame 加载并推进代次；返回新代次。
    pub(crate) fn next_blame_generation(&mut self) -> u64 {
        if let Some(flag) = self.blame_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.blame_generation = self.blame_generation.wrapping_add(1);
        self.blame_generation
    }

    pub(crate) fn next_repo_generation(&mut self) -> u64 {
        if let Some(flag) = self.repo_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.repo_generation = self.repo_generation.wrapping_add(1);
        self.repo_generation
    }

    pub(crate) fn next_commit_generation(&mut self) -> u64 {
        self.commit_generation = self.commit_generation.wrapping_add(1);
        self.commit_generation
    }

    pub(crate) fn next_compare_generation(&mut self) -> u64 {
        self.compare_generation = self.compare_generation.wrapping_add(1);
        self.compare_generation
    }

    pub(crate) fn next_history_generation(&mut self) -> u64 {
        self.history_generation = self.history_generation.wrapping_add(1);
        self.history_generation
    }

    // ---- 比较模式 ---------------------------------------------------------

    /// 取消并作废任何进行中的仓库扫描任务。
    pub(crate) fn cancel_repo_jobs(&mut self) {
        if let Some(flag) = self.repo_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.repo_generation = self.repo_generation.wrapping_add(1);
    }

    /// 启动一次比较加载（读取内容、解码、Diff、语法高亮均在后台执行）。
    fn start_compare(&mut self, inputs: CompareInputs, cx: &mut Context<Self>) {
        self.cancel_repo_jobs();
        self.cancel_session_jobs();
        let mut options = self.diff_view.read(cx).model().options().clone();
        options.ignore_eol = false;
        self.diff_view
            .update(cx, |view, cx| view.set_options(options.clone(), cx));
        let generation = self.next_diff_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.diff_cancel = Some(cancel.clone());
        let left_title = inputs.left.title();
        let right_title = inputs.right.title();
        let left_log = inputs.left.log_description();
        let right_log = inputs.right.log_description();
        let compare_state = CompareState {
            inputs: inputs.clone(),
            left_title: left_title.clone(),
            right_title: right_title.clone(),
        };
        self.workspace = Workspace::Compare(compare_state);
        self.current = None;
        self.diff_view.update(cx, |view, cx| view.set_loading(cx));
        self.set_task("计算 Diff…", cx);
        self.set_status(format!("正在比较 {left_title} ↔ {right_title}…"), false, cx);
        tracing::info!(
            target: "workbench",
            "compare started: gen={} left={} right={}",
            generation,
            left_log,
            right_log
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { diff_job::run_compare(&inputs, &options, &cancel) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_compare_loaded(generation, &left_title, &right_title, result, cx);
            });
        })
        .detach();
    }

    /// 比较模式后台加载完成。
    fn on_compare_loaded(
        &mut self,
        generation: u64,
        left_title: &str,
        right_title: &str,
        result: Result<PreparedDiff, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.diff_generation {
            tracing::info!(
                target: "workbench",
                "compare result dropped (stale generation): gen={} current={}",
                generation,
                self.diff_generation
            );
            return;
        }
        self.diff_cancel = None;
        match result {
            Ok(prepared) => {
                self.apply_prepared(
                    prepared,
                    ApplyPrepared {
                        left_title: left_title.to_string(),
                        right_title: right_title.to_string(),
                        origin: DiffOrigin::Compare,
                        options: None,
                        eol_note: None,
                    },
                    cx,
                );
            }
            Err(JobError::Cancelled) => {
                self.set_task("空闲", cx);
            }
            Err(JobError::Message(message)) => {
                self.on_diff_failed(&message, cx);
            }
        }
    }

    /// Diff 计算失败：更新 DiffView 错误视图、状态栏与日志。
    pub(crate) fn on_diff_failed(&mut self, message: &str, cx: &mut Context<Self>) {
        self.current = None;
        self.diff_view
            .update(cx, |view, cx| view.set_error(message.to_string(), cx));
        self.set_task("空闲", cx);
        self.set_status(message.to_string(), true, cx);
        tracing::warn!(target: "workbench", "diff failed: {}", message);
    }

    /// 把后台准备好的 Diff 注入 DiffView 并记录当前元数据。
    pub(crate) fn apply_prepared(
        &mut self,
        prepared: PreparedDiff,
        context: ApplyPrepared,
        cx: &mut Context<Self>,
    ) {
        let ApplyPrepared {
            left_title,
            right_title,
            origin,
            options,
            eol_note,
        } = context;
        let left_title = left_title.as_str();
        let right_title = right_title.as_str();
        let PreparedDiff { diff, left, right } = prepared;
        // 切换文件 / 重新加载：取消在途语法任务并让旧结果失效。
        self.syntax_cancel.store(true, Ordering::Relaxed);
        self.syntax_cancel = Arc::new(AtomicBool::new(false));
        self.syntax_epoch = self.syntax_epoch.wrapping_add(1);
        let session_origin = matches!(origin, DiffOrigin::Session);
        let path = diff.path.clone();
        let old_path = diff.old_path.clone();
        let status = diff.status;
        let binary = diff.is_binary();
        let stats = diff.stats;
        let left_meta = status::side_meta_text(binary, &left);
        let right_meta = status::side_meta_text(binary, &right);
        let switching_file = self
            .current
            .as_ref()
            .is_none_or(|current| current.path != path);
        if switching_file && self.current.is_some() {
            self.remember_current_decisions(cx);
        }
        let saved_decisions = if switching_file {
            self.restored_hunk_decisions(&path)
        } else {
            Vec::new()
        };
        self.diff_view.update(cx, |view, cx| {
            if let Some(options) = options {
                view.set_options(options, cx);
            }
            view.set_diff(
                diff,
                left.clone(),
                right.clone(),
                left_title.to_string(),
                right_title.to_string(),
                path.clone(),
                cx,
            );
            if !saved_decisions.is_empty() {
                restore_saved_decisions(view, &saved_decisions, cx);
            }
            if switching_file {
                view.jump_to_first_hunk(cx);
            }
        });
        self.current = Some(CurrentDiff {
            left,
            right,
            left_title: left_title.to_string(),
            right_title: right_title.to_string(),
            path: path.clone(),
            old_path,
            status,
            binary,
            origin,
            eol_note: eol_note.clone(),
        });
        if session_origin {
            self.push_review_panel_data(cx);
        } else {
            self.diff_view.update(cx, |view, cx| {
                view.set_line_markers(rw_ui_diff::LineMarkers::new(), cx);
            });
        }
        self.set_task("空闲", cx);
        let summary = status::stats_text(&stats);
        let message = match &eol_note {
            Some(_) => {
                format!("已加载 {path}：{summary}（两侧换行形式不同，已启用忽略 EOL）")
            }
            None => format!("已加载 {path}：{summary}"),
        };
        self.set_status(message, false, cx);
        tracing::info!(
            target: "workbench",
            "diff loaded: path={} left={} right={} status={:?} binary={} stats=\"{}\" left_meta=\"{}\" right_meta=\"{}\" eol_note={}",
            path,
            left_title,
            right_title,
            status,
            binary,
            status::stats_log_text(&stats),
            left_meta,
            right_meta,
            eol_note.is_some()
        );
    }

    // ---- 重算 / 事件 ------------------------------------------------------

    /// 把当前 DiffView 中的 Hunk 决策记录到内存表（切换文件前调用）。
    ///
    /// 会话中处于 `Original ↔ 版本` 对比时按 `(版本, 路径)` 记录到 `SessionState::apply_hunks`，
    /// 供 Apply「已接受的 Hunk」范围使用；其他情况仍记录到跨模式的内存表。
    fn remember_current_decisions(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        let path = current.path.clone();
        let session_origin = matches!(current.origin, DiffOrigin::Session);
        let session_version = if session_origin {
            self.session_apply_version()
        } else {
            None
        };
        let entries: Vec<(String, HunkDecision)> = self
            .diff_view
            .read(cx)
            .model()
            .decisions()
            .iter()
            .map(|(id, decision)| (id.to_string(), decision))
            .collect();
        if let Some(version_id) = session_version {
            if let Workspace::Session(state) = &mut self.workspace {
                if entries.is_empty() {
                    state.apply_hunks.remove(&(version_id, path));
                } else {
                    state.apply_hunks.insert((version_id, path), entries);
                }
            }
            return;
        }
        if entries.is_empty() {
            self.decision_memory.remove(&path);
        } else {
            self.decision_memory.insert(path, entries);
        }
    }

    /// 记录单条 Hunk 决策变化（保持内存表与视图一致）。
    fn remember_decision(&mut self, hunk_id: &str, decision: HunkDecision) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        let path = current.path.clone();
        let session_version = if matches!(current.origin, DiffOrigin::Session) {
            self.session_apply_version()
        } else {
            None
        };
        if let Some(version_id) = session_version {
            let Workspace::Session(state) = &mut self.workspace else {
                return;
            };
            let key = (version_id, path);
            if decision.is_decided() {
                let entry = state.apply_hunks.entry(key).or_default();
                if let Some(existing) = entry.iter_mut().find(|(id, _)| id == hunk_id) {
                    existing.1 = decision;
                } else {
                    entry.push((hunk_id.to_string(), decision));
                }
            } else if let Some(entry) = state.apply_hunks.get_mut(&key) {
                entry.retain(|(id, _)| id != hunk_id);
                if entry.is_empty() {
                    state.apply_hunks.remove(&key);
                }
            }
            return;
        }
        if decision.is_decided() {
            let entry = self.decision_memory.entry(path).or_default();
            if let Some(existing) = entry.iter_mut().find(|(id, _)| id == hunk_id) {
                existing.1 = decision;
            } else {
                entry.push((hunk_id.to_string(), decision));
            }
        } else if let Some(entry) = self.decision_memory.get_mut(&path) {
            entry.retain(|(id, _)| id != hunk_id);
            if entry.is_empty() {
                self.decision_memory.remove(&path);
            }
        }
    }

    /// DiffView 事件处理。
    #[allow(clippy::too_many_lines)]
    fn on_diff_event(
        &mut self,
        event: &DiffViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DiffViewEvent::RecomputeRequested { options } => {
                self.recompute(options.clone(), cx);
            }
            DiffViewEvent::AddAnnotation { side, line_range } => {
                self.on_add_annotation(*side, *line_range, window, cx);
            }
            DiffViewEvent::ViewAnnotations { side, line_range } => {
                self.on_view_annotations(*side, *line_range, window, cx);
            }
            DiffViewEvent::SelectionChanged { selection } => {
                match selection {
                    Some(selection) => {
                        let range = selection.range();
                        let side = match selection.side {
                            DiffSide::Left => "左侧",
                            DiffSide::Right => "右侧",
                        };
                        self.set_status(
                            format!(
                                "已选 {} 行 · {side} L{} · Ctrl+C 复制",
                                range.line_count(),
                                range.compact()
                            ),
                            false,
                            cx,
                        );
                    }
                    None => self.set_status("已清除选区", false, cx),
                }
                tracing::info!(
                    target: "workbench",
                    "diff selection changed: {:?}",
                    selection.as_ref().map(|sel| (sel.side.label(), sel.anchor, sel.focus))
                );
            }
            DiffViewEvent::HunkDecisionChanged {
                hunk_id,
                decision,
                index,
                total,
                location,
            } => {
                let label = decision_label(*decision);
                self.remember_decision(hunk_id, *decision);
                tracing::info!(
                    target: "workbench",
                    "hunk decision changed: id={} decision={}",
                    hunk_id,
                    label
                );
                let prefix = match decision {
                    HunkDecision::Accepted => "已接受",
                    HunkDecision::Rejected => "已拒绝",
                    HunkDecision::Undecided => "已取消",
                };
                let ordinal = match index {
                    Some(position) => format!("变更块 {}/{}", position + 1, total),
                    None => format!("变更块（共 {total} 块）"),
                };
                self.set_status(
                    format!("{prefix}{ordinal}（{location}）· 仅内存标记，不修改文件"),
                    false,
                    cx,
                );
            }
            DiffViewEvent::Copied {
                kind,
                lines,
                detail,
            } => {
                let message = match kind {
                    CopyKind::Code => format!("已复制 {lines} 行代码（{detail}）"),
                    CopyKind::Location => format!("已复制位置：{detail}"),
                    CopyKind::MarkdownLink => format!("已复制 Markdown 链接：{detail}"),
                };
                tracing::info!(
                    target: "workbench",
                    "diff copy: kind={kind:?} lines={lines} detail={detail}"
                );
                self.set_status(message, false, cx);
            }
            DiffViewEvent::OpenInEditor { path, line } => {
                self.open_in_vscode(path, *line, cx);
            }
            DiffViewEvent::HunkNavigationWrapped {
                wrapped_to_first,
                index,
                total,
            } => {
                let message = if *total <= 1 {
                    "当前只有一个变更块".to_string()
                } else if *wrapped_to_first {
                    format!(
                        "已是最后一个变更块，已回到第一个（{}/{}）",
                        index + 1,
                        total
                    )
                } else {
                    format!(
                        "已是第一个变更块，已跳到最后一个（{}/{}）",
                        index + 1,
                        total
                    )
                };
                self.show_toast(message, cx);
            }
        }
    }

    /// 解析当前工作区里的仓库相对路径（绝对路径直接返回）。
    fn resolve_worktree_path(&self, path: &str) -> Option<PathBuf> {
        let candidate = Path::new(path);
        if candidate.is_absolute() {
            return Some(candidate.to_path_buf());
        }
        match &self.workspace {
            Workspace::Repo(state) => state.repo.workdir().map(|root| root.join(path)),
            Workspace::Session(state) => Some(state.repo_root.join(path)),
            Workspace::Compare(_) | Workspace::Welcome => None,
        }
    }

    /// 在 VS Code 中打开工作区文件并定位到指定行（`path` 为仓库相对路径）。
    pub(crate) fn open_in_vscode(&mut self, path: &str, line: u32, cx: &mut Context<Self>) {
        let Some(abs) = self.resolve_worktree_path(path) else {
            self.set_status(
                format!("无法在 VS Code 中打开：找不到 {path} 对应的磁盘文件"),
                true,
                cx,
            );
            return;
        };
        if !abs.is_file() {
            self.set_status(
                format!("无法在 VS Code 中打开：工作区中没有 {path}（可能只存在于旧版本 / 提交）"),
                true,
                cx,
            );
            return;
        }
        match crate::external_editor::open_in_vscode(&abs, line) {
            Ok(uri) => {
                tracing::info!(
                    target: "workbench",
                    "open in vscode requested: path={} line={} uri={}",
                    abs.display(),
                    line,
                    uri
                );
                self.set_status(format!("已在 VS Code 中打开：{path}:{line}"), false, cx);
            }
            Err(message) => {
                tracing::warn!(
                    target: "workbench",
                    "open in vscode failed: path={} line={} error={}",
                    abs.display(),
                    line,
                    message
                );
                self.set_status(format!("无法在 VS Code 中打开：{message}"), true, cx);
            }
        }
    }

    /// `DiffView` 请求某侧一段连续行的语法高亮（视口懒加载）：
    /// 在后台用 `IncrementalHighlighter` 计算后回传 `DiffView::set_syntax_spans`。
    ///
    /// 结果只在同一 Diff 代次（`syntax_epoch`）内有效；切换文件 / 重新加载时旧任务被取消、
    /// 过期结果直接丢弃，不会把上一个文件的语法着色落到新文件上。
    pub(crate) fn on_syntax_range_requested(
        &mut self,
        event: &SyntaxRangeRequested,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        if current.binary {
            return;
        }
        let side = event.side;
        let (document, path) = match side {
            DiffSide::Left => (
                current.left.clone(),
                current
                    .old_path
                    .clone()
                    .unwrap_or_else(|| current.path.clone()),
            ),
            DiffSide::Right => (current.right.clone(), current.path.clone()),
        };
        let theme = match self.settings.theme {
            ThemePreference::Dark => SYNTAX_THEME_DARK,
            ThemePreference::Light => SYNTAX_THEME_LIGHT,
        };
        let slot = self.active_syntax_slot();
        let cache = self.syntax_cache.clone();
        let cancel = self.syntax_cancel.clone();
        let epoch = self.syntax_epoch;
        let start = event.start_line;
        let end = event.end_line;
        tracing::debug!(
            target: "workbench",
            "syntax range requested: side={side:?} lines={start}..{end} path={path}"
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::syntax_job::highlight_range(crate::syntax_job::RangeRequest {
                        slot: &slot,
                        cache: &cache,
                        side,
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
                if this.syntax_epoch != epoch {
                    tracing::debug!(
                        target: "workbench",
                        "syntax spans dropped (stale): side={side:?} lines={start}..{end}"
                    );
                    return;
                }
                match result {
                    Ok(spans) => {
                        tracing::debug!(
                            target: "workbench",
                            "syntax spans ready: side={side:?} lines={start}..{end} rows={}",
                            spans.len()
                        );
                        this.diff_view.update(cx, |view, cx| {
                            view.set_syntax_spans(side, start, spans, cx);
                        });
                    }
                    Err(SyntaxError::Cancelled) => {}
                    Err(error) => {
                        tracing::warn!(
                            target: "workbench",
                            "syntax range highlight failed: side={side:?} lines={start}..{end} {error}"
                        );
                    }
                }
            });
        })
        .detach();
    }

    /// 按 DiffView 给出的新选项在后台重新计算当前文件 Diff。
    fn recompute(&mut self, options: DiffOptions, cx: &mut Context<Self>) {
        let Some((binary, left, right, path, old_path, status)) =
            self.current.as_ref().map(|current| {
                (
                    current.binary,
                    current.left.clone(),
                    current.right.clone(),
                    current.path.clone(),
                    current.old_path.clone(),
                    current.status,
                )
            })
        else {
            tracing::warn!(target: "workbench", "recompute ignored: no current diff");
            return;
        };
        if binary {
            tracing::info!(target: "workbench", "recompute ignored: binary diff");
            return;
        }
        let generation = self.next_diff_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.diff_cancel = Some(cancel.clone());
        let options_for_log = format!(
            "inline={:?} ignore_whitespace={}",
            options.inline.mode, options.ignore_whitespace
        );
        self.set_task("重新计算 Diff…", cx);
        tracing::info!(
            target: "workbench",
            "recompute started: gen={} path={} {}",
            generation,
            path,
            options_for_log
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    diff_job::recompute_diff(
                        &path,
                        old_path.as_deref(),
                        status,
                        &left,
                        &right,
                        &options,
                        &cancel,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_recompute_loaded(generation, result, cx);
            });
        })
        .detach();
    }

    /// 重算后台任务完成：只在 generation 匹配时用新 Diff 更新 DiffView（保留位置 / 语法 / 决策）。
    fn on_recompute_loaded(
        &mut self,
        generation: u64,
        result: Result<rw_diff_engine::FileDiff, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.diff_generation {
            tracing::info!(
                target: "workbench",
                "recompute dropped (stale generation): gen={} current={}",
                generation,
                self.diff_generation
            );
            return;
        }
        self.diff_cancel = None;
        match result {
            Ok(diff) => {
                let Some(current) = &self.current else {
                    self.set_task("空闲", cx);
                    return;
                };
                let left = current.left.clone();
                let right = current.right.clone();
                let left_title = current.left_title.clone();
                let right_title = current.right_title.clone();
                let path = current.path.clone();
                let stats = diff.stats;
                self.diff_view.update(cx, |view, cx| {
                    view.set_diff(diff, left, right, left_title, right_title, path, cx);
                });
                self.set_task("空闲", cx);
                self.set_status(
                    format!("已重新计算 Diff：{}", status::stats_text(&stats)),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "recompute completed: stats=\"{}\"",
                    status::stats_log_text(&stats)
                );
            }
            Err(JobError::Cancelled) => {
                self.set_task("空闲", cx);
            }
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                self.set_status(message.clone(), true, cx);
                tracing::warn!(target: "workbench", "recompute failed: {}", message);
            }
        }
    }

    // ---- 仓库模式：打开 / 刷新 --------------------------------------------

    /// 后台打开仓库目录（向上发现仓库），成功后自动打开第一个变更文件。
    pub(crate) fn open_repository(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.pending_shell_open = None;
        self.open_repository_inner(path, cx);
    }

    /// 从资源管理器 / 外部文件管理器 / `--read` / `--blame` 打开文件：
    /// 先打开其所在 Git 仓库，仓库就绪后定位相对路径并进入阅读或 Blame 视图。
    pub(crate) fn open_file_from_external(
        &mut self,
        path: PathBuf,
        mode: FileOpenMode,
        cx: &mut Context<Self>,
    ) {
        let view_mode = match mode {
            FileOpenMode::Read => FileViewMode::Read,
            FileOpenMode::Blame => FileViewMode::Blame,
        };
        if path.is_dir() {
            self.open_repository(path, cx);
            return;
        }
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        self.pending_shell_open = Some((path, view_mode));
        self.open_repository_inner(parent, cx);
    }

    fn open_repository_inner(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(service) = self.app.service.clone() else {
            let message = self
                .app
                .service_error
                .clone()
                .unwrap_or_else(|| "应用服务尚未就绪".to_string());
            self.set_status(format!("无法打开仓库：{message}"), true, cx);
            return;
        };
        self.cancel_session_jobs();
        self.picker.open = false;
        self.picker.sessions.clear();
        let generation = self.next_repo_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.repo_cancel = Some(cancel.clone());
        self.set_task("扫描仓库…", cx);
        self.set_status(format!("正在打开仓库 {}…", path.display()), false, cx);
        tracing::info!(
            target: "workbench",
            "repo open started: gen={} path={}",
            generation,
            path.display()
        );
        let requested = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { repo_job::open_repo(&service, &requested, &cancel) })
                .await;
            let _ = this.update(cx, |this, cx| this.on_repo_opened(generation, result, cx));
        })
        .detach();
    }

    /// 仓库打开完成。
    #[allow(clippy::too_many_lines)]
    fn on_repo_opened(
        &mut self,
        generation: u64,
        result: Result<repo_job::OpenedRepo, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.repo_generation {
            tracing::info!(
                target: "workbench",
                "repo open result dropped (stale generation): gen={} current={}",
                generation,
                self.repo_generation
            );
            return;
        }
        self.repo_cancel = None;
        match result {
            Ok(opened) => {
                let repo_job::OpenedRepo {
                    repo,
                    project_name,
                    snapshot,
                } = opened;
                let commits = snapshot.log.len();
                let (repo_state, first_change) =
                    RepoState::from_snapshot(repo, project_name.clone(), snapshot);
                let total = repo_state
                    .groups
                    .iter()
                    .map(|group| group.files.len())
                    .sum::<usize>();
                let head_label = head_label(&repo_state.head);
                self.workspace = Workspace::Repo(Box::new(repo_state));
                self.cancel_diff_job();
                self.next_commit_generation();
                self.stale_repo_target = None;
                self.file_filter_reset_pending = true;
                self.reader_scroll_lines.clear();
                self.blame_cache.clear();
                self.blame_commit_menu = None;
                self.next_file_generation();
                self.next_blame_generation();
                self.file_cancel = None;
                self.blame_cancel = None;
                self.decision_memory.clear();
                self.current = None;
                self.diff_view.update(cx, |view, cx| view.clear(cx));
                self.file_view.update(cx, |view, cx| view.clear(cx));
                self.set_task("空闲", cx);
                self.set_status(
                    format!(
                        "已打开仓库 {}：{} 个变更条目，{} 个提交",
                        project_name, total, commits
                    ),
                    false,
                    cx,
                );
                tracing::info!(
                    target: "workbench",
                    "repo opened: project={} changes={} commits={} head={}",
                    project_name,
                    total,
                    commits,
                    head_label
                );
                let pending_open = self.pending_shell_open.take();
                let mut opened_external = false;
                if let Some((path, mode)) = pending_open {
                    let relative = match &self.workspace {
                        Workspace::Repo(state) => repo_relative_path(state.repo.workdir(), &path),
                        _ => None,
                    };
                    match relative {
                        Some(relative) => {
                            tracing::info!(
                                target: "workbench",
                                "external open: abs={} relative={} mode={}",
                                path.display(),
                                relative,
                                mode.label()
                            );
                            self.open_repo_file(relative, mode, cx);
                            opened_external = true;
                        }
                        None => {
                            tracing::warn!(
                                target: "workbench",
                                "external open path outside repository worktree: {}",
                                path.display()
                            );
                            self.set_status(
                                format!("文件不在仓库工作区内，无法定位：{}", path.display()),
                                true,
                                cx,
                            );
                        }
                    }
                }
                if !opened_external && let Some(file) = first_change {
                    let scope = match &mut self.workspace {
                        Workspace::Repo(state) => state.comparison.select_change(&file),
                        _ => CompareScope::HeadWorktree,
                    };
                    let target = target_for_status_file(&file, scope);
                    self.set_change_selection(&file);
                    self.open_repo_target(target, cx);
                }
            }
            Err(JobError::Cancelled) => {
                self.pending_shell_open = None;
                self.set_task("空闲", cx);
            }
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                if let Some((path, mode)) = self.pending_shell_open.take() {
                    if mode == FileViewMode::Read && path.is_file() {
                        tracing::info!(
                            target: "workbench",
                            "external open not in git repo, fallback single-file compare: {}",
                            path.display()
                        );
                        let inputs = CompareInputs {
                            left: SourceSpec::File(path),
                            right: SourceSpec::Empty {
                                title: "（空）".to_string(),
                            },
                        };
                        self.start_compare(inputs, cx);
                        return;
                    }
                    if mode == FileViewMode::Blame {
                        self.set_status(
                            format!("Blame 需要文件位于 Git 仓库中：{message}"),
                            true,
                            cx,
                        );
                        return;
                    }
                }
                self.set_status(format!("打开仓库失败：{message}"), true, cx);
                tracing::warn!(target: "workbench", "repo open failed: {}", message);
            }
        }
    }

    /// 记录更改标签页的选中高亮。
    fn set_change_selection(&mut self, file: &StatusFile) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.selection = Some(LeftSelection::ChangeFile {
                group: file.group,
                path: file.path.clone(),
            });
        }
    }

    /// 仓库 HEAD 的简短显示标签。
    pub(crate) fn repo_head_label(&self) -> String {
        let Workspace::Repo(state) = &self.workspace else {
            return "—".to_string();
        };
        head_label(&state.head)
    }

    /// F5 刷新：比较模式重新加载来源；仓库模式重新扫描状态 / 日志并刷新当前选中内容。
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        match &self.workspace {
            Workspace::Welcome => {
                self.set_status("没有可刷新的内容", false, cx);
            }
            Workspace::Compare(state) => {
                let inputs = state.inputs.clone();
                tracing::info!(target: "workbench", "refresh compare");
                self.start_compare(inputs, cx);
            }
            Workspace::Repo(state) => {
                let repo = state.repo.clone();
                let generation = self.next_repo_generation();
                let cancel = Arc::new(AtomicBool::new(false));
                self.repo_cancel = Some(cancel.clone());
                self.set_task("刷新仓库…", cx);
                self.set_status("正在刷新仓库…", false, cx);
                tracing::info!(target: "workbench", "refresh repo: gen={}", generation);
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move { repo_job::scan_repo(&repo, &cancel) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.on_repo_scanned(generation, result, cx);
                    });
                })
                .detach();
            }
            Workspace::Session(_) => self.refresh_session(cx),
        }
    }

    /// 仓库刷新扫描完成。
    fn on_repo_scanned(
        &mut self,
        generation: u64,
        result: Result<RepoSnapshot, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.repo_generation {
            tracing::info!(target: "workbench", "repo scan dropped (stale generation)");
            return;
        }
        self.repo_cancel = None;
        match result {
            Ok(snapshot) => {
                let entries = snapshot.status.len();
                let commits = snapshot.log.len();
                let (selected_commit, new_head) = match &mut self.workspace {
                    Workspace::Repo(state) => {
                        let previous_head = state.head.commit.clone();
                        let new_head = snapshot
                            .head
                            .commit
                            .clone()
                            .filter(|commit| Some(commit) != previous_head.as_ref());
                        state.apply_snapshot(snapshot);
                        (state.selected_commit.clone(), new_head)
                    }
                    _ => (None, None),
                };
                self.set_task("空闲", cx);
                let message = match new_head.as_deref() {
                    Some(commit) => format!(
                        "已刷新仓库：{entries} 个变更条目，{commits} 个提交 · 检测到新提交 {}（可在「历史」查看提交日志并审阅）",
                        short7(commit)
                    ),
                    None => format!("已刷新仓库：{entries} 个变更条目，{commits} 个提交"),
                };
                self.set_status(message, false, cx);
                tracing::info!(
                    target: "workbench",
                    "repo refreshed: entries={} commits={}",
                    entries,
                    commits
                );
                // 工作区内容可能变化：丢弃逐文件 Blame 缓存，随后按需重新计算。
                self.blame_cache.clear();
                self.blame_commit_menu = None;
                self.reload_after_refresh(selected_commit, cx);
            }
            Err(JobError::Cancelled) => self.set_task("空闲", cx),
            Err(JobError::Message(message)) => {
                self.set_task("空闲", cx);
                self.set_status(format!("刷新仓库失败：{message}"), true, cx);
                tracing::warn!(target: "workbench", "repo refresh failed: {}", message);
            }
        }
    }

    /// 刷新后重新加载当前打开的 Diff 与历史相关列表。
    fn reload_after_refresh(
        &mut self,
        selected_commit: Option<CommitInfo>,
        cx: &mut Context<Self>,
    ) {
        // 仅当用户正停留在「历史」标签页时才更新其任务 / 状态栏提示；其余情况静默刷新列表，
        // 不切换标签页、不抢「已刷新仓库」的状态提示。
        let reader_visible = self.reader_active();
        let announce = matches!(
            &self.workspace,
            Workspace::Repo(state) if state.tab == LeftTab::History
        );
        if let Some(commit) = selected_commit {
            self.select_commit_inner(commit, announce, false, cx);
        }
        let compare_pair = match &self.workspace {
            Workspace::Repo(state) => {
                if state.comparison.scope() == CompareScope::CommitPair {
                    state
                        .comparison
                        .commit_pair()
                        .map(|(a, b)| (a.clone(), b.clone()))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((a, b)) = compare_pair {
            self.ensure_compare_changes(a, b, true, announce, cx);
        }
        let history_path = match &self.workspace {
            Workspace::Repo(state) => state.file_history.as_ref().map(|view| view.path.clone()),
            _ => None,
        };
        if let Some(path) = history_path {
            if announce {
                self.request_file_history_for(path, cx);
            } else {
                self.request_file_history_for_inner(path, false, cx);
            }
        }
        let current_repo_target = self
            .current
            .as_ref()
            .and_then(|current| match &current.origin {
                DiffOrigin::Repo(target) => Some(target.clone()),
                DiffOrigin::Compare | DiffOrigin::Session => None,
            })
            .or_else(|| self.in_flight_repo_target.clone());
        let open_file = match &self.workspace {
            Workspace::Repo(state) => state.open_file.clone(),
            _ => None,
        };
        // 已打开的阅读文件无论当前在哪个标签页都静默重载：内容、HEAD 回退标记与语法主题保持最新。
        if let Some(open) = open_file {
            self.reload_open_file_silent(open.path, open.mode, cx);
            if reader_visible {
                // 阅读视图可见时当前 Diff 暂时落后于工作区：记录目标并在离开「文件」标签页时再重载。
                // 若当时还有在途 Diff 任务，立即取消，避免旧结果晚到后覆盖「已刷新仓库」提示。
                self.stale_repo_target = current_repo_target;
                if self.in_flight_repo_target.is_some() {
                    self.cancel_diff_job();
                }
                return;
            }
        }
        if let Some(target) = current_repo_target {
            self.stale_repo_target = None;
            self.open_repo_target(target, cx);
        }
    }

    // ---- 仓库模式：Diff 目标 ----------------------------------------------

    /// 后台读取目标两侧内容并计算 Diff。
    fn open_repo_target(&mut self, target: DiffTarget, cx: &mut Context<Self>) {
        let repo = match &self.workspace {
            Workspace::Repo(state) => state.repo.clone(),
            _ => return,
        };
        let mut options = self.diff_view.read(cx).model().options().clone();
        options.ignore_eol = false;
        // 新加载的 Diff 基于最新工作区，不再需要「离开阅读视图时重载」。
        self.stale_repo_target = None;
        let generation = self.next_diff_generation();
        let cancel = Arc::new(AtomicBool::new(false));
        self.diff_cancel = Some(cancel.clone());
        self.current = None;
        let path = target.path().to_string();
        let log_label = target.log_label();
        self.diff_view.update(cx, |view, cx| {
            view.set_options(options.clone(), cx);
            view.set_loading(cx);
        });
        self.set_task("计算 Diff…", cx);
        self.set_status(format!("正在加载 {path}…"), false, cx);
        self.in_flight_repo_target = Some(target.clone());
        tracing::info!(
            target: "workbench",
            "repo diff started: gen={} target={}",
            generation,
            log_label
        );
        let target_for_job = target.clone();
        let target_for_origin = target;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    repo_job::run_repo_diff(&repo, &target_for_job, &options, &cancel)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_repo_diff_loaded(generation, &log_label, target_for_origin, result, cx);
            });
        })
        .detach();
    }

    /// 仓库文件 Diff 后台任务完成。
    fn on_repo_diff_loaded(
        &mut self,
        generation: u64,
        log_label: &str,
        target: DiffTarget,
        result: Result<repo_job::RepoPrepared, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.diff_generation {
            tracing::info!(
                target: "workbench",
                "repo diff dropped (stale generation): gen={} current={}",
                generation,
                self.diff_generation
            );
            return;
        }
        self.diff_cancel = None;
        self.in_flight_repo_target = None;
        match result {
            Ok(ready) => {
                self.apply_prepared(
                    ready.prepared,
                    ApplyPrepared {
                        left_title: ready.left_title,
                        right_title: ready.right_title,
                        origin: DiffOrigin::Repo(target),
                        options: None,
                        eol_note: None,
                    },
                    cx,
                );
            }
            Err(JobError::Cancelled) => self.set_task("空闲", cx),
            Err(JobError::Message(message)) => {
                tracing::info!(target: "workbench", "repo diff notice: {} {}", log_label, message);
                self.on_diff_failed(&message, cx);
            }
        }
    }

    /// 点击更改标签页中的文件：按分组切换默认比较范围并加载 Diff。
    pub(crate) fn on_change_file_clicked(&mut self, file: StatusFile, cx: &mut Context<Self>) {
        let scope = match &mut self.workspace {
            Workspace::Repo(state) => {
                state.tab = LeftTab::Changes;
                state.comparison.clear_selected_change();
                let scope = state.comparison.select_change(&file);
                state.selection = Some(LeftSelection::ChangeFile {
                    group: file.group,
                    path: file.path.clone(),
                });
                scope
            }
            _ => return,
        };
        tracing::info!(
            target: "workbench",
            "change file selected: path={} group={:?} scope={}",
            file.path,
            file.group,
            scope.picker_label()
        );
        let target = target_for_status_file(&file, scope);
        self.open_repo_target(target, cx);
    }

    /// 顶栏比较选择器切换范围。
    pub(crate) fn choose_scope(&mut self, scope: CompareScope, cx: &mut Context<Self>) {
        let (changed, selected_change, pair) = match &mut self.workspace {
            Workspace::Repo(state) => {
                if scope == CompareScope::CommitPair && !state.comparison.commit_pair_ready() {
                    return;
                }
                let changed = state.comparison.set_scope(scope);
                let selected = state.comparison.selected_change().cloned();
                let pair = state
                    .comparison
                    .commit_pair()
                    .map(|(a, b)| (a.clone(), b.clone()));
                (changed, selected, pair)
            }
            _ => return,
        };
        if !changed {
            return;
        }
        tracing::info!(
            target: "workbench",
            "compare scope changed: scope={}",
            scope.picker_label()
        );
        let leaving_files = matches!(
            &self.workspace,
            Workspace::Repo(state) if state.tab == LeftTab::Files
        );
        match scope {
            CompareScope::CommitPair => {
                if let Workspace::Repo(state) = &mut self.workspace {
                    state.tab = LeftTab::History;
                    state.comparison.clear_selected_change();
                }
                if leaving_files {
                    self.reload_stale_repo_diff(cx);
                }
                if let Some((a, b)) = pair {
                    self.ensure_compare_changes(a, b, false, true, cx);
                    self.set_status("正在比较提交 A ↔ 提交 B", false, cx);
                }
            }
            _ => {
                if let Some(file) = selected_change {
                    let target = target_for_status_file(&file, scope);
                    self.open_repo_target(target, cx);
                }
                cx.notify();
            }
        }
    }

    // ---- 仓库模式：历史 / 提交 / 文件历史 ---------------------------------

    /// 打开当前分支的提交日志（历史标签页的日志列表视图）。
    pub(crate) fn open_commit_log(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.workspace, Workspace::Repo(_)) {
            self.set_status("提交日志仅在仓库模式可用", true, cx);
            return;
        }
        if let Workspace::Repo(state) = &mut self.workspace {
            state.tab = LeftTab::History;
            state.commit_detail_open = false;
        }
        let branch = self.repo_head_label();
        let count = match &self.workspace {
            Workspace::Repo(state) => crate::repo_model::history_commits(
                &state.log,
                state.head.commit.as_deref(),
                state.history_first_parent,
            )
            .len(),
            _ => 0,
        };
        tracing::info!(target: "workbench", "commit log opened: branch={branch} count={count}");
        self.set_status(
            format!("提交日志：当前分支 {branch}（{count} 个提交）"),
            false,
            cx,
        );
        cx.notify();
    }

    /// 打开当前选中提交的详情视图（提交文件列表）。
    pub(crate) fn open_commit_detail(&mut self, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace
            && state.selected_commit.is_some()
        {
            state.tab = LeftTab::History;
            state.commit_detail_open = true;
            cx.notify();
        }
    }

    /// 关闭提交详情，回到提交日志列表。
    pub(crate) fn close_commit_detail(&mut self, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.commit_detail_open = false;
            cx.notify();
        }
    }

    /// 切换提交日志范围（`true` = 当前分支第一父链，`false` = HEAD 可达全部提交）。
    pub(crate) fn set_history_scope(&mut self, first_parent: bool, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace
            && state.history_first_parent != first_parent
        {
            state.history_first_parent = first_parent;
            cx.notify();
        }
    }

    /// 当前仓库本地审核记录的键（工作区绝对路径）；非仓库模式返回 `None`。
    fn repo_review_key(&self) -> Option<String> {
        match &self.workspace {
            Workspace::Repo(state) => state
                .repo
                .workdir()
                .map(|path| path.to_string_lossy().into_owned()),
            _ => None,
        }
    }

    /// 指定提交是否已标记为已审阅（本地记录）。
    pub(crate) fn commit_reviewed(&self, commit_id: &str) -> bool {
        self.repo_review_key()
            .is_some_and(|key| self.commit_reviews.is_reviewed(&key, commit_id))
    }

    /// 指定提交的某个文件是否已查看过（本地记录）。
    pub(crate) fn commit_file_viewed(&self, commit_id: &str, path: &str) -> bool {
        self.repo_review_key()
            .is_some_and(|key| self.commit_reviews.is_file_viewed(&key, commit_id, path))
    }

    /// 指定提交的 `paths` 中已查看过的文件数量。
    pub(crate) fn commit_viewed_count(&self, commit_id: &str, paths: &[String]) -> usize {
        self.repo_review_key().map_or(0, |key| {
            self.commit_reviews.viewed_count(&key, commit_id, paths)
        })
    }

    /// 保存本地审核记录；失败时写日志并在状态栏提示。
    fn persist_commit_reviews(&mut self, cx: &mut Context<Self>) -> bool {
        let data_dir = self.app.data_dir.clone();
        match self.commit_reviews.save(&data_dir) {
            Ok(path) => {
                tracing::debug!(target: "workbench", "commit review store saved: path={}", path.display());
                true
            }
            Err(error) => {
                tracing::warn!(target: "workbench", "commit review store save failed: {error}");
                self.set_status(format!("无法保存本地审核记录：{error}"), true, cx);
                false
            }
        }
    }

    /// 记录提交文件已查看（首次查看时写盘）。
    fn mark_commit_file_viewed(&mut self, commit_id: &str, path: &str, cx: &mut Context<Self>) {
        let Some(key) = self.repo_review_key() else {
            return;
        };
        if self.commit_reviews.mark_file_viewed(&key, commit_id, path) {
            let _ = self.persist_commit_reviews(cx);
            cx.notify();
        }
    }

    /// 切换指定提交的「已审阅」本地标记并写入应用数据目录。
    pub(crate) fn toggle_commit_reviewed(&mut self, commit: CommitInfo, cx: &mut Context<Self>) {
        let Some(key) = self.repo_review_key() else {
            self.set_status("本地审核仅在仓库模式可用", true, cx);
            return;
        };
        let next = !self.commit_reviews.is_reviewed(&key, &commit.id);
        self.commit_reviews.set_reviewed(&key, &commit.id, next);
        if self.persist_commit_reviews(cx) {
            let message = if next {
                format!("已将提交 {} 标记为已审阅（本地记录）", commit.short_id)
            } else {
                format!("已取消提交 {} 的已审阅标记", commit.short_id)
            };
            tracing::info!(
                target: "workbench",
                "commit review toggled: commit={} reviewed={next}",
                commit.short_id
            );
            self.set_status(message, false, cx);
        }
        cx.notify();
    }

    /// 在提交的文件列表中前进 / 后退一个文件（提交审阅条）。
    pub(crate) fn review_step_file(&mut self, delta: i32, cx: &mut Context<Self>) {
        let (commit, changes, current_path) = match &self.workspace {
            Workspace::Repo(state) => {
                let Some(commit) = state.selected_commit.clone() else {
                    return;
                };
                let Some(LeftSelection::CommitFile { commit_id, path }) = &state.selection else {
                    return;
                };
                if commit_id != &commit.id {
                    return;
                }
                (commit, state.commit_changes.clone(), path.clone())
            }
            _ => return,
        };
        if changes.is_empty() {
            return;
        }
        let Some(index) = changes.iter().position(|change| {
            change.path == current_path || change.old_path.as_deref() == Some(current_path.as_str())
        }) else {
            return;
        };
        let last = changes.len().saturating_sub(1);
        let next = usize::try_from((index as i32 + delta).clamp(0, last as i32)).unwrap_or(index);
        if next == index {
            return;
        }
        let Some(change) = changes.get(next).cloned() else {
            return;
        };
        self.open_commit_file(&commit, &change, cx);
    }

    /// 选中提交并加载其变更文件列表。
    pub(crate) fn select_commit(&mut self, commit: CommitInfo, cx: &mut Context<Self>) {
        self.select_commit_inner(commit, true, true, cx);
    }

    /// 选中提交并加载变更列表。
    ///
    /// `announce` 为假时静默刷新（不切标签页、不抢状态栏）；`open_detail` 为真时进入
    /// 历史标签页的提交详情视图（提交文件列表），否则保留当前日志 / 详情状态（F5 刷新）。
    fn select_commit_inner(
        &mut self,
        commit: CommitInfo,
        announce: bool,
        open_detail: bool,
        cx: &mut Context<Self>,
    ) {
        let leaving_files = matches!(
            &self.workspace,
            Workspace::Repo(state) if state.tab == LeftTab::Files
        );
        let repo = match &mut self.workspace {
            Workspace::Repo(state) => {
                if announce {
                    state.tab = LeftTab::History;
                }
                if open_detail {
                    state.commit_detail_open = true;
                }
                state.selected_commit = Some(commit.clone());
                state.commit_changes.clear();
                state.commit_changes_loading = true;
                state.comparison.clear_selected_change();
                state.repo.clone()
            }
            _ => return,
        };
        let generation = self.next_commit_generation();
        let commit_id = commit.id.clone();
        let commit_for_job = commit_id.clone();
        if announce {
            if leaving_files {
                self.reload_stale_repo_diff(cx);
            }
            self.set_task("读取提交变更…", cx);
        } else {
            self.clear_task_if_superseded(&["读取提交变更…"], cx);
        }
        tracing::info!(
            target: "workbench",
            "commit selected: id={} short={} summary={:?} announce={announce}",
            commit_id,
            commit.short_id,
            commit.summary
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { repo_job::load_commit_changes(&repo, &commit_for_job) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_commit_changes_loaded(generation, &commit_id, announce, result, cx);
            });
        })
        .detach();
    }

    /// 提交变更列表加载完成（文件历史入口会继续打开匹配的文件 Diff）。
    fn on_commit_changes_loaded(
        &mut self,
        generation: u64,
        commit_id: &str,
        announce: bool,
        result: Result<Vec<TreeChange>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.commit_generation {
            return;
        }
        let pending = match &mut self.workspace {
            Workspace::Repo(state) => {
                if state
                    .selected_commit
                    .as_ref()
                    .is_none_or(|commit| commit.id != commit_id)
                {
                    return;
                }
                state.commit_changes_loading = false;
                match result {
                    Ok(changes) => {
                        state.commit_changes = changes;
                        state.pending_commit_file.take()
                    }
                    Err(error) => {
                        state.pending_commit_file = None;
                        if announce {
                            self.set_task("空闲", cx);
                            let message = job_error_message(error);
                            self.set_status(format!("读取提交变更失败：{message}"), true, cx);
                        }
                        cx.notify();
                        return;
                    }
                }
            }
            _ => return,
        };
        if announce {
            self.set_task("空闲", cx);
        }
        let count = match &self.workspace {
            Workspace::Repo(state) => state.commit_changes.len(),
            _ => 0,
        };
        if let (Some(path), Workspace::Repo(state)) = (pending.as_deref(), &self.workspace) {
            let matched = state
                .commit_changes
                .iter()
                .find(|change| change.path == path || change.old_path.as_deref() == Some(path))
                .cloned();
            let commit = state.selected_commit.clone();
            if let (Some(change), Some(commit)) = (matched, commit) {
                self.open_commit_file(&commit, &change, cx);
                return;
            }
        }
        // 从提交日志进入详情时，自动打开第一个变更文件，提交后可直接开始逐文件本地审核。
        if announce && let Workspace::Repo(state) = &self.workspace {
            let already_selected = matches!(
                &state.selection,
                Some(LeftSelection::CommitFile { commit_id, path })
                    if state.selected_commit.as_ref().is_some_and(|commit| commit_id == &commit.id)
                        && state.commit_changes.iter().any(|change| change.path == *path)
            );
            if state.commit_detail_open && !already_selected {
                let first = state.commit_changes.first().cloned();
                let commit = state.selected_commit.clone();
                if let (Some(change), Some(commit)) = (first, commit) {
                    self.open_commit_file(&commit, &change, cx);
                    return;
                }
            }
        }
        if announce {
            self.set_status(format!("提交 {commit_id}：{count} 个文件变更"), false, cx);
        }
        cx.notify();
    }

    /// 点击提交中的文件：加载父提交 → 该提交的文件 Diff。
    pub(crate) fn open_commit_file(
        &mut self,
        commit: &CommitInfo,
        change: &TreeChange,
        cx: &mut Context<Self>,
    ) {
        let target = target_for_commit_change(commit, change);
        if let Workspace::Repo(state) = &mut self.workspace {
            state.selection = Some(LeftSelection::CommitFile {
                commit_id: commit.id.clone(),
                path: change.path.clone(),
            });
            state.comparison.clear_selected_change();
        }
        self.mark_commit_file_viewed(&commit.id, &change.path, cx);
        tracing::info!(
            target: "workbench",
            "commit file selected: commit={} path={} kind={:?}",
            commit.short_id,
            change.path,
            change.kind
        );
        self.open_repo_target(target, cx);
    }

    /// 点击提交 A ↔ 提交 B 列表中的文件。
    pub(crate) fn open_compare_file(
        &mut self,
        a: &CommitRef,
        b: &CommitRef,
        change: &TreeChange,
        cx: &mut Context<Self>,
    ) {
        let target = target_for_compare_change(a, b, change);
        if let Workspace::Repo(state) = &mut self.workspace {
            state.selection = Some(LeftSelection::CompareFile {
                path: change.path.clone(),
            });
            state.comparison.clear_selected_change();
        }
        tracing::info!(
            target: "workbench",
            "compare file selected: a={} b={} path={} kind={:?}",
            a.short_id,
            b.short_id,
            change.path,
            change.kind
        );
        self.open_repo_target(target, cx);
    }

    /// 加载两个提交之间的文件变更（`force` 为真时即使已加载也重新读取）；`announce` 为假时静默刷新。
    fn ensure_compare_changes(
        &mut self,
        a: CommitRef,
        b: CommitRef,
        force: bool,
        announce: bool,
        cx: &mut Context<Self>,
    ) {
        let pair_key = (a.id.clone(), b.id.clone());
        let repo = match &mut self.workspace {
            Workspace::Repo(state) => {
                if !force
                    && state.compare_changes_for.as_ref() == Some(&pair_key)
                    && !state.compare_changes_loading
                {
                    return;
                }
                state.compare_changes_for = Some(pair_key.clone());
                state.compare_changes.clear();
                state.compare_changes_loading = true;
                state.repo.clone()
            }
            _ => return,
        };
        let generation = self.next_compare_generation();
        let (a_id, b_id) = pair_key;
        let a_for_job = a_id.clone();
        let b_for_job = b_id.clone();
        if announce {
            self.set_task("比较提交…", cx);
        } else {
            self.clear_task_if_superseded(&["比较提交…"], cx);
        }
        tracing::info!(
            target: "workbench",
            "compare commits started: a={} b={} announce={announce}",
            a_id,
            b_id
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    repo_job::load_compare_changes(&repo, &a_for_job, &b_for_job)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_compare_changes_loaded(generation, &a_id, &b_id, announce, result, cx);
            });
        })
        .detach();
    }

    /// 提交对变更列表加载完成。
    fn on_compare_changes_loaded(
        &mut self,
        generation: u64,
        a_id: &str,
        b_id: &str,
        announce: bool,
        result: Result<Vec<TreeChange>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.compare_generation {
            return;
        }
        let count = match &mut self.workspace {
            Workspace::Repo(state) => {
                if state.compare_changes_for.as_ref() != Some(&(a_id.to_string(), b_id.to_string()))
                {
                    return;
                }
                state.compare_changes_loading = false;
                match result {
                    Ok(changes) => {
                        state.compare_changes = changes;
                        state.compare_changes.len()
                    }
                    Err(error) => {
                        if announce {
                            self.set_task("空闲", cx);
                            let message = job_error_message(error);
                            self.set_status(format!("比较提交失败：{message}"), true, cx);
                        }
                        cx.notify();
                        return;
                    }
                }
            }
            _ => return,
        };
        if announce {
            self.set_task("空闲", cx);
            self.set_status(
                format!(
                    "提交 {} ↔ 提交 {}：{} 个文件变更",
                    short7(a_id),
                    short7(b_id),
                    count
                ),
                false,
                cx,
            );
        }
        cx.notify();
    }

    /// 历史列表中点击 A / B 槽位按钮。
    pub(crate) fn on_pick_commit(
        &mut self,
        commit: CommitInfo,
        slot: PickSlot,
        cx: &mut Context<Self>,
    ) {
        let (pair, scope) = match &mut self.workspace {
            Workspace::Repo(state) => {
                match slot {
                    PickSlot::A => state.comparison.pick_a(&commit),
                    PickSlot::B => state.comparison.pick_b(&commit),
                }
                let pair = state
                    .comparison
                    .commit_pair()
                    .map(|(a, b)| (a.clone(), b.clone()));
                (pair, state.comparison.scope())
            }
            _ => return,
        };
        let picked = match &self.workspace {
            Workspace::Repo(state) => match slot {
                PickSlot::A => state.comparison.picked_a().cloned(),
                PickSlot::B => state.comparison.picked_b().cloned(),
            },
            _ => None,
        };
        tracing::info!(
            target: "workbench",
            "commit pick: slot={:?} commit={} selected={:?}",
            slot,
            commit.short_id,
            picked.as_ref().map(|c| c.short_id.as_str())
        );
        if scope == CompareScope::CommitPair
            && let Some((a, b)) = pair
        {
            self.ensure_compare_changes(a, b, false, true, cx);
        }
        let message = match picked {
            Some(commit_ref) => {
                format!("已选择提交 {}：{}", commit_ref.short_id, commit_ref.summary)
            }
            None => "已取消提交选择".to_string(),
        };
        self.set_status(message, false, cx);
    }

    /// 「文件历史」动作：列出当前文件（或选中更改文件）的提交历史。
    pub(crate) fn request_file_history(&mut self, cx: &mut Context<Self>) {
        let path = match &self.workspace {
            Workspace::Repo(state) => self
                .current
                .as_ref()
                .map(|current| current.path.clone())
                .or_else(|| {
                    state
                        .comparison
                        .selected_change()
                        .map(|file| file.path.clone())
                }),
            _ => None,
        };
        let Some(path) = path else {
            self.set_status("文件历史：请先选择一个文件", true, cx);
            return;
        };
        self.request_file_history_for(path, cx);
    }

    /// 为指定路径加载文件历史。
    pub(crate) fn request_file_history_for(&mut self, path: String, cx: &mut Context<Self>) {
        self.request_file_history_for_inner(path, true, cx);
    }

    /// 为指定路径加载文件历史；`announce` 为假时静默刷新（不切标签页、不抢状态栏）。
    fn request_file_history_for_inner(
        &mut self,
        path: String,
        announce: bool,
        cx: &mut Context<Self>,
    ) {
        let leaving_files = matches!(
            &self.workspace,
            Workspace::Repo(state) if state.tab == LeftTab::Files
        );
        let repo = match &mut self.workspace {
            Workspace::Repo(state) => {
                if announce {
                    state.tab = LeftTab::History;
                }
                state.file_history = Some(FileHistoryView {
                    path: path.clone(),
                    commits: Vec::new(),
                    loading: true,
                });
                state.repo.clone()
            }
            _ => return,
        };
        let generation = self.next_history_generation();
        if announce {
            if leaving_files {
                self.reload_stale_repo_diff(cx);
            }
            self.set_task("读取文件历史…", cx);
        } else {
            self.clear_task_if_superseded(&["读取文件历史…"], cx);
        }
        tracing::info!(
            target: "workbench",
            "file history started: path={} announce={announce}",
            path
        );
        let path_for_job = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { repo_job::load_file_history(&repo, &path_for_job) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_file_history_loaded(generation, &path, announce, result, cx);
            });
        })
        .detach();
    }

    /// 文件历史加载完成。
    fn on_file_history_loaded(
        &mut self,
        generation: u64,
        path: &str,
        announce: bool,
        result: Result<Vec<CommitInfo>, JobError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.history_generation {
            return;
        }
        let count = match &mut self.workspace {
            Workspace::Repo(state) => {
                let Some(view) = state.file_history.as_mut() else {
                    return;
                };
                if view.path != path {
                    return;
                }
                view.loading = false;
                match result {
                    Ok(commits) => {
                        view.commits = commits;
                        view.commits.len()
                    }
                    Err(error) => {
                        state.file_history = None;
                        if announce {
                            self.set_task("空闲", cx);
                            let message = job_error_message(error);
                            self.set_status(format!("读取文件历史失败：{message}"), true, cx);
                        }
                        cx.notify();
                        return;
                    }
                }
            }
            _ => return,
        };
        if announce {
            self.set_task("空闲", cx);
            self.set_status(format!("文件历史 {path}：{count} 个提交"), false, cx);
        }
        cx.notify();
    }

    /// 在文件历史列表中点击提交：选中该提交并自动打开当前文件在该提交中的 Diff。
    pub(crate) fn open_file_history_commit(
        &mut self,
        commit: CommitInfo,
        path: String,
        cx: &mut Context<Self>,
    ) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.pending_commit_file = Some(path);
            state.selection = Some(LeftSelection::FileHistoryCommit {
                commit_id: commit.id.clone(),
            });
        }
        self.select_commit(commit, cx);
    }

    /// 切换左侧面板标签页。
    pub(crate) fn switch_tab(&mut self, tab: LeftTab, cx: &mut Context<Self>) {
        self.blame_commit_menu = None;
        // 切换标签页不清空阅读视图状态：回到「文件」标签页时恢复上次打开的文件。
        let leaving_files = matches!(&self.workspace, Workspace::Repo(state) if state.tab == LeftTab::Files)
            && tab != LeftTab::Files;
        let entering_files = matches!(&self.workspace, Workspace::Repo(state) if state.tab != LeftTab::Files)
            && tab == LeftTab::Files;
        if let Workspace::Repo(state) = &mut self.workspace {
            state.tab = tab;
            cx.notify();
        }
        // 阅读期间刷新过仓库：首次切回其他标签页时重载当前 Diff，避免展示过期内容。
        if leaving_files {
            self.reload_stale_repo_diff(cx);
        }
        if entering_files {
            self.sync_tree_cursor_to_open_file(cx);
        }
    }

    /// 切换更改 / 历史文件列表的树形（目录层级）与平铺（完整路径）显示。
    pub(crate) fn toggle_changes_tree(&mut self, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.changes_tree = !state.changes_tree;
            tracing::info!(
                target: "workbench",
                "changes tree view toggled: {}",
                state.changes_tree
            );
            cx.notify();
        }
    }

    /// 回到「文件」标签页时把树游标定位到当前打开的文件（该文件在可见行中时）。
    fn sync_tree_cursor_to_open_file(&mut self, cx: &mut Context<Self>) {
        let open_path = match &self.workspace {
            Workspace::Repo(state) => state.open_file.as_ref().map(|open| open.path.clone()),
            _ => None,
        };
        let Some(path) = open_path else {
            return;
        };
        let index = self.visible_file_rows().iter().position(|row| match row {
            crate::repo_model::FileTreeRow::File { path: row_path, .. }
            | crate::repo_model::FileTreeRow::SearchFile { path: row_path, .. } => {
                *row_path == path
            }
            crate::repo_model::FileTreeRow::Dir { .. } => false,
        });
        if let Some(index) = index {
            self.set_tree_cursor(Some(index), cx);
        }
    }

    /// 阅读期间刷新过仓库导致当前 Diff 过期时，重新加载当前仓库 Diff 目标。
    pub(crate) fn reload_stale_repo_diff(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.stale_repo_target.take() else {
            return;
        };
        self.open_repo_target(target, cx);
    }

    // ---- 输入栏 / 对话框 / 动作 -------------------------------------------

    fn on_input_event(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => self.preview_find_input(cx),
            InputEvent::PressEnter { .. } => self.handle_input_enter(window, cx),
            _ => {}
        }
    }

    /// 查找输入栏内容变化：即时更新命中高亮并跳到首个命中（查找栏关闭或跳转行模式时忽略）。
    fn preview_find_input(&mut self, cx: &mut Context<Self>) {
        if self.input_bar.mode() != Some(InputMode::Find) {
            return;
        }
        let query = self.input_bar.value(cx);
        if self.reader_active() {
            if !self.file_view.read(cx).is_ready() {
                return;
            }
            let view = self.file_view.clone();
            if view.read(cx).find_query() == query {
                return;
            }
            view.update(cx, |view, cx| {
                view.set_query(&query, cx);
                if !query.is_empty() {
                    let _ = view.find_next(cx);
                }
            });
            let (current, total) = {
                let find = view.read(cx).find();
                (find.current_index(), find.total())
            };
            self.report_find_status(&query, current, total, cx);
        } else {
            let view = self.diff_view.clone();
            if !view.read(cx).model().is_ready() {
                return;
            }
            if view.read(cx).model().find_query() == query {
                return;
            }
            view.update(cx, |view, cx| {
                view.set_query(&query, cx);
                if !query.is_empty() {
                    view.find_next(cx);
                }
            });
            let (current, total) = {
                let model = view.read(cx).model();
                (model.find_current_index(), model.find_total())
            };
            self.report_find_status(&query, current, total, cx);
        }
    }

    /// 在状态栏汇报查找进度 / 无命中 / 清空提示。
    fn report_find_status(
        &mut self,
        query: &str,
        current: Option<usize>,
        total: usize,
        cx: &mut Context<Self>,
    ) {
        if query.is_empty() {
            self.set_status("查找已清空", false, cx);
        } else if let Some(index) = current
            && total > 0
        {
            self.set_status(
                status::find_progress_text(query, index + 1, total),
                false,
                cx,
            );
        } else {
            self.set_status(status::find_missing_text(query), true, cx);
        }
    }

    /// 输入栏按 Enter：按当前模式执行跳转行或查找。
    fn handle_input_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = self.input_bar.mode() else {
            return;
        };
        let value = self.input_bar.value(cx);
        match mode {
            InputMode::GoToLine => self.apply_go_to_line(&value, window, cx),
            InputMode::Find => {
                if value.is_empty() {
                    tracing::info!(target: "workbench", "find ignored: empty query");
                    self.set_status(status::find_missing_text(""), true, cx);
                } else {
                    self.run_find(&value, true, cx);
                }
            }
        }
    }

    /// 在 DiffView 中执行查找（`forward` 为真取下一个，否则上一个）。
    fn run_find(&mut self, query: &str, forward: bool, cx: &mut Context<Self>) {
        if self.reader_active() {
            self.run_file_find(query, forward, cx);
            return;
        }
        let view = self.diff_view.clone();
        if !view.read(cx).model().is_ready() {
            self.set_status("当前没有打开的 Diff", true, cx);
            return;
        }
        let same_query = view.read(cx).model().find_query() == query;
        if !same_query {
            view.update(cx, |view, cx| view.set_query(query, cx));
        }
        view.update(cx, |view, cx| {
            if forward {
                view.find_next(cx);
            } else {
                view.find_previous(cx);
            }
        });
        let (current, total) = {
            let model = view.read(cx).model();
            (model.find_current_index(), model.find_total())
        };
        match (current, total) {
            (Some(index), total) if total > 0 => {
                let position = index + 1;
                tracing::info!(
                    target: "workbench",
                    "find match: query={:?} position={}/{} forward={} query_changed={}",
                    query,
                    position,
                    total,
                    forward,
                    !same_query
                );
                self.set_status(
                    status::find_progress_text(query, position, total),
                    false,
                    cx,
                );
            }
            _ => {
                tracing::info!(
                    target: "workbench",
                    "find no match: query={:?} total={} forward={}",
                    query,
                    total,
                    forward
                );
                self.set_status(status::find_missing_text(query), true, cx);
            }
        }
    }

    /// 当前查找查询：输入栏可见时优先取输入栏内容，否则取 DiffView 保存的查询。
    pub(crate) fn current_find_query(&self, cx: &App) -> String {
        if self.input_bar.mode() == Some(InputMode::Find) {
            let typed = self.input_bar.value(cx);
            if !typed.is_empty() {
                return typed;
            }
        }
        if self.reader_active() {
            return self.file_view.read(cx).find_query().to_string();
        }
        self.diff_view.read(cx).model().find_query().to_string()
    }

    /// F3 / Shift+F3：跳到下一个 / 上一个查找命中。
    pub(crate) fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let query = self.current_find_query(cx);
        if query.is_empty() {
            tracing::info!(target: "workbench", "find ignored: empty-query");
            self.set_status("没有查找内容：先按 Ctrl+F 输入查询", true, cx);
            return;
        }
        self.run_find(&query, forward, cx);
    }

    /// Ctrl+G：跳转到指定行（尽可能把 DiffView 滚动到该行所在行）。
    fn apply_go_to_line(&mut self, input: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = parse_line_number(input) else {
            tracing::info!(target: "workbench", "go-to-line rejected: input={:?}", input);
            self.set_status(
                "请输入有效的行号（正整数）或位置标记（path:line）",
                true,
                cx,
            );
            return;
        };
        if self.reader_active() {
            let max_line = self.file_view.read(cx).line_count();
            if max_line == 0 {
                self.set_status("当前没有打开的文件", true, cx);
                return;
            }
            if line > max_line {
                tracing::info!(
                    target: "workbench",
                    "go-to-line rejected (file view): line={} max={}",
                    line,
                    max_line
                );
                self.set_status(format!("行号超出范围：当前文件共 {max_line} 行"), true, cx);
                return;
            }
            let Ok(line_number) = u32::try_from(line) else {
                self.set_status("行号超出范围", true, cx);
                return;
            };
            let moved = self
                .file_view
                .update(cx, |view, cx| view.scroll_to_line(line_number, cx));
            if !moved {
                self.set_status("无法定位到该行", true, cx);
                return;
            }
            self.input_bar.close();
            self.file_view.update(cx, |view, cx| view.focus(window, cx));
            tracing::info!(target: "workbench", "go-to-line (file view): line={line}");
            self.set_status(status::go_to_line_text(line), false, cx);
            return;
        }
        let Some((max_line, side)) = self.current.as_ref().map(|current| {
            let right_lines = current.right.line_count();
            let max_line = if right_lines > 0 {
                right_lines
            } else {
                current.left.line_count()
            };
            let side = if right_lines > 0 {
                DiffSide::Right
            } else {
                DiffSide::Left
            };
            (max_line, side)
        }) else {
            self.set_status("当前没有打开的 Diff", true, cx);
            return;
        };
        let view = self.diff_view.clone();
        let visible = {
            let model = view.read(cx).model();
            model.is_ready() && !model.is_binary() && !model.is_identical()
        };
        if !visible {
            self.set_status("当前没有可跳转的差异行", true, cx);
            return;
        }
        if line > max_line {
            tracing::info!(
                target: "workbench",
                "go-to-line rejected: line={} max={}",
                line,
                max_line
            );
            self.set_status(format!("行号超出范围：当前文件共 {max_line} 行"), true, cx);
            return;
        }
        let Ok(line_number) = u32::try_from(line) else {
            self.set_status("行号超出范围", true, cx);
            return;
        };
        let moved = view.update(cx, |view, cx| view.scroll_to_line(side, line_number, cx));
        if !moved {
            self.set_status("无法定位到该行", true, cx);
            return;
        }
        self.input_bar.close();
        view.update(cx, |view, cx| view.focus(window, cx));
        tracing::info!(target: "workbench", "go-to-line: line={} side={}", line, side.label());
        self.set_status(status::go_to_line_text(line), false, cx);
    }

    /// Ctrl+O：使用 GPUI 内置文件选择对话框选择两个文件。
    pub(crate) fn prompt_compare_files(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择两个文件进行比较（按住 Ctrl 多选）".into()),
        });
        self.set_status("正在选择文件…", false, cx);
        tracing::info!(target: "workbench", "compare file dialog opened");
        cx.spawn(async move |this, cx| {
            let picked = receiver.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => this.handle_compare_paths(paths, cx),
                Ok(Ok(None)) | Err(_) => {
                    tracing::info!(target: "workbench", "compare file dialog cancelled");
                    this.set_status("已取消选择文件", false, cx);
                }
                Ok(Err(error)) => {
                    tracing::warn!(target: "workbench", "compare file dialog failed: {error}");
                    this.set_status(format!("打开文件对话框失败：{error}"), true, cx);
                }
            });
        })
        .detach();
    }

    /// 文件选择对话框返回的路径：多于两个只取前两个；一个文件时右侧为空文档。
    fn handle_compare_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            tracing::info!(target: "workbench", "compare file dialog returned no paths");
            self.set_status("已取消选择文件", false, cx);
            return;
        }
        let left = paths[0].clone();
        let right = paths.get(1).cloned();
        let right_spec = match &right {
            Some(path) => SourceSpec::File(path.clone()),
            None => SourceSpec::Empty {
                title: "（空）".to_string(),
            },
        };
        tracing::info!(
            target: "workbench",
            "compare files picked: left={} right={:?}",
            left.display(),
            right.as_ref().map(|path| path.display().to_string())
        );
        if right.is_none() {
            self.set_status("只选择了一个文件，右侧按空文档比较", false, cx);
        }
        self.start_compare(
            CompareInputs {
                left: SourceSpec::File(left),
                right: right_spec,
            },
            cx,
        );
    }

    /// Ctrl+Shift+O：使用 GPUI 内置路径选择对话框选择仓库目录。
    pub(crate) fn prompt_repository(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 Git 仓库目录".into()),
        });
        self.set_status("正在选择仓库目录…", false, cx);
        tracing::info!(target: "workbench", "repository dialog opened");
        cx.spawn(async move |this, cx| {
            let picked = receiver.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => {
                        tracing::info!(
                            target: "workbench",
                            "repository picked: path={}",
                            path.display()
                        );
                        this.open_repository(path, cx);
                    }
                    None => this.set_status("已取消选择仓库目录", false, cx),
                },
                Ok(Ok(None)) | Err(_) => {
                    tracing::info!(target: "workbench", "repository dialog cancelled");
                    this.set_status("已取消选择仓库目录", false, cx);
                }
                Ok(Err(error)) => {
                    tracing::warn!(target: "workbench", "repository dialog failed: {error}");
                    this.set_status(format!("打开目录对话框失败：{error}"), true, cx);
                }
            });
        })
        .detach();
    }

    // ---- 动作处理器 -------------------------------------------------------

    pub(crate) fn on_quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        tracing::info!(target: "workbench", "quit requested");
        cx.quit();
    }

    pub(crate) fn on_open_compare(
        &mut self,
        _: &OpenCompare,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt_compare_files(cx);
    }

    pub(crate) fn on_open_repository(
        &mut self,
        _: &OpenRepository,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt_repository(cx);
    }

    /// 打开内置示例对进行比较（欢迎页按钮与动作共用）。
    pub(crate) fn open_samples(&mut self, cx: &mut Context<Self>) {
        tracing::info!(target: "workbench", "open built-in samples");
        self.start_compare(sample_inputs(), cx);
    }

    /// 展开 / 折叠左侧面板（Ctrl+B 与顶栏按钮共用）。
    pub(crate) fn toggle_left_panel(&mut self, cx: &mut Context<Self>) {
        self.left_collapsed = !self.left_collapsed;
        tracing::info!(
            target: "workbench",
            "left panel collapsed: {}",
            self.left_collapsed
        );
        cx.notify();
    }

    /// 从日志列表点击提交：清除文件历史的待打开路径并选中该提交。
    pub(crate) fn select_commit_from_log(&mut self, commit: CommitInfo, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.pending_commit_file = None;
            state.selection = None;
        }
        self.select_commit(commit, cx);
    }

    /// 清空历史中挑选的提交 A / B（与「提交 A ↔ 提交 B」按钮对应）。
    pub(crate) fn clear_commit_picks(&mut self, cx: &mut Context<Self>) {
        if let Workspace::Repo(state) = &mut self.workspace {
            state.comparison.clear_picks();
            state.compare_changes_for = None;
            state.compare_changes.clear();
            state.compare_changes_loading = false;
        }
        self.compare_generation = self.compare_generation.wrapping_add(1);
        tracing::info!(target: "workbench", "commit picks cleared");
        self.set_status("已清除提交 A / B 选择", false, cx);
    }

    pub(crate) fn on_open_samples(
        &mut self,
        _: &OpenSamples,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_samples(cx);
    }

    pub(crate) fn on_refresh(&mut self, _: &Refresh, _window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(cx);
    }

    pub(crate) fn on_toggle_left_panel(
        &mut self,
        _: &ToggleLeftPanel,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_left_panel(cx);
    }

    pub(crate) fn on_focus_panel(
        &mut self,
        _: &FocusPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel_focus.focus(window, cx);
        tracing::info!(target: "workbench", "focus: panel");
        cx.notify();
    }

    pub(crate) fn on_focus_diff(
        &mut self,
        _: &FocusDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reader_active() {
            self.file_view.update(cx, |view, cx| view.focus(window, cx));
            tracing::info!(target: "workbench", "focus: file view");
        } else {
            self.diff_view.update(cx, |view, cx| view.focus(window, cx));
            tracing::info!(target: "workbench", "focus: diff");
        }
        cx.notify();
    }

    pub(crate) fn on_open_go_to_line(
        &mut self,
        _: &OpenGoToLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input_bar.open(InputMode::GoToLine, window, cx);
        tracing::info!(target: "workbench", "input bar opened: mode=go-to-line");
        self.set_status("跳转到行：输入行号后按 Enter，Esc 取消", false, cx);
    }

    pub(crate) fn on_open_find(
        &mut self,
        _: &OpenFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.current_find_query(cx);
        self.input_bar
            .open_with_value(InputMode::Find, &previous, window, cx);
        tracing::info!(target: "workbench", "input bar opened: mode=find");
        self.set_status(
            "查找：输入文本即时高亮，Enter / F3 下一个命中，Esc 关闭",
            false,
            cx,
        );
    }

    pub(crate) fn on_find_next(
        &mut self,
        _: &FindNextMatch,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find_step(true, cx);
    }

    pub(crate) fn on_find_previous(
        &mut self,
        _: &FindPreviousMatch,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find_step(false, cx);
    }

    pub(crate) fn on_close_input(
        &mut self,
        _: &CloseInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Esc：优先关闭最上层覆盖层（命令面板 / 帮助 / 导出 / 导入摘要 / Apply），其次关闭输入栏。
        if self.palette.open {
            self.close_palette(window, cx);
            return;
        }
        if self.settings_open {
            self.close_settings(cx);
            return;
        }
        if self.about_open {
            self.close_about(cx);
            return;
        }
        if self.help_open {
            self.close_help(cx);
            return;
        }
        if self.export_dialog.is_some() {
            self.close_export_dialog(cx);
            return;
        }
        if self.import_result.is_some() {
            self.close_import_result(cx);
            return;
        }
        if self.apply_overlay.is_some() {
            self.close_apply_overlay(cx);
            return;
        }
        if self.blame_commit_menu.is_some() {
            tracing::info!(target: "workbench", "blame commit menu closed (Esc)");
            self.close_blame_commit_menu_with_focus(window, cx);
            return;
        }
        if !self.input_bar.is_visible() {
            // 没有输入栏时 Esc 关闭当前阅读视图（文件标签页）。
            if self.reader_active() {
                self.close_open_file(cx);
            }
            return;
        }
        self.input_bar.close();
        if self.reader_active() {
            self.file_view.update(cx, |view, cx| view.focus(window, cx));
        } else {
            self.diff_view.update(cx, |view, cx| view.focus(window, cx));
        }
        tracing::info!(target: "workbench", "input bar closed");
        cx.notify();
    }

    pub(crate) fn change_font(&mut self, op: FontOp, cx: &mut Context<Self>) {
        let view = self.diff_view.clone();
        let size = view.update(cx, |view, cx| match op {
            FontOp::Increase => view.increase_font_size(cx),
            FontOp::Decrease => view.decrease_font_size(cx),
            FontOp::Reset => view.reset_font_size(cx),
        });
        self.file_view.update(cx, |view, cx| {
            view.set_font_size(size, cx);
        });
        tracing::info!(
            target: "workbench",
            "font size changed: reason={} size_px={:.0}",
            op.reason(),
            size
        );
        self.sync_editor_font_size(size, cx);
        self.set_status(format!("Diff 字号：{size:.0} px"), false, cx);
    }

    pub(crate) fn on_increase_font(
        &mut self,
        _: &IncreaseFont,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_font(FontOp::Increase, cx);
    }

    pub(crate) fn on_decrease_font(
        &mut self,
        _: &DecreaseFont,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_font(FontOp::Decrease, cx);
    }

    pub(crate) fn on_reset_font(
        &mut self,
        _: &ResetFont,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_font(FontOp::Reset, cx);
    }
}

/// 字号调整动作（日志 reason 字段）。
#[derive(Clone, Copy)]
pub(crate) enum FontOp {
    Increase,
    Decrease,
    Reset,
}

impl FontOp {
    fn reason(self) -> &'static str {
        match self {
            FontOp::Increase => "increase",
            FontOp::Decrease => "decrease",
            FontOp::Reset => "reset",
        }
    }
}

/// 把内存中保存的 Hunk 决策恢复到当前 Diff（仅保留仍存在的 Hunk ID）。
fn restore_saved_decisions(
    view: &mut DiffView,
    saved: &[(String, HunkDecision)],
    cx: &mut Context<DiffView>,
) {
    let hunk_ids: Vec<String> = view
        .model()
        .diff()
        .map(|diff| diff.hunks.iter().map(|hunk| hunk.id.clone()).collect())
        .unwrap_or_default();
    {
        let model = view.model_mut();
        for (hunk_id, decision) in saved {
            if hunk_ids.iter().any(|candidate| candidate == hunk_id) {
                let _ = model.set_hunk_decision(hunk_id, *decision);
            }
        }
    }
    cx.notify();
}

/// 构造启动参数对应的比较输入。
fn compare_inputs_for_launch(launch: LaunchMode) -> CompareInputs {
    match launch {
        LaunchMode::Samples => sample_inputs(),
        LaunchMode::Compare { left, right } => CompareInputs {
            left: SourceSpec::File(left),
            right: match right {
                Some(path) => SourceSpec::File(path),
                None => SourceSpec::Empty {
                    title: "（空）".to_string(),
                },
            },
        },
        LaunchMode::Demo { lines } => CompareInputs {
            left: SourceSpec::Demo {
                lines,
                variant: DemoVariant::Original,
            },
            right: SourceSpec::Demo {
                lines,
                variant: DemoVariant::Modified,
            },
        },
        LaunchMode::Welcome
        | LaunchMode::Repo(_)
        | LaunchMode::DemoReview(_)
        | LaunchMode::OpenFile { .. } => sample_inputs(),
    }
}

/// 内置示例对的比较输入。
fn sample_inputs() -> CompareInputs {
    CompareInputs {
        left: SourceSpec::Sample(SampleKind::Original),
        right: SourceSpec::Sample(SampleKind::Modified),
    }
}

/// 启动模式的简短日志描述。
fn launch_description(launch: &LaunchMode) -> String {
    match launch {
        LaunchMode::Welcome => "welcome".to_string(),
        LaunchMode::Samples => "builtin-samples".to_string(),
        LaunchMode::Repo(path) => format!("repo path={}", path.display()),
        LaunchMode::Compare { left, right } => format!(
            "compare left={} right={}",
            left.display(),
            right
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "(empty)".to_string())
        ),
        LaunchMode::Demo { lines } => format!("demo lines={lines}"),
        LaunchMode::DemoReview(dir) => format!("demo-review dir={}", dir.display()),
        LaunchMode::OpenFile { path, mode } => {
            format!("open-file mode={} path={}", mode.label(), path.display())
        }
    }
}

/// 把外部传入的文件路径解析为仓库工作区内的 `/` 分隔相对路径。
fn repo_relative_path(workdir: Option<&Path>, path: &Path) -> Option<String> {
    let workdir = workdir?;
    let stripped = match (std::fs::canonicalize(path), std::fs::canonicalize(workdir)) {
        (Ok(file), Ok(root)) => file.strip_prefix(&root).ok().map(Path::to_path_buf),
        _ => path.strip_prefix(workdir).ok().map(Path::to_path_buf),
    }?;
    let mut parts = Vec::new();
    for component in stripped.components() {
        match component {
            std::path::Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Hunk 决策的中文标签。
fn decision_label(decision: rw_ui_diff::HunkDecision) -> &'static str {
    match decision {
        rw_ui_diff::HunkDecision::Undecided => "未决定",
        rw_ui_diff::HunkDecision::Accepted => "已接受",
        rw_ui_diff::HunkDecision::Rejected => "已拒绝",
    }
}

/// HEAD 的简短显示标签（分支短名 / 游离 HEAD 缩写 / 尚无提交）。
fn head_label(head: &GitHeadInfo) -> String {
    if head.unborn {
        return "尚无提交".to_string();
    }
    if head.detached {
        return head
            .commit
            .as_deref()
            .map(short7)
            .unwrap_or_else(|| "detached".to_string());
    }
    head.branch
        .as_deref()
        .map(|branch| {
            branch
                .strip_prefix("refs/heads/")
                .unwrap_or(branch)
                .to_string()
        })
        .unwrap_or_else(|| "HEAD".to_string())
}

/// 解析跳转行输入（必须是正整数）。
fn parse_line_number(input: &str) -> Option<usize> {
    let trimmed = input.trim();
    if let Ok(line) = trimmed.parse::<usize>() {
        return (line > 0).then_some(line);
    }
    // VS Code / GitHub Markdown 行锚点：path#L12 或 path#L12-L20（取起始行）。
    if let Some((_, anchor)) = trimmed.rsplit_once("#L") {
        let start = anchor.split('-').next().unwrap_or(anchor);
        return start.parse::<usize>().ok().filter(|line| *line > 0);
    }
    // VS Code 终端位置标记：path:12、path:12:3、path:12-20。
    let (prefix, tail) = trimmed.rsplit_once(':')?;
    let last = parse_positive_or_range_start(tail)?;
    // `path:12:3` 的末段是列号；若前一段也是正整数，则它才是行号。
    if let Some((_, maybe_line)) = prefix.rsplit_once(':')
        && let Some(line) = parse_positive_or_range_start(maybe_line)
    {
        return Some(line);
    }
    Some(last)
}

/// 解析正整数或 `start-end` 形式的起始正整数（`0` 与负数返回 `None`）。
fn parse_positive_or_range_start(text: &str) -> Option<usize> {
    let start = text.split('-').next().unwrap_or(text);
    start.parse::<usize>().ok().filter(|line| *line > 0)
}

/// 截取提交 ID 前 7 位。
fn short7(id: &str) -> String {
    id.chars().take(7).collect()
}

/// 后台任务错误到显示文本。
fn job_error_message(error: JobError) -> String {
    match error {
        JobError::Cancelled => "已取消".to_string(),
        JobError::Message(message) => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_line_number_accepts_positive_integers() {
        assert_eq!(parse_line_number("1"), Some(1));
        assert_eq!(parse_line_number(" 42 "), Some(42));
        assert_eq!(parse_line_number("0"), None);
        assert_eq!(parse_line_number("-3"), None);
        assert_eq!(parse_line_number("abc"), None);
        assert_eq!(parse_line_number(""), None);
        // VS Code 终端 / Markdown 位置标记同样可粘贴跳转。
        assert_eq!(
            parse_line_number("Client/Platform/Engine/ClassicLib/src/EmuLib.cpp:1257"),
            Some(1257)
        );
        assert_eq!(parse_line_number("src/a.cpp:12:3"), Some(12));
        assert_eq!(parse_line_number("src/a.cpp:12-20"), Some(12));
        assert_eq!(parse_line_number("src/a.cpp#L12"), Some(12));
        assert_eq!(parse_line_number("src/a.cpp#L12-L20"), Some(12));
        assert_eq!(parse_line_number("src/a.cpp:0"), None);
        assert_eq!(parse_line_number("src/a.cpp"), None);
    }

    #[test]
    fn head_label_variants() {
        assert_eq!(
            head_label(&GitHeadInfo {
                branch: None,
                commit: None,
                detached: false,
                unborn: true,
            }),
            "尚无提交"
        );
        assert_eq!(
            head_label(&GitHeadInfo {
                branch: Some("refs/heads/main".into()),
                commit: Some("0123456789abcdef".into()),
                detached: false,
                unborn: false,
            }),
            "main"
        );
        assert_eq!(
            head_label(&GitHeadInfo {
                branch: None,
                commit: Some("0123456789abcdef".into()),
                detached: true,
                unborn: false,
            }),
            "0123456"
        );
    }

    #[test]
    fn decision_labels_cover_all_states() {
        assert_eq!(
            decision_label(rw_ui_diff::HunkDecision::Undecided),
            "未决定"
        );
        assert_eq!(decision_label(rw_ui_diff::HunkDecision::Accepted), "已接受");
        assert_eq!(decision_label(rw_ui_diff::HunkDecision::Rejected), "已拒绝");
    }

    #[test]
    fn blame_cache_keeps_twenty_and_evicts_least_recently_used() {
        let mut cache = BlameCache::default();
        for index in 0..BLAME_CACHE_CAPACITY {
            cache.insert(format!("f{index}.rs"), Arc::new(Vec::new()));
        }
        assert_eq!(cache.len(), BLAME_CACHE_CAPACITY);
        // 命中 f0 会把它移到最近使用，最旧变成 f1。
        assert!(cache.get("f0.rs").is_some());
        cache.insert("new.rs".into(), Arc::new(Vec::new()));
        assert_eq!(cache.len(), BLAME_CACHE_CAPACITY);
        assert!(cache.get("f0.rs").is_some());
        assert!(cache.get("new.rs").is_some());
        assert!(cache.get("f1.rs").is_none());
        // 重复写入已有键不增加条目。
        cache.insert("f2.rs".into(), Arc::new(Vec::new()));
        assert_eq!(cache.len(), BLAME_CACHE_CAPACITY);
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert!(cache.get("f0.rs").is_none());
    }
}
