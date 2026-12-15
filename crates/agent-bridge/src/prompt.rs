//! Agent Prompt 渲染（spec §9.2 固定提示词 + 任务列表 + 结果格式说明 + JSON 示例）。
//!
//! 修改代码包的 `prompt.md`、Copy Prompt（[`crate::ReviewPackage::render_prompt`]）与
//! 评估请求包的 Prompt 均由本模块生成；相同输入产生逐字节相同的文本。

use std::collections::BTreeMap;
use std::fmt::Write as _;

use rw_ai_review::{ASSESSMENT_EXAMPLE_JSON, ReviewContext, build_assessment_prompt};
use rw_core::{Annotation, AnnotationId, ModificationPlan, PlanAction};
use serde_json::{Value, json};

use crate::manifest::{PackageKind, ReviewPackageManifest};
use crate::render_util::{
    location_header, push_anchor_block, push_assessment, push_constraints, push_decision,
    target_description,
};
use crate::schema::{AGENT_RESULT_SCHEMA, RESULT_RELATIVE_PATH, REVIEW_PACKAGE_SCHEMA};

/// spec §9.2 规定的固定中文 Agent Prompt 正文（逐字保留）。
pub const SPEC_AGENT_PROMPT: &str = "你需要处理一个代码 Review Session。

目标：
根据人工批注和已经确认的 AI 技术评估修改代码。

注意：

1. 人工批注不一定完全正确。
2. AI 技术评估中被人工接受的驳回意见，不需要执行原始批注。
3. 对人工 Override 的意见必须按最终确认内容执行。
4. 不允许修改无关代码。
5. 不允许覆盖 Original。
6. 所有修改写入指定目标 Version。
7. 保留现有代码风格。
8. 修改完成后说明实际变更。
9. 不要伪造测试结果。
10. 输出结构化修改记录。

完成后提供：
- 修改文件列表。
- 对应批注 ID。
- 修改说明。
- 测试结果。
- 未处理事项。
- 新版本标识。";

/// 修改任务 Prompt 的固定约束摘要（与 `docs/AGENT-PROTOCOL.md` v0.2 第 8 节一致）。
pub const MODIFICATION_RULES: &[&str] = &[
    "只修改目标版本工作目录（constraints.writable_directory）中与任务相关的文件，不得修改无关代码。",
    "禁止修改 Original、BaseSnapshot、源版本或只读上下文。",
    "禁止覆盖或合并人工批注；禁止设置 Resolved、Approved 或 human_decision 等人工状态。",
    "每个批注的 action 必须按计划执行：modify 按任务说明修改；skip 不修改并说明原因；clarify 不修改并提出说明。",
    "保留现有代码风格、编码、BOM 与换行符，所有修改必须可以经 Diff 审查。",
    "tests 只记录实际执行过的命令，必须包含 command、exit_code 与 output_summary；禁止伪造测试结果。",
    "结构化结果写入 results/agent-result.json，new_version 必须等于目标版本 ID。",
];

/// 评估请求 Prompt 的固定约束摘要。
pub const ASSESSMENT_RULES: &[&str] = &[
    "本次为评估请求：只输出 AI 技术评估，不要修改任何代码或文件。",
    "每条批注输出一个符合 rw.assessment/0.1 的评估文档，放进结果的 assessments 数组中。",
    "assessments[].comment_id 必须是对应批注 ID 的完整 UUID 字符串；禁止引用包中不存在的批注。",
    "评估必须遵守 docs/AI-REVIEW-POLICY.md：四态必备输出、证据可定位、事实与推断分开、禁止伪造测试结果。",
    "禁止设置 Resolved、Approved、human_decision 或任何人工决策字段。",
    "结构化结果写入 results/agent-result.json；评估请求不得包含 new_version、changes 或 modified_files。",
];

/// 生成修改代码包的 Agent Prompt（即 `prompt.md` 内容）。
pub(crate) fn modification_prompt(
    manifest: &ReviewPackageManifest,
    annotations: &[Annotation],
    plan: &ModificationPlan,
    context_paths: &BTreeMap<AnnotationId, String>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Agent Prompt（{}）", manifest.package_id);
    let _ = writeln!(out);
    let _ = writeln!(out, "{SPEC_AGENT_PROMPT}");
    let _ = writeln!(out);
    let _ = writeln!(out, "---");
    let _ = writeln!(out);
    push_manifest_section(&mut out, manifest);
    let _ = writeln!(out, "## 修改约束");
    let _ = writeln!(out);
    push_constraints(&mut out, &manifest.constraints);
    let _ = writeln!(out);
    for rule in MODIFICATION_RULES {
        let _ = writeln!(out, "- {rule}");
    }
    let _ = writeln!(out);
    push_task_section(&mut out, manifest, annotations, plan, context_paths);
    push_modification_output_section(&mut out, manifest, annotations);
    out
}

/// 生成评估请求包的 Agent Prompt（每条批注嵌入 `rw-ai-review` 的评估 Prompt）。
pub(crate) fn assessment_request_prompt(
    manifest: &ReviewPackageManifest,
    annotations: &[Annotation],
    contexts: &BTreeMap<AnnotationId, ReviewContext>,
    context_paths: &BTreeMap<AnnotationId, String>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Agent Prompt：AI 技术评估请求（{}）",
        manifest.package_id
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "你需要对下面的人工批注进行 AI 技术评估。本任务只评估、不修改代码：禁止修改任何代码或文件，\
         禁止创建新版本。请为每条批注输出一个符合 `rw.assessment/0.1` 的评估文档，并写入结构化结果文件。"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "---");
    let _ = writeln!(out);
    push_manifest_section(&mut out, manifest);
    let _ = writeln!(out, "## 评估约束");
    let _ = writeln!(out);
    push_constraints(&mut out, &manifest.constraints);
    let _ = writeln!(out);
    for rule in ASSESSMENT_RULES {
        let _ = writeln!(out, "- {rule}");
    }
    let _ = writeln!(out);
    push_assessment_requests(&mut out, annotations, contexts, context_paths);
    push_assessment_output_section(&mut out, manifest, annotations);
    out
}

fn base_short_ref(manifest: &ReviewPackageManifest) -> String {
    match &manifest.base_snapshot.commit {
        Some(commit) if !commit.is_empty() => commit.chars().take(8).collect(),
        _ => format!("base:{}", manifest.base_snapshot.snapshot_ref),
    }
}

fn push_manifest_section(out: &mut String, manifest: &ReviewPackageManifest) {
    let _ = writeln!(out, "## 本次 Review 信息");
    let _ = writeln!(out);
    let _ = writeln!(out, "- Package ID: `{}`", manifest.package_id);
    let _ = writeln!(
        out,
        "- Package 类型: `{}`（{}）",
        manifest.kind.as_str(),
        match manifest.kind {
            PackageKind::Modification => "修改代码",
            PackageKind::AssessmentRequest => "AI 技术评估，不修改代码",
        }
    );
    let _ = writeln!(
        out,
        "- Session: `{}`（{}）",
        manifest.session.id, manifest.session.title
    );
    let _ = writeln!(
        out,
        "- Base Snapshot（Original，只读）: `{}`；commit: {}；branch: {}",
        manifest.base_snapshot.snapshot_ref,
        manifest
            .base_snapshot
            .commit
            .as_deref()
            .unwrap_or("(无提交)"),
        manifest.base_snapshot.branch.as_deref().unwrap_or("(未知)")
    );
    let _ = writeln!(
        out,
        "- Source Version: `{}`（标签 `{}`；快照 `{}`）",
        manifest.source_version.id,
        manifest.source_version.label,
        manifest.source_version.snapshot_ref
    );
    match &manifest.target_version {
        Some(target) => {
            let _ = writeln!(
                out,
                "- Target Version: `{}`（标签 `{}`；快照 `{}`）",
                target.id, target.label, target.snapshot_ref
            );
            let _ = writeln!(
                out,
                "- 目标工作目录（唯一可修改的代码目录）: `{}`",
                target.working_directory
            );
        }
        None => {
            let _ = writeln!(out, "- Target Version: (无；评估请求不产生新版本)");
        }
    }
    let _ = writeln!(
        out,
        "- 结构化结果路径（包内相对路径）: `{}`",
        RESULT_RELATIVE_PATH
    );
    let _ = writeln!(out, "- 导出时间: {}", manifest.created_at);
    let _ = writeln!(out);
}

fn push_task_section(
    out: &mut String,
    manifest: &ReviewPackageManifest,
    annotations: &[Annotation],
    plan: &ModificationPlan,
    context_paths: &BTreeMap<AnnotationId, String>,
) {
    let _ = writeln!(out, "## 修改任务列表");
    let _ = writeln!(out);
    if plan.tasks().is_empty() {
        let _ = writeln!(
            out,
            "本次修改计划没有任务：不要修改任何代码，changes 为空，modified_files 为空。"
        );
        let _ = writeln!(out);
        return;
    }
    let by_id: BTreeMap<AnnotationId, &Annotation> =
        annotations.iter().map(|item| (item.id(), item)).collect();
    let base_ref = base_short_ref(manifest);
    for (index, task) in plan.tasks().iter().enumerate() {
        let annotation = by_id.get(&task.annotation_id).copied();
        let context_path = context_paths.get(&task.annotation_id);
        push_task_block(
            out,
            index + 1,
            task,
            annotation,
            &base_ref,
            context_path.map(String::as_str),
        );
    }
}

fn push_task_block(
    out: &mut String,
    index: usize,
    task: &rw_core::PlanTask,
    annotation: Option<&Annotation>,
    base_ref: &str,
    context_path: Option<&str>,
) {
    let _ = writeln!(
        out,
        "### 任务 {index}: `{}` — 批注 `{}`",
        task.action.as_str(),
        task.annotation_id
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "- 任务说明：{}", task.description.trim());
    match &task.action {
        PlanAction::Modify => {
            let _ = writeln!(
                out,
                "- 执行要求：按任务说明修改目标工作目录中的代码，并在结果中记录 `modified`。"
            );
        }
        PlanAction::Skip { reason } => {
            let _ = writeln!(
                out,
                "- 执行要求：不要修改代码；在结果中记录 `skipped` 并说明原因（{reason}）。"
            );
        }
        PlanAction::Clarify => {
            let _ = writeln!(
                out,
                "- 执行要求：不要修改代码；在结果中记录 `needs_clarification` 并写清需要澄清的问题。"
            );
        }
    }
    if let Some(path) = context_path {
        let _ = writeln!(out, "- 上下文文件：`{path}`");
    }
    let Some(annotation) = annotation else {
        let _ = writeln!(out, "- 警告：包内未找到该批注的完整记录。");
        let _ = writeln!(out);
        return;
    };
    let _ = writeln!(out, "- 位置头部：{}", location_header(annotation, base_ref));
    let _ = writeln!(out, "- 目标：{}", target_description(annotation));
    let _ = writeln!(out, "- 批注正文：");
    let _ = writeln!(out);
    let body = annotation.body().trim().replace('\n', "\n> ");
    let _ = writeln!(out, "> {body}");
    let _ = writeln!(out);
    push_anchor_block(out, annotation);
    if let Some((last_index, assessment)) = annotation.assessments().iter().enumerate().next_back()
    {
        push_assessment(out, Some(last_index), assessment);
    } else {
        let _ = writeln!(out, "- AI 评估：尚无 AI 评估记录。");
    }
    match annotation.human_decision() {
        Some(decision) => push_decision(out, decision),
        None => {
            let _ = writeln!(out, "- 人工决策：尚未作出人工决策。");
        }
    }
    if !annotation.replies().is_empty() {
        let _ = writeln!(out, "- 已有回复：{} 条", annotation.replies().len());
    }
    let _ = writeln!(out);
}

fn push_modification_output_section(
    out: &mut String,
    manifest: &ReviewPackageManifest,
    annotations: &[Annotation],
) {
    let _ = writeln!(out, "## 输出要求（必须遵守）");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "1. 在目标工作目录 `{}` 中完成代码修改；禁止修改该目录之外的文件。",
        manifest
            .target_version
            .as_ref()
            .map(|target| target.working_directory.as_str())
            .unwrap_or("(无)")
    );
    let _ = writeln!(
        out,
        "2. 把结构化结果写入 `{RESULT_RELATIVE_PATH}`（UTF-8 无 BOM JSON 对象），顶层 `schema` 必须为 `{AGENT_RESULT_SCHEMA}`。"
    );
    let _ = writeln!(
        out,
        "3. `changes[]` 每项包含 `annotation_id`（包内批注 UUID）、`status`（只能是 `modified` / `skipped` / `failed` / `needs_clarification`）、`description`，可选 `files`。同一批注只能出现一次。"
    );
    let _ = writeln!(
        out,
        "4. 禁止在结果中出现 `resolved`、`approved`、`human_decision`、`approval`、`implementation_status` 等状态或字段；Agent 永远不能把批注标为 Resolved 或把代码标为 Approved。"
    );
    let _ = writeln!(
        out,
        "5. `modified_files` 列出所有修改或删除的文件（包内相对路径、`/` 分隔、安全相对路径；必须真实存在于目标工作目录或列入 `deleted_files`）。`deleted_files` 列出被删除的文件。"
    );
    let _ = writeln!(
        out,
        "6. `tests[]` 只记录实际执行过的命令，必须给出 `command`、`exit_code`、`output_summary`（可选 `status`: `passed`/`failed`、`executed_at`）；缺少 `command` 或 `exit_code` 会被记为未执行并标记。"
    );
    let _ = writeln!(
        out,
        "7. `new_version` 必须等于目标版本 ID `{}`。",
        manifest
            .target_version
            .as_ref()
            .map(|target| target.id.to_string())
            .unwrap_or_default()
    );
    let _ = writeln!(
        out,
        "8. 包内 `{REVIEW_PACKAGE_SCHEMA}` 清单只可读取；不要修改清单、计划、批注或上下文文件。"
    );
    let _ = writeln!(out);
    let example = modification_example(manifest, annotations);
    push_json_example(out, &example);
}

fn push_assessment_requests(
    out: &mut String,
    annotations: &[Annotation],
    contexts: &BTreeMap<AnnotationId, ReviewContext>,
    context_paths: &BTreeMap<AnnotationId, String>,
) {
    let _ = writeln!(out, "## 批注评估请求");
    let _ = writeln!(out);
    if annotations.is_empty() {
        let _ = writeln!(out, "包内没有需要评估的批注，assessments 为空数组。");
        let _ = writeln!(out);
        return;
    }
    for annotation in annotations {
        let id = annotation.id();
        let path = context_paths
            .get(&id)
            .map(String::as_str)
            .unwrap_or("context/(缺失)");
        let _ = writeln!(out, "---");
        let _ = writeln!(out);
        let _ = writeln!(out, "### 批注 `{id}`（上下文文件 `{path}`）");
        let _ = writeln!(out);
        if let Some(context) = contexts.get(&id) {
            let prompt = build_assessment_prompt(annotation, context);
            let _ = writeln!(out, "{prompt}");
        } else {
            let _ = writeln!(
                out,
                "(缺少该批注的上下文；如无法评估请使用 need_clarification。)"
            );
            let _ = writeln!(out);
        }
    }
}

fn push_assessment_output_section(
    out: &mut String,
    manifest: &ReviewPackageManifest,
    annotations: &[Annotation],
) {
    let _ = writeln!(out, "## 输出要求（必须遵守）");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "1. 不要修改任何代码；只把结构化结果写入 `{RESULT_RELATIVE_PATH}`（UTF-8 无 BOM JSON 对象），顶层 `schema` 必须为 `{AGENT_RESULT_SCHEMA}`。"
    );
    let _ = writeln!(
        out,
        "2. 必填匹配字段：`package_id` = `{}`、`session_id` = `{}`、`source_version` = `{}`。",
        manifest.package_id, manifest.session.id, manifest.source_version.id
    );
    let _ = writeln!(
        out,
        "3. 评估请求结果不得包含 `new_version`、`changes`、`modified_files`、`deleted_files`（必须为空或省略）。"
    );
    let _ = writeln!(
        out,
        "4. `assessments` 数组每项是一个完整的 `rw.assessment/0.1` 评估文档；`comment_id` 必须是对应批注的完整 UUID；同一批注在本次结果中至多一条评估。"
    );
    let _ = writeln!(
        out,
        "5. 评估文档必须通过 rw-ai-review 校验：证据文件与行号真实存在、四态必备字段齐全、禁止伪造测试结果；`tests` 只记录实际执行的命令并与评估声明一致。"
    );
    let _ = writeln!(
        out,
        "6. 禁止在结果或评估文档中出现 `resolved`、`approved`、`human_decision`、`approval` 等人工状态字段。"
    );
    let _ = writeln!(out);
    let example = assessment_example(manifest, annotations);
    push_json_example(out, &example);
}

fn push_json_example(out: &mut String, example: &Value) {
    let _ = writeln!(out, "### 结果 JSON 示例");
    let _ = writeln!(out);
    let _ = writeln!(out, "```json");
    match serde_json::to_string_pretty(example) {
        Ok(text) => {
            let _ = writeln!(out, "{text}");
        }
        Err(_) => {
            let _ = writeln!(out, "{{}}");
        }
    }
    let _ = writeln!(out, "```");
    let _ = writeln!(out);
}

fn modification_example(manifest: &ReviewPackageManifest, annotations: &[Annotation]) -> Value {
    let target_id = manifest
        .target_version
        .as_ref()
        .map(|target| target.id.to_string())
        .unwrap_or_default();
    let changes = if let Some(annotation) = annotations.first() {
        json!([
            {
                "annotation_id": annotation.id().to_string(),
                "status": "modified",
                "description": "说明针对该批注实际做了什么修改",
                "files": ["src/example.rs"]
            }
        ])
    } else {
        json!([])
    };
    json!({
        "schema": AGENT_RESULT_SCHEMA,
        "package_id": manifest.package_id,
        "session_id": manifest.session.id.to_string(),
        "source_version": manifest.source_version.id.to_string(),
        "new_version": target_id,
        "agent": {"name": "external-review-agent", "run_id": "run-001"},
        "changes": changes,
        "modified_files": if annotations.is_empty() { json!([]) } else { json!(["src/example.rs"]) },
        "deleted_files": [],
        "tests": [
            {
                "command": "cargo test -p example",
                "status": "passed",
                "exit_code": 0,
                "output_summary": "12 passed; 0 failed"
            }
        ],
        "unresolved_items": [],
        "assessments": [],
        "notes": "所有修改仅位于目标工作目录；未触碰 Original 与只读文件。"
    })
}

fn assessment_example(manifest: &ReviewPackageManifest, annotations: &[Annotation]) -> Value {
    let mut assessment: Value =
        serde_json::from_str(ASSESSMENT_EXAMPLE_JSON).unwrap_or_else(|_| json!({}));
    if let Some(annotation) = annotations.first()
        && let Some(object) = assessment.as_object_mut()
    {
        object.insert("comment_id".to_owned(), json!(annotation.id().to_string()));
        object.insert(
            "assessment_id".to_owned(),
            json!(format!("assessment-{}", annotation.id())),
        );
    }
    json!({
        "schema": AGENT_RESULT_SCHEMA,
        "package_id": manifest.package_id,
        "session_id": manifest.session.id.to_string(),
        "source_version": manifest.source_version.id.to_string(),
        "agent": {"name": "external-review-agent", "run_id": "run-001"},
        "changes": [],
        "modified_files": [],
        "deleted_files": [],
        "tests": [],
        "unresolved_items": [],
        "assessments": [assessment],
        "notes": "仅输出评估意见，未修改任何代码。"
    })
}
