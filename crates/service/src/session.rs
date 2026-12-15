//! Review Session 生命周期与 BaseSnapshot 捕获（spec 4.1–4.2）。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use rw_core::{
    BaseSnapshot, EolStyle, FileMetadata, HeadInfo as SnapshotHeadInfo, ReviewSession, SessionId,
    SnapshotLayers, Timestamp,
};
use rw_git_backend::GitRepo;
use rw_persistence::SnapshotFile;

use crate::error::{Result, ServiceError};
use crate::service::{ProgressCallback, ReviewService, emit_progress, same_path};
use crate::snapshot_source::{decode_metadata, write_commit_from_files};

/// 单个工作区层文件的解码元数据草稿（blob ID 由快照提交后补齐）。
struct FileMetaDraft {
    path: String,
    executable: bool,
    size: u64,
    encoding: String,
    eol_style: EolStyle,
}

/// BaseSnapshot 三层快照与原文件元数据。
struct CapturedLayers {
    head: Option<String>,
    index: Option<String>,
    working_tree: String,
    untracked_paths: Vec<String>,
    metas: Vec<FileMetaDraft>,
}

impl ReviewService {
    /// 为指定仓库创建 Review Session，并冻结 BaseSnapshot（HEAD / Index / WorkingTree=Original）。
    ///
    /// 三层快照都写入应用私有的 `SnapshotStore`，绝不写入用户仓库；WorkingTree 层保存
    /// 跟踪文件的磁盘原始字节加上未跟踪且未被忽略的文件（已删除的跟踪文件不出现）。
    /// 长操作支持取消标志与可选进度回调。
    pub fn create_session(
        &self,
        repo_root: impl AsRef<Path>,
        title: impl Into<String>,
        cancel: &AtomicBool,
        progress: Option<ProgressCallback<'_>>,
    ) -> Result<ReviewSession> {
        Self::check_cancel(cancel)?;
        let git = GitRepo::open(repo_root.as_ref())?;
        let workdir = git
            .workdir()
            .ok_or_else(|| ServiceError::invalid("目标路径是 bare 仓库，没有可捕获的工作区"))?;
        let repo_root_text = workdir.to_string_lossy().into_owned();
        let head = git.head()?;
        let snapshot_head = head.commit.clone().map(|commit| SnapshotHeadInfo {
            commit,
            branch: head.branch.as_deref().map(|branch| {
                branch
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch)
                    .to_owned()
            }),
        });
        emit_progress(progress, "capture_start", 0, Some(3), "开始捕获基准快照");
        let captured = self.capture_layers(&git, head.unborn, cancel, progress)?;
        Self::check_cancel(cancel)?;
        let captured_at = Timestamp::now();
        let files = self.build_file_metadata(&captured, cancel)?;
        let layers = SnapshotLayers {
            head: captured.head,
            index: captured.index,
            working_tree: captured.working_tree,
        };
        let base = BaseSnapshot::new(
            captured_at,
            snapshot_head,
            layers,
            captured.untracked_paths,
            files,
        );
        let session = ReviewSession::new(title, repo_root_text, base, captured_at);
        self.retain_base_refs(&session)?;
        self.inner.store.insert_session(&session)?;
        emit_progress(progress, "capture_done", 3, Some(3), "基准快照已保存");
        Ok(session)
    }

    /// 列出会话；给定 `repo_root` 时只返回该仓库的会话，`None` 返回全部会话。
    pub fn list_sessions(&self, repo_root: Option<&Path>) -> Result<Vec<ReviewSession>> {
        let sessions = self.inner.store.list_sessions()?;
        let Some(root) = repo_root else {
            return Ok(sessions);
        };
        Ok(sessions
            .into_iter()
            .filter(|session| same_path(Path::new(session.repo_root()), root))
            .collect())
    }

    /// 读取指定会话；不存在返回 [`ServiceError::NotFound`]。
    pub fn get_session(&self, session_id: SessionId) -> Result<ReviewSession> {
        self.load_session(session_id)
    }

    /// 人工结束会话（`Active -> Closed`），并写入审计事件。
    pub fn close_session(&self, session_id: SessionId) -> Result<ReviewSession> {
        let mut session = self.load_session(session_id)?;
        session.close(&self.human_actor())?;
        self.inner.store.update_session(&session)?;
        Ok(session)
    }

    /// 捕获 HEAD / Index / WorkingTree 三层并写入私有快照库。
    fn capture_layers(
        &self,
        git: &GitRepo,
        head_unborn: bool,
        cancel: &AtomicBool,
        progress: Option<ProgressCallback<'_>>,
    ) -> Result<CapturedLayers> {
        let snapshots = self.snapshots()?;
        let head = if head_unborn {
            None
        } else {
            emit_progress(progress, "capture_head", 0, Some(3), "读取 HEAD 树");
            let entries = git.head_tree_files(cancel)?;
            Self::check_cancel(cancel)?;
            let files = entries
                .into_iter()
                .map(|entry| SnapshotFile::new(entry.path, entry.executable, entry.bytes))
                .collect();
            Some(write_commit_from_files(&snapshots, files, "base:head")?)
        };
        emit_progress(progress, "capture_index", 1, Some(3), "读取 Index stage-0");
        let index_entries = git.index_files(cancel)?;
        Self::check_cancel(cancel)?;
        let index_files = index_entries
            .into_iter()
            .map(|entry| SnapshotFile::new(entry.path, entry.executable, entry.bytes))
            .collect();
        let index = Some(write_commit_from_files(
            &snapshots,
            index_files,
            "base:index",
        )?);
        emit_progress(progress, "capture_worktree", 2, Some(3), "读取工作区文件");
        let listing = git.worktree_snapshot_files(cancel)?;
        Self::check_cancel(cancel)?;
        let (metas, snapshot_files) = Self::draft_worktree_metadata(listing.files);
        let working_tree =
            write_commit_from_files(&snapshots, snapshot_files, "base:working-tree")?;
        Ok(CapturedLayers {
            head,
            index,
            working_tree,
            untracked_paths: listing.untracked_paths,
            metas,
        })
    }

    /// 计算工作区文件元数据并转换为快照文件条目。
    fn draft_worktree_metadata(
        files: Vec<rw_git_backend::WorktreeFile>,
    ) -> (Vec<FileMetaDraft>, Vec<SnapshotFile>) {
        let mut metas = Vec::with_capacity(files.len());
        let mut snapshot_files = Vec::with_capacity(files.len());
        for file in files {
            let (encoding, eol_style) = decode_metadata(&file.bytes);
            let size = file.bytes.len() as u64;
            metas.push(FileMetaDraft {
                path: file.path.clone(),
                executable: file.executable,
                size,
                encoding,
                eol_style,
            });
            snapshot_files.push(SnapshotFile::new(file.path, file.executable, file.bytes));
        }
        (metas, snapshot_files)
    }

    /// 从私有快照库读取 blob ID 并组装 BaseSnapshot 文件元数据。
    fn build_file_metadata(
        &self,
        captured: &CapturedLayers,
        cancel: &AtomicBool,
    ) -> Result<Vec<FileMetadata>> {
        let snapshots = self.snapshots()?;
        let mut blob_ids: BTreeMap<String, String> = snapshots
            .list_files(&captured.working_tree)?
            .into_iter()
            .map(|(path, _, blob_id, _)| (path, blob_id))
            .collect();
        let mut files = Vec::with_capacity(captured.metas.len());
        for meta in &captured.metas {
            Self::check_cancel(cancel)?;
            files.push(FileMetadata {
                path: meta.path.clone(),
                executable: meta.executable,
                size: meta.size,
                encoding: meta.encoding.clone(),
                eol_style: meta.eol_style,
                blob_id: blob_ids.remove(&meta.path).unwrap_or_default(),
            });
        }
        Ok(files)
    }

    /// 为 BaseSnapshot 三层写入保留引用，防止对象不可达。
    fn retain_base_refs(&self, session: &ReviewSession) -> Result<()> {
        let snapshots = self.snapshots()?;
        let id = session.base().id().to_string();
        let layers = session.base().layers();
        if let Some(head) = &layers.head {
            snapshots.set_ref("base-head", &id, head)?;
        }
        if let Some(index) = &layers.index {
            snapshots.set_ref("base-index", &id, index)?;
        }
        snapshots.set_ref("base-original", &id, &layers.working_tree)?;
        Ok(())
    }
}
