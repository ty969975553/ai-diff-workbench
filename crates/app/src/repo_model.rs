//! 仓库模式的 GPUI 无关选择模型：状态分组、比较选择（HEAD / 暂存区 / 工作区 / 提交对）、
//! 提交挑选项与 Diff 目标推导。
//!
//! 所有类型都可以在普通单元测试中验证；UI 层只负责把用户点击转发到这里，再根据
//! [`DiffTarget`] 在后台读取数据并计算 Diff。

use rw_diff_engine::FileStatus;
use rw_service::{CommitInfo, GitChangeKind as ChangeKind, StatusEntry, TreeChange};

/// 左侧面板的标签页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeftTab {
    /// 更改（按 已暂存 / 未暂存 / 未跟踪 / 冲突 分组）。
    Changes,
    /// 历史（提交日志、提交文件列表、文件历史）。
    History,
}

impl LeftTab {
    /// 标签显示文本。
    pub(crate) fn label(self) -> &'static str {
        match self {
            LeftTab::Changes => "更改",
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

    /// 该分组对应的默认比较范围。
    pub(crate) fn default_for_group(group: ChangeGroup) -> CompareScope {
        match group {
            ChangeGroup::Staged => CompareScope::HeadIndex,
            ChangeGroup::Unstaged => CompareScope::IndexWorktree,
            ChangeGroup::Untracked | ChangeGroup::Conflicted => CompareScope::HeadWorktree,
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

    /// 在更改标签页点击一个文件：记录选中项并按分组切换到对应的默认比较范围。
    ///
    /// 返回该文件实际应使用的比较范围（见 [`target_for_status_file`]）。
    pub(crate) fn select_change(&mut self, file: &StatusFile) -> CompareScope {
        self.selected_change = Some(file.clone());
        self.scope = CompareScope::default_for_group(file.group);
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
    fn comparison_model_selects_default_scope_per_group() {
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
        assert_eq!(model.select_change(&staged), CompareScope::HeadIndex);
        assert_eq!(model.scope(), CompareScope::HeadIndex);
        let unstaged = StatusFile {
            path: "x.rs".into(),
            group: ChangeGroup::Unstaged,
            badge: "M",
            kind: Some(ChangeKind::Modified),
            renamed_from: None,
            untracked: false,
            conflicted: false,
        };
        assert_eq!(model.select_change(&unstaged), CompareScope::IndexWorktree);
        assert!(model.set_scope(CompareScope::HeadWorktree));
        assert!(!model.set_scope(CompareScope::HeadWorktree));
        assert!(!model.set_scope(CompareScope::CommitPair));
        assert_eq!(model.scope_label(), "HEAD ↔ 工作区");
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
}
