//! Review Package 导出：构建内存中的包内容并写入目录（manifest / annotations / plan / context / prompt）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rw_ai_review::{
    ContextOptions, DEFAULT_CONTEXT_RADIUS, ReviewContext, SourceProvider, build_review_context,
};
use rw_core::{Annotation, AnnotationId, ModificationPlan, ReviewSession, Timestamp, Version};
use serde::{Deserialize, Serialize};

use crate::error::BridgeError;
use crate::manifest::{
    AnnotationsDocument, BaseSnapshotRef, PackageConstraints, PackageKind, PackageSessionRef,
    PackageVersionRef, ReviewPackageManifest, TargetVersionRef,
};
use crate::markdown::{ReviewSummaryInput, render_review_markdown};
use crate::prompt::{assessment_request_prompt, modification_prompt};
use crate::schema::{
    ANNOTATIONS_FILE, ANNOTATIONS_SCHEMA, CONTEXT_DIR, MANIFEST_FILE, PLAN_FILE, PROMPT_FILE,
    RESULTS_DIR, REVIEW_MARKDOWN_FILE, REVIEW_PACKAGE_SCHEMA, is_safe_package_id,
};

/// 修改代码包的导出请求（由调用方提供会话、版本、物化工作目录、批注、计划与代码来源）。
pub struct ModificationPackageRequest<'a> {
    package_id: String,
    session: &'a ReviewSession,
    source_version: &'a Version,
    target_version: &'a Version,
    working_directory: &'a Path,
    annotations: &'a [Annotation],
    plan: &'a ModificationPlan,
    source: &'a dyn SourceProvider,
    created_at: Timestamp,
    context_radius: usize,
    /// 调用方提供的每个文件的 Original → 版本 Diff 文本（相对路径 → Diff）。
    file_diffs: BTreeMap<String, String>,
}

impl<'a> ModificationPackageRequest<'a> {
    /// 创建导出请求；上下文摘录半径默认为 [`DEFAULT_CONTEXT_RADIUS`]（5 行）。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        package_id: impl Into<String>,
        session: &'a ReviewSession,
        source_version: &'a Version,
        target_version: &'a Version,
        working_directory: &'a Path,
        annotations: &'a [Annotation],
        plan: &'a ModificationPlan,
        source: &'a dyn SourceProvider,
        created_at: Timestamp,
    ) -> Self {
        Self {
            package_id: package_id.into(),
            session,
            source_version,
            target_version,
            working_directory,
            annotations,
            plan,
            source,
            created_at,
            context_radius: DEFAULT_CONTEXT_RADIUS,
            file_diffs: BTreeMap::new(),
        }
    }

    /// 设置上下文摘录半径。
    pub const fn with_context_radius(mut self, radius: usize) -> Self {
        self.context_radius = radius;
        self
    }

    /// 为指定文件提供 Original 与当前版本之间的 Diff 文本（由调用方计算）。
    pub fn with_file_diff(mut self, file: impl Into<String>, diff_text: impl Into<String>) -> Self {
        self.file_diffs.insert(file.into(), diff_text.into());
        self
    }

    /// 批量设置每个文件的 Original → 版本 Diff 文本（由调用方计算）。
    pub fn with_file_diffs(mut self, file_diffs: BTreeMap<String, String>) -> Self {
        self.file_diffs = file_diffs;
        self
    }
}

/// 评估请求包的导出请求（Agent 只评估批注，不修改代码）。
pub struct AssessmentPackageRequest<'a> {
    package_id: String,
    session: &'a ReviewSession,
    source_version: &'a Version,
    annotations: &'a [Annotation],
    source: &'a dyn SourceProvider,
    created_at: Timestamp,
    context_radius: usize,
    /// 调用方提供的每个文件的 Original → 版本 Diff 文本（相对路径 → Diff）。
    file_diffs: BTreeMap<String, String>,
}

impl<'a> AssessmentPackageRequest<'a> {
    /// 创建评估请求导出请求。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        package_id: impl Into<String>,
        session: &'a ReviewSession,
        source_version: &'a Version,
        annotations: &'a [Annotation],
        source: &'a dyn SourceProvider,
        created_at: Timestamp,
    ) -> Self {
        Self {
            package_id: package_id.into(),
            session,
            source_version,
            annotations,
            source,
            created_at,
            context_radius: DEFAULT_CONTEXT_RADIUS,
            file_diffs: BTreeMap::new(),
        }
    }

    /// 设置上下文摘录半径。
    pub const fn with_context_radius(mut self, radius: usize) -> Self {
        self.context_radius = radius;
        self
    }

    /// 为指定文件提供 Original 与当前版本之间的 Diff 文本（由调用方计算）。
    pub fn with_file_diff(mut self, file: impl Into<String>, diff_text: impl Into<String>) -> Self {
        self.file_diffs.insert(file.into(), diff_text.into());
        self
    }

    /// 批量设置每个文件的 Original → 版本 Diff 文本（由调用方计算）。
    pub fn with_file_diffs(mut self, file_diffs: BTreeMap<String, String>) -> Self {
        self.file_diffs = file_diffs;
        self
    }
}

/// 一条批注的上下文导出文件（`context/<annotation-id>.md`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextArtifact {
    /// 对应批注 ID。
    pub annotation_id: AnnotationId,
    /// 包内相对路径（`context/<annotation-id>.md`）。
    pub file_name: String,
    /// Markdown 内容（`rw-ai-review` ReviewContext 渲染结果）。
    pub markdown: String,
}

/// 已构建、尚未落盘的 Review Package 内容。
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewPackage {
    /// 包清单。
    pub manifest: ReviewPackageManifest,
    /// 批注列表。
    pub annotations: Vec<Annotation>,
    /// 修改计划（仅修改代码包）。
    pub plan: Option<ModificationPlan>,
    /// 每条批注的上下文文件。
    pub contexts: Vec<ContextArtifact>,
    /// `prompt.md` 文本（Copy Prompt 使用同一份文本）。
    pub prompt: String,
    /// `review.md` 文本（Markdown Review 摘要）。
    pub review_markdown: String,
}

impl ReviewPackage {
    /// Copy Prompt：返回与 `prompt.md` 逐字节相同的 Prompt 文本。
    pub fn render_prompt(&self) -> String {
        self.prompt.clone()
    }
}

/// 已写入磁盘的导出结果。
#[derive(Debug, Clone)]
pub struct ExportedPackage {
    /// 包目录。
    pub directory: PathBuf,
    /// 包内容。
    pub package: ReviewPackage,
}

impl ExportedPackage {
    /// Copy Prompt：返回与 `prompt.md` 逐字节相同的 Prompt 文本。
    pub fn render_prompt(&self) -> String {
        self.package.render_prompt()
    }
}

/// 在内存中构建修改代码包（不写磁盘）。
pub fn build_review_package(
    request: &ModificationPackageRequest<'_>,
) -> Result<ReviewPackage, BridgeError> {
    validate_request_common(
        &request.package_id,
        request.session,
        request.source_version,
        request.annotations,
    )?;
    if request.target_version.session_id() != request.session.id() {
        return Err(BridgeError::InvalidInput(
            "target version does not belong to the session".to_owned(),
        ));
    }
    if request.source_version.id() == request.target_version.id() {
        return Err(BridgeError::InvalidInput(
            "source version and target version must differ".to_owned(),
        ));
    }
    if request.plan.source_version() != request.source_version.id()
        || request.plan.target_version() != request.target_version.id()
    {
        return Err(BridgeError::InvalidInput(
            "modification plan source/target versions do not match the request".to_owned(),
        ));
    }
    if request.working_directory.as_os_str().is_empty() {
        return Err(BridgeError::InvalidInput(
            "target working directory must not be empty".to_owned(),
        ));
    }
    let working_directory = request.working_directory.to_string_lossy().into_owned();
    let manifest = ReviewPackageManifest {
        schema: REVIEW_PACKAGE_SCHEMA.to_owned(),
        package_id: request.package_id.clone(),
        kind: PackageKind::Modification,
        created_at: request.created_at,
        session: PackageSessionRef::from_session(request.session),
        base_snapshot: BaseSnapshotRef::from_snapshot(request.session.base()),
        source_version: PackageVersionRef::from_version(request.source_version),
        target_version: Some(TargetVersionRef::new(
            request.target_version,
            &working_directory,
        )),
        constraints: PackageConstraints::for_modification(&working_directory),
    };
    let (contexts, _, context_paths) = build_contexts(
        request.annotations,
        request.source,
        request.context_radius,
        &request.file_diffs,
    );
    let prompt = modification_prompt(&manifest, request.annotations, request.plan, &context_paths);
    let review_markdown = render_review_markdown(&ReviewSummaryInput {
        session: request.session,
        source_version: request.source_version,
        target_version: Some(request.target_version),
        annotations: request.annotations,
        plan: Some(request.plan),
        constraints: Some(&manifest.constraints),
    });
    Ok(ReviewPackage {
        manifest,
        annotations: request.annotations.to_vec(),
        plan: Some(request.plan.clone()),
        contexts,
        prompt,
        review_markdown,
    })
}

/// 在内存中构建评估请求包（不写磁盘）。
pub fn build_assessment_request_package(
    request: &AssessmentPackageRequest<'_>,
) -> Result<ReviewPackage, BridgeError> {
    validate_request_common(
        &request.package_id,
        request.session,
        request.source_version,
        request.annotations,
    )?;
    let manifest = ReviewPackageManifest {
        schema: REVIEW_PACKAGE_SCHEMA.to_owned(),
        package_id: request.package_id.clone(),
        kind: PackageKind::AssessmentRequest,
        created_at: request.created_at,
        session: PackageSessionRef::from_session(request.session),
        base_snapshot: BaseSnapshotRef::from_snapshot(request.session.base()),
        source_version: PackageVersionRef::from_version(request.source_version),
        target_version: None,
        constraints: PackageConstraints::for_assessment(),
    };
    let (contexts, context_map, context_paths) = build_contexts(
        request.annotations,
        request.source,
        request.context_radius,
        &request.file_diffs,
    );
    let prompt =
        assessment_request_prompt(&manifest, request.annotations, &context_map, &context_paths);
    let review_markdown = render_review_markdown(&ReviewSummaryInput {
        session: request.session,
        source_version: request.source_version,
        target_version: None,
        annotations: request.annotations,
        plan: None,
        constraints: Some(&manifest.constraints),
    });
    Ok(ReviewPackage {
        manifest,
        annotations: request.annotations.to_vec(),
        plan: None,
        contexts,
        prompt,
        review_markdown,
    })
}

fn validate_request_common(
    package_id: &str,
    session: &ReviewSession,
    source_version: &Version,
    annotations: &[Annotation],
) -> Result<(), BridgeError> {
    if !is_safe_package_id(package_id) {
        return Err(BridgeError::InvalidPackageId(package_id.to_owned()));
    }
    if source_version.session_id() != session.id() {
        return Err(BridgeError::InvalidInput(
            "source version does not belong to the session".to_owned(),
        ));
    }
    if annotations
        .iter()
        .any(|annotation| annotation.session_id() != session.id())
    {
        return Err(BridgeError::InvalidInput(
            "an annotation does not belong to the session".to_owned(),
        ));
    }
    Ok(())
}

type ContextMaps = (
    Vec<ContextArtifact>,
    BTreeMap<AnnotationId, ReviewContext>,
    BTreeMap<AnnotationId, String>,
);

fn build_contexts(
    annotations: &[Annotation],
    source: &dyn SourceProvider,
    radius: usize,
    file_diffs: &BTreeMap<String, String>,
) -> ContextMaps {
    let mut artifacts = Vec::with_capacity(annotations.len());
    let mut contexts = BTreeMap::new();
    let mut paths = BTreeMap::new();
    for annotation in annotations {
        let file_diff = annotation
            .target()
            .file()
            .and_then(|file| file_diffs.get(file));
        let mut options = ContextOptions::new().with_radius(radius);
        if let Some(diff_text) = file_diff {
            options = options.with_file_diff(diff_text.as_str());
        }
        let context = build_review_context(annotation, annotations, source, &options);
        let file_name = format!("{CONTEXT_DIR}/{}.md", annotation.id());
        let markdown = format!(
            "# 评估上下文：{}\n\n{}",
            annotation.id(),
            context.to_markdown()
        );
        artifacts.push(ContextArtifact {
            annotation_id: annotation.id(),
            file_name: file_name.clone(),
            markdown,
        });
        contexts.insert(annotation.id(), context);
        paths.insert(annotation.id(), file_name);
    }
    (artifacts, contexts, paths)
}

/// 把构建好的包内容写入目录：`manifest.json`、`annotations.json`、可选 `plan.json`、
/// `prompt.md`、`review.md`、`context/*.md` 与空的 `results/` 目录。
pub fn write_package(package: &ReviewPackage, out_dir: &Path) -> Result<(), BridgeError> {
    std::fs::create_dir_all(out_dir).map_err(|error| BridgeError::io(out_dir, error))?;
    let context_dir = out_dir.join(CONTEXT_DIR);
    if context_dir.exists() {
        std::fs::remove_dir_all(&context_dir)
            .map_err(|error| BridgeError::io(&context_dir, error))?;
    }
    std::fs::create_dir_all(&context_dir).map_err(|error| BridgeError::io(&context_dir, error))?;
    let results_dir = out_dir.join(RESULTS_DIR);
    std::fs::create_dir_all(&results_dir).map_err(|error| BridgeError::io(&results_dir, error))?;
    write_json(&out_dir.join(MANIFEST_FILE), &package.manifest)?;
    let annotations_doc = AnnotationsDocument {
        schema: ANNOTATIONS_SCHEMA.to_owned(),
        package_id: package.manifest.package_id.clone(),
        annotations: package.annotations.clone(),
    };
    write_json(&out_dir.join(ANNOTATIONS_FILE), &annotations_doc)?;
    if let Some(plan) = &package.plan {
        write_json(&out_dir.join(PLAN_FILE), plan)?;
    }
    write_text(&out_dir.join(PROMPT_FILE), &package.prompt)?;
    write_text(
        &out_dir.join(REVIEW_MARKDOWN_FILE),
        &package.review_markdown,
    )?;
    for artifact in &package.contexts {
        let path = out_dir.join(&artifact.file_name);
        write_text(&path, &artifact.markdown)?;
    }
    Ok(())
}

/// 构建并导出修改代码包到 `out_dir`。
pub fn export_review_package(
    request: &ModificationPackageRequest<'_>,
    out_dir: &Path,
) -> Result<ExportedPackage, BridgeError> {
    let package = build_review_package(request)?;
    write_package(&package, out_dir)?;
    Ok(ExportedPackage {
        directory: out_dir.to_path_buf(),
        package,
    })
}

/// 构建并导出评估请求包到 `out_dir`。
pub fn export_assessment_request_package(
    request: &AssessmentPackageRequest<'_>,
    out_dir: &Path,
) -> Result<ExportedPackage, BridgeError> {
    let package = build_assessment_request_package(request)?;
    write_package(&package, out_dir)?;
    Ok(ExportedPackage {
        directory: out_dir.to_path_buf(),
        package,
    })
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), BridgeError> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| BridgeError::Json(error.to_string()))?;
    text.push('\n');
    write_text(path, &text)
}

fn write_text(path: &Path, content: &str) -> Result<(), BridgeError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| BridgeError::io(parent, error))?;
    }
    std::fs::write(path, content.as_bytes()).map_err(|error| BridgeError::io(path, error))
}
