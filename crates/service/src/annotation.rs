//! 批注：创建锚点、编辑、删除、回复、查询与版本间重定位（spec 5）。

use rw_annotation::{Relocation, StaleReason, try_create_anchor};
use rw_core::{
    Actor, AnchorSide, Annotation, AnnotationId, AnnotationTarget, CodeAnchor, SessionId,
    Timestamp, Version, VersionId,
};

use crate::error::{Result, ServiceError};
use crate::service::ReviewService;
use crate::snapshot_source::{read_snapshot_file_with_blob, snapshot_lines};

/// 批注目标类型（与 `rw-core::AnnotationTarget` 对应的输入枚举）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnnotationTargetKind {
    /// 行级批注（单行）。
    Line,
    /// 多行范围批注。
    Range,
    /// 代码选区批注（锚定所选行范围）。
    Selection,
    /// 文件级批注（无行锚点）。
    File,
    /// 全局 Review 意见（无文件与行锚点）。
    Global,
}

/// 创建批注请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddAnnotationRequest {
    /// 批注所属版本。
    pub version_id: VersionId,
    /// 批注目标类型。
    pub kind: AnnotationTargetKind,
    /// 目标文件路径（File / Global 时可为 `None`；Global 忽略）。
    pub file: Option<String>,
    /// 锚点所在代码侧（Original 或 Version）。
    pub side: AnchorSide,
    /// 起始行号（1 起始；无锚点类型忽略）。
    pub start_line: Option<u32>,
    /// 结束行号（1 起始，包含；Line 类型忽略并等于起始行）。
    pub end_line: Option<u32>,
    /// 批注正文。
    pub body: String,
}

impl AddAnnotationRequest {
    /// 创建行级批注请求（`side` 指定锚定 Original 或 Version 快照）。
    pub fn line(
        version_id: VersionId,
        file: impl Into<String>,
        side: AnchorSide,
        line: u32,
        body: impl Into<String>,
    ) -> Self {
        Self {
            version_id,
            kind: AnnotationTargetKind::Line,
            file: Some(file.into()),
            side,
            start_line: Some(line),
            end_line: Some(line),
            body: body.into(),
        }
    }

    /// 创建多行范围批注请求。
    pub fn range(
        version_id: VersionId,
        file: impl Into<String>,
        side: AnchorSide,
        start_line: u32,
        end_line: u32,
        body: impl Into<String>,
    ) -> Self {
        Self {
            version_id,
            kind: AnnotationTargetKind::Range,
            file: Some(file.into()),
            side,
            start_line: Some(start_line),
            end_line: Some(end_line),
            body: body.into(),
        }
    }

    /// 创建代码选区批注请求。
    pub fn selection(
        version_id: VersionId,
        file: impl Into<String>,
        side: AnchorSide,
        start_line: u32,
        end_line: u32,
        body: impl Into<String>,
    ) -> Self {
        Self {
            version_id,
            kind: AnnotationTargetKind::Selection,
            file: Some(file.into()),
            side,
            start_line: Some(start_line),
            end_line: Some(end_line),
            body: body.into(),
        }
    }

    /// 创建文件级批注请求。
    pub fn file(version_id: VersionId, file: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            version_id,
            kind: AnnotationTargetKind::File,
            file: Some(file.into()),
            side: AnchorSide::Version,
            start_line: None,
            end_line: None,
            body: body.into(),
        }
    }

    /// 创建全局批注请求。
    pub fn global(version_id: VersionId, body: impl Into<String>) -> Self {
        Self {
            version_id,
            kind: AnnotationTargetKind::Global,
            file: None,
            side: AnchorSide::Version,
            start_line: None,
            end_line: None,
            body: body.into(),
        }
    }
}

/// 批注列表过滤条件（`version` 与 `file` 同时给出时取交集）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnnotationFilter {
    /// 只返回属于该版本的批注。
    pub version: Option<VersionId>,
    /// 只返回目标文件等于该路径的批注（不含 Global）。
    pub file: Option<String>,
}

/// 单条批注的重定位结果。
#[derive(Debug, Clone, PartialEq)]
pub struct RelocationOutcome {
    /// 批注 ID。
    pub annotation_id: AnnotationId,
    /// `rw-annotation` 给出的定位判定。
    pub relocation: Relocation,
    /// 重定位后（已持久化）的批注状态。
    pub annotation: Annotation,
}

impl ReviewService {
    /// 创建并持久化人工批注；有锚点的目标会从对应快照文件计算 [`CodeAnchor`]。
    ///
    /// 锚点行文本通过 `rw-diff-engine` 文本规则解码后切分；`blob_hash` 使用快照中该文件的
    /// blob ID。二进制文件不支持行锚点。
    pub fn add_annotation(
        &self,
        session_id: SessionId,
        request: AddAnnotationRequest,
    ) -> Result<Annotation> {
        let session = self.load_session(session_id)?;
        let version = self.load_version(session_id, request.version_id)?;
        if version.status() == rw_core::VersionStatus::Deleted {
            return Err(ServiceError::invalid("不能向已删除版本添加批注"));
        }
        let target = self.build_annotation_target(&session, &version, &request)?;
        let annotation = Annotation::new(
            session_id,
            request.version_id,
            target,
            request.body,
            &self.human_actor(),
            Timestamp::now(),
        )?;
        self.inner.store.insert_annotation(&annotation)?;
        Ok(annotation)
    }

    /// 人工修改批注正文（仅人工；已解决批注需先重新打开）。
    pub fn edit_annotation(
        &self,
        annotation_id: AnnotationId,
        new_body: impl Into<String>,
    ) -> Result<Annotation> {
        let mut annotation = self.load_annotation(annotation_id)?;
        annotation.edit_body(&self.human_actor(), new_body, Timestamp::now())?;
        self.inner.store.update_annotation(&annotation)?;
        Ok(annotation)
    }

    /// 人工删除批注（领域模型不定义删除状态：直接从持久层移除；已解决批注需先重新打开）。
    pub fn delete_annotation(&self, annotation_id: AnnotationId) -> Result<()> {
        let annotation = self.load_annotation(annotation_id)?;
        if annotation.is_resolved() {
            return Err(ServiceError::invalid("已解决的批注不能删除，请先重新打开"));
        }
        if !self.inner.store.delete_annotation(annotation_id)? {
            return Err(ServiceError::not_found("批注", annotation_id.to_string()));
        }
        Ok(())
    }

    /// 以人工身份为批注添加回复（不改变任何状态轴）。
    pub fn reply(
        &self,
        annotation_id: AnnotationId,
        body: impl Into<String>,
    ) -> Result<Annotation> {
        let actor = self.human_actor();
        self.reply_as(annotation_id, &actor, body)
    }

    /// 以指定人工或 Agent 身份添加回复（System 身份被领域守卫拒绝）。
    pub fn reply_as(
        &self,
        annotation_id: AnnotationId,
        author: &Actor,
        body: impl Into<String>,
    ) -> Result<Annotation> {
        let mut annotation = self.load_annotation(annotation_id)?;
        annotation.add_reply(author, body, Timestamp::now())?;
        self.inner.store.update_annotation(&annotation)?;
        Ok(annotation)
    }

    /// 按版本 / 文件过滤列出会话内批注；`filter = None` 返回全部批注。
    pub fn list_annotations(
        &self,
        session_id: SessionId,
        filter: Option<&AnnotationFilter>,
    ) -> Result<Vec<Annotation>> {
        self.load_session(session_id)?;
        let mut annotations = self.inner.store.list_annotations_by_session(session_id)?;
        if let Some(filter) = filter {
            if let Some(version) = filter.version {
                annotations.retain(|annotation| annotation.version_id() == version);
            }
            if let Some(file) = &filter.file {
                annotations.retain(|annotation| annotation.target().file() == Some(file.as_str()));
            }
        }
        Ok(annotations)
    }

    /// 读取单条批注。
    pub fn get_annotation(&self, annotation_id: AnnotationId) -> Result<Annotation> {
        self.load_annotation(annotation_id)
    }

    /// 把 `from_version` 上的已锚定批注重定位到 `to_version` 的代码。
    ///
    /// - `Exact`：位置不变（必要时清除 Stale）；
    /// - `Moved`：唯一确定的新位置，更新锚点（行号、文本、哈希、blob 与版本）并写审计事件；
    /// - `Ambiguous` / `Stale`：标记 Stale，**不**改写锚点，绝不自动绑定到不同代码。
    ///
    /// 文件/全局批注没有锚点，不参与重定位，不会出现在结果中。
    pub fn relocate_annotations(
        &self,
        session_id: SessionId,
        from_version: VersionId,
        to_version: VersionId,
    ) -> Result<Vec<RelocationOutcome>> {
        let _session = self.load_session(session_id)?;
        let _from = self.load_version(session_id, from_version)?;
        let to = self.load_version(session_id, to_version)?;
        if to.status() == rw_core::VersionStatus::Deleted {
            return Err(ServiceError::invalid("目标版本已删除，不能重定位批注"));
        }
        let annotations = self.inner.store.list_annotations_by_version(from_version)?;
        let mut outcomes = Vec::new();
        for mut annotation in annotations {
            let Some(anchor) = annotation.target().anchor().cloned() else {
                continue;
            };
            let relocation =
                self.relocate_one(&mut annotation, &anchor, to_version, to.snapshot_ref())?;
            outcomes.push(RelocationOutcome {
                annotation_id: annotation.id(),
                relocation,
                annotation,
            });
        }
        Ok(outcomes)
    }

    /// 构造批注目标（含二进制定位与锚点哈希）。
    fn build_annotation_target(
        &self,
        session: &rw_core::ReviewSession,
        version: &Version,
        request: &AddAnnotationRequest,
    ) -> Result<AnnotationTarget> {
        match request.kind {
            AnnotationTargetKind::Global => Ok(AnnotationTarget::Global),
            AnnotationTargetKind::File => {
                let file = require_file(request.file.as_deref())?;
                validate_safe_path(file)?;
                Ok(AnnotationTarget::File {
                    file: file.to_owned(),
                })
            }
            kind @ (AnnotationTargetKind::Line
            | AnnotationTargetKind::Range
            | AnnotationTargetKind::Selection) => {
                let file = require_file(request.file.as_deref())?;
                validate_safe_path(file)?;
                let start = request
                    .start_line
                    .ok_or_else(|| ServiceError::invalid("锚定批注缺少起始行号"))?;
                let end = resolve_end_line(kind, start, request.end_line)?;
                let commit = match request.side {
                    AnchorSide::Original => session.base().original_ref().to_owned(),
                    AnchorSide::Version => version.snapshot_ref().to_owned(),
                };
                let (bytes, blob_id) = {
                    let snapshots = self.snapshots()?;
                    read_snapshot_file_with_blob(&snapshots, &commit, file)?.ok_or_else(|| {
                        ServiceError::invalid(format!("锚定目标文件在快照中不存在：{file}"))
                    })?
                };
                let lines = snapshot_lines(&bytes).ok_or_else(|| {
                    ServiceError::invalid(format!("二进制文件不支持行级锚点：{file}"))
                })?;
                let anchor = try_create_anchor(
                    &lines,
                    request.side,
                    start,
                    end,
                    request.version_id,
                    file,
                    blob_id,
                )?;
                Ok(match kind {
                    AnnotationTargetKind::Line => AnnotationTarget::Line { anchor },
                    AnnotationTargetKind::Range => AnnotationTarget::Range { anchor },
                    AnnotationTargetKind::Selection => AnnotationTarget::Selection { anchor },
                    AnnotationTargetKind::File | AnnotationTargetKind::Global => {
                        return Err(ServiceError::invalid("无效的批注目标类型"));
                    }
                })
            }
        }
    }

    /// 重定位单条批注并写回持久层。
    fn relocate_one(
        &self,
        annotation: &mut Annotation,
        anchor: &CodeAnchor,
        to_version: VersionId,
        to_snapshot: &str,
    ) -> Result<Relocation> {
        let now = Timestamp::now();
        let actor = self.human_actor();
        let (bytes, blob_id) = {
            let snapshots = self.snapshots()?;
            read_snapshot_file_with_blob(&snapshots, to_snapshot, &anchor.file)?
                .map_or((None, String::new()), |(b, id)| (Some(b), id))
        };
        let Some(lines) = bytes.as_deref().and_then(snapshot_lines) else {
            let relocation = Relocation::Stale {
                reason: StaleReason::ContentNotFound,
                suggestion: None,
            };
            annotation.set_stale(true, &actor, now);
            self.inner.store.update_annotation(annotation)?;
            return Ok(relocation);
        };
        let relocation = rw_annotation::relocate(anchor, &lines);
        match &relocation {
            Relocation::Exact { .. } => {
                if annotation.is_stale() {
                    annotation.set_stale(false, &actor, now);
                    self.inner.store.update_annotation(annotation)?;
                }
            }
            Relocation::Moved { start, end } => {
                let mut updated = try_create_anchor(
                    &lines,
                    anchor.side,
                    *start,
                    *end,
                    to_version,
                    anchor.file.clone(),
                    blob_id,
                )?;
                updated.original_line = anchor.original_line;
                annotation.relocate_anchor(updated, &actor, now)?;
                annotation.set_stale(false, &actor, now);
                self.inner.store.update_annotation(annotation)?;
            }
            Relocation::Ambiguous { .. } | Relocation::Stale { .. } => {
                annotation.set_stale(true, &actor, now);
                self.inner.store.update_annotation(annotation)?;
            }
        }
        Ok(relocation)
    }
}

/// 要求批注请求包含文件路径。
fn require_file(file: Option<&str>) -> Result<&str> {
    let file = file.ok_or_else(|| ServiceError::invalid("该批注类型需要目标文件"))?;
    if file.is_empty() {
        return Err(ServiceError::invalid("目标文件路径不能为空"));
    }
    Ok(file)
}

/// 校验相对路径安全（复用 Agent 协议规则）。
fn validate_safe_path(file: &str) -> Result<()> {
    if !rw_ai_review::is_safe_relative_path(file) {
        return Err(ServiceError::invalid(format!("非法文件路径：{file}")));
    }
    Ok(())
}

/// 解析结束行号（Line 必须单行；其他锚定类型默认等于起始行）。
fn resolve_end_line(kind: AnnotationTargetKind, start: u32, end: Option<u32>) -> Result<u32> {
    match kind {
        AnnotationTargetKind::Line => {
            if let Some(value) = end
                && value != start
            {
                return Err(ServiceError::invalid("行级批注的结束行必须等于起始行"));
            }
            Ok(start)
        }
        _ => Ok(end.unwrap_or(start)),
    }
}
