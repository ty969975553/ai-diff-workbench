//! 工作区状态计算（只读遍历 gix status，不调用 `Outcome::write_changes`）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use gix::bstr::BString;
use gix::status::index_worktree::Item as WorktreeItem;
use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
use gix::status::{Item, UntrackedFiles};

use crate::error::GitError;
use crate::types::{ChangeKind, StatusEntry};
use crate::util::{index_mode_category, lossy, to_slashes};

/// 单个路径的暂存变更部分。
struct StagedPart {
    kind: ChangeKind,
    renamed_from: Option<String>,
}

/// 单个路径的未暂存变更部分。
struct UnstagedPart {
    kind: ChangeKind,
    renamed_from: Option<String>,
}

/// 状态累积器：收集四类原始信息后合并为按路径排序的 `StatusEntry` 列表。
#[derive(Default)]
struct Accumulator {
    staged: BTreeMap<String, StagedPart>,
    unstaged: BTreeMap<String, UnstagedPart>,
    untracked: BTreeSet<String>,
    conflicts: BTreeSet<String>,
}

/// 计算工作区状态；`cancel` 置位时返回 [`GitError::Cancelled`]。
pub(crate) fn collect_status(
    repo: &gix::Repository,
    cancel: &AtomicBool,
) -> Result<Vec<StatusEntry>, GitError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let platform = repo
        .status(gix::progress::Discard)
        .map_err(|e| GitError::git("初始化工作区状态扫描", e))?
        .untracked_files(UntrackedFiles::Files);
    let iter = platform
        .into_iter(Vec::<BString>::new())
        .map_err(|e| GitError::git("开始工作区状态扫描", e))?;
    // 默认未启用 gix `parallel` 特性时，`into_iter` 会先完成整轮扫描再逐项返回；
    // 扫描期间置位的取消标志在这里立即生效，不再逐项构建结果。
    if cancel.load(Ordering::Relaxed) {
        return Err(GitError::Cancelled);
    }
    let mut acc = Accumulator::default();
    for item in iter {
        if cancel.load(Ordering::Relaxed) {
            return Err(GitError::Cancelled);
        }
        match item.map_err(|e| GitError::git("遍历工作区状态", e))? {
            Item::TreeIndex(change) => acc.on_tree_index(change),
            Item::IndexWorktree(item) => acc.on_index_worktree(item),
        }
    }
    Ok(acc.finish())
}

impl Accumulator {
    /// 处理 HEAD ↔ Index 变更。
    fn on_tree_index(&mut self, change: gix::diff::index::ChangeRef<'_, '_>) {
        use gix::diff::index::ChangeRef as C;
        match change {
            C::Addition {
                location,
                entry_mode,
                ..
            } => {
                if index_mode_category(entry_mode) == 3 {
                    return;
                }
                self.staged.insert(
                    normalize_path(location.as_ref()),
                    StagedPart {
                        kind: ChangeKind::Added,
                        renamed_from: None,
                    },
                );
            }
            C::Deletion {
                location,
                entry_mode,
                ..
            } => {
                if index_mode_category(entry_mode) == 3 {
                    return;
                }
                self.staged.insert(
                    normalize_path(location.as_ref()),
                    StagedPart {
                        kind: ChangeKind::Deleted,
                        renamed_from: None,
                    },
                );
            }
            C::Modification {
                location,
                previous_entry_mode,
                entry_mode,
                ..
            } => {
                let kind = if index_mode_category(previous_entry_mode)
                    != index_mode_category(entry_mode)
                {
                    ChangeKind::TypeChange
                } else {
                    ChangeKind::Modified
                };
                self.staged.insert(
                    normalize_path(location.as_ref()),
                    StagedPart {
                        kind,
                        renamed_from: None,
                    },
                );
            }
            C::Rewrite {
                source_location,
                location,
                copy,
                ..
            } => {
                let path = normalize_path(location.as_ref());
                let (kind, renamed_from) = if copy {
                    (ChangeKind::Added, None)
                } else {
                    (
                        ChangeKind::Renamed,
                        Some(normalize_path(source_location.as_ref())),
                    )
                };
                self.staged.insert(path, StagedPart { kind, renamed_from });
            }
        }
    }

    /// 处理 Index ↔ Worktree 变更与未跟踪目录条目。
    fn on_index_worktree(&mut self, item: WorktreeItem) {
        match item {
            WorktreeItem::Modification {
                rela_path, status, ..
            } => {
                let path = normalize_path(&rela_path);
                match status {
                    EntryStatus::Change(Change::Removed) => {
                        self.unstaged.insert(
                            path,
                            UnstagedPart {
                                kind: ChangeKind::Deleted,
                                renamed_from: None,
                            },
                        );
                    }
                    EntryStatus::Change(Change::Type { .. }) => {
                        self.unstaged.insert(
                            path,
                            UnstagedPart {
                                kind: ChangeKind::TypeChange,
                                renamed_from: None,
                            },
                        );
                    }
                    EntryStatus::Change(Change::Modification { .. })
                    | EntryStatus::Change(Change::SubmoduleModification(_)) => {
                        self.unstaged.insert(
                            path,
                            UnstagedPart {
                                kind: ChangeKind::Modified,
                                renamed_from: None,
                            },
                        );
                    }
                    EntryStatus::Conflict { .. } => {
                        self.conflicts.insert(path);
                    }
                    EntryStatus::IntentToAdd => {
                        self.unstaged.insert(
                            path,
                            UnstagedPart {
                                kind: ChangeKind::Added,
                                renamed_from: None,
                            },
                        );
                    }
                    EntryStatus::NeedsUpdate(_) => {}
                }
            }
            WorktreeItem::DirectoryContents { entry, .. } => {
                if matches!(entry.status, gix::dir::entry::Status::Untracked) {
                    self.untracked.insert(normalize_path(&entry.rela_path));
                }
            }
            WorktreeItem::Rewrite {
                source,
                dirwalk_entry,
                copy,
                ..
            } => {
                let path = normalize_path(&dirwalk_entry.rela_path);
                let (kind, renamed_from) = if copy {
                    (ChangeKind::Added, None)
                } else {
                    (
                        ChangeKind::Renamed,
                        Some(normalize_path(source.rela_path())),
                    )
                };
                self.unstaged
                    .insert(path, UnstagedPart { kind, renamed_from });
            }
        }
    }

    /// 合并暂存 / 未暂存 / 未跟踪 / 冲突为最终条目列表。
    fn finish(self) -> Vec<StatusEntry> {
        let mut paths: BTreeSet<String> = BTreeSet::new();
        paths.extend(self.staged.keys().cloned());
        paths.extend(self.unstaged.keys().cloned());
        paths.extend(self.untracked.iter().cloned());
        paths.extend(self.conflicts.iter().cloned());
        let mut staged = self.staged;
        let mut unstaged = self.unstaged;
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let st = staged.remove(&path);
            let un = unstaged.remove(&path);
            let conflicted = self.conflicts.contains(&path);
            let renamed_from = if conflicted {
                None
            } else {
                st.as_ref()
                    .and_then(|s| s.renamed_from.clone())
                    .or_else(|| un.as_ref().and_then(|u| u.renamed_from.clone()))
            };
            let staged_kind = if conflicted { None } else { st.map(|s| s.kind) };
            let unstaged_kind = if conflicted { None } else { un.map(|u| u.kind) };
            let untracked = self.untracked.contains(&path);
            out.push(StatusEntry {
                path,
                staged: staged_kind,
                unstaged: unstaged_kind,
                untracked,
                conflicted,
                renamed_from,
            });
        }
        out
    }
}

/// 把 gix 路径（`BStr` / `BString`）规范化为 `/` 分隔的 UTF-8 字符串。
fn normalize_path(raw: &(impl AsRef<[u8]> + ?Sized)) -> String {
    to_slashes(&lossy(raw))
}
