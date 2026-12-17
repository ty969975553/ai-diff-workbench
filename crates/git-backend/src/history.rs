//! 提交历史、文件历史与提交间树差异。
//!
//! 重命名检测行为：树差异显式启用 gix 的 rewrite 跟踪，使用与 `git diff -M` 一致的默认参数
//! （相似度阈值 50%，仅检测重命名，不检测复制；超过 1000×1000 的模糊候选上限后跳过模糊匹配）。
//! 目录重命名会被推断为树条目（mode 为 tree）的 Rewrite，本模块将其过滤掉，只返回文件级变更。

use gix::revision::walk::{CommitTimeOrder, Sorting};

use crate::error::GitError;
use crate::repo::{GitRepo, resolve_commit};
use crate::types::{ChangeKind, CommitInfo, TreeChange};
use crate::util::{entry_mode_category, lossy, to_slashes};

impl GitRepo {
    /// 从 `start`（`None` 表示 HEAD）开始按提交时间从新到旧列出最多 `limit` 个提交。
    ///
    /// 遍历所有父分支（合并提交全部父提交都会可达）。`limit == 0` 返回空列表；
    /// HEAD 为 unborn（且未指定 `start`）时返回空列表。
    pub fn log(&self, start: Option<&str>, limit: usize) -> Result<Vec<CommitInfo>, GitError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let repo = self.local();
        let start_id = match start {
            Some(revision) => resolve_commit(&repo, revision)?.id().detach(),
            None => {
                let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
                if head.is_unborn() {
                    return Ok(Vec::new());
                }
                repo.head_commit()
                    .map_err(|e| GitError::git("读取 HEAD 提交", e))?
                    .id()
                    .detach()
            }
        };
        let walk = repo
            .rev_walk([start_id])
            .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
            .all()
            .map_err(|e| GitError::git("遍历提交历史", e))?;
        let mut out = Vec::new();
        for info in walk {
            if out.len() >= limit {
                break;
            }
            let info = info.map_err(|e| GitError::git("读取历史提交", e))?;
            let commit = info
                .object()
                .map_err(|e| GitError::git("加载历史提交对象", e))?;
            out.push(commit_info(&commit)?);
        }
        Ok(out)
    }

    /// 列出修改过 `path` 的提交（沿 HEAD 的第一父提交链，新到旧，最多 `limit` 条）。
    ///
    /// 新增、修改、删除，以及该路径作为重命名源/目标的提交都会命中。
    pub fn file_history(&self, path: &str, limit: usize) -> Result<Vec<CommitInfo>, GitError> {
        let target = crate::util::validate_rel_path(path)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let repo = self.local();
        let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
        if head.is_unborn() {
            return Ok(Vec::new());
        }
        let head_id = repo
            .head_commit()
            .map_err(|e| GitError::git("读取 HEAD 提交", e))?
            .id()
            .detach();
        let walk = repo
            .rev_walk([head_id])
            .first_parent_only()
            .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
            .all()
            .map_err(|e| GitError::git("遍历文件历史", e))?;
        let mut out = Vec::new();
        for info in walk {
            if out.len() >= limit {
                break;
            }
            let info = info.map_err(|e| GitError::git("读取文件历史提交", e))?;
            let commit = repo
                .find_commit(info.id)
                .map_err(|e| GitError::git("加载文件历史提交对象", e))?;
            let changes = changes_for_commit(&repo, &commit)?;
            let touches = changes
                .iter()
                .any(|change| change.path == target || change.old_path.as_deref() == Some(&target));
            if touches {
                out.push(commit_info(&commit)?);
            }
        }
        Ok(out)
    }

    /// 列出某个提交相对于其第一父提交的树变更；根提交相对空树比较。
    pub fn commit_changes(&self, commit: &str) -> Result<Vec<TreeChange>, GitError> {
        let repo = self.local();
        let commit = resolve_commit(&repo, commit)?;
        changes_for_commit(&repo, &commit)
    }

    /// 读取单个提交的元数据（完整 ID、缩写、作者、时间、父提交与摘要）。
    pub fn commit_info(&self, commit: &str) -> Result<CommitInfo, GitError> {
        let repo = self.local();
        let commit = resolve_commit(&repo, commit)?;
        commit_info(&commit)
    }

    /// 计算 `a` → `b` 两个提交之间的树变更（`a` 为旧，`b` 为新）。
    pub fn compare_commits(&self, a: &str, b: &str) -> Result<Vec<TreeChange>, GitError> {
        let repo = self.local();
        let old_commit = resolve_commit(&repo, a)?;
        let new_commit = resolve_commit(&repo, b)?;
        let old_tree = old_commit
            .tree()
            .map_err(|e| GitError::git(format!("读取提交 `{a}` 的树"), e))?;
        let new_tree = new_commit
            .tree()
            .map_err(|e| GitError::git(format!("读取提交 `{b}` 的树"), e))?;
        collect_tree_changes(&repo, Some(&old_tree), Some(&new_tree))
    }
}

/// 把一个提交的树与第一父提交的树（根提交与空树）进行比较。
fn changes_for_commit(
    repo: &gix::Repository,
    commit: &gix::Commit<'_>,
) -> Result<Vec<TreeChange>, GitError> {
    let commit_id = commit.id().detach();
    let new_tree = commit
        .tree()
        .map_err(|e| GitError::git(format!("读取提交 {commit_id} 的树"), e))?;
    let parent_id = commit.parent_ids().next().map(|id| id.detach());
    let old_tree = match parent_id {
        Some(parent_id) => {
            let parent = repo
                .find_commit(parent_id)
                .map_err(|e| GitError::git(format!("读取父提交 {parent_id}"), e))?;
            Some(
                parent
                    .tree()
                    .map_err(|e| GitError::git(format!("读取父提交 {parent_id} 的树"), e))?,
            )
        }
        None => None,
    };
    collect_tree_changes(repo, old_tree.as_ref(), Some(&new_tree))
}

/// 计算两个树之间的文件级变更（启用重命名检测，过滤目录条目并排序）。
fn collect_tree_changes(
    repo: &gix::Repository,
    old_tree: Option<&gix::Tree<'_>>,
    new_tree: Option<&gix::Tree<'_>>,
) -> Result<Vec<TreeChange>, GitError> {
    let mut options = gix::diff::Options::default();
    options.track_rewrites(Some(gix::diff::Rewrites::default()));
    let changes = repo
        .diff_tree_to_tree(old_tree, new_tree, options)
        .map_err(|e| GitError::git("计算树差异", e))?;
    let mut out: Vec<TreeChange> = changes.into_iter().filter_map(map_tree_change).collect();
    out.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.old_path.cmp(&b.old_path))
    });
    Ok(out)
}

/// 把 gix 的树变更转换为公共 [`TreeChange`]；目录条目返回 `None`。
fn map_tree_change(change: gix::object::tree::diff::ChangeDetached) -> Option<TreeChange> {
    use gix::object::tree::diff::ChangeDetached as C;
    match change {
        C::Addition {
            location,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                return None;
            }
            Some(TreeChange {
                path: normalize_path(&location),
                old_path: None,
                kind: ChangeKind::Added,
                old_blob: None,
                new_blob: Some(id.to_string()),
            })
        }
        C::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                return None;
            }
            Some(TreeChange {
                path: normalize_path(&location),
                old_path: None,
                kind: ChangeKind::Deleted,
                old_blob: Some(id.to_string()),
                new_blob: None,
            })
        }
        C::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() || previous_entry_mode.is_tree() {
                return None;
            }
            let kind =
                if entry_mode_category(previous_entry_mode) != entry_mode_category(entry_mode) {
                    ChangeKind::TypeChange
                } else {
                    ChangeKind::Modified
                };
            Some(TreeChange {
                path: normalize_path(&location),
                old_path: None,
                kind,
                old_blob: Some(previous_id.to_string()),
                new_blob: Some(id.to_string()),
            })
        }
        C::Rewrite {
            source_location,
            source_entry_mode,
            source_id,
            entry_mode,
            id,
            location,
            copy,
            ..
        } => {
            if entry_mode.is_tree() || source_entry_mode.is_tree() {
                return None;
            }
            if copy {
                return Some(TreeChange {
                    path: normalize_path(&location),
                    old_path: None,
                    kind: ChangeKind::Added,
                    old_blob: None,
                    new_blob: Some(id.to_string()),
                });
            }
            Some(TreeChange {
                path: normalize_path(&location),
                old_path: Some(normalize_path(&source_location)),
                kind: ChangeKind::Renamed,
                old_blob: Some(source_id.to_string()),
                new_blob: Some(id.to_string()),
            })
        }
    }
}

/// 把 gix 提交对象转换为 [`CommitInfo`]。
fn commit_info(commit: &gix::Commit<'_>) -> Result<CommitInfo, GitError> {
    let id = commit.id();
    let full_id = id.detach().to_string();
    let short_id = id.shorten_or_id().to_string();
    let message = commit
        .message()
        .map_err(|e| GitError::git(format!("解析提交 {full_id} 消息"), e))?;
    let summary_cow = message.summary();
    // 提交说明是文本而非路径，必须逐字保留（包括反斜杠）。
    let summary = lossy(summary_cow.as_ref());
    let author = commit
        .author()
        .map_err(|e| GitError::git(format!("解析提交 {full_id} 作者"), e))?;
    let time = author
        .time()
        .map_err(|e| GitError::git(format!("解析提交 {full_id} 时间"), e))?
        .seconds;
    let parent_ids = commit
        .parent_ids()
        .map(|parent| parent.detach().to_string())
        .collect();
    Ok(CommitInfo {
        id: full_id,
        short_id,
        summary,
        author_name: lossy(author.name),
        author_email: lossy(author.email),
        time,
        parent_ids,
    })
}

/// 规范化 gix 字节串（`BString` / `BStr`）为 `/` 分隔字符串。
fn normalize_path(raw: &(impl AsRef<[u8]> + ?Sized)) -> String {
    to_slashes(&lossy(raw))
}
