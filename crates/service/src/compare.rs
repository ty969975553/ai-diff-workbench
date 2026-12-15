//! 版本对比：比较任意两侧（Original / HEAD / Index / Version / CurrentWorkspace）。

use std::sync::atomic::AtomicBool;

use rw_core::{ReviewSession, SessionId, VersionId};
use rw_git_backend::GitRepo;
use rw_persistence::{ChangeKind as SnapshotChangeKind, SnapshotFile};
use serde::{Deserialize, Serialize};

use crate::error::{Result, ServiceError};
use crate::service::ReviewService;
use crate::snapshot_source::write_commit_from_files;

/// 参与对比的一侧代码来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// BaseSnapshot 的 WorkingTree 层（Original）。
    Original,
    /// BaseSnapshot 的 HEAD 层（Git 存储形式）。
    Head,
    /// BaseSnapshot 的 Index 层（Git 暂存区形式）。
    Index,
    /// 某个 Version 的私有快照。
    Version(VersionId),
    /// 用户当前工作区（通过 `rw-git-backend` 实时只读捕获）。
    CurrentWorkspace,
}

impl Side {
    /// 是否属于 Git 存储形式（HEAD / Index，换行符通常已规范化为 LF）。
    pub fn is_git_form(&self) -> bool {
        matches!(self, Self::Head | Self::Index)
    }

    /// 是否属于工作区形式（Original / Version / CurrentWorkspace，保留原始换行符）。
    pub fn is_worktree_form(&self) -> bool {
        matches!(
            self,
            Self::Original | Self::Version(_) | Self::CurrentWorkspace
        )
    }
}

/// 两个对比侧之间单个路径的变化类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangedKind {
    /// 右侧新增该文件。
    Added,
    /// 右侧删除了该文件。
    Deleted,
    /// 内容或可执行位发生变化。
    Modified,
}

impl ChangedKind {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Deleted => "deleted",
            Self::Modified => "modified",
        }
    }
}

/// 对比结果中的单个变化路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedPath {
    /// `/` 分隔的相对路径。
    pub path: String,
    /// 变化类型（相对 `left -> right` 方向）。
    pub kind: ChangedKind,
}

/// 一对文件内容（`None` 表示该侧不存在该文件）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePair {
    /// 左侧文件字节。
    pub left: Option<Vec<u8>>,
    /// 右侧文件字节。
    pub right: Option<Vec<u8>>,
    /// 当一侧为 Git 存储形式（HEAD / Index）、另一侧为工作区形式时给出的换行符提示；
    /// 否则为 `None`。UI 可据此启用 `ignore_eol`。
    pub eol_note: Option<String>,
}

impl ReviewService {
    /// 比较两侧代码，返回按路径排序的变化路径列表。
    pub fn compare(
        &self,
        session_id: SessionId,
        left: Side,
        right: Side,
    ) -> Result<Vec<ChangedPath>> {
        let session = self.load_session(session_id)?;
        let left_commit = self.effective_commit(&session, left)?;
        let right_commit = self.effective_commit(&session, right)?;
        let changed = {
            let snapshots = self.snapshots()?;
            snapshots.changed_paths(&left_commit, &right_commit)?
        };
        Ok(changed
            .into_iter()
            .map(|change| ChangedPath {
                path: change.path,
                kind: match change.kind {
                    SnapshotChangeKind::Added => ChangedKind::Added,
                    SnapshotChangeKind::Deleted => ChangedKind::Deleted,
                    SnapshotChangeKind::Modified => ChangedKind::Modified,
                },
            })
            .collect())
    }

    /// 读取指定路径在左右两侧的原始字节，并给出换行符形式提示。
    pub fn load_pair(
        &self,
        session_id: SessionId,
        left: Side,
        right: Side,
        path: &str,
    ) -> Result<FilePair> {
        let session = self.load_session(session_id)?;
        let left_bytes = self.side_bytes(&session, left, path)?;
        let right_bytes = self.side_bytes(&session, right, path)?;
        let eol_note = if (left.is_git_form() && right.is_worktree_form())
            || (right.is_git_form() && left.is_worktree_form())
        {
            Some(
                "两侧一侧为 Git 存储形式（HEAD / Index，换行符通常规范化为 LF），另一侧为工作区形式（可能为 CRLF）；建议启用 Ignore EOL 以避免纯换行符差异。"
                    .to_owned(),
            )
        } else {
            None
        };
        Ok(FilePair {
            left: left_bytes,
            right: right_bytes,
            eol_note,
        })
    }

    /// 把对比侧解析为快照提交；HEAD 缺失（unborn）时创建一个空提交参与比较。
    fn effective_commit(&self, session: &ReviewSession, side: Side) -> Result<String> {
        if let Some(commit) = self.side_commit(session, side)? {
            return Ok(commit);
        }
        let snapshots = self.snapshots()?;
        write_commit_from_files(&snapshots, Vec::new(), "empty")
    }

    /// 解析对比侧对应的快照提交；HEAD 层在 unborn 时为 `None`。
    fn side_commit(&self, session: &ReviewSession, side: Side) -> Result<Option<String>> {
        match side {
            Side::Original => Ok(Some(session.base().original_ref().to_owned())),
            Side::Head => Ok(session.base().layers().head.clone()),
            Side::Index => Ok(session.base().layers().index.clone()),
            Side::Version(version_id) => {
                let version = self.load_version(session.id(), version_id)?;
                if version.status() == rw_core::VersionStatus::Deleted {
                    return Err(ServiceError::invalid(format!(
                        "版本 {} 已删除，不能参与对比",
                        version.label()
                    )));
                }
                Ok(Some(version.snapshot_ref().to_owned()))
            }
            Side::CurrentWorkspace => self.capture_current_workspace(session).map(Some),
        }
    }

    /// 把当前工作区文件只读捕获为私有快照库中的临时提交（不设置引用）。
    fn capture_current_workspace(&self, session: &ReviewSession) -> Result<String> {
        let git = GitRepo::open(session.repo_root())?;
        let cancel = AtomicBool::new(false);
        let listing = git.worktree_snapshot_files(&cancel)?;
        let files = listing
            .files
            .into_iter()
            .map(|file| SnapshotFile::new(file.path, file.executable, file.bytes))
            .collect();
        let snapshots = self.snapshots()?;
        write_commit_from_files(&snapshots, files, "current-workspace")
    }

    /// 读取某一侧指定路径的原始字节。
    fn side_bytes(
        &self,
        session: &ReviewSession,
        side: Side,
        path: &str,
    ) -> Result<Option<Vec<u8>>> {
        if side == Side::CurrentWorkspace {
            let git = GitRepo::open(session.repo_root())?;
            return Ok(git.read_worktree_file(path)?);
        }
        let commit = self.side_commit(session, side)?;
        let Some(commit) = commit else {
            return Ok(None);
        };
        let snapshots = self.snapshots()?;
        Ok(snapshots.read_file(&commit, path)?)
    }
}
