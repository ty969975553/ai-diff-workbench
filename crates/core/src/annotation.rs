//! Annotation：人工批注及其生命周期状态机（spec §5、§7、§8.3、§10、§20）。
//!
//! 四分状态轴在此保持独立：
//! - **AI Assessment**：[`Annotation::assessments`] 只追加、不覆盖历史，AI 驳回不删除批注；
//! - **Human Decision**：[`Annotation::human_decision`] 只有人工可以写入，Override 保留原始评估；
//! - **Implementation Status**：[`Annotation::implementation_status`] 由修改/验证流程推进；
//! - **Review Approval** 位于 [`crate::ReviewApproval`]，与本结构分开存储。
//!
//! 批注生命周期：`Created -> Assessing -> Assessed -> Decided -> Modifying -> Verifying
//! -> Resolved | Reopened`。只有人工可以决策、Override、Resolve、Reopen；Agent 可以添加评估、
//! 回复与实现状态更新，但永远不能 Resolve。每次状态转换都追加一条 [`AuditEvent`]。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::anchor::CodeAnchor;
use crate::assessment::{AiAssessment, AssessmentVerdict};
use crate::audit::AuditEvent;
use crate::authorization::SessionAuthorization;
use crate::decision::{DecisionKind, HumanDecision};
use crate::error::DomainError;
use crate::ids::{AnnotationId, SessionId, VersionId};
use crate::implementation::ImplementationStatus;
use crate::time::Timestamp;

/// 批注目标：行、多行范围、代码选区、文件或全局。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnnotationTarget {
    /// 行级批注。
    Line {
        /// 代码锚点。
        anchor: CodeAnchor,
    },
    /// 多行范围批注。
    Range {
        /// 代码锚点。
        anchor: CodeAnchor,
    },
    /// 代码选区批注。
    Selection {
        /// 代码锚点。
        anchor: CodeAnchor,
    },
    /// 文件级批注。
    File {
        /// 文件相对路径。
        file: String,
    },
    /// 全局 Review 意见。
    Global,
}

impl AnnotationTarget {
    /// 返回代码锚点（File / Global 批注没有锚点）。
    pub fn anchor(&self) -> Option<&CodeAnchor> {
        match self {
            Self::Line { anchor } | Self::Range { anchor } | Self::Selection { anchor } => {
                Some(anchor)
            }
            Self::File { .. } | Self::Global => None,
        }
    }

    /// 返回目标文件路径（Global 批注没有文件）。
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Line { anchor } | Self::Range { anchor } | Self::Selection { anchor } => {
                Some(&anchor.file)
            }
            Self::File { file } => Some(file),
            Self::Global => None,
        }
    }

    /// 目标类型标识（`line` / `range` / `selection` / `file` / `global`）。
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Line { .. } => "line",
            Self::Range { .. } => "range",
            Self::Selection { .. } => "selection",
            Self::File { .. } => "file",
            Self::Global => "global",
        }
    }
}

/// 批注生命周期状态（spec §5.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationStatus {
    /// 已创建，等待 AI 评估。
    Created,
    /// AI 正在评估。
    Assessing,
    /// AI 已完成评估，等待人工决策。
    Assessed,
    /// 人工已作出决策。
    Decided,
    /// AI 正在按决策修改目标版本。
    Modifying,
    /// 修改已实现，等待验证与人工确认。
    Verifying,
    /// 人工确认已解决。
    Resolved,
    /// 人工重新打开。
    Reopened,
}

impl AnnotationStatus {
    /// 稳定的小写标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Assessing => "assessing",
            Self::Assessed => "assessed",
            Self::Decided => "decided",
            Self::Modifying => "modifying",
            Self::Verifying => "verifying",
            Self::Resolved => "resolved",
            Self::Reopened => "reopened",
        }
    }
}

impl std::fmt::Display for AnnotationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 批注下的一条回复/对话（不改变任何状态轴，docs/AI-REVIEW-POLICY.md §9.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// 回复者（人工或 AI Agent）。
    pub author: Actor,
    /// 回复正文。
    pub body: String,
    /// 回复时间（UTC）。
    pub created_at: Timestamp,
}

/// 批注正文的一次修订记录（原始正文与每次编辑后的正文均保留）。
///
/// 第一条为创建时的原始正文（`author` 为批注创建者、`created_at` 为创建时间），
/// 之后每次 [`Annotation::edit_body`] 按顺序追加一条，记录新正文、编辑者与编辑时间，
/// 并保留编辑前的生命周期状态与人工决策，确保正文历史可追溯（spec §20.9）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnotationRevision {
    /// 该修订的批注正文。
    pub body: String,
    /// 撰写该修订正文的作者（原始正文为批注创建者，修改后为编辑人）。
    pub author: Actor,
    /// 该修订写入时间（UTC）。
    pub created_at: Timestamp,
    /// 该修订形成前的生命周期状态。
    pub status_before: AnnotationStatus,
    /// 该修订形成前的人工决策（若有）。
    #[serde(default)]
    pub previous_decision: Option<HumanDecision>,
}

/// 一条修改记录（spec §5.2：批注包含修改记录）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModificationRecord {
    /// 记录时间（UTC）。
    pub at: Timestamp,
    /// 操作者。
    pub actor: Actor,
    /// 关联的版本（若有）。
    #[serde(default)]
    pub version_id: Option<VersionId>,
    /// 修改摘要。
    pub summary: String,
    /// 涉及的文件相对路径。
    #[serde(default)]
    pub files: Vec<String>,
}

impl ModificationRecord {
    /// 创建一条修改记录。
    pub fn new(
        at: Timestamp,
        actor: &Actor,
        version_id: Option<VersionId>,
        summary: impl Into<String>,
        files: Vec<String>,
    ) -> Self {
        Self {
            at,
            actor: actor.clone(),
            version_id,
            summary: summary.into(),
            files,
        }
    }
}

/// 人工批注及其四条独立状态轴中的批注级三条（AI 评估、人工决策、实现状态）。
///
/// 字段私有以保证状态机不变量；持久层通过 serde JSON 往返恢复完整状态，
/// 状态转换必须通过方法执行并自动记录审计事件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    id: AnnotationId,
    session_id: SessionId,
    version_id: VersionId,
    target: AnnotationTarget,
    body: String,
    #[serde(default)]
    body_revisions: Vec<AnnotationRevision>,
    author: Actor,
    created_at: Timestamp,
    edited_at: Option<Timestamp>,
    status: AnnotationStatus,
    stale: bool,
    replies: Vec<Reply>,
    assessments: Vec<AiAssessment>,
    human_decision: Option<HumanDecision>,
    implementation_status: ImplementationStatus,
    /// 人工决策版本计数：每次 [`Annotation::decide`] 递增，用于判断实现状态是否属于最新决策。
    #[serde(default)]
    decision_revision: u64,
    /// 产生当前 `Implemented` / `Verified` 实现状态时所对应的人工决策版本。
    #[serde(default)]
    implementation_decision_revision: Option<u64>,
    modifications: Vec<ModificationRecord>,
    audit: Vec<AuditEvent>,
}

impl Annotation {
    /// 创建批注（只有人工可以创建，spec §5、docs/AI-REVIEW-POLICY.md §3）。
    ///
    /// 初始状态为 [`AnnotationStatus::Created`]，并写入一条 `created` 审计事件。
    pub fn new(
        session_id: SessionId,
        version_id: VersionId,
        target: AnnotationTarget,
        body: impl Into<String>,
        author: &Actor,
        at: Timestamp,
    ) -> Result<Self, DomainError> {
        author.require_human("create an annotation")?;
        let body = body.into();
        let original_revision = AnnotationRevision {
            body: body.clone(),
            author: author.clone(),
            created_at: at,
            status_before: AnnotationStatus::Created,
            previous_decision: None,
        };
        Ok(Self {
            id: AnnotationId::new(),
            session_id,
            version_id,
            target,
            body,
            body_revisions: vec![original_revision],
            author: author.clone(),
            created_at: at,
            edited_at: None,
            status: AnnotationStatus::Created,
            stale: false,
            replies: Vec::new(),
            assessments: Vec::new(),
            human_decision: None,
            implementation_status: ImplementationStatus::NotStarted,
            decision_revision: 0,
            implementation_decision_revision: None,
            modifications: Vec::new(),
            audit: vec![AuditEvent::new(at, author, "created", "annotation created")],
        })
    }

    /// 批注标识。
    pub const fn id(&self) -> AnnotationId {
        self.id
    }

    /// 所属会话标识。
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// 批注所属版本标识。
    pub const fn version_id(&self) -> VersionId {
        self.version_id
    }

    /// 批注目标。
    pub fn target(&self) -> &AnnotationTarget {
        &self.target
    }

    /// 批注正文。
    pub fn body(&self) -> &str {
        &self.body
    }

    /// 批注正文修订历史（第一条为原始正文，其余按编辑顺序追加，记录作者与时间）。
    pub fn body_revisions(&self) -> &[AnnotationRevision] {
        &self.body_revisions
    }

    /// 原始批注正文（历史缺失时回退为当前正文）。
    pub fn original_body(&self) -> &str {
        self.body_revisions
            .first()
            .map_or(self.body.as_str(), |revision| revision.body.as_str())
    }

    /// 当前正文的修订序号（0 表示仍为原始正文）。
    pub fn current_revision(&self) -> usize {
        self.body_revisions.len().saturating_sub(1)
    }

    /// 批注创建者。
    pub fn author(&self) -> &Actor {
        &self.author
    }

    /// 创建时间（UTC）。
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// 最近一次编辑时间（UTC）。
    pub const fn edited_at(&self) -> Option<Timestamp> {
        self.edited_at
    }

    /// 生命周期状态。
    pub const fn status(&self) -> AnnotationStatus {
        self.status
    }

    /// 锚点是否已失效（Stale）。
    pub const fn is_stale(&self) -> bool {
        self.stale
    }

    /// 回复列表。
    pub fn replies(&self) -> &[Reply] {
        &self.replies
    }

    /// AI 评估历史（只追加，旧评估保留）。
    pub fn assessments(&self) -> &[AiAssessment] {
        &self.assessments
    }

    /// 最近一次 AI 评估。
    pub fn latest_assessment(&self) -> Option<&AiAssessment> {
        self.assessments.last()
    }

    /// 人工决策（待人工决策时为 `None`）。
    pub fn human_decision(&self) -> Option<&HumanDecision> {
        self.human_decision.as_ref()
    }

    /// 人工决策所引用的那次 AI 评估（按 `assessment_index` 查找）。
    pub fn decision_assessment(&self) -> Option<&AiAssessment> {
        let index = self.human_decision.as_ref()?.assessment_index?;
        self.assessments.get(index)
    }

    /// 实现状态。
    pub fn implementation_status(&self) -> &ImplementationStatus {
        &self.implementation_status
    }

    /// 修改记录列表。
    pub fn modifications(&self) -> &[ModificationRecord] {
        &self.modifications
    }

    /// 审计事件列表（按发生顺序）。
    pub fn audit(&self) -> &[AuditEvent] {
        &self.audit
    }

    /// 批注是否已由人工确认解决。
    pub const fn is_resolved(&self) -> bool {
        matches!(self.status, AnnotationStatus::Resolved)
    }

    /// 开始 AI 评估：`Created | Reopened -> Assessing`（仅 Agent）。
    pub fn start_assessment(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_agent("start an assessment")?;
        let next = AnnotationStatus::Assessing;
        if !matches!(
            self.status,
            AnnotationStatus::Created | AnnotationStatus::Reopened
        ) {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: next.as_str(),
            });
        }
        let from = self.status;
        self.status = next;
        self.push_audit(
            at,
            actor,
            "assessment_started",
            format!("{} -> {}", from.as_str(), next.as_str()),
        );
        Ok(())
    }

    /// 当前批注是否允许追加新的 AI 评估。
    ///
    /// 规则（docs/AI-REVIEW-POLICY.md §11.1、P-08）：人工已经明确确认指令（`AgreeWithAi` /
    /// `Override`）后，AI 不得再追加评估来改写生命周期或绕过人工指令；只有人工尚未决策、
    /// 明确要求重新评估、修改批注（`EditAnnotation`）或暂不处理（`Defer`，新评估仅作为历史
    /// 记录）时才允许追加。
    pub fn can_accept_new_assessment(&self) -> bool {
        if !matches!(
            self.status,
            AnnotationStatus::Created
                | AnnotationStatus::Assessing
                | AnnotationStatus::Reopened
                | AnnotationStatus::Assessed
                | AnnotationStatus::Decided
        ) {
            return false;
        }
        !matches!(
            self.human_decision.as_ref().map(|decision| &decision.kind),
            Some(DecisionKind::AgreeWithAi | DecisionKind::Override { .. })
        )
    }

    /// 添加一条 AI 评估（仅 Agent），批注进入 [`AnnotationStatus::Assessed`]。
    ///
    /// 默认按“必须人工确认”的 Session 授权策略执行（等价于
    /// [`Annotation::add_assessment_with_authorization`] 传入默认策略）。详见后者。
    pub fn add_assessment(
        &mut self,
        actor: &Actor,
        assessment: AiAssessment,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        self.add_assessment_with_authorization(
            actor,
            assessment,
            at,
            &SessionAuthorization::HumanConfirmationRequired,
        )
    }

    /// 按 Session 授权策略添加一条 AI 评估（仅 Agent）。
    ///
    /// - 新评估总是追加到历史末尾，不覆盖旧评估；
    /// - 人工已作出 `AgreeWithAi` / `Override` 确认后拒绝追加（[`DomainError::InvalidTransition`]），
    ///   生命周期与人工决策保持不变；`Modifying` / `Verifying` / `Resolved` 同样拒绝；
    /// - 人工要求重新评估（`RequestReassessment`）或修改批注（`EditAnnotation`）后，新评估使批注
    ///   进入 `Assessed` 并清除对应待定决策；`Defer` 后追加的评估仅记录历史，保持 `Decided`
    ///   生命周期与 `Defer` 决策不变（不翻转、不脱离人工决策）；
    /// - `requires_human_decision = false` 仅允许 `accepted` 且被 [`SessionAuthorization`]
    ///   显式授权自动执行该批注，否则返回 [`DomainError::InvalidDecision`]（spec §6.2 A）。
    pub fn add_assessment_with_authorization(
        &mut self,
        actor: &Actor,
        assessment: AiAssessment,
        at: Timestamp,
        authorization: &SessionAuthorization,
    ) -> Result<(), DomainError> {
        actor.require_agent("add an AI assessment")?;
        if !assessment.assessor.is_agent() {
            return Err(DomainError::ActorNotAllowed {
                actor: assessment.assessor.clone(),
                action: "assess as an AI agent",
            });
        }
        assessment.validate()?;
        self.validate_assessment_authorization(&assessment, authorization)?;
        if !self.can_accept_new_assessment() {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: AnnotationStatus::Assessed.as_str(),
            });
        }
        let from = self.status;
        let verdict = assessment.verdict;
        let confidence = assessment.confidence;
        let history_only = self.status == AnnotationStatus::Decided;
        self.assessments.push(assessment);
        if !history_only {
            self.status = AnnotationStatus::Assessed;
            if matches!(
                self.human_decision.as_ref().map(|decision| &decision.kind),
                Some(DecisionKind::RequestReassessment { .. } | DecisionKind::EditAnnotation)
            ) {
                self.human_decision = None;
            }
        }
        let next = self.status;
        let suffix = if history_only {
            "; recorded as assessment history, decision and lifecycle preserved"
        } else {
            ""
        };
        let details = format!(
            "{} -> {}: verdict={} confidence={confidence:.2} index={}{suffix}",
            from.as_str(),
            next.as_str(),
            verdict.as_str(),
            self.assessments.len() - 1
        );
        self.push_audit(at, actor, "assessment_added", details);
        Ok(())
    }

    fn validate_assessment_authorization(
        &self,
        assessment: &AiAssessment,
        authorization: &SessionAuthorization,
    ) -> Result<(), DomainError> {
        if assessment.requires_human_decision {
            return Ok(());
        }
        if assessment.verdict != AssessmentVerdict::Accepted {
            return Err(DomainError::InvalidDecision(
                "only an accepted assessment may set requires_human_decision=false".to_owned(),
            ));
        }
        if !authorization.allows_auto_execution(self.id) {
            return Err(DomainError::InvalidDecision(
                "requires_human_decision=false requires explicit session authorization for this annotation"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// 记录人工决策（仅人工）。
    ///
    /// - 需要已有至少一条 AI 评估；
    /// - `AgreeWithAi` / `Override` / `Defer` 进入 [`AnnotationStatus::Decided`]；
    /// - `RequestReassessment` 进入 [`AnnotationStatus::Assessing`]，等待新评估；
    /// - `EditAnnotation` 进入 [`AnnotationStatus::Created`]；
    /// - `AgreeWithAi` / `Override` / `Defer` 只允许在 `Assessed` / `Decided` / `Reopened` 状态作出；
    ///   `RequestReassessment` 额外允许在 `Modifying` / `Verifying` 状态作出；
    /// - Override 保留全部原始评估，并在决策中记录人工指令与已确认风险（spec §7.2）；
    ///   空指令、空问题或未确认被覆盖评估列出的风险会被拒绝（[`DecisionKind::validate_for`]）；
    /// - 每次新决策都会递增决策版本并重置实现状态轴，使旧实现不能作为新决策的完成依据。
    pub fn decide(
        &mut self,
        actor: &Actor,
        kind: DecisionKind,
        note: Option<String>,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_human("decide the annotation")?;
        let latest = self
            .assessments
            .last()
            .ok_or(DomainError::MissingAssessment)?;
        kind.validate_for(latest)?;
        let next = status_after_decision(&kind);
        let allowed = match self.status {
            AnnotationStatus::Assessed | AnnotationStatus::Decided | AnnotationStatus::Reopened => {
                true
            }
            AnnotationStatus::Modifying | AnnotationStatus::Verifying => {
                matches!(&kind, DecisionKind::RequestReassessment { .. })
            }
            AnnotationStatus::Created
            | AnnotationStatus::Assessing
            | AnnotationStatus::Resolved => false,
        };
        if !allowed {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: next.as_str(),
            });
        }
        let details = describe_decision(&kind);
        let assessment_index = Some(self.assessments.len() - 1);
        let from = self.status;
        let from_impl = self.implementation_status.as_str();
        let reset_impl = self.reset_implementation_for_new_decision();
        self.decision_revision = self.decision_revision.saturating_add(1);
        self.status = next;
        self.human_decision = Some(HumanDecision {
            kind,
            decided_by: actor.clone(),
            decided_at: at,
            note,
            assessment_index,
        });
        let reset_note = if reset_impl {
            format!("; implementation reset from {from_impl}")
        } else {
            String::new()
        };
        self.push_audit(
            at,
            actor,
            "decision_recorded",
            format!(
                "{} -> {}: {details}{reset_note}",
                from.as_str(),
                next.as_str()
            ),
        );
        Ok(())
    }

    /// 人工修改批注正文（仅人工）。
    ///
    /// 记录 `edited_at`，追加一条 [`AnnotationRevision`]（保留原始正文与每次编辑的作者/时间），
    /// 批注回到 [`AnnotationStatus::Created`] 等待重新评估，人工决策复位为待定并重置实现状态轴；
    /// AI 评估历史保留。已解决批注需先 [`Annotation::reopen`]。
    pub fn edit_body(
        &mut self,
        actor: &Actor,
        new_body: impl Into<String>,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_human("edit the annotation")?;
        let next = AnnotationStatus::Created;
        if self.status == AnnotationStatus::Resolved {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: next.as_str(),
            });
        }
        let from = self.status;
        self.ensure_original_revision();
        let previous_decision = self.human_decision.clone();
        let new_body = new_body.into();
        let revision_index = self.body_revisions.len();
        self.body_revisions.push(AnnotationRevision {
            body: new_body.clone(),
            author: actor.clone(),
            created_at: at,
            status_before: from,
            previous_decision,
        });
        self.body = new_body;
        self.edited_at = Some(at);
        self.status = next;
        self.human_decision = None;
        self.reset_implementation_for_new_decision();
        self.push_audit(
            at,
            actor,
            "annotation_edited",
            format!(
                "{} -> {}: body revised to revision #{revision_index} (original body retained), re-assessment required",
                from.as_str(),
                next.as_str()
            ),
        );
        Ok(())
    }

    /// 添加回复（人工或 Agent；System 不允许）。回复不改变任何状态轴。
    pub fn add_reply(
        &mut self,
        actor: &Actor,
        body: impl Into<String>,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        if actor.is_system() {
            return Err(DomainError::ActorNotAllowed {
                actor: actor.clone(),
                action: "add a reply",
            });
        }
        self.replies.push(Reply {
            author: actor.clone(),
            body: body.into(),
            created_at: at,
        });
        self.push_audit(
            at,
            actor,
            "reply_added",
            format!("reply #{}", self.replies.len()),
        );
        Ok(())
    }

    /// 设置 Stale 标志（由 `rw-annotation` 重定位结果驱动）；值变化时追加审计事件。
    pub fn set_stale(&mut self, stale: bool, actor: &Actor, at: Timestamp) {
        if self.stale == stale {
            return;
        }
        self.stale = stale;
        self.push_audit(at, actor, "stale_changed", format!("stale={stale}"));
    }

    /// 开始修改（便捷方法）：把实现状态推进为 [`ImplementationStatus::InProgress`]。
    pub fn begin_modification(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        self.update_implementation(actor, ImplementationStatus::InProgress, at)
    }

    /// 更新实现状态轴（人工或 Agent；`Skipped` 仅人工可设置）。
    ///
    /// 该操作只改变实现状态轴与生命周期聚合状态（`Modifying` / `Verifying` / `Decided`），
    /// 不会隐式改变人工决策，也不会把批注置为 Resolved。`Implemented` / `Verified` 会追加一条修改记录。
    pub fn update_implementation(
        &mut self,
        actor: &Actor,
        new_status: ImplementationStatus,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        if actor.is_system() {
            return Err(DomainError::ActorNotAllowed {
                actor: actor.clone(),
                action: "update implementation status",
            });
        }
        if matches!(new_status, ImplementationStatus::Skipped { .. }) && !actor.is_human() {
            return Err(DomainError::ActorNotAllowed {
                actor: actor.clone(),
                action: "skip an annotation",
            });
        }
        validate_implementation_transition(&self.implementation_status, &new_status)?;
        if !matches!(
            self.status,
            AnnotationStatus::Decided
                | AnnotationStatus::Modifying
                | AnnotationStatus::Verifying
                | AnnotationStatus::Reopened
        ) {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: AnnotationStatus::Modifying.as_str(),
            });
        }
        let next_lifecycle = match &new_status {
            ImplementationStatus::NotStarted | ImplementationStatus::Skipped { .. } => {
                AnnotationStatus::Decided
            }
            ImplementationStatus::Planned
            | ImplementationStatus::InProgress
            | ImplementationStatus::Failed { .. } => AnnotationStatus::Modifying,
            ImplementationStatus::Implemented { .. } | ImplementationStatus::Verified { .. } => {
                AnnotationStatus::Verifying
            }
        };
        let from_impl = std::mem::replace(&mut self.implementation_status, new_status);
        if matches!(
            self.implementation_status,
            ImplementationStatus::Implemented { .. } | ImplementationStatus::Verified { .. }
        ) {
            self.implementation_decision_revision = Some(self.decision_revision);
        }
        let from_lifecycle = std::mem::replace(&mut self.status, next_lifecycle);
        if let Some(version_id) = self.implementation_status.version_id() {
            let summary = format!(
                "{} in version {version_id}",
                self.implementation_status.as_str()
            );
            self.modifications.push(ModificationRecord {
                at,
                actor: actor.clone(),
                version_id: Some(version_id),
                summary,
                files: Vec::new(),
            });
        }
        let details = format!(
            "implementation {} -> {}; lifecycle {} -> {}",
            from_impl.as_str(),
            self.implementation_status.as_str(),
            from_lifecycle.as_str(),
            next_lifecycle.as_str()
        );
        self.push_audit(at, actor, "implementation_updated", details);
        Ok(())
    }

    /// 人工确认解决批注：`Verifying -> Resolved`（人工确认实现结果），
    /// 或人工接受 AI 驳回 / 暂不处理时从 `Decided -> Resolved`。
    ///
    /// 从 `Decided` 依赖 `Implemented` / `Verified` 解决时，实现状态必须属于当前最新人工决策
    /// （[`Annotation::implementation_matches_current_decision`]）；人工重新评估、修改批注或作出
    /// 新决策后旧实现不再有效（spec §8.3、docs/AI-REVIEW-POLICY.md §11.3）。
    /// 只有人工可以调用；Agent 即使完成修改与验证也不能 Resolve（spec §8.3、§20）。
    pub fn resolve(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_human("resolve the annotation")?;
        let implementation_done = matches!(
            self.implementation_status,
            ImplementationStatus::Implemented { .. } | ImplementationStatus::Verified { .. }
        ) && self.implementation_matches_current_decision();
        let can_resolve = match self.status {
            AnnotationStatus::Verifying => implementation_done,
            AnnotationStatus::Decided => {
                implementation_done
                    || match self.human_decision.as_ref().map(|decision| &decision.kind) {
                        Some(DecisionKind::Defer) => true,
                        Some(DecisionKind::AgreeWithAi) => {
                            let assessment = self
                                .decision_assessment()
                                .or_else(|| self.latest_assessment());
                            matches!(
                                assessment.map(|item| item.verdict),
                                Some(AssessmentVerdict::Rejected)
                            )
                        }
                        _ => false,
                    }
            }
            _ => false,
        };
        if !can_resolve {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: AnnotationStatus::Resolved.as_str(),
            });
        }
        let from = self.status;
        self.status = AnnotationStatus::Resolved;
        self.push_audit(
            at,
            actor,
            "resolved",
            format!("{} -> resolved", from.as_str()),
        );
        Ok(())
    }

    /// 人工重新打开已解决批注：`Resolved -> Reopened`（仅人工）。
    ///
    /// 清空当前人工决策并重置实现状态轴，使重新打开后的批注需要重新评估/决策与实际修改确认。
    pub fn reopen(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_human("reopen the annotation")?;
        if self.status != AnnotationStatus::Resolved {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: AnnotationStatus::Reopened.as_str(),
            });
        }
        self.status = AnnotationStatus::Reopened;
        self.human_decision = None;
        self.reset_implementation_for_new_decision();
        self.push_audit(
            at,
            actor,
            "reopened",
            "resolved -> reopened; human decision and implementation state reset",
        );
        Ok(())
    }

    /// 按重定位结果更新锚定批注的代码锚点（不改变任何状态轴），并追加一条 `anchor_relocated`
    /// 审计事件。
    ///
    /// 仅适用于 `Line` / `Range` / `Selection` 批注；`File` / `Global` 批注没有锚点，返回
    /// [`DomainError::InvalidTransition`]。是否重定位以及何时标记 Stale 由服务层根据
    /// `rw-annotation` 的判定结果决定，本方法只负责替换锚点与记录审计。
    pub fn relocate_anchor(
        &mut self,
        anchor: CodeAnchor,
        actor: &Actor,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        let kind = self.target.kind_name();
        let current = match &mut self.target {
            AnnotationTarget::Line { anchor: current }
            | AnnotationTarget::Range { anchor: current }
            | AnnotationTarget::Selection { anchor: current } => current,
            AnnotationTarget::File { .. } | AnnotationTarget::Global => {
                return Err(DomainError::InvalidTransition {
                    entity: "annotation target",
                    from: kind,
                    to: "anchored",
                });
            }
        };
        let before = format!(
            "{}:{}..{}",
            current.file, current.start_line, current.end_line
        );
        let after = format!("{}:{}..{}", anchor.file, anchor.start_line, anchor.end_line);
        *current = anchor;
        self.push_audit(
            at,
            actor,
            "anchor_relocated",
            format!("{before} -> {after}"),
        );
        Ok(())
    }

    /// 追加一条外部记录的修改记录（不改变状态轴，仅追加记录与审计事件）。
    pub fn add_modification_record(&mut self, record: ModificationRecord) {
        let at = record.at;
        let actor = record.actor.clone();
        let summary = record.summary.clone();
        self.modifications.push(record);
        self.push_audit(at, &actor, "modification_recorded", summary);
    }

    /// 当前的 `Implemented` / `Verified` 实现状态是否属于最新一次人工决策。
    ///
    /// 人工作出新决策、请求重新评估、修改批注或重新打开后，旧实现记录不再匹配，
    /// 因而不能作为新决策的 Resolve 依据。
    pub fn implementation_matches_current_decision(&self) -> bool {
        match self.implementation_decision_revision {
            Some(revision) => revision == self.decision_revision,
            // 兼容引入决策版本前的持久化数据：仅在没有决策版本时视为匹配。
            None => self.decision_revision == 0,
        }
    }

    fn ensure_original_revision(&mut self) {
        if !self.body_revisions.is_empty() {
            return;
        }
        // 兼容引入修订历史前持久化的批注：首次编辑前先补录原始正文。
        self.body_revisions.push(AnnotationRevision {
            body: self.body.clone(),
            author: self.author.clone(),
            created_at: self.created_at,
            status_before: AnnotationStatus::Created,
            previous_decision: None,
        });
    }

    /// 重置实现状态轴；返回是否确实有非 `NotStarted` 状态被重置。
    fn reset_implementation_for_new_decision(&mut self) -> bool {
        let had_implementation =
            !matches!(self.implementation_status, ImplementationStatus::NotStarted);
        self.implementation_status = ImplementationStatus::NotStarted;
        self.implementation_decision_revision = None;
        had_implementation
    }

    fn push_audit(
        &mut self,
        at: Timestamp,
        actor: &Actor,
        action: &str,
        details: impl Into<String>,
    ) {
        self.audit.push(AuditEvent::new(at, actor, action, details));
    }
}

fn status_after_decision(kind: &DecisionKind) -> AnnotationStatus {
    match kind {
        DecisionKind::AgreeWithAi | DecisionKind::Override { .. } | DecisionKind::Defer => {
            AnnotationStatus::Decided
        }
        DecisionKind::RequestReassessment { .. } => AnnotationStatus::Assessing,
        DecisionKind::EditAnnotation => AnnotationStatus::Created,
    }
}

fn describe_decision(kind: &DecisionKind) -> String {
    match kind {
        DecisionKind::AgreeWithAi => "agree with AI".to_owned(),
        DecisionKind::Override {
            instruction,
            risks_acknowledged,
        } => format!(
            "override: {instruction} (risks acknowledged: {})",
            risks_acknowledged.len()
        ),
        DecisionKind::RequestReassessment { question } => {
            format!("request reassessment: {question}")
        }
        DecisionKind::EditAnnotation => "edit annotation".to_owned(),
        DecisionKind::Defer => "defer".to_owned(),
    }
}

fn validate_implementation_transition(
    from: &ImplementationStatus,
    to: &ImplementationStatus,
) -> Result<(), DomainError> {
    use ImplementationStatus::{
        Failed, Implemented, InProgress, NotStarted, Planned, Skipped, Verified,
    };
    let allowed = matches!(
        (from, to),
        (
            NotStarted | Planned | InProgress,
            Planned | InProgress | Implemented { .. } | Failed { .. } | Skipped { .. },
        ) | (
            Implemented { .. },
            Implemented { .. } | InProgress | Verified { .. }
        ) | (Verified { .. }, Verified { .. } | InProgress)
            | (
                Failed { .. },
                Planned | InProgress | Failed { .. } | Skipped { .. }
            )
            | (Skipped { .. }, InProgress)
    );
    if !allowed {
        return Err(DomainError::InvalidTransition {
            entity: "implementation",
            from: from.as_str(),
            to: to.as_str(),
        });
    }
    if let (
        Implemented {
            version_id: implemented,
        },
        Verified {
            version_id: verified,
        },
    ) = (from, to)
        && implemented != verified
    {
        return Err(DomainError::InvalidTransition {
            entity: "implementation",
            from: "implemented",
            to: "verified",
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::Actor;
    use crate::anchor::AnchorSide;
    use crate::assessment::{Evidence, EvidenceKind};

    fn ts(millis: i64) -> Timestamp {
        Timestamp::from_unix_millis(millis)
    }

    fn anchor(version_id: VersionId) -> CodeAnchor {
        CodeAnchor {
            file: "src/lib.rs".to_owned(),
            side: AnchorSide::Version,
            start_line: 10,
            end_line: 10,
            original_line: 10,
            selected_text: "let x = 1;".to_owned(),
            content_hash: "h1".to_owned(),
            context_hash: "h2".to_owned(),
            blob_hash: "h3".to_owned(),
            version_id,
        }
    }

    fn new_annotation() -> Annotation {
        let version_id = VersionId::new();
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::Line {
                anchor: anchor(version_id),
            },
            "这里应该使用同步调用",
            &Actor::human("alice"),
            ts(1),
        )
        .unwrap()
    }

    fn assessment(verdict: AssessmentVerdict) -> AiAssessment {
        AiAssessment {
            verdict,
            confidence: 0.9,
            intent: "简化网络请求结果处理".to_owned(),
            reasoning_summary: "当前函数运行在 UI 主线程".to_owned(),
            evidence: vec![Evidence {
                file: "src/lib.rs".to_owned(),
                start_line: 10,
                end_line: 10,
                description: "调用发生在 UI 线程".to_owned(),
                kind: EvidenceKind::Fact,
            }],
            risks: vec!["同步请求可能阻塞界面".to_owned()],
            alternative: match verdict {
                AssessmentVerdict::PartiallyAccepted => Some("保留异步接口，简化回调".to_owned()),
                _ => None,
            },
            questions: if verdict == AssessmentVerdict::NeedClarification {
                vec!["具体是哪一个调用？".to_owned()]
            } else {
                Vec::new()
            },
            requires_human_decision: true,
            assessed_at: ts(2),
            assessor: Actor::agent("reviewer", Some("run-1".to_owned())),
        }
    }

    fn assessed(verdict: AssessmentVerdict) -> Annotation {
        let agent = Actor::agent("reviewer", None);
        let mut annotation = new_annotation();
        annotation.start_assessment(&agent, ts(2)).unwrap();
        annotation
            .add_assessment(&agent, assessment(verdict), ts(2))
            .unwrap();
        annotation
    }

    #[test]
    fn creation_requires_human_and_ai_cannot_decide_or_resolve() {
        let agent = Actor::agent("reviewer", None);
        let version_id = VersionId::new();
        assert!(matches!(
            Annotation::new(
                SessionId::new(),
                version_id,
                AnnotationTarget::Global,
                "x",
                &agent,
                ts(1)
            ),
            Err(DomainError::ActorNotAllowed { .. })
        ));

        let mut annotation = assessed(AssessmentVerdict::Accepted);
        assert_eq!(annotation.status(), AnnotationStatus::Assessed);
        assert_eq!(annotation.assessments().len(), 1);
        assert!(matches!(
            annotation.decide(&agent, DecisionKind::AgreeWithAi, None, ts(3)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        assert!(matches!(
            annotation.resolve(&agent, ts(4)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        // AI 无法越过人工决策直接修改实现状态。
        assert!(
            annotation
                .update_implementation(&agent, ImplementationStatus::InProgress, ts(4))
                .is_err()
        );
        assert!(!annotation.is_resolved());
    }

    #[test]
    fn override_preserves_original_assessment_and_records_risks() {
        let agent = Actor::agent("reviewer", None);
        let alice = Actor::human("alice");
        let mut annotation = assessed(AssessmentVerdict::Rejected);
        let original = annotation.assessments()[0].clone();
        assert_eq!(annotation.status(), AnnotationStatus::Assessed);

        annotation
            .decide(
                &alice,
                DecisionKind::Override {
                    instruction: "仍然改为同步调用".to_owned(),
                    risks_acknowledged: vec!["UI 阻塞风险".to_owned()],
                },
                Some("已评估影响".to_owned()),
                ts(3),
            )
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Decided);
        // AI 驳回没有删除批注，也未改写原始评估。
        assert_eq!(annotation.assessments().len(), 1);
        assert_eq!(annotation.assessments()[0], original);
        let decision = annotation.human_decision().unwrap();
        assert_eq!(
            decision.kind,
            DecisionKind::Override {
                instruction: "仍然改为同步调用".to_owned(),
                risks_acknowledged: vec!["UI 阻塞风险".to_owned()],
            }
        );
        assert_eq!(decision.assessment_index, Some(0));
        assert_eq!(decision.decided_by, alice);
        // 申请重新评估与驳回都保留。
        assert!(matches!(
            annotation.decide(&alice, DecisionKind::Defer, None, ts(4)),
            Ok(())
        ));
        assert_eq!(annotation.assessments().len(), 1);
        assert_eq!(annotation.status(), AnnotationStatus::Decided);
        let _ = agent;
    }

    #[test]
    fn rejected_assessment_keeps_annotation_and_human_can_accept_it() {
        let alice = Actor::human("alice");
        let mut annotation = assessed(AssessmentVerdict::Rejected);
        assert_eq!(annotation.assessments().len(), 1);
        assert_eq!(annotation.status(), AnnotationStatus::Assessed);
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, ts(3))
            .unwrap();
        annotation.resolve(&alice, ts(4)).unwrap();
        assert!(annotation.is_resolved());
        assert_eq!(annotation.assessments().len(), 1);
        assert_eq!(annotation.status(), AnnotationStatus::Resolved);
    }

    #[test]
    fn resolution_requires_human_after_implementation_and_reopen_is_human_only() {
        let agent = Actor::agent("coder", None);
        let alice = Actor::human("alice");
        let version_id = VersionId::new();
        let mut annotation = assessed(AssessmentVerdict::Accepted);
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, ts(3))
            .unwrap();
        // 只同意不等于已解决。
        assert!(annotation.resolve(&alice, ts(4)).is_err());

        annotation.begin_modification(&agent, ts(4)).unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Modifying);
        annotation
            .update_implementation(
                &agent,
                ImplementationStatus::Implemented { version_id },
                ts(5),
            )
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Verifying);
        assert_eq!(annotation.modifications().len(), 1);

        // AI 不能在验证通过后自行 Resolve。
        assert!(matches!(
            annotation.resolve(&agent, ts(6)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        annotation
            .update_implementation(&agent, ImplementationStatus::Verified { version_id }, ts(6))
            .unwrap();
        assert!(matches!(
            annotation.resolve(&agent, ts(7)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        annotation.resolve(&alice, ts(7)).unwrap();
        assert!(annotation.is_resolved());

        assert!(matches!(
            annotation.reopen(&agent, ts(8)),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        annotation.reopen(&alice, ts(8)).unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Reopened);
    }

    #[test]
    fn defer_can_be_resolved_and_reassessment_loops_through_agent() {
        let agent = Actor::agent("reviewer", None);
        let alice = Actor::human("alice");
        let mut annotation = assessed(AssessmentVerdict::NeedClarification);
        annotation
            .decide(
                &alice,
                DecisionKind::RequestReassessment {
                    question: "请结合调用方说明".to_owned(),
                },
                None,
                ts(3),
            )
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Assessing);
        annotation
            .add_assessment(&agent, assessment(AssessmentVerdict::Accepted), ts(4))
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Assessed);
        assert!(annotation.human_decision().is_none());
        assert_eq!(annotation.assessments().len(), 2);

        annotation
            .decide(&alice, DecisionKind::Defer, None, ts(5))
            .unwrap();
        annotation.resolve(&alice, ts(6)).unwrap();
        assert!(annotation.is_resolved());

        // 每次转换都写入审计事件。
        let actions: Vec<&str> = annotation
            .audit()
            .iter()
            .map(|event| event.action.as_str())
            .collect();
        assert!(actions.contains(&"created"));
        assert!(actions.contains(&"decision_recorded"));
        assert!(actions.contains(&"assessment_added"));
        assert!(actions.contains(&"resolved"));
    }

    #[test]
    fn rm_04_assessment_rejected_after_confirmed_human_decision() {
        let agent = Actor::agent("reviewer", None);
        let alice = Actor::human("alice");

        // Override 已确认人工指令：后续 AI 评估不得翻转生命周期或脱离人工决策。
        let mut overridden = assessed(AssessmentVerdict::Rejected);
        overridden
            .decide(
                &alice,
                DecisionKind::Override {
                    instruction: "按人工指令执行".to_owned(),
                    risks_acknowledged: vec!["同步请求可能阻塞界面".to_owned()],
                },
                None,
                ts(3),
            )
            .unwrap();
        let decision = overridden.human_decision().cloned();
        assert!(matches!(
            overridden.add_assessment(&agent, assessment(AssessmentVerdict::Accepted), ts(4)),
            Err(DomainError::InvalidTransition { .. })
        ));
        assert_eq!(overridden.status(), AnnotationStatus::Decided);
        assert_eq!(overridden.human_decision().cloned(), decision);
        assert_eq!(overridden.assessments().len(), 1);

        // AgreeWithAi 同样受保护。
        let mut agreed = assessed(AssessmentVerdict::Accepted);
        agreed
            .decide(&alice, DecisionKind::AgreeWithAi, None, ts(3))
            .unwrap();
        assert!(matches!(
            agreed.add_assessment(&agent, assessment(AssessmentVerdict::Rejected), ts(4)),
            Err(DomainError::InvalidTransition { .. })
        ));
        assert_eq!(agreed.status(), AnnotationStatus::Decided);
        assert_eq!(agreed.assessments().len(), 1);

        // Defer 后新评估只作为历史记录，保持 Decided 与 Defer 决策不变。
        let mut deferred = assessed(AssessmentVerdict::Accepted);
        deferred
            .decide(&alice, DecisionKind::Defer, None, ts(3))
            .unwrap();
        deferred
            .add_assessment(&agent, assessment(AssessmentVerdict::Rejected), ts(4))
            .unwrap();
        assert_eq!(deferred.status(), AnnotationStatus::Decided);
        assert!(matches!(
            deferred.human_decision().map(|decision| &decision.kind),
            Some(DecisionKind::Defer)
        ));
        assert_eq!(deferred.assessments().len(), 2);
    }

    #[test]
    fn rm_07_override_requires_instruction_and_risk_acknowledgement() {
        let alice = Actor::human("alice");
        let mut annotation = assessed(AssessmentVerdict::Rejected);
        assert!(matches!(
            annotation.decide(
                &alice,
                DecisionKind::Override {
                    instruction: "   ".to_owned(),
                    risks_acknowledged: vec!["同步请求可能阻塞界面".to_owned()],
                },
                None,
                ts(3),
            ),
            Err(DomainError::InvalidDecision(_))
        ));
        assert_eq!(annotation.status(), AnnotationStatus::Assessed);
        assert!(annotation.human_decision().is_none());

        // 评估列出了风险，必须显式确认至少一条风险。
        assert!(matches!(
            annotation.decide(
                &alice,
                DecisionKind::Override {
                    instruction: "仍然按批注执行".to_owned(),
                    risks_acknowledged: Vec::new(),
                },
                None,
                ts(3),
            ),
            Err(DomainError::InvalidDecision(_))
        ));
        assert!(matches!(
            annotation.decide(
                &alice,
                DecisionKind::Override {
                    instruction: "仍然按批注执行".to_owned(),
                    risks_acknowledged: vec!["  ".to_owned()],
                },
                None,
                ts(3),
            ),
            Err(DomainError::InvalidDecision(_))
        ));
        assert!(matches!(
            annotation.decide(
                &alice,
                DecisionKind::RequestReassessment {
                    question: "  ".to_owned()
                },
                None,
                ts(3),
            ),
            Err(DomainError::InvalidDecision(_))
        ));
        annotation
            .decide(
                &alice,
                DecisionKind::Override {
                    instruction: "仍然按批注执行".to_owned(),
                    risks_acknowledged: vec!["同步请求可能阻塞界面".to_owned()],
                },
                None,
                ts(3),
            )
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Decided);
    }

    #[test]
    fn rm_08_resolve_rejects_stale_implementation_after_reassessment_and_override() {
        let agent = Actor::agent("coder", None);
        let alice = Actor::human("alice");
        let first_version = VersionId::new();
        let second_version = VersionId::new();
        let mut annotation = assessed(AssessmentVerdict::Rejected);
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, ts(3))
            .unwrap();
        annotation
            .update_implementation(
                &agent,
                ImplementationStatus::Implemented {
                    version_id: first_version,
                },
                ts(4),
            )
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Verifying);

        // 要求重新评估：旧实现失效。
        annotation
            .decide(
                &alice,
                DecisionKind::RequestReassessment {
                    question: "请结合新调用方重新评估".to_owned(),
                },
                None,
                ts(5),
            )
            .unwrap();
        assert_eq!(
            annotation.implementation_status(),
            &ImplementationStatus::NotStarted
        );
        annotation
            .add_assessment(&agent, assessment(AssessmentVerdict::Accepted), ts(6))
            .unwrap();
        annotation
            .decide(
                &alice,
                DecisionKind::Override {
                    instruction: "按最新指令修改".to_owned(),
                    risks_acknowledged: vec!["同步请求可能阻塞界面".to_owned()],
                },
                None,
                ts(7),
            )
            .unwrap();
        // 旧实现不能作为新 Override 的解决依据。
        assert!(matches!(
            annotation.resolve(&alice, ts(8)),
            Err(DomainError::InvalidTransition { .. })
        ));
        assert_eq!(annotation.status(), AnnotationStatus::Decided);

        // 按新决策重新实现后，人工才能 Resolve。
        annotation
            .update_implementation(
                &agent,
                ImplementationStatus::Implemented {
                    version_id: second_version,
                },
                ts(9),
            )
            .unwrap();
        annotation.resolve(&alice, ts(10)).unwrap();
        assert!(annotation.is_resolved());
    }

    #[test]
    fn rm_09_edit_body_preserves_revision_history() {
        let alice = Actor::human("alice");
        let agent = Actor::agent("reviewer", None);
        let mut annotation = assessed(AssessmentVerdict::Accepted);
        let original_body = annotation.body().to_owned();
        let original_author = annotation.author().clone();
        let created_at = annotation.created_at();
        annotation
            .decide(&alice, DecisionKind::AgreeWithAi, None, ts(3))
            .unwrap();
        annotation
            .edit_body(&alice, "保留锁并增加注释", ts(4))
            .unwrap();
        assert_eq!(annotation.body(), "保留锁并增加注释");
        assert_eq!(annotation.original_body(), original_body);
        let revisions = annotation.body_revisions();
        assert_eq!(revisions.len(), 2);
        assert_eq!(revisions[0].body, original_body);
        assert_eq!(revisions[0].author, original_author);
        assert_eq!(revisions[0].created_at, created_at);
        assert_eq!(revisions[1].body, "保留锁并增加注释");
        assert_eq!(revisions[1].author, alice);
        assert_eq!(revisions[1].created_at, ts(4));
        assert_eq!(revisions[1].status_before, AnnotationStatus::Decided);
        assert!(revisions[1].previous_decision.is_some());
        let json = serde_json::to_string(&annotation).unwrap();
        assert!(
            json.contains(&original_body),
            "original body retained in JSON"
        );
        assert!(json.contains("保留锁并增加注释"));
        // 编辑后原决策被清除、批注回到待重新评估。
        assert_eq!(annotation.status(), AnnotationStatus::Created);
        assert!(annotation.human_decision().is_none());

        // 新修订可继续评估，且不会改变原始正文历史。
        annotation
            .add_assessment(&agent, assessment(AssessmentVerdict::Accepted), ts(5))
            .unwrap();
        assert_eq!(annotation.original_body(), original_body);
        assert_eq!(annotation.body_revisions().len(), 2);
    }

    #[test]
    fn rm_10_accepted_without_human_decision_requires_explicit_session_authorization() {
        let agent = Actor::agent("reviewer", None);
        let mut no_decision = assessment(AssessmentVerdict::Accepted);
        no_decision.requires_human_decision = false;

        let mut annotation = new_annotation();
        assert!(matches!(
            annotation.add_assessment(&agent, no_decision.clone(), ts(2)),
            Err(DomainError::InvalidDecision(_))
        ));
        assert_eq!(annotation.status(), AnnotationStatus::Created);
        assert!(annotation.assessments().is_empty());

        let mut rejected = assessment(AssessmentVerdict::Rejected);
        rejected.requires_human_decision = false;
        let policy = SessionAuthorization::AutoExecuteAuthorized {
            annotation_ids: vec![annotation.id()],
            authorized_by: Actor::human("alice"),
            authorized_at: ts(2),
        };
        assert!(matches!(
            annotation.add_assessment_with_authorization(&agent, rejected, ts(2), &policy),
            Err(DomainError::InvalidDecision(_))
        ));

        // 仅当 Session 明确授权该批注时才允许 false。
        annotation
            .add_assessment_with_authorization(&agent, no_decision.clone(), ts(2), &policy)
            .unwrap();
        assert_eq!(annotation.status(), AnnotationStatus::Assessed);
        assert!(
            !annotation
                .latest_assessment()
                .unwrap()
                .requires_human_decision
        );

        let other_policy = SessionAuthorization::AutoExecuteAuthorized {
            annotation_ids: vec![AnnotationId::new()],
            authorized_by: Actor::human("alice"),
            authorized_at: ts(2),
        };
        let mut other = new_annotation();
        assert!(matches!(
            other.add_assessment_with_authorization(&agent, no_decision, ts(2), &other_policy),
            Err(DomainError::InvalidDecision(_))
        ));
    }

    #[test]
    fn annotation_serde_roundtrip() {
        let agent = Actor::agent("reviewer", None);
        let alice = Actor::human("alice");
        let mut annotation = assessed(AssessmentVerdict::PartiallyAccepted);
        annotation
            .decide(
                &alice,
                DecisionKind::Override {
                    instruction: "忽略替代方案".to_owned(),
                    risks_acknowledged: vec!["风险一".to_owned()],
                },
                Some("备注".to_owned()),
                ts(3),
            )
            .unwrap();
        annotation.add_reply(&agent, "收到", ts(4)).unwrap();
        annotation.set_stale(true, &agent, ts(5));
        let json = serde_json::to_string(&annotation).unwrap();
        let back: Annotation = serde_json::from_str(&json).unwrap();
        assert_eq!(back, annotation);
        assert!(back.is_stale());
        assert_eq!(back.replies().len(), 1);
        assert_eq!(back.human_decision().unwrap().assessment_index, Some(0));
    }
}
