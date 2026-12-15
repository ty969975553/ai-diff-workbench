//! AI 评估导入、人工决策、批注关系与修改计划（spec 6、7、8.2）。

use rw_ai_review::{
    AnnotationRelation, ValidationReport, detect_relations, parse_assessment_document,
    validate_document,
};
use rw_core::{
    Annotation, AnnotationId, DecisionKind, ModificationPlan, SessionId, Timestamp, VersionId,
};
use rw_persistence::StoredPlan;

use crate::error::{Result, ServiceError};
use crate::service::ReviewService;
use crate::snapshot_source::{SnapshotSource, refs_for_versions};

impl ReviewService {
    /// 导入并校验一份 `rw.assessment/0.1` 评估 JSON。
    ///
    /// 对会话内版本快照构造 `SourceProvider` 校验证据文件与行号；校验报告无论有效与否都会
    /// 返回；仅在 `report.is_valid()` 时把 `document.assessment` 追加到批注（Agent 身份取自
    /// 文档 provenance）。JSON 解析失败返回错误。
    pub fn import_assessment(
        &self,
        session_id: SessionId,
        annotation_id: AnnotationId,
        json: &str,
    ) -> Result<ValidationReport> {
        self.load_session(session_id)?;
        let mut annotation = self.load_annotation_in_session(session_id, annotation_id)?;
        let document = parse_assessment_document(json)?;
        if !document.assessment.assessor.is_agent() {
            return Err(ServiceError::invalid(
                "评估文档的 assessor 必须为 AI Agent（external_agent 或 fixed_case_provider）",
            ));
        }
        let versions = self.inner.store.list_versions_by_session(session_id)?;
        let report = {
            let snapshots = self.snapshots()?;
            let source = SnapshotSource::new(&snapshots, refs_for_versions(&versions));
            validate_document(&document, &annotation, &source)
        };
        if report.is_valid() {
            let actor = document.assessment.assessor.clone();
            annotation.add_assessment(&actor, document.assessment, Timestamp::now())?;
            self.inner.store.update_annotation(&annotation)?;
        }
        Ok(report)
    }

    /// 人工记录对批注的决策（同意 / Override / 要求重评 / 修改批注 / 暂不处理）。
    pub fn record_decision(
        &self,
        annotation_id: AnnotationId,
        kind: DecisionKind,
        note: Option<String>,
    ) -> Result<Annotation> {
        let mut annotation = self.load_annotation(annotation_id)?;
        annotation.decide(&self.human_actor(), kind, note, Timestamp::now())?;
        self.inner.store.update_annotation(&annotation)?;
        Ok(annotation)
    }

    /// 计算会话内批注之间的关系（重复 / 冲突 / 同目标 / 依赖），不修改任何状态。
    pub fn relations(&self, session_id: SessionId) -> Result<Vec<AnnotationRelation>> {
        self.load_session(session_id)?;
        let annotations = self.inner.store.list_annotations_by_session(session_id)?;
        Ok(detect_relations(&annotations))
    }

    /// 根据源版本批注的人工决策推导并保存修改计划（未确认）。
    ///
    /// 使用 `rw-core` 默认推导规则；返回带数据库行号的 [`StoredPlan`]，供
    /// [`ReviewService::confirm_plan`] 与 `export_package` 使用。
    pub fn build_plan(
        &self,
        session_id: SessionId,
        source_version: VersionId,
        target_version: VersionId,
    ) -> Result<StoredPlan> {
        self.load_session(session_id)?;
        let source = self.load_version(session_id, source_version)?;
        let target = self.load_version(session_id, target_version)?;
        if source.status() == rw_core::VersionStatus::Deleted
            || target.status() == rw_core::VersionStatus::Deleted
        {
            return Err(ServiceError::invalid("不能为已删除版本构建修改计划"));
        }
        let annotations = self
            .inner
            .store
            .list_annotations_by_version(source_version)?;
        let plan =
            ModificationPlan::from_annotations(source_version, target_version, &annotations)?;
        let id = self.inner.store.insert_plan(&plan)?;
        Ok(StoredPlan { id, plan })
    }

    /// 人工确认修改计划；重复确认被 `rw-core` 拒绝。
    pub fn confirm_plan(&self, plan_id: i64) -> Result<StoredPlan> {
        let stored = self.get_plan(plan_id)?;
        let mut plan = stored.plan;
        plan.approve(&self.human_actor())?;
        self.inner.store.update_plan(plan_id, &plan)?;
        Ok(StoredPlan { id: plan_id, plan })
    }

    /// 读取已保存的修改计划。
    pub fn get_plan(&self, plan_id: i64) -> Result<StoredPlan> {
        self.inner
            .store
            .plan(plan_id)?
            .ok_or_else(|| ServiceError::not_found("修改计划", plan_id.to_string()))
    }
}
