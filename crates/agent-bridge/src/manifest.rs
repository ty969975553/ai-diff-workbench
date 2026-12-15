//! Review Package 清单（`manifest.json`）与批注文档（`annotations.json`）的线协议类型。

use rw_core::{Annotation, BaseSnapshot, ReviewSession, SessionId, Timestamp, Version, VersionId};
use serde::{Deserialize, Serialize};

use crate::schema::RESULT_RELATIVE_PATH;

/// Review Package 的类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    /// 修改代码：Agent 在目标版本工作目录中按任务修改代码并返回结果。
    Modification,
    /// 评估请求：Agent 只对批注给出 `rw.assessment/0.1` 技术评估，不修改代码。
    AssessmentRequest,
}

impl PackageKind {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Modification => "modification",
            Self::AssessmentRequest => "assessment_request",
        }
    }
}

/// 包清单中的 Session 引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSessionRef {
    /// Session 标识。
    pub id: SessionId,
    /// Session 标题。
    pub title: String,
}

impl PackageSessionRef {
    /// 从 [`ReviewSession`] 构造引用。
    pub fn from_session(session: &ReviewSession) -> Self {
        Self {
            id: session.id(),
            title: session.title().to_owned(),
        }
    }
}

/// 包清单中的 Base Snapshot（Original）引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseSnapshotRef {
    /// BaseSnapshot 标识。
    pub id: rw_core::BaseSnapshotId,
    /// Original 快照引用（即 `layers.working_tree`，不是 HEAD）。
    pub snapshot_ref: String,
    /// 捕获时的 HEAD 提交；无提交时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// 捕获时的分支名；分离 HEAD 时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// 捕获时间（UTC）。
    pub captured_at: Timestamp,
    /// 未跟踪文件路径列表（已包含在 `snapshot_ref` 中）。
    #[serde(default)]
    pub untracked_paths: Vec<String>,
}

impl BaseSnapshotRef {
    /// 从 [`BaseSnapshot`] 构造引用。
    pub fn from_snapshot(snapshot: &BaseSnapshot) -> Self {
        Self {
            id: snapshot.id(),
            snapshot_ref: snapshot.original_ref().to_owned(),
            commit: snapshot.head().map(|head| head.commit.clone()),
            branch: snapshot.head().and_then(|head| head.branch.clone()),
            captured_at: snapshot.captured_at(),
            untracked_paths: snapshot.untracked_paths().to_vec(),
        }
    }
}

/// 包清单中的版本引用（源版本与目标版本共用的基础字段）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageVersionRef {
    /// 版本标识。
    pub id: VersionId,
    /// 版本标签（如 `A`、`A2`）。
    pub label: String,
    /// 版本快照引用。
    pub snapshot_ref: String,
    /// 版本说明。
    pub description: String,
}

impl PackageVersionRef {
    /// 从 [`Version`] 构造引用。
    pub fn from_version(version: &Version) -> Self {
        Self {
            id: version.id(),
            label: version.label().to_owned(),
            snapshot_ref: version.snapshot_ref().to_owned(),
            description: version.description().to_owned(),
        }
    }
}

/// 包清单中的目标版本引用：除版本信息外，还包含调用方提供的物化工作目录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetVersionRef {
    /// 目标版本标识（Agent Result 的 `new_version` 必须等于该值）。
    pub id: VersionId,
    /// 目标版本标签。
    pub label: String,
    /// 目标版本快照引用。
    pub snapshot_ref: String,
    /// 目标版本说明。
    pub description: String,
    /// 目标版本的物化工作目录（调用方提供；Agent 唯一可修改的代码位置）。
    pub working_directory: String,
}

impl TargetVersionRef {
    /// 从 [`Version`] 与物化工作目录构造目标版本引用。
    pub fn new(version: &Version, working_directory: &str) -> Self {
        Self {
            id: version.id(),
            label: version.label().to_owned(),
            snapshot_ref: version.snapshot_ref().to_owned(),
            description: version.description().to_owned(),
            working_directory: working_directory.to_owned(),
        }
    }
}

/// 协议约束（对应 spec §9.2 的修改约束与 `docs/AGENT-PROTOCOL.md` 第 4.4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageConstraints {
    /// 是否只允许修改目标版本（修改包必须为 `true`）。
    pub only_target_version_modifiable: bool,
    /// 是否禁止修改 Original / BaseSnapshot。
    pub forbid_original_modification: bool,
    /// 是否禁止 Agent 设置 Resolved / Approved / 人工决策。
    pub forbid_resolved_or_approval: bool,
    /// 是否禁止伪造测试结果。
    pub forbid_fabricated_tests: bool,
    /// 是否要求保留现有代码风格。
    pub preserve_code_style: bool,
    /// 是否要求保留编码 / BOM / 换行符。
    pub preserve_encoding_eol: bool,
    /// 是否禁止无关代码修改。
    pub forbid_unrelated_changes: bool,
    /// 可写目录（修改包为目标版本物化工作目录；评估请求包为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writable_directory: Option<String>,
    /// 结构化结果在包内的固定相对路径。
    pub expected_result_path: String,
    /// 给 Agent 的补充说明。
    #[serde(default)]
    pub notes: Vec<String>,
}

impl PackageConstraints {
    /// 构造修改代码包的约束。
    pub fn for_modification(working_directory: &str) -> Self {
        Self {
            only_target_version_modifiable: true,
            forbid_original_modification: true,
            forbid_resolved_or_approval: true,
            forbid_fabricated_tests: true,
            preserve_code_style: true,
            preserve_encoding_eol: true,
            forbid_unrelated_changes: true,
            writable_directory: Some(working_directory.to_owned()),
            expected_result_path: RESULT_RELATIVE_PATH.to_owned(),
            notes: vec![
                "只修改目标版本工作目录中与任务相关的文件，不得修改无关代码。".to_owned(),
                "修改后提供实际执行的测试命令、退出码 exit_code 与输出摘要。".to_owned(),
                "禁止设置 Resolved、Approved 或任何人工作出决策的字段。".to_owned(),
            ],
        }
    }

    /// 构造评估请求包的约束（不修改任何代码）。
    pub fn for_assessment() -> Self {
        Self {
            only_target_version_modifiable: false,
            forbid_original_modification: true,
            forbid_resolved_or_approval: true,
            forbid_fabricated_tests: true,
            preserve_code_style: true,
            preserve_encoding_eol: true,
            forbid_unrelated_changes: true,
            writable_directory: None,
            expected_result_path: RESULT_RELATIVE_PATH.to_owned(),
            notes: vec![
                "本次为评估请求：只对批注进行技术评估，不要修改任何代码或文件。".to_owned(),
                "评估文档遵循 rw.assessment/0.1（docs/AI-REVIEW-POLICY.md）。".to_owned(),
                "禁止设置 Resolved、Approved 或任何人工作出决策的字段。".to_owned(),
            ],
        }
    }
}

/// Review Package 清单（`manifest.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPackageManifest {
    /// 固定为 [`crate::schema::REVIEW_PACKAGE_SCHEMA`]。
    pub schema: String,
    /// 包唯一标识（安全 slug）。
    pub package_id: String,
    /// 包类型。
    pub kind: PackageKind,
    /// 导出时间（UTC）。
    pub created_at: Timestamp,
    /// 所属 Review Session。
    pub session: PackageSessionRef,
    /// Original（Base Snapshot）引用。
    pub base_snapshot: BaseSnapshotRef,
    /// 源版本引用。
    pub source_version: PackageVersionRef,
    /// 目标版本引用（仅修改代码包存在）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<TargetVersionRef>,
    /// 协议约束。
    pub constraints: PackageConstraints,
}

impl ReviewPackageManifest {
    /// 返回批注对应的上下文文件包内相对路径（`context/<annotation-id>.md`）。
    pub fn context_path_for(&self, annotation_id: &rw_core::AnnotationId) -> String {
        format!("{}/{annotation_id}.md", crate::schema::CONTEXT_DIR)
    }
}

/// `annotations.json` 文档：包含包内批注的完整可序列化状态
/// （锚点、AI 评估历史、人工决策、实现状态、回复、修改记录与审计事件）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationsDocument {
    /// 固定为 [`crate::schema::ANNOTATIONS_SCHEMA`]。
    pub schema: String,
    /// 所属包 ID。
    pub package_id: String,
    /// 批注列表（`rw_core::Annotation` 的 JSON 形式）。
    pub annotations: Vec<Annotation>,
}
