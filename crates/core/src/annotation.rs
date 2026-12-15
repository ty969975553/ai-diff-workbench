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
    author: Actor,
    created_at: Timestamp,
    edited_at: Option<Timestamp>,
    status: AnnotationStatus,
    stale: bool,
    replies: Vec<Reply>,
    assessments: Vec<AiAssessment>,
    human_decision: Option<HumanDecision>,
    implementation_status: ImplementationStatus,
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
        Ok(Self {
            id: AnnotationId::new(),
            session_id,
            version_id,
            target,
            body: body.into(),
            author: author.clone(),
            created_at: at,
            edited_at: None,
            status: AnnotationStatus::Created,
            stale: false,
            replies: Vec::new(),
            assessments: Vec::new(),
            human_decision: None,
            implementation_status: ImplementationStatus::NotStarted,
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

    /// 添加一条 AI 评估（仅 Agent），批注进入 [`AnnotationStatus::Assessed`]。
    ///
    /// 允许从 `Created` / `Assessing` / `Reopened` / `Assessed` / `Decided` 追加；
    /// 新评估总是追加到历史末尾，不覆盖旧评估。若此前人工要求重新评估，本次新评估后人工决策复位为待定。
    pub fn add_assessment(
        &mut self,
        actor: &Actor,
        assessment: AiAssessment,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_agent("add an AI assessment")?;
        if !assessment.assessor.is_agent() {
            return Err(DomainError::ActorNotAllowed {
                actor: assessment.assessor.clone(),
                action: "assess as an AI agent",
            });
        }
        assessment.validate()?;
        let next = AnnotationStatus::Assessed;
        if !matches!(
            self.status,
            AnnotationStatus::Created
                | AnnotationStatus::Assessing
                | AnnotationStatus::Reopened
                | AnnotationStatus::Assessed
                | AnnotationStatus::Decided
        ) {
            return Err(DomainError::InvalidTransition {
                entity: "annotation",
                from: self.status.as_str(),
                to: next.as_str(),
            });
        }
        let verdict = assessment.verdict;
        let confidence = assessment.confidence;
        let from = self.status;
        self.assessments.push(assessment);
        self.status = next;
        if matches!(
            self.human_decision.as_ref().map(|decision| &decision.kind),
            Some(DecisionKind::RequestReassessment { .. })
        ) {
            self.human_decision = None;
        }
        let details = format!(
            "{} -> {}: verdict={} confidence={confidence:.2} index={}",
            from.as_str(),
            next.as_str(),
            verdict.as_str(),
            self.assessments.len() - 1
        );
        self.push_audit(at, actor, "assessment_added", details);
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
    /// - Override 保留全部原始评估，并在决策中记录人工指令与已确认风险（spec §7.2）。
    pub fn decide(
        &mut self,
        actor: &Actor,
        kind: DecisionKind,
        note: Option<String>,
        at: Timestamp,
    ) -> Result<(), DomainError> {
        actor.require_human("decide the annotation")?;
        if self.assessments.is_empty() {
            return Err(DomainError::MissingAssessment);
        }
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
        self.status = next;
        self.human_decision = Some(HumanDecision {
            kind,
            decided_by: actor.clone(),
            decided_at: at,
            note,
            assessment_index,
        });
        self.push_audit(
            at,
            actor,
            "decision_recorded",
            format!("{} -> {}: {details}", from.as_str(), next.as_str()),
        );
        Ok(())
    }

    /// 人工修改批注正文（仅人工）。
    ///
    /// 记录 `edited_at`，批注回到 [`AnnotationStatus::Created`] 等待重新评估，人工决策复位为待定；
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
        self.body = new_body.into();
        self.edited_at = Some(at);
        self.status = next;
        self.human_decision = None;
        self.push_audit(
            at,
            actor,
            "annotation_edited",
            format!(
                "{} -> {}: body revised, re-assessment required",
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
    /// 只有人工可以调用；Agent 即使完成修改与验证也不能 Resolve（spec §8.3、§20）。
    pub fn resolve(&mut self, actor: &Actor, at: Timestamp) -> Result<(), DomainError> {
        actor.require_human("resolve the annotation")?;
        let implementation_done = matches!(
            self.implementation_status,
            ImplementationStatus::Implemented { .. } | ImplementationStatus::Verified { .. }
        );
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
        self.push_audit(at, actor, "reopened", "resolved -> reopened");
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
