//! ModificationPlan：AI 修改前计划（spec §8.2）。
//!
//! 计划由人工确认（或按 Session 授权策略自动执行）后才可用于修改；默认任务从已作出人工决策的
//! 批注推导：接受 AI 驳回 -> `Skip`、接受 AI -> `Modify`、部分接受 -> 按 AI 替代方案 `Modify`、
//! Override -> 按人工指令 `Modify`、需要澄清 / 要求重评 -> `Clarify`、暂不处理 -> `Skip`。

use serde::{Deserialize, Serialize};

use crate::actor::Actor;
use crate::annotation::Annotation;
use crate::assessment::AssessmentVerdict;
use crate::decision::DecisionKind;
use crate::error::DomainError;
use crate::ids::{AnnotationId, VersionId};

/// 计划任务的动作（spec §8.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PlanAction {
    /// 按说明修改目标版本。
    Modify,
    /// 跳过该批注并说明原因。
    Skip {
        /// 跳过原因（例如人工接受了 AI 的技术驳回）。
        reason: String,
    },
    /// 需要进一步澄清或重新评估，暂不修改。
    Clarify,
}

impl PlanAction {
    /// 稳定的动作标识。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Modify => "modify",
            Self::Skip { .. } => "skip",
            Self::Clarify => "clarify",
        }
    }
}

/// 修改计划中的一条任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTask {
    /// 对应批注标识。
    pub annotation_id: AnnotationId,
    /// 任务动作。
    pub action: PlanAction,
    /// 任务说明：修改说明、跳过原因或需要澄清的问题。
    pub description: String,
}

impl PlanTask {
    /// 创建修改任务。
    pub fn modify(annotation_id: AnnotationId, description: impl Into<String>) -> Self {
        Self {
            annotation_id,
            action: PlanAction::Modify,
            description: description.into(),
        }
    }

    /// 创建跳过任务。
    pub fn skip(annotation_id: AnnotationId, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            annotation_id,
            action: PlanAction::Skip {
                reason: reason.clone(),
            },
            description: reason,
        }
    }

    /// 创建澄清/重评任务。
    pub fn clarify(annotation_id: AnnotationId, description: impl Into<String>) -> Self {
        Self {
            annotation_id,
            action: PlanAction::Clarify,
            description: description.into(),
        }
    }
}

/// 修改前计划（spec §8.2）。
///
/// 只有人工可以确认计划；`approved_by` 为 `None` 时计划尚未获确认，不得用于修改。
/// 持久层通过 serde JSON 往返恢复完整状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModificationPlan {
    source_version: VersionId,
    target_version: VersionId,
    tasks: Vec<PlanTask>,
    #[serde(default)]
    approved_by: Option<Actor>,
}

impl ModificationPlan {
    /// 创建计划构建器。
    pub fn builder(
        source_version: VersionId,
        target_version: VersionId,
    ) -> ModificationPlanBuilder {
        ModificationPlanBuilder::new(source_version, target_version)
    }

    /// 一步从批注推导默认任务并生成计划（未确认）。
    pub fn from_annotations(
        source_version: VersionId,
        target_version: VersionId,
        annotations: &[Annotation],
    ) -> Result<Self, DomainError> {
        Self::builder(source_version, target_version)
            .derive_from(annotations)?
            .build()
    }

    /// 源版本。
    pub const fn source_version(&self) -> VersionId {
        self.source_version
    }

    /// 目标版本。
    pub const fn target_version(&self) -> VersionId {
        self.target_version
    }

    /// 任务列表。
    pub fn tasks(&self) -> &[PlanTask] {
        &self.tasks
    }

    /// 确认计划的人工操作者；未确认时为 `None`。
    pub fn approved_by(&self) -> Option<&Actor> {
        self.approved_by.as_ref()
    }

    /// 计划是否已获人工确认。
    pub fn is_approved(&self) -> bool {
        self.approved_by.is_some()
    }

    /// 人工确认计划（只有人工可以确认；重复确认被拒绝）。
    pub fn approve(&mut self, actor: &Actor) -> Result<(), DomainError> {
        actor.require_human("approve the modification plan")?;
        if self.approved_by.is_some() {
            return Err(DomainError::InvalidPlan(
                "modification plan is already approved".to_owned(),
            ));
        }
        self.approved_by = Some(actor.clone());
        Ok(())
    }
}

/// [`ModificationPlan`] 的构建器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModificationPlanBuilder {
    source_version: VersionId,
    target_version: VersionId,
    tasks: Vec<PlanTask>,
}

impl ModificationPlanBuilder {
    /// 创建构建器（计划尚未确认）。
    pub fn new(source_version: VersionId, target_version: VersionId) -> Self {
        Self {
            source_version,
            target_version,
            tasks: Vec::new(),
        }
    }

    /// 手动追加一条任务。
    pub fn task(mut self, task: PlanTask) -> Self {
        self.tasks.push(task);
        self
    }

    /// 从批注的人工决策推导默认任务并追加（未作出决策或已解决的批注被忽略）。
    pub fn derive_from(mut self, annotations: &[Annotation]) -> Result<Self, DomainError> {
        for annotation in annotations {
            if let Some(task) = derive_default_task(annotation)? {
                self.tasks.push(task);
            }
        }
        Ok(self)
    }

    /// 生成计划；源版本与目标版本相同则返回 [`DomainError::InvalidPlan`]。
    pub fn build(self) -> Result<ModificationPlan, DomainError> {
        if self.source_version == self.target_version {
            return Err(DomainError::InvalidPlan(
                "source_version and target_version must differ".to_owned(),
            ));
        }
        Ok(ModificationPlan {
            source_version: self.source_version,
            target_version: self.target_version,
            tasks: self.tasks,
            approved_by: None,
        })
    }
}

/// 从单条批注的人工决策与 AI 评估推导默认计划任务（spec §8.2 推导表）。
///
/// - 未作出人工决策的批注：若最近评估为 `Accepted` 且 `requires_human_decision = false`
///   （只有 Session 显式授权自动执行时才可能），按评估意图推导 `Modify`，避免授权批注被静默跳过；
///   否则返回 `Ok(None)`；
/// - 已解决的批注返回 `Ok(None)`；
/// - 接受 AI 的 `Accepted` -> `Modify`（按 AI 理解的意图）；
/// - 接受 AI 的 `PartiallyAccepted` -> `Modify`（按 AI 替代方案；缺失时退回意图）；
/// - 接受 AI 的 `Rejected` -> `Skip`（原因固定为“人工接受了 AI 的技术驳回”）；
/// - 接受 AI 的 `NeedClarification` -> `Clarify`（问题列表）；
/// - `Override` -> `Modify`（按人工最终指令）；
/// - `RequestReassessment` -> `Clarify`（人工的问题）；
/// - `EditAnnotation` -> `Clarify`（批注已改，需重新评估）；
/// - `Defer` -> `Skip`（“人工暂不处理”）。
pub fn derive_default_task(annotation: &Annotation) -> Result<Option<PlanTask>, DomainError> {
    if annotation.is_resolved() {
        return Ok(None);
    }
    let Some(decision) = annotation.human_decision() else {
        return Ok(auto_authorized_task(annotation));
    };
    let task = match &decision.kind {
        DecisionKind::AgreeWithAi => {
            let assessment = annotation
                .decision_assessment()
                .or_else(|| annotation.latest_assessment())
                .ok_or(DomainError::MissingAssessment)?;
            match assessment.verdict {
                AssessmentVerdict::Accepted => {
                    PlanTask::modify(annotation.id(), assessment.intent.clone())
                }
                AssessmentVerdict::PartiallyAccepted => {
                    let description = assessment
                        .alternative
                        .clone()
                        .unwrap_or_else(|| assessment.intent.clone());
                    PlanTask::modify(annotation.id(), description)
                }
                AssessmentVerdict::Rejected => {
                    PlanTask::skip(annotation.id(), "人工接受了 AI 的技术驳回")
                }
                AssessmentVerdict::NeedClarification => {
                    let description = if assessment.questions.is_empty() {
                        "需要澄清".to_owned()
                    } else {
                        assessment.questions.join("；")
                    };
                    PlanTask::clarify(annotation.id(), description)
                }
            }
        }
        DecisionKind::Override { instruction, .. } => {
            PlanTask::modify(annotation.id(), instruction.clone())
        }
        DecisionKind::RequestReassessment { question } => {
            PlanTask::clarify(annotation.id(), question.clone())
        }
        DecisionKind::EditAnnotation => {
            PlanTask::clarify(annotation.id(), "人工修改了批注，需要重新评估")
        }
        DecisionKind::Defer => PlanTask::skip(annotation.id(), "人工暂不处理"),
    };
    Ok(Some(task))
}

fn auto_authorized_task(annotation: &Annotation) -> Option<PlanTask> {
    let assessment = annotation.latest_assessment()?;
    if assessment.requires_human_decision || assessment.verdict != AssessmentVerdict::Accepted {
        return None;
    }
    Some(PlanTask::modify(annotation.id(), assessment.intent.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::Actor;
    use crate::annotation::AnnotationTarget;
    use crate::assessment::AiAssessment;
    use crate::time::Timestamp;

    fn ts(millis: i64) -> Timestamp {
        Timestamp::from_unix_millis(millis)
    }

    fn assessment(verdict: AssessmentVerdict) -> AiAssessment {
        AiAssessment {
            verdict,
            confidence: 0.85,
            intent: "按 AI 意图修改".to_owned(),
            reasoning_summary: "理由".to_owned(),
            evidence: Vec::new(),
            risks: vec!["风险".to_owned()],
            alternative: match verdict {
                AssessmentVerdict::PartiallyAccepted => Some("采用 AI 替代方案".to_owned()),
                _ => None,
            },
            questions: match verdict {
                AssessmentVerdict::NeedClarification => vec!["请说明调用场景".to_owned()],
                _ => Vec::new(),
            },
            requires_human_decision: true,
            assessed_at: ts(2),
            assessor: Actor::agent("reviewer", None),
        }
    }

    fn decided_annotation(verdict: AssessmentVerdict, kind: DecisionKind) -> Annotation {
        let agent = Actor::agent("reviewer", None);
        let alice = Actor::human("alice");
        let mut annotation = Annotation::new(
            crate::SessionId::new(),
            VersionId::new(),
            AnnotationTarget::Global,
            "批注",
            &alice,
            ts(1),
        )
        .unwrap();
        annotation.start_assessment(&agent, ts(2)).unwrap();
        annotation
            .add_assessment(&agent, assessment(verdict), ts(2))
            .unwrap();
        annotation.decide(&alice, kind, None, ts(3)).unwrap();
        annotation
    }

    #[test]
    fn derivation_table_matches_spec() {
        let accepted = decided_annotation(AssessmentVerdict::Accepted, DecisionKind::AgreeWithAi);
        let task = derive_default_task(&accepted).unwrap().unwrap();
        assert_eq!(task.action, PlanAction::Modify);
        assert_eq!(task.description, "按 AI 意图修改");

        let partial = decided_annotation(
            AssessmentVerdict::PartiallyAccepted,
            DecisionKind::AgreeWithAi,
        );
        let task = derive_default_task(&partial).unwrap().unwrap();
        assert_eq!(task.action, PlanAction::Modify);
        assert_eq!(task.description, "采用 AI 替代方案");

        let rejected = decided_annotation(AssessmentVerdict::Rejected, DecisionKind::AgreeWithAi);
        let task = derive_default_task(&rejected).unwrap().unwrap();
        assert_eq!(
            task.action,
            PlanAction::Skip {
                reason: "人工接受了 AI 的技术驳回".to_owned()
            }
        );

        let clarify = decided_annotation(
            AssessmentVerdict::NeedClarification,
            DecisionKind::AgreeWithAi,
        );
        let task = derive_default_task(&clarify).unwrap().unwrap();
        assert_eq!(task.action, PlanAction::Clarify);
        assert_eq!(task.description, "请说明调用场景");

        let overridden = decided_annotation(
            AssessmentVerdict::Rejected,
            DecisionKind::Override {
                instruction: "仍然按原始批注执行".to_owned(),
                risks_acknowledged: vec!["风险一".to_owned()],
            },
        );
        let task = derive_default_task(&overridden).unwrap().unwrap();
        assert_eq!(task.action, PlanAction::Modify);
        assert_eq!(task.description, "仍然按原始批注执行");

        let reassess = decided_annotation(
            AssessmentVerdict::Accepted,
            DecisionKind::RequestReassessment {
                question: "请补充调用链证据".to_owned(),
            },
        );
        let task = derive_default_task(&reassess).unwrap().unwrap();
        assert_eq!(task.action, PlanAction::Clarify);
        assert_eq!(task.description, "请补充调用链证据");

        let deferred = decided_annotation(AssessmentVerdict::Accepted, DecisionKind::Defer);
        let task = derive_default_task(&deferred).unwrap().unwrap();
        assert_eq!(
            task.action,
            PlanAction::Skip {
                reason: "人工暂不处理".to_owned()
            }
        );
    }

    #[test]
    fn rm_10_authorized_auto_execution_assessment_is_not_silently_skipped_by_plan() {
        let alice = Actor::human("alice");
        let agent = Actor::agent("reviewer", None);
        let mut annotation = Annotation::new(
            crate::SessionId::new(),
            VersionId::new(),
            AnnotationTarget::Global,
            "已授权自动执行的批注",
            &alice,
            ts(1),
        )
        .unwrap();
        let mut auto = assessment(AssessmentVerdict::Accepted);
        auto.requires_human_decision = false;
        let policy = crate::SessionAuthorization::AutoExecuteAuthorized {
            annotation_ids: vec![annotation.id()],
            authorized_by: alice,
            authorized_at: ts(2),
        };
        annotation
            .add_assessment_with_authorization(&agent, auto, ts(2), &policy)
            .unwrap();
        let task = derive_default_task(&annotation).unwrap().unwrap();
        assert_eq!(task.action, PlanAction::Modify);
        assert_eq!(task.description, "按 AI 意图修改");
    }

    #[test]
    fn builder_skips_undecided_and_validates_versions() {
        let alice = Actor::human("alice");
        let undecided = Annotation::new(
            crate::SessionId::new(),
            VersionId::new(),
            AnnotationTarget::Global,
            "未决策",
            &alice,
            ts(1),
        )
        .unwrap();
        let decided = decided_annotation(AssessmentVerdict::Accepted, DecisionKind::Defer);
        let source = VersionId::new();
        let target = VersionId::new();
        let plan =
            ModificationPlan::from_annotations(source, target, &[undecided, decided]).unwrap();
        assert_eq!(plan.tasks().len(), 1);
        assert_eq!(plan.source_version(), source);
        assert_eq!(plan.target_version(), target);
        assert!(!plan.is_approved());

        assert!(matches!(
            ModificationPlan::builder(source, source).build(),
            Err(DomainError::InvalidPlan(_))
        ));
    }

    #[test]
    fn plan_approval_is_human_only_and_serde_roundtrips() {
        let plan_annotations = vec![decided_annotation(
            AssessmentVerdict::Accepted,
            DecisionKind::AgreeWithAi,
        )];
        let source = VersionId::new();
        let target = VersionId::new();
        let mut plan =
            ModificationPlan::from_annotations(source, target, &plan_annotations).unwrap();
        let agent = Actor::agent("coder", None);
        let alice = Actor::human("alice");
        assert!(matches!(
            plan.approve(&agent),
            Err(DomainError::ActorNotAllowed { .. })
        ));
        assert!(!plan.is_approved());
        plan.approve(&alice).unwrap();
        assert!(plan.is_approved());
        assert_eq!(plan.approved_by(), Some(&alice));
        assert!(plan.approve(&alice).is_err());

        let json = serde_json::to_string(&plan).unwrap();
        let back: ModificationPlan = serde_json::from_str(&json).unwrap();
        assert_eq!(back, plan);
    }
}
