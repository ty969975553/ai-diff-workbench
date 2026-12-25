//! 仓库模式的 GPUI 无关选择模型：状态分组、比较选择（HEAD / 暂存区 / 工作区 / 提交对）、
//! 提交挑选项与 Diff 目标推导。
//!
//! 所有类型都可以在普通单元测试中验证；UI 层只负责把用户点击转发到这里，再根据
//! [`DiffTarget`] 在后台读取数据并计算 Diff。

use std::collections::{BTreeSet, HashMap};

use rw_diff_engine::FileStatus;
use rw_service::{CommitInfo, GitChangeKind as ChangeKind, StatusEntry, TreeChange};

/// 左侧面板的标签页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeftTab {
    /// 更改（按 已暂存 / 未暂存 / 未跟踪 / 冲突 分组）。
    Changes,
    /// 文件（仓库文件树：全部文件 + 变更标记，可阅读 / Blame）。
    Files,
    /// 历史（提交日志、提交文件列表、文件历史）。
    History,
}

/// 按「当前分支」范围过滤提交日志。
///
/// - `first_parent_only == true`：从 HEAD 沿第一父提交链取提交（`git log --first-parent`），
///   展示当前分支的线性历史，合并提交作为单个节点出现；
/// - `first_parent_only == false`：保持日志原有顺序（HEAD 可达的全部提交，含合并进来的分支）。
///
/// `head_commit` 为 `None`（unborn）或 HEAD 不在已加载日志中时，当前分支模式返回空列表。
pub(crate) fn history_commits<'a>(
    log: &'a [CommitInfo],
    head_commit: Option<&str>,
    first_parent_only: bool,
) -> Vec<&'a CommitInfo> {
    if !first_parent_only {
        return log.iter().collect();
    }
    let Some(head) = head_commit else {
        return Vec::new();
    };
    let by_id: HashMap<&str, &CommitInfo> = log
        .iter()
        .map(|commit| (commit.id.as_str(), commit))
        .collect();
    let mut out = Vec::new();
    let mut current = Some(head);
    while let Some(id) = current {
        let Some(commit) = by_id.get(id) else {
            break;
        };
        out.push(*commit);
        current = commit.parent_ids.first().map(String::as_str);
    }
    out
}

impl LeftTab {
    /// 标签显示文本。
    pub(crate) fn label(self) -> &'static str {
        match self {
            LeftTab::Changes => "更改",
            LeftTab::Files => "文件",
            LeftTab::History => "历史",
        }
    }
}

/// 更改列表的分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ChangeGroup {
    /// 已暂存（HEAD ↔ 暂存区）。
    Staged,
    /// 未暂存（暂存区 ↔ 工作区）。
    Unstaged,
    /// 未跟踪。
    Untracked,
    /// 合并冲突。
    Conflicted,
}

impl ChangeGroup {
    /// 分组标题。
    pub(crate) fn label(self) -> &'static str {
        match self {
            ChangeGroup::Staged => "已暂存",
            ChangeGroup::Unstaged => "未暂存",
            ChangeGroup::Untracked => "未跟踪",
            ChangeGroup::Conflicted => "冲突",
        }
    }
}

/// 更改列表中的单个文件条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StatusFile {
    /// 仓库相对路径（`/` 分隔）。
    pub path: String,
    /// 所属分组。
    pub group: ChangeGroup,
    /// 状态徽标（`A` / `M` / `D` / `R` / `U`）。
    pub badge: &'static str,
    /// 该分组对应的变更类型（未跟踪 / 冲突为 `None`）。
    pub kind: Option<ChangeKind>,
    /// 重命名来源路径（仅 `Renamed` 时有值）。
    pub renamed_from: Option<String>,
    /// 是否未跟踪。
    pub untracked: bool,
    /// 是否处于冲突状态。
    pub conflicted: bool,
}

/// 一个分组及其文件（按路径排序，保持 `StatusEntry` 的原始顺序）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StatusGroup {
    /// 分组。
    pub group: ChangeGroup,
    /// 分组标题。
    pub label: &'static str,
    /// 该分组下的文件。
    pub files: Vec<StatusFile>,
}

/// 变更类型对应的单字母徽标（A / M / D / R / U）。
pub(crate) fn badge_for_kind(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "A",
        ChangeKind::Modified | ChangeKind::TypeChange => "M",
        ChangeKind::Deleted => "D",
        ChangeKind::Renamed => "R",
    }
}

/// 把 git 状态条目按 已暂存 / 未暂存 / 未跟踪 / 冲突 分组。
///
/// 同一路径可以同时出现在「已暂存」与「未暂存」两组（例如已暂存修改后又有新的
/// 未暂存修改）；空分组不返回。
pub(crate) fn group_status(entries: &[StatusEntry]) -> Vec<StatusGroup> {
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let mut conflicted = Vec::new();
    for entry in entries {
        if entry.conflicted {
            conflicted.push(StatusFile {
                path: entry.path.clone(),
                group: ChangeGroup::Conflicted,
                badge: "U",
                kind: None,
                renamed_from: entry.renamed_from.clone(),
                untracked: false,
                conflicted: true,
            });
            continue;
        }
        if entry.untracked {
            untracked.push(StatusFile {
                path: entry.path.clone(),
                group: ChangeGroup::Untracked,
                badge: "U",
                kind: None,
                renamed_from: None,
                untracked: true,
                conflicted: false,
            });
        }
        if let Some(kind) = entry.staged {
            staged.push(make_file(entry, ChangeGroup::Staged, kind));
        }
        if let Some(kind) = entry.unstaged {
            unstaged.push(make_file(entry, ChangeGroup::Unstaged, kind));
        }
    }
    let mut groups = Vec::new();
    for (group, files) in [
        (ChangeGroup::Staged, staged),
        (ChangeGroup::Unstaged, unstaged),
        (ChangeGroup::Untracked, untracked),
        (ChangeGroup::Conflicted, conflicted),
    ] {
        if !files.is_empty() {
            groups.push(StatusGroup {
                group,
                label: group.label(),
                files,
            });
        }
    }
    groups
}

/// 由状态条目与分组构造列表项。
fn make_file(entry: &StatusEntry, group: ChangeGroup, kind: ChangeKind) -> StatusFile {
    StatusFile {
        path: entry.path.clone(),
        group,
        badge: badge_for_kind(kind),
        kind: Some(kind),
        renamed_from: if kind == ChangeKind::Renamed {
            entry.renamed_from.clone()
        } else {
            None
        },
        untracked: false,
        conflicted: false,
    }
}

/// 顶栏比较选择器的选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompareScope {
    /// HEAD ↔ 工作区。
    HeadWorktree,
    /// HEAD ↔ 暂存区。
    HeadIndex,
    /// 暂存区 ↔ 工作区。
    IndexWorktree,
    /// 提交 A ↔ 提交 B。
    CommitPair,
}

impl CompareScope {
    /// 三个基础比较范围（按顶栏显示顺序）。
    pub(crate) const BASIC: [CompareScope; 3] = [
        CompareScope::HeadWorktree,
        CompareScope::HeadIndex,
        CompareScope::IndexWorktree,
    ];

    /// 选择器按钮文本。
    pub(crate) fn picker_label(self) -> &'static str {
        match self {
            CompareScope::HeadWorktree => "HEAD ↔ 工作区",
            CompareScope::HeadIndex => "HEAD ↔ 暂存区",
            CompareScope::IndexWorktree => "暂存区 ↔ 工作区",
            CompareScope::CommitPair => "提交 A ↔ 提交 B",
        }
    }
}

/// 提交引用（用于 A / B 两个比较槽）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommitRef {
    /// 完整十六进制 ID。
    pub id: String,
    /// 缩写 ID。
    pub short_id: String,
    /// 摘要。
    pub summary: String,
}

impl CommitRef {
    /// 由完整提交信息构造引用。
    pub(crate) fn from_commit(commit: &CommitInfo) -> Self {
        CommitRef {
            id: commit.id.clone(),
            short_id: commit.short_id.clone(),
            summary: commit.summary.clone(),
        }
    }
}

/// 顶栏比较选择模型：当前比较范围、当前选中的更改文件、历史中挑选的两个提交。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComparisonModel {
    scope: CompareScope,
    selected_change: Option<StatusFile>,
    picked_a: Option<CommitRef>,
    picked_b: Option<CommitRef>,
}

impl ComparisonModel {
    /// 创建默认模型（HEAD ↔ 工作区，未选文件、未挑提交）。
    pub(crate) fn new() -> Self {
        Self {
            scope: CompareScope::HeadWorktree,
            selected_change: None,
            picked_a: None,
            picked_b: None,
        }
    }

    /// 当前比较范围。
    pub(crate) fn scope(&self) -> CompareScope {
        self.scope
    }

    /// 当前选中的更改文件（更改标签页）。
    pub(crate) fn selected_change(&self) -> Option<&StatusFile> {
        self.selected_change.as_ref()
    }

    /// 当前顶栏比较标签。
    pub(crate) fn scope_label(&self) -> String {
        match (self.scope, self.commit_pair()) {
            (CompareScope::CommitPair, Some((a, b))) => {
                format!("提交 {} ↔ 提交 {}", a.short_id, b.short_id)
            }
            _ => self.scope.picker_label().to_string(),
        }
    }

    /// 已挑选的提交 A。
    pub(crate) fn picked_a(&self) -> Option<&CommitRef> {
        self.picked_a.as_ref()
    }

    /// 已挑选的提交 B。
    pub(crate) fn picked_b(&self) -> Option<&CommitRef> {
        self.picked_b.as_ref()
    }

    /// 同时取得两个已挑选提交。
    pub(crate) fn commit_pair(&self) -> Option<(&CommitRef, &CommitRef)> {
        match (&self.picked_a, &self.picked_b) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        }
    }

    /// 是否已经挑选了两个提交（可用「提交 A ↔ 提交 B」）。
    pub(crate) fn commit_pair_ready(&self) -> bool {
        self.picked_a.is_some() && self.picked_b.is_some()
    }

    /// 可选比较范围：三个基础范围；两个提交都挑选后追加「提交 A ↔ 提交 B」。
    pub(crate) fn available_scopes(&self) -> Vec<CompareScope> {
        let mut scopes = CompareScope::BASIC.to_vec();
        if self.commit_pair_ready() {
            scopes.push(CompareScope::CommitPair);
        }
        scopes
    }

    /// 用户点击比较范围按钮。`CommitPair` 需要两个提交都已挑选；返回是否发生了变化。
    pub(crate) fn set_scope(&mut self, scope: CompareScope) -> bool {
        if scope == CompareScope::CommitPair && !self.commit_pair_ready() {
            return false;
        }
        if self.scope == scope {
            return false;
        }
        self.scope = scope;
        true
    }

    /// 在更改标签页点击一个文件：记录选中项，并统一回到「HEAD ↔ 工作区」比较，
    /// 即本地修改（含已暂存与未暂存）相对 HEAD 的差异；多轮版本比较仅用于 AI 会话。
    ///
    /// 返回该文件实际应使用的比较范围（见 [`target_for_status_file`]）。
    pub(crate) fn select_change(&mut self, file: &StatusFile) -> CompareScope {
        self.selected_change = Some(file.clone());
        self.scope = CompareScope::HeadWorktree;
        self.scope
    }

    /// 清除更改文件选中状态（例如切换到历史标签页时）。
    pub(crate) fn clear_selected_change(&mut self) {
        self.selected_change = None;
    }

    /// 把提交放入 A 槽：再次点击同一提交则取消；与 B 槽相同时清空 B 槽。
    pub(crate) fn pick_a(&mut self, commit: &CommitInfo) {
        let candidate = CommitRef::from_commit(commit);
        if self.picked_a.as_ref() == Some(&candidate) {
            self.picked_a = None;
        } else {
            self.picked_a = Some(candidate.clone());
            if self.picked_b.as_ref() == Some(&candidate) {
                self.picked_b = None;
            }
        }
        self.reconcile_pair_scope();
    }

    /// 把提交放入 B 槽：再次点击同一提交则取消；与 A 槽相同时清空 A 槽。
    pub(crate) fn pick_b(&mut self, commit: &CommitInfo) {
        let candidate = CommitRef::from_commit(commit);
        if self.picked_b.as_ref() == Some(&candidate) {
            self.picked_b = None;
        } else {
            self.picked_b = Some(candidate.clone());
            if self.picked_a.as_ref() == Some(&candidate) {
                self.picked_a = None;
            }
        }
        self.reconcile_pair_scope();
    }

    /// 清空两个提交槽，并在需要时退回 HEAD ↔ 工作区。
    pub(crate) fn clear_picks(&mut self) {
        self.picked_a = None;
        self.picked_b = None;
        self.reconcile_pair_scope();
    }

    /// 若提交对不再完整，则把比较范围切回 HEAD ↔ 工作区。
    fn reconcile_pair_scope(&mut self) {
        if self.scope == CompareScope::CommitPair && !self.commit_pair_ready() {
            self.scope = CompareScope::HeadWorktree;
        }
    }
}

impl Default for ComparisonModel {
    fn default() -> Self {
        Self::new()
    }
}

/// 变更类型到 Diff 文件状态。
pub(crate) fn status_from_kind(kind: ChangeKind) -> FileStatus {
    match kind {
        ChangeKind::Added => FileStatus::Added,
        ChangeKind::Deleted => FileStatus::Deleted,
        ChangeKind::Renamed => FileStatus::Renamed,
        ChangeKind::Modified | ChangeKind::TypeChange => FileStatus::Modified,
    }
}

/// 列表项对应的文件状态。
pub(crate) fn file_status(file: &StatusFile) -> FileStatus {
    if file.untracked {
        FileStatus::Added
    } else {
        file.kind.map_or(FileStatus::Modified, status_from_kind)
    }
}

/// 后台读取一对内容并计算 Diff 的目标（由左侧面板 / 顶栏选择产生）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiffTarget {
    /// HEAD ↔ 工作区（工作区侧使用 git 归一化后的内容）。
    HeadWorktree {
        /// 仓库相对路径。
        path: String,
        /// 重命名来源路径。
        old_path: Option<String>,
        /// 文件状态。
        status: FileStatus,
    },
    /// HEAD ↔ 暂存区。
    HeadIndex {
        /// 仓库相对路径。
        path: String,
        /// 重命名来源路径。
        old_path: Option<String>,
        /// 文件状态。
        status: FileStatus,
    },
    /// 暂存区 ↔ 工作区。
    IndexWorktree {
        /// 仓库相对路径。
        path: String,
        /// 文件状态。
        status: FileStatus,
    },
    /// 未跟踪文件：空文档 ↔ 工作区文件。
    Untracked {
        /// 仓库相对路径。
        path: String,
    },
    /// 提交中的文件：父提交 ↔ 该提交。
    CommitFile {
        /// 父提交 ID；根提交为 `None`（左侧为空）。
        parent: Option<String>,
        /// 提交完整 ID。
        commit: String,
        /// 提交缩写 ID。
        commit_short: String,
        /// 仓库相对路径。
        path: String,
        /// 重命名来源路径。
        old_path: Option<String>,
        /// 文件状态。
        status: FileStatus,
    },
    /// 两个提交之间的文件比较（提交 A ↔ 提交 B）。
    CompareFile {
        /// 提交 A 完整 ID（旧）。
        a: String,
        /// 提交 B 完整 ID（新）。
        b: String,
        /// 提交 A 缩写 ID。
        a_short: String,
        /// 提交 B 缩写 ID。
        b_short: String,
        /// 仓库相对路径。
        path: String,
        /// 重命名来源路径。
        old_path: Option<String>,
        /// 文件状态。
        status: FileStatus,
    },
    /// 冲突文件（本轮不展示行级 Diff）。
    Conflict {
        /// 仓库相对路径。
        path: String,
    },
}

impl DiffTarget {
    /// 目标文件的仓库相对路径。
    pub(crate) fn path(&self) -> &str {
        match self {
            DiffTarget::HeadWorktree { path, .. }
            | DiffTarget::HeadIndex { path, .. }
            | DiffTarget::IndexWorktree { path, .. }
            | DiffTarget::Untracked { path }
            | DiffTarget::CommitFile { path, .. }
            | DiffTarget::CompareFile { path, .. }
            | DiffTarget::Conflict { path } => path,
        }
    }

    /// Diff 左侧标题。
    pub(crate) fn left_title(&self) -> String {
        match self {
            DiffTarget::HeadWorktree { .. } | DiffTarget::HeadIndex { .. } => "HEAD".to_string(),
            DiffTarget::IndexWorktree { .. } => "暂存区".to_string(),
            DiffTarget::Untracked { .. } => "（空）".to_string(),
            DiffTarget::CommitFile {
                parent, old_path, ..
            } => {
                let _ = old_path;
                parent
                    .as_deref()
                    .map(|id| id.chars().take(7).collect())
                    .unwrap_or_else(|| "（空）".to_string())
            }
            DiffTarget::CompareFile { a_short, .. } => a_short.clone(),
            DiffTarget::Conflict { .. } => "—".to_string(),
        }
    }

    /// Diff 右侧标题。
    pub(crate) fn right_title(&self) -> String {
        match self {
            DiffTarget::HeadWorktree { .. } | DiffTarget::Untracked { .. } => "工作区".to_string(),
            DiffTarget::HeadIndex { .. } => "暂存区".to_string(),
            DiffTarget::IndexWorktree { .. } => "工作区".to_string(),
            DiffTarget::CommitFile { commit_short, .. } => commit_short.clone(),
            DiffTarget::CompareFile { b_short, .. } => b_short.clone(),
            DiffTarget::Conflict { .. } => "—".to_string(),
        }
    }

    /// 日志用的 ASCII 描述。
    pub(crate) fn log_label(&self) -> String {
        let kind = match self {
            DiffTarget::HeadWorktree { .. } => "head-worktree",
            DiffTarget::HeadIndex { .. } => "head-index",
            DiffTarget::IndexWorktree { .. } => "index-worktree",
            DiffTarget::Untracked { .. } => "untracked",
            DiffTarget::CommitFile { .. } => "commit-file",
            DiffTarget::CompareFile { .. } => "compare-file",
            DiffTarget::Conflict { .. } => "conflict",
        };
        format!("{kind}:{}", self.path())
    }
}

/// 根据更改列表条目与比较范围推导 Diff 目标。
///
/// 冲突文件返回 [`DiffTarget::Conflict`]；未跟踪文件始终是空文档 ↔ 工作区文件；
/// 其余文件按比较范围选择对应两侧（重命名来源路径只在 HEAD 侧适用）。
pub(crate) fn target_for_status_file(file: &StatusFile, scope: CompareScope) -> DiffTarget {
    if file.conflicted {
        return DiffTarget::Conflict {
            path: file.path.clone(),
        };
    }
    if file.untracked {
        return DiffTarget::Untracked {
            path: file.path.clone(),
        };
    }
    let status = file_status(file);
    match scope {
        CompareScope::HeadWorktree => DiffTarget::HeadWorktree {
            path: file.path.clone(),
            old_path: file.renamed_from.clone(),
            status,
        },
        CompareScope::HeadIndex => DiffTarget::HeadIndex {
            path: file.path.clone(),
            old_path: file.renamed_from.clone(),
            status,
        },
        CompareScope::IndexWorktree => DiffTarget::IndexWorktree {
            path: file.path.clone(),
            status,
        },
        CompareScope::CommitPair => DiffTarget::HeadWorktree {
            path: file.path.clone(),
            old_path: file.renamed_from.clone(),
            status,
        },
    }
}

/// 提交中的某个文件变更对应的 Diff 目标（父提交 ↔ 该提交）。
pub(crate) fn target_for_commit_change(commit: &CommitInfo, change: &TreeChange) -> DiffTarget {
    DiffTarget::CommitFile {
        parent: commit.parent_ids.first().cloned(),
        commit: commit.id.clone(),
        commit_short: commit.short_id.clone(),
        path: change.path.clone(),
        old_path: change.old_path.clone(),
        status: status_from_kind(change.kind),
    }
}

/// 两个提交之间的某个文件变更对应的 Diff 目标（提交 A ↔ 提交 B）。
pub(crate) fn target_for_compare_change(
    a: &CommitRef,
    b: &CommitRef,
    change: &TreeChange,
) -> DiffTarget {
    DiffTarget::CompareFile {
        a: a.id.clone(),
        b: b.id.clone(),
        a_short: a.short_id.clone(),
        b_short: b.short_id.clone(),
        path: change.path.clone(),
        old_path: change.old_path.clone(),
        status: status_from_kind(change.kind),
    }
}

/// 左侧面板当前高亮的行（用于跨标签页保持选中样式）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LeftSelection {
    /// 更改标签页中的文件。
    ChangeFile {
        /// 所属分组。
        group: ChangeGroup,
        /// 路径。
        path: String,
    },
    /// 历史标签页中某个提交下的文件。
    CommitFile {
        /// 提交完整 ID。
        commit_id: String,
        /// 路径。
        path: String,
    },
    /// 提交 A ↔ 提交 B 变更列表中的文件。
    CompareFile {
        /// 路径。
        path: String,
    },
    /// 文件历史列表中的提交。
    FileHistoryCommit {
        /// 提交完整 ID。
        commit_id: String,
    },
}

// ---- Files 标签页：仓库文件树 ---------------------------------------------

/// Files 标签页：单个文件条目（路径 + 变更徽标）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoFileEntry {
    /// 仓库相对路径（`/` 分隔）。
    pub path: String,
    /// 变更徽标：`A` / `M` / `D` / `R` / `U`（冲突）/ `?`（未跟踪）；`None` 表示未变更。
    pub badge: Option<&'static str>,
}

/// 由状态条目得出 Files 标签页的变更徽标（未跟踪显示 `?`，冲突显示 `U`）。
///
/// 同时存在暂存与未暂存变更时：工作区删除优先显示 `D`，否则优先展示暂存区相对 HEAD 的
/// 语义（如 `A` + 未暂存 `M` 显示 `A`，`R` + 未暂存 `M` 显示 `R`）。
fn badge_for_status(entry: &StatusEntry) -> &'static str {
    if entry.conflicted {
        return "U";
    }
    if entry.untracked {
        return "?";
    }
    if entry.unstaged == Some(ChangeKind::Deleted) {
        return "D";
    }
    match entry.staged.or(entry.unstaged) {
        Some(kind) => badge_for_kind(kind),
        None => "M",
    }
}

/// 合并两个聚合徽标（目录聚合用：冲突 > 未跟踪 > 删除 > 新增 > 重命名 > 修改）。
fn merge_tree_badge(
    current: Option<&'static str>,
    next: Option<&'static str>,
) -> Option<&'static str> {
    let rank = |badge: &str| match badge {
        "U" => 6,
        "?" => 5,
        "D" => 4,
        "A" => 3,
        "R" => 2,
        "M" => 1,
        _ => 0,
    };
    match (current, next) {
        (None, next) => next,
        (current, None) => current,
        (Some(a), Some(b)) => Some(if rank(a) >= rank(b) { a } else { b }),
    }
}

/// 合并 HEAD 树路径与工作区状态，得到 Files 标签页的全部文件条目（按路径排序）。
///
/// - HEAD 树中的全部文件（未变更的 `badge = None`）；
/// - 状态条目中的新路径（暂存新增、未跟踪等）追加进来；
/// - 重命名的旧路径（`renamed_from`）在工作区已不存在，标记为 `D`。
pub(crate) fn build_repo_file_entries(
    head_paths: &[String],
    status: &[StatusEntry],
) -> Vec<RepoFileEntry> {
    let mut entries: std::collections::BTreeMap<String, Option<&'static str>> =
        std::collections::BTreeMap::new();
    for path in head_paths {
        entries.insert(path.clone(), None);
    }
    for entry in status {
        if let Some(old) = &entry.renamed_from {
            entries
                .entry(old.clone())
                .and_modify(|badge| {
                    if badge.is_none() {
                        *badge = Some("D");
                    }
                })
                .or_insert(Some("D"));
        }
        entries.insert(entry.path.clone(), Some(badge_for_status(entry)));
    }
    entries
        .into_iter()
        .map(|(path, badge)| RepoFileEntry { path, badge })
        .collect()
}

/// 更改 / 提交变更文件列表的树形视图行（始终展开）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChangeTreeRow {
    /// 目录行。
    Dir {
        /// 目录完整路径（`/` 分隔）。
        path: String,
        /// 目录名（最后一段）。
        name: String,
        /// 缩进层级（0 开始）。
        depth: usize,
    },
    /// 文件行。
    File {
        /// 文件完整路径（`/` 分隔）。
        path: String,
        /// 文件名（最后一段）。
        name: String,
        /// 缩进层级（0 开始）。
        depth: usize,
    },
}

#[derive(Default)]
struct ChangeDirAcc {
    dirs: std::collections::BTreeMap<String, ChangeDirAcc>,
    files: Vec<(String, String)>,
}

/// 把一组文件路径构造成展开的树形行列表（同级目录在前、文件在后，按名称排序）。
pub(crate) fn build_change_tree_rows(paths: &[String]) -> Vec<ChangeTreeRow> {
    let mut root = ChangeDirAcc::default();
    for path in paths {
        let trimmed = path.trim_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let mut parts: Vec<&str> = trimmed.split('/').collect();
        let Some(name) = parts.pop() else {
            continue;
        };
        if name.is_empty() || parts.iter().any(|part| part.is_empty()) {
            continue;
        }
        let mut cursor = &mut root;
        for part in parts {
            cursor = cursor.dirs.entry(part.to_string()).or_default();
        }
        cursor.files.push((trimmed.to_string(), name.to_string()));
    }
    let mut rows = Vec::new();
    push_change_tree_rows(&root, "", 0, &mut rows);
    rows
}

fn push_change_tree_rows(
    acc: &ChangeDirAcc,
    prefix: &str,
    depth: usize,
    rows: &mut Vec<ChangeTreeRow>,
) {
    let mut dirs: Vec<(&String, &ChangeDirAcc)> = acc.dirs.iter().collect();
    dirs.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then_with(|| a.0.cmp(b.0))
    });
    for (name, child) in dirs {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        rows.push(ChangeTreeRow::Dir {
            path: path.clone(),
            name: name.clone(),
            depth,
        });
        push_change_tree_rows(child, &path, depth + 1, rows);
    }
    let mut files = acc.files.clone();
    files.sort_by(|a, b| {
        a.1.to_lowercase()
            .cmp(&b.1.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    for (path, name) in files {
        rows.push(ChangeTreeRow::File { path, name, depth });
    }
}

/// 路径的所有祖先目录（不含文件名自身），按从外层到内层顺序。
pub(crate) fn ancestor_dirs(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let mut dirs = Vec::new();
    let mut prefix = String::new();
    for part in &parts[..parts.len().saturating_sub(1)] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        dirs.push(prefix.clone());
    }
    dirs
}

/// 收集所有包含有变更徽标文件的目录路径（用于开启「仅改动」时自动展开）。
pub(crate) fn changed_dir_paths(entries: &[RepoFileEntry]) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for entry in entries {
        if entry.badge.is_none() {
            continue;
        }
        for dir in ancestor_dirs(&entry.path) {
            dirs.insert(dir);
        }
    }
    dirs.into_iter().collect()
}

/// 文件树节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileTreeNode {
    /// 目录节点（子节点目录在前、文件在后）。
    Dir {
        /// 目录路径（`/` 分隔）。
        path: String,
        /// 目录名。
        name: String,
        /// 子节点。
        children: Vec<FileTreeNode>,
        /// 子树中有变更时的聚合徽标。
        badge: Option<&'static str>,
    },
    /// 文件节点。
    File {
        /// 仓库相对路径。
        path: String,
        /// 文件名。
        name: String,
        /// 变更徽标（`None` 表示未变更）。
        badge: Option<&'static str>,
    },
}

/// 构建目录树时使用的中间累加结构。
#[derive(Default)]
struct DirAcc {
    dirs: std::collections::BTreeMap<String, DirAcc>,
    files: Vec<RepoFileEntry>,
}

/// 把文件条目构建为目录树（同级目录在前、文件在后，按名称不区分大小写排序）。
pub(crate) fn build_file_tree(entries: &[RepoFileEntry]) -> Vec<FileTreeNode> {
    let mut root = DirAcc::default();
    for entry in entries {
        let mut parts: Vec<&str> = entry.path.split('/').collect();
        if parts.is_empty() || parts.iter().any(|part| part.is_empty()) {
            continue;
        }
        let name = parts.pop().unwrap_or("");
        let mut cursor = &mut root;
        for part in parts {
            cursor = cursor.dirs.entry(part.to_string()).or_default();
        }
        cursor.files.push(RepoFileEntry {
            path: entry.path.clone(),
            badge: entry.badge,
        });
        let _ = name;
    }
    build_nodes(&root, "")
}

fn build_nodes(acc: &DirAcc, prefix: &str) -> Vec<FileTreeNode> {
    let mut dirs: Vec<(&String, &DirAcc)> = acc.dirs.iter().collect();
    dirs.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then(a.0.cmp(b.0))
    });
    let mut files: Vec<&RepoFileEntry> = acc.files.iter().collect();
    files.sort_by(|a, b| {
        file_name(&a.path)
            .to_lowercase()
            .cmp(&file_name(&b.path).to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut nodes = Vec::with_capacity(dirs.len() + files.len());
    for (name, child) in dirs {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let children = build_nodes(child, &path);
        let badge = children
            .iter()
            .fold(None, |acc, node| merge_tree_badge(acc, node_badge(node)));
        nodes.push(FileTreeNode::Dir {
            path,
            name: name.clone(),
            children,
            badge,
        });
    }
    for file in files {
        nodes.push(FileTreeNode::File {
            path: file.path.clone(),
            name: file_name(&file.path).to_string(),
            badge: file.badge,
        });
    }
    nodes
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn node_badge(node: &FileTreeNode) -> Option<&'static str> {
    match node {
        FileTreeNode::Dir { badge, .. } | FileTreeNode::File { badge, .. } => *badge,
    }
}

/// 文件树展平后的渲染行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileTreeRow {
    /// 目录行（可折叠）。
    Dir {
        /// 目录路径。
        path: String,
        /// 目录名。
        name: String,
        /// 缩进层级（0 开始）。
        depth: usize,
        /// 是否已折叠。
        collapsed: bool,
        /// 聚合徽标。
        badge: Option<&'static str>,
    },
    /// 文件行。
    File {
        /// 仓库相对路径。
        path: String,
        /// 文件名。
        name: String,
        /// 缩进层级（0 开始）。
        depth: usize,
        /// 变更徽标。
        badge: Option<&'static str>,
    },
    /// 筛选 / 快速打开时的扁平结果行（按匹配度排序，附带所在目录提示）。
    SearchFile {
        /// 仓库相对路径。
        path: String,
        /// 文件名。
        name: String,
        /// 所在目录（根目录文件为空）。
        parent: String,
        /// 变更徽标。
        badge: Option<&'static str>,
    },
}

/// 判断 `needle` 是否为 `haystack` 的子序列，并要求相邻命中字符之间最多跳过
/// [`MAX_FUZZY_GAP`] 个字符；命中时返回总共跳过的字符数（越小越紧凑）。
///
/// 第一个命中字符之前的前缀不计入间隔（例如 `srcmain` 可以跳过 `crates/app/`）；
/// 会尝试首字符的每个出现位置，避免贪心选中更早但走不通的位置
/// （如 `crates` 里的 `s` 会挡住 `src/main.rs` 的匹配）。
fn subsequence_gap(needle: &str, haystack: &str) -> Option<usize> {
    const MAX_FUZZY_GAP: usize = 4;
    let needle_chars: Vec<char> = needle.chars().collect();
    let hay: Vec<char> = haystack.chars().collect();
    let (&first, rest) = needle_chars.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let mut best: Option<usize> = None;
    for start in 0..hay.len() {
        if hay[start] != first {
            continue;
        }
        let mut pos = start + 1;
        let mut total_gap = 0usize;
        let mut matched = true;
        for &want in rest {
            let mut skipped = 0usize;
            loop {
                if pos >= hay.len() {
                    matched = false;
                    break;
                }
                if hay[pos] == want {
                    pos += 1;
                    break;
                }
                skipped += 1;
                if skipped > MAX_FUZZY_GAP {
                    matched = false;
                    break;
                }
                pos += 1;
            }
            if !matched {
                break;
            }
            total_gap += skipped;
        }
        if matched && best.is_none_or(|current| total_gap < current) {
            best = Some(total_gap);
        }
    }
    best
}

/// 筛选 / 快速打开：在全部文件条目中按匹配度排序返回扁平结果行。
///
/// 排序优先级：文件名完全匹配 > 文件名前缀 > 文件名包含 > 路径包含 > 路径子序列模糊匹配；
/// 模糊匹配按跳过的字符总数从少到多排序，其余同级按路径长度、再按字典序（忽略大小写）。
/// `changed_only` 为真时只保留有变更徽标的文件。
pub(crate) fn search_file_rows(
    entries: &[RepoFileEntry],
    filter: &str,
    changed_only: bool,
) -> Vec<FileTreeRow> {
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let fuzzy = needle.chars().count() >= 2;
    let mut ranked: Vec<(u8, usize, usize, String, &RepoFileEntry)> = entries
        .iter()
        .filter(|entry| !changed_only || entry.badge.is_some())
        .filter_map(|entry| {
            let lower_path = entry.path.to_lowercase();
            let name_lower = lower_path.rsplit('/').next().unwrap_or(&lower_path);
            let name_chars = entry.path.chars().count();
            let (rank, gap) = if name_lower == needle {
                (0, 0)
            } else if name_lower.starts_with(&needle) {
                (1, 0)
            } else if name_lower.contains(&needle) {
                (2, 0)
            } else if lower_path.contains(&needle) {
                (3, 0)
            } else if fuzzy {
                (4, subsequence_gap(&needle, &lower_path)?)
            } else {
                return None;
            };
            Some((rank, gap, name_chars, lower_path, entry))
        })
        .collect();
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    ranked
        .into_iter()
        .map(|(_, _, _, _, entry)| {
            let (parent, name) = match entry.path.rsplit_once('/') {
                Some((parent, name)) => (parent.to_string(), name.to_string()),
                None => (String::new(), entry.path.clone()),
            };
            FileTreeRow::SearchFile {
                path: entry.path.clone(),
                name,
                parent,
                badge: entry.badge,
            }
        })
        .collect()
}

/// 把目录树展平为可见行。
///
/// - 目录默认折叠；只有 `expanded` 中显式展开的目录才显示其子项（大仓库默认只显示顶层）；
/// - `filter` 非空时只保留路径（不区分大小写）包含筛选文本的文件，并强制展开相关目录；
/// - 筛选没有命中时返回空列表。
pub(crate) fn flatten_file_tree(
    nodes: &[FileTreeNode],
    expanded: &BTreeSet<String>,
    filter: &str,
    changed_only: bool,
) -> Vec<FileTreeRow> {
    let needle = filter.trim().to_lowercase();
    let filtering = !needle.is_empty();
    let mut rows = Vec::new();
    collect_tree_rows(
        nodes,
        0,
        expanded,
        &needle,
        filtering,
        changed_only,
        &mut rows,
    );
    rows
}

#[allow(clippy::too_many_arguments)]
fn collect_tree_rows(
    nodes: &[FileTreeNode],
    depth: usize,
    expanded: &BTreeSet<String>,
    needle: &str,
    filtering: bool,
    changed_only: bool,
    out: &mut Vec<FileTreeRow>,
) -> bool {
    // 文本筛选时强制展开包含匹配项的目录；「仅改动」只过滤文件，目录折叠状态照常生效。
    let forcing = filtering;
    let restrict = filtering || changed_only;
    let mut matched_any = false;
    for node in nodes {
        match node {
            FileTreeNode::File { path, name, badge } => {
                if filtering && !path.to_lowercase().contains(needle) {
                    continue;
                }
                if changed_only && badge.is_none() {
                    continue;
                }
                out.push(FileTreeRow::File {
                    path: path.clone(),
                    name: name.clone(),
                    depth,
                    badge: *badge,
                });
                matched_any = true;
            }
            FileTreeNode::Dir {
                path,
                name,
                children,
                badge,
            } => {
                if restrict {
                    let mut child_rows = Vec::new();
                    if collect_tree_rows(
                        children,
                        depth + 1,
                        expanded,
                        needle,
                        filtering,
                        changed_only,
                        &mut child_rows,
                    ) {
                        let is_expanded = forcing || expanded.contains(path);
                        out.push(FileTreeRow::Dir {
                            path: path.clone(),
                            name: name.clone(),
                            depth,
                            collapsed: !is_expanded,
                            badge: *badge,
                        });
                        if is_expanded {
                            out.extend(child_rows);
                        }
                        matched_any = true;
                    }
                } else {
                    let is_expanded = expanded.contains(path);
                    out.push(FileTreeRow::Dir {
                        path: path.clone(),
                        name: name.clone(),
                        depth,
                        collapsed: !is_expanded,
                        badge: *badge,
                    });
                    if is_expanded {
                        collect_tree_rows(children, depth + 1, expanded, needle, false, false, out);
                    }
                    matched_any = true;
                }
            }
        }
    }
    matched_any
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, staged: Option<ChangeKind>, unstaged: Option<ChangeKind>) -> StatusEntry {
        StatusEntry {
            path: path.to_string(),
            staged,
            unstaged,
            untracked: false,
            conflicted: false,
            renamed_from: None,
        }
    }

    fn untracked(path: &str) -> StatusEntry {
        StatusEntry {
            path: path.to_string(),
            staged: None,
            unstaged: None,
            untracked: true,
            conflicted: false,
            renamed_from: None,
        }
    }

    fn conflicted(path: &str) -> StatusEntry {
        StatusEntry {
            path: path.to_string(),
            staged: None,
            unstaged: None,
            untracked: false,
            conflicted: true,
            renamed_from: None,
        }
    }

    fn commit(id: &str, summary: &str) -> CommitInfo {
        CommitInfo {
            id: id.to_string(),
            short_id: id.chars().take(7).collect(),
            summary: summary.to_string(),
            author_name: "Tester".to_string(),
            author_email: "t@example.com".to_string(),
            time: 0,
            parent_ids: vec!["p1".to_string()],
        }
    }

    fn change(path: &str, kind: ChangeKind) -> TreeChange {
        TreeChange {
            path: path.to_string(),
            old_path: None,
            kind,
            old_blob: None,
            new_blob: None,
        }
    }

    #[test]
    fn group_status_splits_buckets_and_badges() {
        let mut renamed = entry("new.rs", Some(ChangeKind::Renamed), None);
        renamed.renamed_from = Some("old.rs".to_string());
        let entries = vec![
            entry(
                "both.rs",
                Some(ChangeKind::Modified),
                Some(ChangeKind::Added),
            ),
            entry("deleted.rs", Some(ChangeKind::Deleted), None),
            untracked("notes.txt"),
            conflicted("conflict.rs"),
            renamed,
        ];
        let groups = group_status(&entries);
        let labels: Vec<_> = groups.iter().map(|g| g.label).collect();
        assert_eq!(labels, vec!["已暂存", "未暂存", "未跟踪", "冲突"]);

        let staged = &groups[0];
        assert_eq!(staged.group, ChangeGroup::Staged);
        let staged_paths: Vec<_> = staged.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(staged_paths, vec!["both.rs", "deleted.rs", "new.rs"]);
        assert_eq!(staged.files[0].badge, "M");
        assert_eq!(staged.files[1].badge, "D");
        assert_eq!(staged.files[2].badge, "R");
        assert_eq!(staged.files[2].renamed_from.as_deref(), Some("old.rs"));

        let unstaged = &groups[1];
        assert_eq!(unstaged.group, ChangeGroup::Unstaged);
        assert_eq!(unstaged.files.len(), 1);
        assert_eq!(unstaged.files[0].path, "both.rs");
        assert_eq!(unstaged.files[0].badge, "A");
        assert_eq!(unstaged.files[0].group, ChangeGroup::Unstaged);

        let untracked_group = &groups[2];
        assert_eq!(untracked_group.files[0].badge, "U");
        assert!(untracked_group.files[0].untracked);

        let conflict_group = &groups[3];
        assert_eq!(conflict_group.files[0].badge, "U");
        assert!(conflict_group.files[0].conflicted);
    }

    #[test]
    fn group_status_omits_empty_groups_and_handles_no_entries() {
        assert!(group_status(&[]).is_empty());
        let groups = group_status(&[untracked("a.txt")]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].label, "未跟踪");
    }

    #[test]
    fn badge_mapping_covers_all_kinds() {
        assert_eq!(badge_for_kind(ChangeKind::Added), "A");
        assert_eq!(badge_for_kind(ChangeKind::Modified), "M");
        assert_eq!(badge_for_kind(ChangeKind::Deleted), "D");
        assert_eq!(badge_for_kind(ChangeKind::Renamed), "R");
        assert_eq!(badge_for_kind(ChangeKind::TypeChange), "M");
    }

    #[test]
    fn badge_for_status_prefers_staged_semantics_but_keeps_worktree_delete() {
        let added_then_modified = entry(
            "new.rs",
            Some(ChangeKind::Added),
            Some(ChangeKind::Modified),
        );
        assert_eq!(badge_for_status(&added_then_modified), "A");
        let renamed_then_modified = entry(
            "b.rs",
            Some(ChangeKind::Renamed),
            Some(ChangeKind::Modified),
        );
        assert_eq!(badge_for_status(&renamed_then_modified), "R");
        let modified_then_deleted = entry(
            "old.rs",
            Some(ChangeKind::Modified),
            Some(ChangeKind::Deleted),
        );
        assert_eq!(badge_for_status(&modified_then_deleted), "D");
        let unstaged_only = entry("x.rs", None, Some(ChangeKind::Modified));
        assert_eq!(badge_for_status(&unstaged_only), "M");
    }

    #[test]
    fn target_for_status_file_follows_scope_and_group() {
        let staged = StatusFile {
            path: "src/lib.rs".into(),
            group: ChangeGroup::Staged,
            badge: "M",
            kind: Some(ChangeKind::Modified),
            renamed_from: None,
            untracked: false,
            conflicted: false,
        };
        assert_eq!(
            target_for_status_file(&staged, CompareScope::HeadIndex),
            DiffTarget::HeadIndex {
                path: "src/lib.rs".into(),
                old_path: None,
                status: FileStatus::Modified
            }
        );
        assert_eq!(
            target_for_status_file(&staged, CompareScope::IndexWorktree),
            DiffTarget::IndexWorktree {
                path: "src/lib.rs".into(),
                status: FileStatus::Modified
            }
        );
        let renamed = StatusFile {
            path: "b.rs".into(),
            group: ChangeGroup::Staged,
            badge: "R",
            kind: Some(ChangeKind::Renamed),
            renamed_from: Some("a.rs".into()),
            untracked: false,
            conflicted: false,
        };
        assert_eq!(
            target_for_status_file(&renamed, CompareScope::HeadWorktree),
            DiffTarget::HeadWorktree {
                path: "b.rs".into(),
                old_path: Some("a.rs".into()),
                status: FileStatus::Renamed
            }
        );
        let untracked_file = StatusFile {
            path: "new.txt".into(),
            group: ChangeGroup::Untracked,
            badge: "U",
            kind: None,
            renamed_from: None,
            untracked: true,
            conflicted: false,
        };
        assert_eq!(
            target_for_status_file(&untracked_file, CompareScope::HeadIndex),
            DiffTarget::Untracked {
                path: "new.txt".into()
            }
        );
        let conflict_file = StatusFile {
            path: "c.rs".into(),
            group: ChangeGroup::Conflicted,
            badge: "U",
            kind: None,
            renamed_from: None,
            untracked: false,
            conflicted: true,
        };
        assert_eq!(
            target_for_status_file(&conflict_file, CompareScope::HeadWorktree),
            DiffTarget::Conflict {
                path: "c.rs".into()
            }
        );
    }

    #[test]
    fn comparison_model_selects_head_worktree_for_all_groups() {
        let mut model = ComparisonModel::new();
        assert_eq!(model.scope(), CompareScope::HeadWorktree);
        assert_eq!(model.available_scopes().len(), 3);
        let staged = StatusFile {
            path: "x.rs".into(),
            group: ChangeGroup::Staged,
            badge: "M",
            kind: Some(ChangeKind::Modified),
            renamed_from: None,
            untracked: false,
            conflicted: false,
        };
        assert_eq!(model.select_change(&staged), CompareScope::HeadWorktree);
        assert_eq!(model.scope(), CompareScope::HeadWorktree);
        let unstaged = StatusFile {
            path: "x.rs".into(),
            group: ChangeGroup::Unstaged,
            badge: "M",
            kind: Some(ChangeKind::Modified),
            renamed_from: None,
            untracked: false,
            conflicted: false,
        };
        assert_eq!(model.select_change(&unstaged), CompareScope::HeadWorktree);
        // 手动切换比较范围仍然可用。
        assert!(model.set_scope(CompareScope::HeadIndex));
        assert!(model.set_scope(CompareScope::IndexWorktree));
        assert!(!model.set_scope(CompareScope::IndexWorktree));
        assert!(!model.set_scope(CompareScope::CommitPair));
        assert_eq!(model.scope_label(), "暂存区 ↔ 工作区");
    }

    #[test]
    fn comparison_model_commit_picks() {
        let mut model = ComparisonModel::new();
        let c1 = commit("aaaaaaa1111", "first");
        let c2 = commit("bbbbbbb2222", "second");
        model.pick_a(&c1);
        assert!(model.picked_a().is_some());
        assert!(!model.commit_pair_ready());
        model.pick_b(&c2);
        assert!(model.commit_pair_ready());
        assert_eq!(model.available_scopes().len(), 4);
        assert!(model.set_scope(CompareScope::CommitPair));
        assert_eq!(model.scope_label(), "提交 aaaaaaa ↔ 提交 bbbbbbb");

        // 同一提交放入 B 槽会清空 A 槽。
        model.pick_b(&c1);
        assert!(model.picked_a().is_none());
        assert_eq!(model.scope(), CompareScope::HeadWorktree);
        assert!(!model.commit_pair_ready());

        // 再次点击同一槽取消。
        model.pick_b(&c1);
        assert!(model.picked_b().is_none());
        model.pick_a(&c1);
        model.pick_b(&c2);
        model.clear_picks();
        assert!(!model.commit_pair_ready());
        assert_eq!(model.scope(), CompareScope::HeadWorktree);
    }

    #[test]
    fn commit_and_compare_targets() {
        let mut c = commit("deadbeef1234", "change");
        c.parent_ids = vec!["parent000000".to_string()];
        let mut renamed = change("b.rs", ChangeKind::Renamed);
        renamed.old_path = Some("a.rs".to_string());
        assert_eq!(
            target_for_commit_change(&c, &renamed),
            DiffTarget::CommitFile {
                parent: Some("parent000000".into()),
                commit: "deadbeef1234".into(),
                commit_short: "deadbee".into(),
                path: "b.rs".into(),
                old_path: Some("a.rs".into()),
                status: FileStatus::Renamed
            }
        );
        let root = CommitInfo {
            parent_ids: Vec::new(),
            ..c.clone()
        };
        assert!(matches!(
            target_for_commit_change(&root, &change("x", ChangeKind::Added)),
            DiffTarget::CommitFile { parent: None, .. }
        ));
        let a = CommitRef::from_commit(&commit("1111111aaaa", "a"));
        let b = CommitRef::from_commit(&commit("2222222bbbb", "b"));
        let target =
            target_for_compare_change(&a, &b, &change("src/main.rs", ChangeKind::Modified));
        assert_eq!(target.left_title(), "1111111");
        assert_eq!(target.right_title(), "2222222");
        assert_eq!(
            target,
            DiffTarget::CompareFile {
                a: "1111111aaaa".into(),
                b: "2222222bbbb".into(),
                a_short: "1111111".into(),
                b_short: "2222222".into(),
                path: "src/main.rs".into(),
                old_path: None,
                status: FileStatus::Modified
            }
        );
    }

    #[test]
    fn target_titles_are_stable() {
        let head_worktree = DiffTarget::HeadWorktree {
            path: "a.rs".into(),
            old_path: None,
            status: FileStatus::Modified,
        };
        assert_eq!(head_worktree.left_title(), "HEAD");
        assert_eq!(head_worktree.right_title(), "工作区");
        let commit_target = DiffTarget::CommitFile {
            parent: Some("1234567890".into()),
            commit: "abcdef1234".into(),
            commit_short: "abcdef1".into(),
            path: "a.rs".into(),
            old_path: None,
            status: FileStatus::Modified,
        };
        assert_eq!(commit_target.left_title(), "1234567");
        assert_eq!(commit_target.right_title(), "abcdef1");
        assert_eq!(commit_target.path(), "a.rs");
        assert!(commit_target.log_label().contains("commit-file"));
    }

    fn status_entry(
        path: &str,
        staged: Option<ChangeKind>,
        unstaged: Option<ChangeKind>,
        untracked: bool,
        renamed_from: Option<&str>,
    ) -> StatusEntry {
        StatusEntry {
            path: path.to_string(),
            staged,
            unstaged,
            untracked,
            conflicted: false,
            renamed_from: renamed_from.map(str::to_string),
        }
    }

    #[test]
    fn repo_file_entries_merge_head_tree_and_status_badges() {
        let head_paths = vec![
            "README.md".to_string(),
            "src/lib.rs".to_string(),
            "src/old.rs".to_string(),
            "gone.txt".to_string(),
        ];
        let status = vec![
            status_entry("src/lib.rs", None, Some(ChangeKind::Modified), false, None),
            status_entry("src/new.rs", Some(ChangeKind::Added), None, false, None),
            status_entry("untracked.txt", None, None, true, None),
            status_entry(
                "src/renamed.rs",
                Some(ChangeKind::Renamed),
                None,
                false,
                Some("src/old.rs"),
            ),
            status_entry("gone.txt", None, Some(ChangeKind::Deleted), false, None),
        ];
        let entries = build_repo_file_entries(&head_paths, &status);
        let find = |path: &str| {
            entries
                .iter()
                .find(|entry| entry.path == path)
                .unwrap_or_else(|| panic!("missing entry {path}"))
                .badge
        };
        assert_eq!(find("README.md"), None);
        assert_eq!(find("src/lib.rs"), Some("M"));
        assert_eq!(find("src/new.rs"), Some("A"));
        assert_eq!(find("untracked.txt"), Some("?"));
        assert_eq!(find("src/renamed.rs"), Some("R"));
        // 重命名的旧路径在工作区已不存在：标记为 D。
        assert_eq!(find("src/old.rs"), Some("D"));
        assert_eq!(find("gone.txt"), Some("D"));
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "README.md",
                "gone.txt",
                "src/lib.rs",
                "src/new.rs",
                "src/old.rs",
                "src/renamed.rs",
                "untracked.txt"
            ]
        );
    }

    #[test]
    fn file_tree_aggregates_badges_and_flattens_collapsed_by_default() {
        let entries = vec![
            RepoFileEntry {
                path: "README.md".into(),
                badge: None,
            },
            RepoFileEntry {
                path: "src/lib.rs".into(),
                badge: Some("M"),
            },
            RepoFileEntry {
                path: "src/deep/new.rs".into(),
                badge: Some("A"),
            },
            RepoFileEntry {
                path: "docs/note.md".into(),
                badge: Some("?"),
            },
            RepoFileEntry {
                path: "alpha.txt".into(),
                badge: None,
            },
        ];
        let tree = build_file_tree(&entries);
        // 目录在前（忽略大小写排序），文件在后。
        let names: Vec<&str> = tree
            .iter()
            .map(|node| match node {
                FileTreeNode::Dir { name, .. } | FileTreeNode::File { name, .. } => name.as_str(),
            })
            .collect();
        assert_eq!(names, vec!["docs", "src", "alpha.txt", "README.md"]);

        // 默认全部折叠：只有顶层目录与顶层文件。
        let expanded = BTreeSet::new();
        let rows = flatten_file_tree(&tree, &expanded, "", false);
        let labels: Vec<(String, bool, Option<&'static str>)> = rows
            .iter()
            .map(|row| match row {
                FileTreeRow::Dir {
                    path,
                    collapsed,
                    badge,
                    ..
                } => (path.clone(), *collapsed, *badge),
                FileTreeRow::File { path, badge, .. }
                | FileTreeRow::SearchFile { path, badge, .. } => (path.clone(), false, *badge),
            })
            .collect();
        assert_eq!(
            labels,
            vec![
                ("docs".to_string(), true, Some("?")),
                ("src".to_string(), true, Some("A")),
                ("alpha.txt".to_string(), false, None),
                ("README.md".to_string(), false, None),
            ]
        );

        // 展开 src：只显示 src 的直接子项（deep 仍折叠）。
        let mut expanded = BTreeSet::new();
        expanded.insert("src".to_string());
        let rows = flatten_file_tree(&tree, &expanded, "", false);
        let paths: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                FileTreeRow::Dir { path, .. }
                | FileTreeRow::File { path, .. }
                | FileTreeRow::SearchFile { path, .. } => path.as_str(),
            })
            .collect();
        assert_eq!(
            paths,
            vec![
                "docs",
                "src",
                "src/deep",
                "src/lib.rs",
                "alpha.txt",
                "README.md"
            ]
        );

        // 筛选：强制展开相关目录，只保留匹配路径；不区分大小写。
        let rows = flatten_file_tree(&tree, &BTreeSet::new(), "NEW.RS", false);
        let paths: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                FileTreeRow::Dir { path, .. }
                | FileTreeRow::File { path, .. }
                | FileTreeRow::SearchFile { path, .. } => path.as_str(),
            })
            .collect();
        assert_eq!(paths, vec!["src", "src/deep", "src/deep/new.rs"]);
        assert!(flatten_file_tree(&tree, &BTreeSet::new(), "no-such-file", false).is_empty());
    }

    #[test]
    fn flatten_changed_only_shows_only_changed_files_and_their_dirs() {
        let entries = vec![
            RepoFileEntry {
                path: "README.md".into(),
                badge: None,
            },
            RepoFileEntry {
                path: "src/lib.rs".into(),
                badge: Some("M"),
            },
            RepoFileEntry {
                path: "src/deep/new.rs".into(),
                badge: Some("A"),
            },
            RepoFileEntry {
                path: "docs/note.md".into(),
                badge: Some("?"),
            },
        ];
        let tree = build_file_tree(&entries);
        let changed_dirs: BTreeSet<String> = changed_dir_paths(&entries).into_iter().collect();
        assert_eq!(
            changed_dirs.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["docs", "src", "src/deep"]
        );
        let rows = flatten_file_tree(&tree, &changed_dirs, "", true);
        let paths: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                FileTreeRow::Dir { path, .. }
                | FileTreeRow::File { path, .. }
                | FileTreeRow::SearchFile { path, .. } => path.as_str(),
            })
            .collect();
        assert_eq!(
            paths,
            vec![
                "docs",
                "docs/note.md",
                "src",
                "src/deep",
                "src/deep/new.rs",
                "src/lib.rs"
            ]
        );
        // 「仅改动」下目录仍可手动折叠：折叠 src/deep 后保留目录行（带聚合徽标），隐藏子项。
        let mut collapsed = changed_dirs.clone();
        collapsed.remove("src/deep");
        let rows = flatten_file_tree(&tree, &collapsed, "", true);
        let paths: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                FileTreeRow::Dir { path, .. }
                | FileTreeRow::File { path, .. }
                | FileTreeRow::SearchFile { path, .. } => path.as_str(),
            })
            .collect();
        assert_eq!(
            paths,
            vec!["docs", "docs/note.md", "src", "src/deep", "src/lib.rs"]
        );
    }

    #[test]
    fn ancestor_dirs_returns_outer_to_inner_and_handles_root_files() {
        assert_eq!(
            ancestor_dirs("crates/app/src/main.rs"),
            vec!["crates", "crates/app", "crates/app/src"]
        );
        assert!(ancestor_dirs("README.md").is_empty());
        assert!(ancestor_dirs("").is_empty());
    }

    #[test]
    fn tree_badge_merge_prefers_most_significant_change() {
        assert_eq!(merge_tree_badge(None, None), None);
        assert_eq!(merge_tree_badge(Some("M"), Some("A")), Some("A"));
        assert_eq!(merge_tree_badge(Some("A"), Some("D")), Some("D"));
        assert_eq!(merge_tree_badge(Some("D"), Some("?")), Some("?"));
        assert_eq!(merge_tree_badge(Some("?"), Some("U")), Some("U"));
        assert_eq!(merge_tree_badge(Some("M"), Some("M")), Some("M"));
    }

    #[test]
    fn search_file_rows_ranks_filename_matches_before_path_matches() {
        let entries = vec![
            RepoFileEntry {
                path: "README.md".into(),
                badge: None,
            },
            RepoFileEntry {
                path: "docs/README.md".into(),
                badge: None,
            },
            RepoFileEntry {
                path: "spikes/x/README.md".into(),
                badge: Some("M"),
            },
            RepoFileEntry {
                path: "crates/app/src/main.rs".into(),
                badge: None,
            },
            RepoFileEntry {
                path: "crates/app/src/reader.rs".into(),
                badge: Some("A"),
            },
            RepoFileEntry {
                path: "docs/screenshots/acceptance/phase9/04-main-diff.png".into(),
                badge: None,
            },
        ];
        let search = |query: &str, changed_only: bool| -> Vec<(String, String, String)> {
            search_file_rows(&entries, query, changed_only)
                .into_iter()
                .map(|row| match row {
                    FileTreeRow::SearchFile {
                        path, name, parent, ..
                    } => (path, name, parent),
                    other => panic!("expected SearchFile, got {other:?}"),
                })
                .collect()
        };

        // 文件名完全匹配优先，同级按路径长度排序。
        let readme = search("readme", false);
        assert_eq!(
            readme.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
            vec!["README.md", "docs/README.md", "spikes/x/README.md"]
        );
        assert_eq!(
            readme[0],
            ("README.md".into(), "README.md".into(), String::new())
        );
        assert_eq!(
            readme[1],
            ("docs/README.md".into(), "README.md".into(), "docs".into())
        );

        // 文件名前缀匹配优先于路径包含匹配。
        let main = search("main", false);
        assert_eq!(main[0].0, "crates/app/src/main.rs");

        // 路径子序列模糊匹配（srcmain -> crates/app/src/main.rs），间隔过大的长路径不算命中。
        let fuzzy = search("srcmain", false);
        assert_eq!(fuzzy.len(), 1);
        assert_eq!(fuzzy[0].0, "crates/app/src/main.rs");

        // 仅改动时过滤掉无徽标文件。
        let changed = search("readme", true);
        assert_eq!(
            changed.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
            vec!["spikes/x/README.md"]
        );
        let changed_rs = search("src", true);
        assert_eq!(
            changed_rs
                .iter()
                .map(|row| row.0.as_str())
                .collect::<Vec<_>>(),
            vec!["crates/app/src/reader.rs"]
        );

        assert!(search("no-such-file", false).is_empty());
        assert!(search("   ", false).is_empty());
    }

    #[test]
    fn change_tree_rows_group_directories_before_files() {
        let paths: Vec<String> = vec![
            "crates/app/src/main.rs".to_string(),
            "crates/app/src/repo_model.rs".to_string(),
            "crates/app/Cargo.toml".to_string(),
            "README.md".to_string(),
        ];
        let rows = build_change_tree_rows(&paths);
        let labels: Vec<String> = rows
            .iter()
            .map(|row| match row {
                ChangeTreeRow::Dir { name, depth, .. } => format!("{}{name}/", "  ".repeat(*depth)),
                ChangeTreeRow::File { name, depth, .. } => format!("{}{name}", "  ".repeat(*depth)),
            })
            .collect();
        assert_eq!(
            labels,
            vec![
                "crates/",
                "  app/",
                "    src/",
                "      main.rs",
                "      repo_model.rs",
                "    Cargo.toml",
                "README.md"
            ]
        );
    }

    #[test]
    fn history_commits_filters_to_first_parent_chain() {
        let commit = |id: &str, parents: &[&str]| CommitInfo {
            id: id.to_string(),
            short_id: id.chars().take(7).collect(),
            summary: format!("commit {id}"),
            author_name: "alice".to_string(),
            author_email: "alice@example.com".to_string(),
            time: 0,
            parent_ids: parents.iter().map(|parent| (*parent).to_string()).collect(),
        };
        // merge -> branch(second parent) 上还有一个提交，仅「全部可达」能看到它。
        let log = vec![
            commit("merge001", &["main000", "side000"]),
            commit("side000", &["base000"]),
            commit("main000", &["base000"]),
            commit("base000", &[]),
        ];
        let branch = history_commits(&log, Some("merge001"), true);
        let ids: Vec<&str> = branch.iter().map(|commit| commit.id.as_str()).collect();
        assert_eq!(ids, vec!["merge001", "main000", "base000"]);

        let all = history_commits(&log, Some("merge001"), false);
        let all_ids: Vec<&str> = all.iter().map(|commit| commit.id.as_str()).collect();
        assert_eq!(all_ids, vec!["merge001", "side000", "main000", "base000"]);
        assert!(history_commits(&log, None, true).is_empty());
        // HEAD 不在已加载日志中时当前分支视图为空。
        assert!(history_commits(&log, Some("missing"), true).is_empty());
    }
}
