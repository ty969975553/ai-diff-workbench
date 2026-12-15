//! Version：独立的代码修改结果与多版本管理（spec §4.3、§8）。
//!
//! 每个 Version 是一个隔离的私有快照，可来源于人工、Agent 结果或复制其他版本。
//! 版本可附加多轮修改标签（A、B、C…，以及 A2、A3…）；已应用的版本不允许删除。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::error::DomainError;
use crate::ids::{AnnotationId, SessionId, VersionId};
use crate::time::Timestamp;

/// 版本的父级：基准快照或另一个版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VersionParent {
    /// 直接基于 Original（BaseSnapshot）。
    Base,
    /// 基于另一个版本（多轮修改 / 复制）。
    Version {
        /// 父版本标识。
        version_id: VersionId,
    },
}

/// 版本的来源追踪。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VersionSource {
    /// 人工手动创建或编辑。
    Human,
    /// 外部 Agent 导入的结果（关联 Review Package）。
    AgentResult {
        /// 产生该版本的 Review Package 标识。
        package_id: String,
    },
    /// 从另一个版本复制。
    Copy {
        /// 被复制的源版本。
        from: VersionId,
    },
}

/// 版本状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionStatus {
    /// 活跃（未应用、未删除），可继续修改或删除。
    Active,
    /// 已应用到用户工作区（不可删除）。
    Applied,
    /// 已删除（仅限未应用版本）。
    Deleted,
}

impl VersionStatus {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Applied => "applied",
            Self::Deleted => "deleted",
        }
    }
}

impl fmt::Display for VersionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 版本的一条修改记录（spec §4.3、§8.3：记录修改文件与对应批注）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRecord {
    /// 记录时间（UTC）。
    pub at: Timestamp,
    /// 执行或记录修改的操作者。
    pub actor: Actor,
    /// 修改摘要。
    pub summary: String,
    /// 涉及的批注。
    #[serde(default)]
    pub annotation_ids: Vec<AnnotationId>,
    /// 涉及的文件相对路径。
    #[serde(default)]
    pub files: Vec<String>,
}

impl ChangeRecord {
    /// 创建一条修改记录。
    pub fn new(
        at: Timestamp,
        actor: &Actor,
        summary: impl Into<String>,
        annotation_ids: Vec<AnnotationId>,
        files: Vec<String>,
    ) -> Self {
        Self {
            at,
            actor: actor.clone(),
            summary: summary.into(),
            annotation_ids,
            files,
        }
    }
}

/// 一个独立的代码修改版本。
///
/// 状态只能通过 [`Version::mark_applied`] 与 [`Version::delete`] 受限转换；
/// 持久层通过 serde JSON 往返恢复完整状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    id: VersionId,
    session_id: SessionId,
    label: String,
    parent: VersionParent,
    source: VersionSource,
    snapshot_ref: String,
    description: String,
    created_at: Timestamp,
    created_by: Actor,
    status: VersionStatus,
    change_records: Vec<ChangeRecord>,
}

impl Version {
    /// 创建新的活跃版本（生成新的 [`VersionId`]）。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: SessionId,
        label: impl Into<String>,
        parent: VersionParent,
        source: VersionSource,
        snapshot_ref: impl Into<String>,
        description: impl Into<String>,
        created_at: Timestamp,
        created_by: &Actor,
    ) -> Self {
        Self {
            id: VersionId::new(),
            session_id,
            label: label.into(),
            parent,
            source,
            snapshot_ref: snapshot_ref.into(),
            description: description.into(),
            created_at,
            created_by: created_by.clone(),
            status: VersionStatus::Active,
            change_records: Vec::new(),
        }
    }

    /// 版本标识。
    pub const fn id(&self) -> VersionId {
        self.id
    }

    /// 所属会话。
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// 版本标签（如 `A`、`B`、`A2`）。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 父级。
    pub const fn parent(&self) -> VersionParent {
        self.parent
    }

    /// 来源。
    pub fn source(&self) -> &VersionSource {
        &self.source
    }

    /// 私有快照库中的快照引用（不透明字符串）。
    pub fn snapshot_ref(&self) -> &str {
        &self.snapshot_ref
    }

    /// 版本说明。
    pub fn description(&self) -> &str {
        &self.description
    }

    /// 创建时间（UTC）。
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// 创建者。
    pub fn created_by(&self) -> &Actor {
        &self.created_by
    }

    /// 当前状态。
    pub const fn status(&self) -> VersionStatus {
        self.status
    }

    /// 修改记录列表。
    pub fn change_records(&self) -> &[ChangeRecord] {
        &self.change_records
    }

    /// 将活跃版本标记为已应用（仅人工；只有 `Active -> Applied`）。
    pub fn mark_applied(&mut self, actor: &Actor) -> Result<(), DomainError> {
        actor.require_human("apply a version")?;
        if self.status != VersionStatus::Active {
            return Err(DomainError::InvalidTransition {
                entity: "version",
                from: self.status.as_str(),
                to: VersionStatus::Applied.as_str(),
            });
        }
        self.status = VersionStatus::Applied;
        Ok(())
    }

    /// 删除未应用版本（仅人工）。
    ///
    /// 已应用的版本拒绝删除（spec §4.3），返回 [`DomainError::AppliedVersionCannotBeDeleted`]。
    pub fn delete(&mut self, actor: &Actor) -> Result<(), DomainError> {
        actor.require_human("delete a version")?;
        match self.status {
            VersionStatus::Applied => Err(DomainError::AppliedVersionCannotBeDeleted(self.id)),
            VersionStatus::Deleted => Err(DomainError::InvalidTransition {
                entity: "version",
                from: self.status.as_str(),
                to: VersionStatus::Deleted.as_str(),
            }),
            VersionStatus::Active => {
                self.status = VersionStatus::Deleted;
                Ok(())
            }
        }
    }

    /// 人工修改版本说明（仅人工；已删除版本拒绝修改）。
    pub fn set_description(
        &mut self,
        actor: &Actor,
        description: impl Into<String>,
    ) -> Result<(), DomainError> {
        actor.require_human("edit the version description")?;
        if self.status == VersionStatus::Deleted {
            return Err(DomainError::InvalidTransition {
                entity: "version",
                from: self.status.as_str(),
                to: "described",
            });
        }
        self.description = description.into();
        Ok(())
    }

    /// 用导入结果的新快照替换活跃版本的快照引用（仅人工）。
    ///
    /// 用于 Agent Result 导入：导出前创建的占位目标版本快照等于父版本，导入时把目标目录
    /// 物化回写后的新提交写入该版本。已应用或已删除版本拒绝修改。
    pub fn update_snapshot_ref(
        &mut self,
        actor: &Actor,
        snapshot_ref: impl Into<String>,
    ) -> Result<(), DomainError> {
        actor.require_human("update the version snapshot")?;
        if self.status != VersionStatus::Active {
            return Err(DomainError::InvalidTransition {
                entity: "version",
                from: self.status.as_str(),
                to: "snapshot_updated",
            });
        }
        self.snapshot_ref = snapshot_ref.into();
        Ok(())
    }

    /// 追加一条修改记录；仅活跃版本可追加（已应用或已删除版本冻结）。
    pub fn add_change_record(&mut self, record: ChangeRecord) -> Result<(), DomainError> {
        if self.status != VersionStatus::Active {
            return Err(DomainError::InvalidTransition {
                entity: "version",
                from: self.status.as_str(),
                to: "change_record",
            });
        }
        self.change_records.push(record);
        Ok(())
    }
}

/// 版本标签分配器（spec §4.3：“支持 A、B、C、D 等多个版本”与多轮修改）。
///
/// - 顶层版本标签：`A`、`B`、…、`Z`、`AA`、`AB`…（双射 26 进制）；
/// - 同一基线的后续轮次：`A -> A2 -> A3`、`B -> B2`（基标签可传 `A` 或 `A2`）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VersionLabeler {
    next_root_index: u32,
    used_roots: BTreeSet<String>,
    round_high: BTreeMap<String, u32>,
}

impl VersionLabeler {
    /// 创建空标签分配器（第一个顶层标签为 `A`）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 根据已有标签重建分配器（用于从持久化状态恢复）。
    pub fn from_labels<I, S>(labels: I) -> Result<Self, DomainError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut labeler = Self::new();
        for item in labels {
            let label = item.as_ref();
            let invalid = || DomainError::InvalidVersionLabel(label.to_owned());
            let (root, round) = split_label(label).ok_or_else(invalid)?;
            let index = root_index(&root).ok_or_else(invalid)?;
            labeler.next_root_index = labeler.next_root_index.max(index.saturating_add(1));
            labeler.used_roots.insert(root.clone());
            if let Some(round) = round {
                let entry = labeler.round_high.entry(root).or_insert(1);
                *entry = (*entry).max(round);
            }
        }
        Ok(labeler)
    }

    /// 分配下一个顶层版本标签（`A`、`B`、`C`…）。
    pub fn allocate_root(&mut self) -> String {
        loop {
            let candidate = root_label(self.next_root_index);
            self.next_root_index = self.next_root_index.saturating_add(1);
            if self.used_roots.insert(candidate.clone()) {
                return candidate;
            }
        }
    }

    /// 为指定基线版本分配后续轮次标签（`A -> A2 -> A3`；也接受 `A2` 作为基线）。
    ///
    /// 基线标签非法时返回 [`DomainError::InvalidVersionLabel`]。
    pub fn allocate_round(&mut self, base_label: &str) -> Result<String, DomainError> {
        let invalid = || DomainError::InvalidVersionLabel(base_label.to_owned());
        let (root, current) = split_label(base_label).ok_or_else(invalid)?;
        let root_pos = root_index(&root).ok_or_else(invalid)?;
        self.next_root_index = self.next_root_index.max(root_pos.saturating_add(1));
        self.used_roots.insert(root.clone());
        let base_round = current.unwrap_or(1);
        let high = self
            .round_high
            .get(&root)
            .copied()
            .unwrap_or(1)
            .max(base_round);
        let next = high.checked_add(1).ok_or_else(invalid)?;
        self.round_high.insert(root.clone(), next);
        Ok(format!("{root}{next}"))
    }
}

/// 把标签拆分为根字母部分与可选轮次数字；非法返回 `None`。
fn split_label(label: &str) -> Option<(String, Option<u32>)> {
    let split = label
        .bytes()
        .position(|byte| !byte.is_ascii_uppercase())
        .unwrap_or(label.len());
    if split == 0 {
        return None;
    }
    let root = label.get(..split)?.to_owned();
    let rest = label.get(split..)?;
    if rest.is_empty() {
        return Some((root, None));
    }
    if !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let round: u32 = rest.parse().ok()?;
    if round < 2 {
        return None;
    }
    Some((root, Some(round)))
}

/// 将根字母（`A`、`B`…`Z`、`AA`…）解码为 0 起始序号；非法返回 `None`。
fn root_index(root: &str) -> Option<u32> {
    if root.is_empty() {
        return None;
    }
    let mut index = 0_u32;
    for byte in root.bytes() {
        if !byte.is_ascii_uppercase() {
            return None;
        }
        let digit = u32::from(byte - b'A' + 1);
        index = index.checked_mul(26)?.checked_add(digit)?;
    }
    Some(index - 1)
}

/// 将 0 起始序号编码为根字母标签（双射 26 进制）。
fn root_label(mut index: u32) -> String {
    let mut chars = Vec::new();
    loop {
        let remainder = (index % 26) as u8;
        chars.push(char::from(b'A' + remainder));
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    chars.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_version(session_id: SessionId) -> Version {
        Version::new(
            session_id,
            "A",
            VersionParent::Base,
            VersionSource::Human,
            "snapshot-a",
            "first attempt",
            Timestamp::from_unix_millis(1_000),
            &Actor::human("alice"),
        )
    }

    #[test]
    fn applied_version_cannot_be_deleted() {
        let session_id = SessionId::new();
        let mut version = sample_version(session_id);
        let alice = Actor::human("alice");
        let agent = Actor::agent("coder", None);

        assert!(matches!(
            version.mark_applied(&agent),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        version.mark_applied(&alice).unwrap();
        assert_eq!(version.status(), VersionStatus::Applied);
        assert!(matches!(
            version.delete(&alice),
            Err(DomainError::AppliedVersionCannotBeDeleted(id)) if id == version.id()
        ));

        let mut deletable = sample_version(session_id);
        deletable.delete(&alice).unwrap();
        assert_eq!(deletable.status(), VersionStatus::Deleted);
        assert!(deletable.delete(&alice).is_err());
    }

    #[test]
    fn version_serde_roundtrip() {
        let mut version = sample_version(SessionId::new());
        version
            .add_change_record(ChangeRecord::new(
                Timestamp::from_unix_millis(2_000),
                &Actor::agent("coder", Some("run-1".to_owned())),
                "simplify handler",
                vec![AnnotationId::new()],
                vec!["src/main.rs".to_owned()],
            ))
            .unwrap();
        let json = serde_json::to_string(&version).unwrap();
        let back: Version = serde_json::from_str(&json).unwrap();
        assert_eq!(back, version);
        assert_eq!(back.change_records().len(), 1);
    }

    #[test]
    fn labeler_root_and_round_allocation() {
        let mut labeler = VersionLabeler::new();
        assert_eq!(labeler.allocate_root(), "A");
        assert_eq!(labeler.allocate_root(), "B");
        assert_eq!(labeler.allocate_round("A").unwrap(), "A2");
        assert_eq!(labeler.allocate_round("A").unwrap(), "A3");
        assert_eq!(labeler.allocate_round("A2").unwrap(), "A4");
        assert_eq!(labeler.allocate_round("B").unwrap(), "B2");
        assert_eq!(labeler.allocate_root(), "C");
        assert!(matches!(
            labeler.allocate_round("1A"),
            Err(DomainError::InvalidVersionLabel(_))
        ));
        assert!(matches!(
            labeler.allocate_round("A1"),
            Err(DomainError::InvalidVersionLabel(_))
        ));
    }

    #[test]
    fn labeler_from_existing_and_multi_letter_roots() {
        let mut labeler = VersionLabeler::from_labels(["A", "A2", "C"]).unwrap();
        assert_eq!(labeler.allocate_round("A").unwrap(), "A3");
        assert_eq!(labeler.allocate_root(), "D");

        let mut labeler = VersionLabeler::new();
        let mut last = String::new();
        for _ in 0..28 {
            last = labeler.allocate_root();
        }
        assert_eq!(last, "AB");
        let mut labeler = VersionLabeler::from_labels(["Z"]).unwrap();
        assert_eq!(labeler.allocate_root(), "AA");
    }
}
