//! 评估上下文包（[`ReviewContext`]）：为一条批注收集代码摘录、作用域启发式、文件 Diff 摘要、
//! 同文件其他批注与批注关系建议（spec §6.1）。
//!
//! - **摘录**：锚点范围前后各扩展 `radius` 行（默认 [`DEFAULT_CONTEXT_RADIUS`] = 5），
//!   带 1 起始行号并标出锚点行；文件级 / 全局批注没有摘录。
//! - **作用域启发式**（语言无关，`docs/AI-REVIEW-POLICY.md` v0.2 有完整说明）：从锚点起始行
//!   向前查找最近一条“像函数/方法/类/结构体等声明头”的行：
//!   1. 去掉行注释（`//`、`#`）后，若包含声明关键字 token（`fn`、`def`、`class`、`struct`、
//!      `enum`、`impl`、`trait`、`interface`、`func`、`function`、`namespace`、`module`、
//!      `object`、`extension`、`protocol`、`macro_rules`），且该行含 `(`、以 `{` 结尾或以 `:`
//!      结尾；
//!   2. 或者该行以 `{` 结尾、包含 `(` 或 `=>`，且首个 token 不是控制流关键字
//!      （`if`/`else`/`for`/`while`/`loop`/`match`/`switch`/`catch`/`try`/`finally`/`do`/
//!      `unless`/`when`/`with`）。
//!
//! 这只是**启发式**：可能找到不精确的声明或找不到（返回 `None`），不是语法解析。
//! - **文件 Diff 摘要**：Original 与目标版本之间的 Diff 文本由调用方提供（例如
//!   `rw-diff-engine` / 导出器生成），本模块只统计新增/删除行数并保留原文。
//! - **其他批注**：同一版本、同一文件（全局批注则为其他全局批注）的其余批注摘要。
//! - **关系**：调用 [`crate::detect_relations_for`] 得到的关系建议。
//!
//! 本模块不做任何 IO；行数据经 [`SourceProvider`] 读取，测试与离线场景可使用
//! [`crate::InMemorySource`]。

use std::fmt::Write as _;

use rw_annotation::LineRange;
use rw_core::{Annotation, AnnotationId, AnnotationStatus, VersionId};
use serde::{Deserialize, Serialize};

use crate::relations::{AnnotationRelation, annotation_line_range, detect_relations_for};
use crate::validation::SourceProvider;

/// 默认的摘录上下文半径（锚点前后各取多少行）。
pub const DEFAULT_CONTEXT_RADIUS: usize = 5;

/// 声明头关键字 token（大小写敏感，见模块文档）。
pub const SCOPE_HEADER_TOKENS: &[&str] = &[
    "fn",
    "def",
    "class",
    "struct",
    "enum",
    "impl",
    "trait",
    "interface",
    "func",
    "function",
    "namespace",
    "module",
    "object",
    "extension",
    "protocol",
    "macro_rules",
];

/// 控制流关键字：弱启发式下不作为作用域声明头。
pub const CONTROL_FLOW_TOKENS: &[&str] = &[
    "if", "else", "for", "while", "loop", "match", "switch", "catch", "try", "finally", "do",
    "unless", "when", "with",
];

/// 上下文构建选项。
#[derive(Debug, Clone, Copy)]
pub struct ContextOptions<'a> {
    /// 锚点前后扩展的行数；[`ContextOptions::default`] 使用 [`DEFAULT_CONTEXT_RADIUS`]。
    pub radius: usize,
    /// 调用方提供的 Original 与目标版本之间的 Diff 文本（unified diff 或任意文本）。
    pub file_diff: Option<&'a str>,
}

impl Default for ContextOptions<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ContextOptions<'a> {
    /// 使用默认半径与无 Diff 的选项。
    pub fn new() -> Self {
        Self {
            radius: DEFAULT_CONTEXT_RADIUS,
            file_diff: None,
        }
    }

    /// 设置摘录半径。
    pub const fn with_radius(mut self, radius: usize) -> Self {
        self.radius = radius;
        self
    }

    /// 设置文件 Diff 文本。
    pub const fn with_file_diff(mut self, file_diff: &'a str) -> Self {
        self.file_diff = Some(file_diff);
        self
    }
}

/// 摘录中的一行（带 1 起始行号与是否属于锚点范围的标记）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextLine {
    /// 1 起始行号。
    pub line: u32,
    /// 该行文本（保留原始缩进，不含行尾换行）。
    pub text: String,
    /// 是否位于锚点行范围内。
    pub in_anchor: bool,
}

/// 启发式识别出的包围作用域声明头。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeInfo {
    /// 声明头所在行号（1 起始）。
    pub header_line: u32,
    /// 声明头行文本（去除首尾空白）。
    pub header_text: String,
}

/// 文件 Diff 摘要（文本由调用方提供，本结构只统计增删行并保留原文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiffSummary {
    /// 文件相对路径（全局批注为空字符串）。
    pub file: String,
    /// 以 `+` 开头且不是 `+++` 文件头的行数。
    pub added_lines: usize,
    /// 以 `-` 开头且不是 `---` 文件头的行数。
    pub removed_lines: usize,
    /// 调用方提供的 Diff 原文（未截断；调用方负责控制大小）。
    pub text: String,
}

/// 同一文件（或全局）其他批注的轻量摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextAnnotation {
    /// 批注 ID。
    pub id: AnnotationId,
    /// 批注正文。
    pub body: String,
    /// 目标文件（全局批注为 `None`）。
    pub file: Option<String>,
    /// 合法行范围（文件级 / 全局 / 非法锚点为 `None`）。
    pub range: Option<LineRange>,
    /// 批注生命周期状态。
    pub status: AnnotationStatus,
    /// 锚点是否 Stale。
    pub stale: bool,
}

/// 一条批注的完整评估上下文包。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewContext {
    /// 被评估批注的 ID。
    pub annotation_id: AnnotationId,
    /// 批注所属版本。
    pub version_id: VersionId,
    /// 目标文件（全局批注为 `None`）。
    pub file: Option<String>,
    /// 锚点行范围（无锚点或锚点非法时为 `None`）。
    pub anchor_range: Option<LineRange>,
    /// 带行号的代码摘录（锚点 ± radius 行，越界截断）。
    pub excerpt: Vec<ContextLine>,
    /// 启发式识别出的包围作用域声明头。
    pub scope: Option<ScopeInfo>,
    /// 文件 Diff 摘要（调用方未提供时为 `None`）。
    pub file_diff: Option<FileDiffSummary>,
    /// 同一文件 / 同一版本（全局批注则为其他全局批注）的其他批注摘要。
    pub other_annotations: Vec<ContextAnnotation>,
    /// 与该批注相关的批注关系建议。
    pub relations: Vec<AnnotationRelation>,
    /// 构建过程中的提示（如无法读取文件、锚点范围越界）。
    pub warnings: Vec<String>,
}

impl ReviewContext {
    /// 渲染为 Markdown（供 Prompt 生成与 Agent 上下文导出使用）。
    pub fn to_markdown(&self) -> String {
        render_context_markdown(self)
    }
}

/// 构建一条批注的评估上下文包。
pub fn build_review_context(
    annotation: &Annotation,
    all_annotations: &[Annotation],
    source: &dyn SourceProvider,
    options: &ContextOptions<'_>,
) -> ReviewContext {
    let version_id = annotation.version_id();
    let file = annotation.target().file().map(str::to_owned);
    let mut warnings = Vec::new();
    let anchor_range = resolve_anchor_range(annotation, &mut warnings);
    let lines = load_lines(&file, &version_id, source, &mut warnings);
    let excerpt = match (&lines, anchor_range) {
        (Some(lines), Some(range)) => build_excerpt(lines, range, options.radius, &mut warnings),
        (Some(lines), None) if lines.is_empty() => {
            warnings.push("目标文件为空，无法生成代码摘录".to_owned());
            Vec::new()
        }
        _ => Vec::new(),
    };
    let scope = match (&lines, anchor_range) {
        (Some(lines), Some(range)) => find_enclosing_scope(lines, range.start_line),
        _ => None,
    };
    let file_diff = options
        .file_diff
        .map(|text| summarize_diff_text(file.as_deref().unwrap_or(""), text));
    let other_annotations = collect_other_annotations(annotation, all_annotations);
    let relations = related_relations(annotation, all_annotations);
    ReviewContext {
        annotation_id: annotation.id(),
        version_id,
        file,
        anchor_range,
        excerpt,
        scope,
        file_diff,
        other_annotations,
        relations,
        warnings,
    }
}

fn resolve_anchor_range(annotation: &Annotation, warnings: &mut Vec<String>) -> Option<LineRange> {
    let anchor = annotation.target().anchor()?;
    if !anchor.is_range_valid() {
        warnings.push("批注锚点行范围非法，无法生成代码摘录".to_owned());
        return None;
    }
    Some(LineRange::new(anchor.start_line, anchor.end_line))
}

fn load_lines(
    file: &Option<String>,
    version_id: &VersionId,
    source: &dyn SourceProvider,
    warnings: &mut Vec<String>,
) -> Option<Vec<String>> {
    let path = file.as_deref()?;
    match source.read_lines(version_id, path) {
        Some(lines) => Some(lines),
        None => {
            warnings.push(format!("无法读取文件 {path} 的代码行，上下文摘录为空"));
            None
        }
    }
}

fn build_excerpt(
    lines: &[String],
    range: LineRange,
    radius: usize,
    warnings: &mut Vec<String>,
) -> Vec<ContextLine> {
    if lines.is_empty() {
        warnings.push("目标文件为空，无法生成代码摘录".to_owned());
        return Vec::new();
    }
    let count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    if range.start_line > count || range.end_line > count {
        warnings.push(format!(
            "锚点行范围 {range} 超出文件行数 {count}，摘录仅包含可用行"
        ));
    }
    if range.start_line > count {
        return Vec::new();
    }
    let radius = u32::try_from(radius).unwrap_or(u32::MAX);
    let first = range.start_line.saturating_sub(radius).max(1);
    let last = range.end_line.saturating_add(radius).min(count);
    let mut excerpt = Vec::with_capacity((last - first + 1) as usize);
    for line in first..=last {
        let text = lines.get((line - 1) as usize).cloned().unwrap_or_default();
        excerpt.push(ContextLine {
            line,
            text,
            in_anchor: range.contains(line),
        });
    }
    excerpt
}

fn collect_other_annotations(
    annotation: &Annotation,
    all_annotations: &[Annotation],
) -> Vec<ContextAnnotation> {
    let version_id = annotation.version_id();
    let file = annotation.target().file();
    let mut others: Vec<ContextAnnotation> = all_annotations
        .iter()
        .filter(|other| other.id() != annotation.id())
        .filter(|other| other.version_id() == version_id)
        .filter(|other| other.target().file() == file)
        .map(|other| ContextAnnotation {
            id: other.id(),
            body: other.body().to_owned(),
            file: other.target().file().map(str::to_owned),
            range: annotation_line_range(other),
            status: other.status(),
            stale: other.is_stale(),
        })
        .collect();
    others.sort_by_key(|item| {
        let range_key = item
            .range
            .map(|range| (range.start_line, range.end_line))
            .unwrap_or((u32::MAX, u32::MAX));
        (range_key, item.id)
    });
    others
}

fn related_relations(
    annotation: &Annotation,
    all_annotations: &[Annotation],
) -> Vec<AnnotationRelation> {
    if all_annotations
        .iter()
        .any(|other| other.id() == annotation.id())
    {
        return detect_relations_for(annotation.id(), all_annotations);
    }
    let mut combined = all_annotations.to_vec();
    combined.push(annotation.clone());
    detect_relations_for(annotation.id(), &combined)
}

/// 统计 Diff 文本中的新增/删除行并保留原文（`+++` / `---` 文件头不计入）。
pub fn summarize_diff_text(file: &str, diff_text: &str) -> FileDiffSummary {
    let mut added_lines = 0;
    let mut removed_lines = 0;
    for line in diff_text.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added_lines += 1;
        } else if line.starts_with('-') {
            removed_lines += 1;
        }
    }
    FileDiffSummary {
        file: file.to_owned(),
        added_lines,
        removed_lines,
        text: diff_text.to_owned(),
    }
}

fn strip_line_comment(line: &str) -> &str {
    let slash = line.find("//");
    let hash = line.find('#');
    let end = match (slash, hash) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => line.len(),
    };
    &line[..end]
}

fn is_scope_header(line: &str) -> bool {
    let code = strip_line_comment(line).trim();
    if code.is_empty() {
        return false;
    }
    let tokens: Vec<&str> = code
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .filter(|token| !token.is_empty())
        .collect();
    let declaration_like =
        code.contains('(') || code.ends_with('{') || code.trim_end().ends_with(':');
    if declaration_like
        && tokens
            .iter()
            .any(|token| SCOPE_HEADER_TOKENS.contains(token))
    {
        return true;
    }
    let first = tokens.first().copied().unwrap_or("");
    if CONTROL_FLOW_TOKENS.contains(&first) {
        return false;
    }
    code.ends_with('{') && (code.contains('(') || code.contains("=>"))
}

/// 启发式查找锚点起始行（含）之前最近的作用域声明头（规则见模块文档）。
pub fn find_enclosing_scope(lines: &[String], anchor_start_line: u32) -> Option<ScopeInfo> {
    if lines.is_empty() || anchor_start_line == 0 {
        return None;
    }
    let max_line = u32::try_from(lines.len())
        .unwrap_or(u32::MAX)
        .min(anchor_start_line);
    for line_no in (1..=max_line).rev() {
        let text = lines.get((line_no - 1) as usize)?;
        if is_scope_header(text) {
            return Some(ScopeInfo {
                header_line: line_no,
                header_text: text.trim().to_owned(),
            });
        }
    }
    None
}

/// 将上下文包渲染为 Markdown。
pub fn render_context_markdown(context: &ReviewContext) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "### 批注上下文");
    let _ = writeln!(out, "- 批注 ID：`{}`", context.annotation_id);
    let _ = writeln!(out, "- 版本：`{}`", context.version_id);
    let _ = writeln!(
        out,
        "- 文件：{}",
        context.file.as_deref().unwrap_or("(全局)")
    );
    let _ = writeln!(
        out,
        "- 锚点范围：{}",
        context
            .anchor_range
            .map_or_else(|| "(无行锚点)".to_owned(), |range| range.to_string())
    );
    match &context.scope {
        Some(scope) => {
            let _ = writeln!(
                out,
                "- 包围作用域（启发式）：第 {} 行 `{}`",
                scope.header_line, scope.header_text
            );
        }
        None => {
            let _ = writeln!(out, "- 包围作用域（启发式）：未识别到");
        }
    }
    render_excerpt(&context.excerpt, &mut out);
    render_file_diff(context.file_diff.as_ref(), &mut out);
    render_other_annotations(&context.other_annotations, &mut out);
    render_relations(&context.relations, &mut out);
    if !context.warnings.is_empty() {
        let _ = writeln!(out, "\n#### 上下文警告");
        for warning in &context.warnings {
            let _ = writeln!(out, "- {warning}");
        }
    }
    out
}

fn render_excerpt(excerpt: &[ContextLine], out: &mut String) {
    if excerpt.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n#### 代码摘录（`>>` 标记锚点行）");
    let _ = writeln!(out, "```text");
    for item in excerpt {
        let marker = if item.in_anchor { ">>" } else { "  " };
        let _ = writeln!(out, "{marker} {:>5} | {}", item.line, item.text);
    }
    let _ = writeln!(out, "```");
}

fn render_file_diff(diff: Option<&FileDiffSummary>, out: &mut String) {
    let Some(diff) = diff else {
        return;
    };
    let _ = writeln!(
        out,
        "\n#### 文件 Diff 摘要（Original → 当前版本，由调用方提供）"
    );
    let _ = writeln!(
        out,
        "- 新增行：{}；删除行：{}",
        diff.added_lines, diff.removed_lines
    );
    let _ = writeln!(out, "```diff");
    let _ = writeln!(out, "{}", diff.text.trim_end());
    let _ = writeln!(out, "```");
}

fn render_other_annotations(others: &[ContextAnnotation], out: &mut String) {
    if others.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n#### 同一文件的其他批注");
    for other in others {
        let range = other
            .range
            .map_or_else(|| "(无行锚点)".to_owned(), |range| range.to_string());
        let stale = if other.stale { "，Stale" } else { "" };
        let _ = writeln!(
            out,
            "- `{}` [{}] {}：{}",
            other.id,
            other.status.as_str(),
            range,
            other.body.trim()
        );
        if !stale.is_empty() {
            let _ = writeln!(out, "  - 注意：锚点已失效（Stale）");
        }
    }
}

fn render_relations(relations: &[AnnotationRelation], out: &mut String) {
    if relations.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n#### 相关批注关系（建议）");
    for relation in relations {
        let _ = writeln!(
            out,
            "- [{}] `{}` ↔ `{}`：{}",
            relation.kind, relation.source_id, relation.target_id, relation.reason
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InMemorySource;
    use rw_annotation::create_anchor;
    use rw_core::{
        Actor, AnchorSide, Annotation, AnnotationTarget, SessionId, Timestamp, VersionId,
    };

    fn sample_annotation(
        version_id: VersionId,
        lines: &[String],
        file: &str,
        start: u32,
        end: u32,
        body: &str,
    ) -> Annotation {
        let anchor = create_anchor(
            lines,
            AnchorSide::Version,
            start,
            end,
            version_id,
            file,
            "sha256:test",
        );
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::Range { anchor },
            body,
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation")
    }

    #[test]
    fn scope_heuristic_finds_declarations_not_control_flow() {
        let lines: Vec<String> = [
            "pub struct Cache {",
            "    inner: Mutex<HashMap<String, String>>,",
            "}",
            "",
            "impl Cache {",
            "    // 插入缓存",
            "    pub fn insert(&self, key: String) {",
            "        if key.is_empty() {",
            "            return;",
            "        }",
            "        let mut guard = self.inner.lock().unwrap();",
            "        guard.insert(key, String::new());",
            "    }",
            "}",
        ]
        .iter()
        .map(|line| (*line).to_owned())
        .collect();
        let scope = find_enclosing_scope(&lines, 11).expect("scope");
        assert_eq!(scope.header_line, 7);
        assert!(scope.header_text.contains("fn insert"));
        let if_scope = find_enclosing_scope(&lines, 10).expect("scope");
        assert_eq!(if_scope.header_line, 7);
        assert_eq!(
            find_enclosing_scope(&lines, 1).map(|s| s.header_line),
            Some(1)
        );

        let python = vec![
            "class Service:".to_owned(),
            "    def handle(self, ctx):".to_owned(),
            "        if ctx:".to_owned(),
            "            return ctx".to_owned(),
        ];
        assert_eq!(
            find_enclosing_scope(&python, 4).map(|s| s.header_line),
            Some(2)
        );
    }

    #[test]
    fn excerpt_respects_radius_and_marks_anchor() {
        let version = VersionId::new();
        let lines: Vec<String> = (1..=12).map(|n| format!("line {n}")).collect();
        let annotation = sample_annotation(version, &lines, "src/a.rs", 5, 6, "批注");
        let source = InMemorySource::new(version).with_file("src/a.rs", lines);
        let context = build_review_context(
            &annotation,
            std::slice::from_ref(&annotation),
            &source,
            &ContextOptions::new().with_radius(2),
        );
        assert_eq!(context.anchor_range, Some(LineRange::new(5, 6)));
        assert_eq!(context.excerpt.len(), 6);
        assert_eq!(context.excerpt.first().map(|l| l.line), Some(3));
        assert_eq!(context.excerpt.last().map(|l| l.line), Some(8));
        let anchor_lines: Vec<u32> = context
            .excerpt
            .iter()
            .filter(|line| line.in_anchor)
            .map(|line| line.line)
            .collect();
        assert_eq!(anchor_lines, vec![5, 6]);
        assert!(context.warnings.is_empty());
        let markdown = context.to_markdown();
        assert!(markdown.contains(">>     5 | line 5"));
    }

    #[test]
    fn context_includes_diff_other_annotations_and_relations() {
        let version = VersionId::new();
        let lines: Vec<String> = [
            "fn sync_cache(ctx: &mut Cache) {",
            "    let guard = ctx.lock();",
            "    let value = compute(&guard);",
            "    ctx.store(value);",
            "}",
        ]
        .iter()
        .map(|line| (*line).to_owned())
        .collect();
        let target = sample_annotation(
            version,
            &lines,
            "src/cache.rs",
            2,
            2,
            "这里应该改为同步调用。",
        );
        let other = sample_annotation(
            version,
            &lines,
            "src/cache.rs",
            2,
            2,
            "这里应该保留异步调用。",
        );
        let source = InMemorySource::new(version).with_file("src/cache.rs", lines);
        let diff = "--- a/src/cache.rs\n+++ b/src/cache.rs\n@@ -1,2 +1,3 @@\n fn sync_cache\n+    let value = compute(&guard);\n-    old_call();\n";
        let context = build_review_context(
            &target,
            &[target.clone(), other.clone()],
            &source,
            &ContextOptions::default().with_file_diff(diff),
        );
        assert!(context.file_diff.is_some());
        let summary = context.file_diff.as_ref().expect("diff");
        assert_eq!(summary.added_lines, 1);
        assert_eq!(summary.removed_lines, 1);
        assert_eq!(context.scope.as_ref().map(|s| s.header_line), Some(1));
        assert_eq!(context.other_annotations.len(), 1);
        assert_eq!(context.other_annotations[0].id, other.id());
        assert_eq!(context.relations.len(), 1);
        assert_eq!(context.relations[0].kind, crate::RelationKind::Conflict);
        let markdown = context.to_markdown();
        assert!(markdown.contains("包围作用域"));
        assert!(markdown.contains("文件 Diff 摘要"));
        assert!(markdown.contains("同一文件的其他批注"));
        assert!(markdown.contains("相关批注关系"));
    }

    #[test]
    fn missing_source_and_global_annotation_are_reported() {
        let version = VersionId::new();
        let anchor = create_anchor(
            &["line 1".to_owned()],
            AnchorSide::Version,
            1,
            1,
            version,
            "src/missing.rs",
            "sha256:test",
        );
        let annotation = Annotation::new(
            SessionId::new(),
            version,
            AnnotationTarget::Line { anchor },
            "批注",
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation");
        let empty_source = InMemorySource::new(version);
        let context = build_review_context(
            &annotation,
            std::slice::from_ref(&annotation),
            &empty_source,
            &ContextOptions::new(),
        );
        assert!(context.excerpt.is_empty());
        assert!(context.warnings.iter().any(|w| w.contains("无法读取文件")));

        let global = Annotation::new(
            SessionId::new(),
            version,
            AnnotationTarget::Global,
            "整体风格建议",
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("global");
        let context = build_review_context(
            &global,
            std::slice::from_ref(&global),
            &empty_source,
            &ContextOptions::default(),
        );
        assert!(context.excerpt.is_empty());
        assert!(context.anchor_range.is_none());
        assert!(context.warnings.is_empty());
    }
}
