//! 版本管理：创建、物化、导入轮次、复制、删除与说明编辑（spec 4.3、8）。

use std::path::PathBuf;

use rw_core::{
    ApprovalState, ChangeRecord, ReviewSession, SessionId, Timestamp, Version, VersionId,
    VersionLabeler, VersionParent, VersionSource, VersionStatus,
};

use crate::error::{Result, ServiceError};
use crate::service::ReviewService;

impl ReviewService {
    /// 创建版本并物化到 `versions/<session>/<label>/` 供外部 AI Agent 编辑。
    ///
    /// - `parent = Base`：分配下一个根标签（`A`、`B`、`C`…），快照等于 Original；
    /// - `parent = Version(id)`：基于该版本分配下一轮标签（`A -> A2`、`A2 -> A3`），
    ///   快照等于父版本当前快照。
    ///
    /// 版本登记到会话；若会话已有审批结果，则按规则重置审批为 `Draft`（新版本不会继承旧批准）。
    pub fn create_version(
        &self,
        session_id: SessionId,
        parent: VersionParent,
        description: impl Into<String>,
    ) -> Result<Version> {
        let session = self.load_session(session_id)?;
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        let mut labeler = labeler_for(&versions)?;
        let (label, parent_commit) = match parent {
            VersionParent::Base => (
                labeler.allocate_root(),
                session.base().original_ref().to_owned(),
            ),
            VersionParent::Version { version_id } => {
                let parent_version = versions
                    .iter()
                    .find(|version| version.id() == version_id)
                    .ok_or_else(|| ServiceError::not_found("版本", version_id.to_string()))?;
                if parent_version.status() == VersionStatus::Deleted {
                    return Err(ServiceError::invalid(format!(
                        "不能基于已删除版本 {} 创建新版本",
                        parent_version.label()
                    )));
                }
                (
                    labeler.allocate_round(parent_version.label())?,
                    parent_version.snapshot_ref().to_owned(),
                )
            }
        };
        let now = Timestamp::now();
        let version = Version::new(
            session_id,
            label,
            parent,
            VersionSource::Human,
            parent_commit.clone(),
            description,
            now,
            &self.human_actor(),
        );
        self.persist_new_version(&session, &version, &parent_commit, true)?;
        Ok(version)
    }

    /// 读取 `version` 的物化目录，回写为新提交并生成下一轮版本（`A -> A2 -> A3`）。
    ///
    /// 新版本的父级为该版本，快照为物化目录内容，修改记录列出与父快照相比发生变化的文件。
    pub fn ingest_version_round(
        &self,
        session_id: SessionId,
        version_id: VersionId,
    ) -> Result<Version> {
        let session = self.load_session(session_id)?;
        let source = self.load_version(session_id, version_id)?;
        ensure_active(&source)?;
        let dir = self.version_dir(session_id, source.label());
        if !dir.is_dir() {
            return Err(ServiceError::invalid(format!(
                "版本 {} 的物化目录不存在：{}",
                source.label(),
                dir.display()
            )));
        }
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        let mut labeler = labeler_for(&versions)?;
        let label = labeler.allocate_round(source.label())?;
        let (commit, changed_files) = {
            let snapshots = self.snapshots()?;
            let message = format!("version {} round import", source.label());
            let commit = snapshots.snapshot_dir(&dir, Some(source.snapshot_ref()), &message)?;
            let changed = snapshots.changed_paths(source.snapshot_ref(), &commit)?;
            let files = changed.into_iter().map(|change| change.path).collect();
            (commit, files)
        };
        let now = Timestamp::now();
        let description = format!("基于版本 {} 物化目录导入的修改", source.label());
        let mut version = Version::new(
            session_id,
            label,
            VersionParent::Version { version_id },
            VersionSource::Human,
            commit.clone(),
            description,
            now,
            &self.human_actor(),
        );
        version.add_change_record(ChangeRecord::new(
            now,
            &self.human_actor(),
            format!("导入版本 {} 物化目录的修改", source.label()),
            Vec::new(),
            changed_files,
        ))?;
        self.persist_new_version(&session, &version, &commit, true)?;
        Ok(version)
    }

    /// 复制一个版本为新的根版本（快照相同、独立标签与物化目录）。
    ///
    /// `description` 为 `None` 时使用默认说明“复制自版本 <label>”。
    pub fn copy_version(
        &self,
        session_id: SessionId,
        source_version_id: VersionId,
        description: Option<&str>,
    ) -> Result<Version> {
        let session = self.load_session(session_id)?;
        let source = self.load_version(session_id, source_version_id)?;
        ensure_active(&source)?;
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        let mut labeler = labeler_for(&versions)?;
        let label = labeler.allocate_root();
        let description = description
            .map(str::to_owned)
            .unwrap_or_else(|| format!("复制自版本 {}", source.label()));
        let snapshot_ref = source.snapshot_ref().to_owned();
        let version = Version::new(
            session_id,
            label,
            VersionParent::Version {
                version_id: source.id(),
            },
            VersionSource::Copy { from: source.id() },
            snapshot_ref.clone(),
            description,
            Timestamp::now(),
            &self.human_actor(),
        );
        self.persist_new_version(&session, &version, &snapshot_ref, true)?;
        Ok(version)
    }

    /// 删除未应用版本（标记为 `Deleted`、移除私有快照引用与物化目录）。
    ///
    /// 已应用版本拒绝删除（`DomainError::AppliedVersionCannotBeDeleted`）。
    pub fn delete_version(&self, session_id: SessionId, version_id: VersionId) -> Result<Version> {
        let mut version = self.load_version(session_id, version_id)?;
        version.delete(&self.human_actor())?;
        self.inner.store.update_version(&version)?;
        {
            let snapshots = self.snapshots()?;
            snapshots.delete_ref("version", &version.id().to_string())?;
        }
        let dir = self.version_dir(session_id, version.label());
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|source| ServiceError::io_path("删除版本物化目录", &dir, source))?;
        }
        Ok(version)
    }

    /// 人工修改版本说明。
    pub fn describe(
        &self,
        session_id: SessionId,
        version_id: VersionId,
        description: impl Into<String>,
    ) -> Result<Version> {
        let mut version = self.load_version(session_id, version_id)?;
        version.set_description(&self.human_actor(), description)?;
        self.inner.store.update_version(&version)?;
        Ok(version)
    }

    /// 列出会话内未删除的版本（按创建时间与 ID 排序）。
    pub fn list_versions(&self, session_id: SessionId) -> Result<Vec<Version>> {
        self.load_session(session_id)?;
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        Ok(versions
            .into_iter()
            .filter(|version| version.status() != VersionStatus::Deleted)
            .collect())
    }

    /// 读取会话内指定版本；不存在或不属于该会话时返回错误。
    pub fn get_version(&self, session_id: SessionId, version_id: VersionId) -> Result<Version> {
        self.load_version(session_id, version_id)
    }

    /// 返回版本物化目录路径（`versions/<session>/<label>/`）。
    pub fn version_directory(
        &self,
        session_id: SessionId,
        version_id: VersionId,
    ) -> Result<PathBuf> {
        let version = self.load_version(session_id, version_id)?;
        Ok(self.version_dir(session_id, version.label()))
    }

    /// 写入版本快照引用、物化目录、数据库记录，并把版本登记到会话。
    fn persist_new_version(
        &self,
        session: &ReviewSession,
        version: &Version,
        commit: &str,
        materialize: bool,
    ) -> Result<()> {
        let dir = self.version_dir(session.id(), version.label());
        {
            let snapshots = self.snapshots()?;
            snapshots.set_ref("version", &version.id().to_string(), commit)?;
            if materialize {
                snapshots.materialize(commit, &dir)?;
            }
        }
        self.inner.store.insert_version(version)?;
        let mut updated_session = session.clone();
        updated_session.register_version(version.id());
        if !matches!(updated_session.approval().state(), ApprovalState::Draft) {
            updated_session
                .approval_mut()
                .restart_for_new_version(&self.human_actor(), Timestamp::now());
        }
        self.inner.store.update_session(&updated_session)?;
        Ok(())
    }
}

/// 由会话内已有版本标签重建标签分配器。
fn labeler_for(versions: &[Version]) -> Result<VersionLabeler> {
    Ok(VersionLabeler::from_labels(
        versions.iter().map(Version::label),
    )?)
}

/// 已删除版本不允许作为来源。
fn ensure_active(version: &Version) -> Result<()> {
    if version.status() == VersionStatus::Deleted {
        return Err(ServiceError::invalid(format!(
            "版本 {} 已删除，不能执行该操作",
            version.label()
        )));
    }
    Ok(())
}
