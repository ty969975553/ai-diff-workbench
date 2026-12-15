//! spec §16 测试矩阵（真实 Git 仓库集成测试，前缀 MX 用于缺陷编号）。
//!
//! 每个测试对应 spec §16 列表中的一项（1–23），使用 `git` CLI 在临时目录构造真实仓库，
//! 通过 `rw-service` 驱动完整应用服务流程，并用 `rw-diff-engine` 断言 Diff 模型。

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::items_after_test_module
)]

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use common::{commit_all, git, head_commit, read_bytes, repo_with_files, write_bytes};
use rw_apply::{ApplyError, JournalState, load_record};
use rw_diff_engine::{
    DiffLineKind, DiffOptions, DiffRowKind, FileDiff, FileStatus, TextDocument, diff_bytes,
    diff_file,
};
use rw_service::{
    Actor, AddAnnotationRequest, AnchorSide, Annotation, AnnotationStatus, ApplyScope,
    ApprovalAction, AssessmentVerdict, ChangedKind, ChangedPath, DecisionKind, EolStyle, FilePair,
    FileVerdict, GitChangeKind, HumanIdentity, ImplementationStatus, PlanAction, RecoveryAction,
    RelationKind, Relocation, ReviewService, ReviewSession, ServiceError, SessionId, Side,
    ValidationReport, Version, VersionId, VersionParent, VersionStatus,
};
use serde_json::{Value, json};

// ---------------------------------------------------------------------------
// 公共辅助
// ---------------------------------------------------------------------------

fn open_service(app_root: &Path) -> ReviewService {
    ReviewService::open(app_root, HumanIdentity::new("测试员")).unwrap()
}

fn new_session(service: &ReviewService, repo: &Path, title: &str) -> ReviewSession {
    service
        .create_session(repo, title, &AtomicBool::new(false), None)
        .unwrap()
}

/// 创建根版本、在物化目录上执行编辑、回写为新的一轮版本。
fn edit_root_version(
    service: &ReviewService,
    session: SessionId,
    description: &str,
    edit: impl FnOnce(&Path),
) -> (Version, Version) {
    let root = service
        .create_version(session, VersionParent::Base, description)
        .unwrap();
    let dir = service.version_directory(session, root.id()).unwrap();
    edit(&dir);
    let next = service.ingest_version_round(session, root.id()).unwrap();
    (root, next)
}

fn changed_kind(changes: &[ChangedPath], path: &str) -> Option<ChangedKind> {
    changes.iter().find(|c| c.path == path).map(|c| c.kind)
}

/// 用 `rw-diff-engine` 计算一对文件在默认文本解码规则下的 Diff。
fn diff_from_pair(
    path: &str,
    pair: &FilePair,
    options: &DiffOptions,
) -> (FileDiff, TextDocument, TextDocument) {
    let status = match (&pair.left, &pair.right) {
        (None, Some(_)) => FileStatus::Added,
        (Some(_), None) => FileStatus::Deleted,
        _ => FileStatus::Modified,
    };
    let old_doc = pair
        .left
        .as_deref()
        .map(|bytes| TextDocument::from_bytes(bytes).expect("old side text"))
        .unwrap_or_else(|| TextDocument::from_text(""));
    let new_doc = pair
        .right
        .as_deref()
        .map(|bytes| TextDocument::from_bytes(bytes).expect("new side text"))
        .unwrap_or_else(|| TextDocument::from_text(""));
    let diff = diff_file(path, None, status, &old_doc, &new_doc, options);
    (diff, old_doc, new_doc)
}

/// 断言双栏行覆盖左右两个完整文件：行下标依次恰好为 0..line_count。
fn assert_rows_cover(diff: &FileDiff, old_lines: usize, new_lines: usize) {
    let left: Vec<usize> = diff.rows.iter().filter_map(|row| row.left).collect();
    let right: Vec<usize> = diff.rows.iter().filter_map(|row| row.right).collect();
    assert_eq!(
        left,
        (0..old_lines).collect::<Vec<_>>(),
        "left rows must cover old file exactly once in order"
    );
    assert_eq!(
        right,
        (0..new_lines).collect::<Vec<_>>(),
        "right rows must cover new file exactly once in order"
    );
    for (index, row) in diff.rows.iter().enumerate() {
        assert!(
            row.left.is_some() || row.right.is_some(),
            "row {index} has no side"
        );
    }
}

/// 行内高亮区间必须落在 UTF-8 字符边界内。
fn assert_char_boundaries(text: &str, highlights: &[rw_diff_engine::InlineChange]) {
    for change in highlights {
        let start = change.start as usize;
        let end = change.end as usize;
        assert!(
            start <= end && end <= text.len(),
            "range {start}..{end} out of bounds for len {}",
            text.len()
        );
        assert!(
            text.is_char_boundary(start) && text.is_char_boundary(end),
            "range {start}..{end} is not on UTF-8 char boundaries of {text:?}"
        );
    }
}

fn approve_for_apply(service: &ReviewService, session: SessionId, version: VersionId) {
    service
        .update_approval(session, ApprovalAction::MarkAiAssessmentCompleted)
        .unwrap();
    service
        .update_approval(session, ApprovalAction::MarkImplementationCompleted)
        .unwrap();
    service
        .update_approval(session, ApprovalAction::MarkVerificationCompleted)
        .unwrap();
    service
        .update_approval(session, ApprovalAction::StartHumanReview)
        .unwrap();
    let approval = service
        .update_approval(
            session,
            ApprovalAction::Approve {
                version_id: version,
            },
        )
        .unwrap();
    assert_eq!(approval.approved_version(), Some(version));
}

fn no_temp_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if entry.file_name().to_string_lossy().starts_with(".rwb-") {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

const MATH_SRC: &str =
    "/// 判断整数是否为偶数。\npub fn is_even(value: i64) -> bool {\n    value % 2 == 0\n}\n";

struct MathFixture {
    _repo: tempfile::TempDir,
    _app: tempfile::TempDir,
    service: ReviewService,
    session: SessionId,
    version: VersionId,
    annotation: Annotation,
}

fn math_fixture(annotation_body: &str) -> MathFixture {
    let repo = repo_with_files(&[("src/math.rs", MATH_SRC.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "AI 评估矩阵");
    let version = service
        .create_version(session.id(), VersionParent::Base, "版本 A")
        .unwrap();
    let annotation = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version.id(),
                "src/math.rs",
                AnchorSide::Version,
                3,
                annotation_body,
            ),
        )
        .unwrap();
    MathFixture {
        _repo: repo,
        _app: app,
        service,
        session: session.id(),
        version: version.id(),
        annotation,
    }
}

fn assessment_base(annotation: &Annotation, assessment_id: &str) -> Value {
    json!({
        "schema": "rw.assessment/0.1",
        "assessment_id": assessment_id,
        "comment_id": annotation.id().to_string(),
        "assessment": "accepted",
        "confidence": 0.9,
        "intent": "评估意图",
        "reasoning_summary": "基于真实代码证据的技术判断。",
        "evidence": [{
            "file": "src/math.rs",
            "start_line": 3,
            "end_line": 3,
            "description": "第 3 行使用取模判断偶数",
            "kind": "fact"
        }],
        "risks": [],
        "alternative": null,
        "requires_human_decision": true,
        "planned_changes": [],
        "clarification_questions": [],
        "inferences": [],
        "relations": [],
        "assessor": {"kind": "external_agent", "name": "review-agent"},
        "assessed_at": "2026-12-16T00:00:00Z"
    })
}

fn accepted_doc(annotation: &Annotation, assessment_id: &str) -> Value {
    let mut doc = assessment_base(annotation, assessment_id);
    doc["assessment"] = json!("accepted");
    doc["confidence"] = json!(0.92);
    doc["intent"] = json!("在文档注释中说明 0 也会被判断为偶数");
    doc["reasoning_summary"] = json!(
        "第 3 行 value % 2 == 0 确实对 0 返回 true，而第 1 行文档注释未说明 0 是偶数；补充注释合理且不改变运行行为。"
    );
    doc["evidence"] = json!([
        {"file": "src/math.rs", "start_line": 3, "end_line": 3,
         "description": "value % 2 == 0 对 0 返回 true", "kind": "fact"},
        {"file": "src/math.rs", "start_line": 1, "end_line": 1,
         "description": "文档注释没有说明 0 是偶数", "kind": "fact"}
    ]);
    doc["risks"] = json!(["注释需要与实现保持同步"]);
    doc["planned_changes"] = json!(["在第 1 行文档注释中说明 0 是偶数"]);
    doc
}

fn partially_accepted_doc(annotation: &Annotation, assessment_id: &str) -> Value {
    let mut doc = assessment_base(annotation, assessment_id);
    doc["assessment"] = json!("partially_accepted");
    doc["confidence"] = json!(0.86);
    doc["intent"] = json!("用显式分支处理 0 的偶数判断");
    doc["reasoning_summary"] = json!(
        "第 3 行取模对 0 返回 true，这一点合理；但额外增加 value == 0 分支不合理，因为既冗余又增加维护成本。替代方案保留现有取模逻辑，仅补充注释说明 0 是偶数，而不是增加显式分支，与原始批注要求不同。"
    );
    doc["evidence"] = json!([
        {"file": "src/math.rs", "start_line": 3, "end_line": 3,
         "description": "value % 2 == 0 已经覆盖 0", "kind": "fact"},
        {"file": "src/math.rs", "start_line": 2, "end_line": 2,
         "description": "函数签名 is_even(value: i64) 没有特殊分支", "kind": "fact"}
    ]);
    doc["risks"] = json!(["若增加显式分支，后续修改需同步两处判断"]);
    doc["alternative"] =
        json!("保留 value % 2 == 0 逻辑，仅补充注释说明 0 是偶数，而不是增加显式分支");
    doc["planned_changes"] = json!(["在第 1 行文档注释中说明 0 是偶数"]);
    doc
}

fn rejected_doc(annotation: &Annotation, assessment_id: &str) -> Value {
    let mut doc = assessment_base(annotation, assessment_id);
    doc["assessment"] = json!("rejected");
    doc["confidence"] = json!(0.95);
    doc["intent"] = json!("认为 is_even 对 0 的判断有误，希望在取模判断前排除 0");
    doc["reasoning_summary"] = json!(
        "0 能被 2 整除，按偶数定义 0 是偶数，value % 2 == 0 对 0 返回 true 是正确的；批注基于错误的技术假设，按建议修改会让 is_even(0) 返回 false，破坏现有逻辑与调用方约定；不存在替代方案，保持现有实现即可。"
    );
    doc["evidence"] = json!([
        {"file": "src/math.rs", "start_line": 3, "end_line": 3,
         "description": "对 0 取模 2 的结果为 0，表达式返回 true，与偶数定义一致", "kind": "fact"},
        {"file": "src/math.rs", "start_line": 1, "end_line": 2,
         "description": "函数契约是判断整数是否为偶数，按数学定义 0 是偶数", "kind": "fact"}
    ]);
    doc["risks"] = json!(["若按批注修改，is_even(0) 会返回 false，与数学定义及调用方约定矛盾"]);
    doc["planned_changes"] = json!([]);
    doc
}

fn need_clarification_doc(annotation: &Annotation, assessment_id: &str) -> Value {
    let mut doc = assessment_base(annotation, assessment_id);
    doc["assessment"] = json!("need_clarification");
    doc["confidence"] = json!(0.35);
    doc["intent"] = json!("意图不确定：不知道要调整函数签名还是取模判断");
    doc["reasoning_summary"] = json!(
        "批注只说明“处理得不对”，未指出期望行为；调用方与期望结果都不在当前上下文中，需要人工澄清后再评估。"
    );
    doc["evidence"] = json!([
        {"file": "src/math.rs", "start_line": 3, "end_line": 3,
         "description": "第 3 行是批注指向的取模判断", "kind": "fact"}
    ]);
    doc["risks"] = json!(["在明确期望行为前执行修改可能破坏现有偶数判断"]);
    doc["clarification_questions"] = json!([
        "你期望 is_even(0) 返回 true 还是 false？",
        "批注针对的是第 2 行的函数签名还是第 3 行的取模判断？"
    ]);
    doc["planned_changes"] = json!([]);
    doc
}

fn assert_valid_import(
    annotation: &Annotation,
    report: &ValidationReport,
    verdict: AssessmentVerdict,
) {
    assert!(
        report.is_valid(),
        "valid assessment rejected: errors={:?} warnings={:?}",
        report.error_codes(),
        report.warning_codes()
    );
    assert!(report.error_codes().is_empty());
    assert_eq!(
        annotation.assessments().len(),
        1,
        "valid assessment must be persisted"
    );
    let assessment = annotation.latest_assessment().unwrap();
    assert_eq!(assessment.verdict, verdict);
    assert!(
        assessment.assessor.is_agent(),
        "imported assessor must be an agent"
    );
    assert_eq!(annotation.status(), AnnotationStatus::Assessed);
    assert!(
        annotation.human_decision().is_none(),
        "AI assessment must not decide"
    );
    assert!(!annotation.is_resolved(), "AI assessment must not resolve");
    assert_eq!(
        annotation.implementation_status(),
        &ImplementationStatus::NotStarted
    );
    assert!(
        annotation
            .audit()
            .iter()
            .any(|event| event.action == "assessment_added"),
        "audit trail must record assessment_added"
    );
}

// ---------------------------------------------------------------------------
// 1–4 新增 / 删除 / 修改 / 空行
// ---------------------------------------------------------------------------

#[test]
fn spec16_01_added_lines() {
    let original = "line 01\nline 02\nline 03\nline 04\nline 05\nline 06\nline 07\nline 08\nline 09\nline 10\nline 11\nline 12\n";
    let modified = "line 01\nline 02\ninserted A\ninserted B\nline 03\nline 04\nline 05\nline 06\nline 07\nline 08\nline 09\nline 10\nline 11\nline 12\ninserted C\n";
    let repo = repo_with_files(&[("src/app.txt", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "新增行");
    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        write_bytes(&dir.join("src/app.txt"), modified.as_bytes());
    });
    assert_eq!(a2.label(), "A2");

    let changes = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "src/app.txt");
    assert_eq!(changes[0].kind, ChangedKind::Modified);

    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/app.txt",
        )
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(original.as_bytes()));
    assert_eq!(pair.right.as_deref(), Some(modified.as_bytes()));
    let (diff, old_doc, new_doc) = diff_from_pair("src/app.txt", &pair, &DiffOptions::default());
    assert_eq!(diff.status, FileStatus::Modified);
    assert_eq!(diff.stats.added, 3);
    assert_eq!(diff.stats.deleted, 0);
    assert_eq!(diff.stats.modified, 0);
    assert_eq!(diff.stats.hunks, diff.hunks.len());
    assert_eq!(diff.hunks.len(), 2);
    let added: Vec<&rw_diff_engine::DiffLine> = diff
        .hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.kind == DiffLineKind::Added)
        .collect();
    assert_eq!(added.len(), 3);
    let contents: Vec<&str> = added.iter().map(|line| line.content.as_str()).collect();
    assert_eq!(contents, vec!["inserted A", "inserted B", "inserted C"]);
    assert!(
        added
            .iter()
            .all(|line| line.old_line.is_none() && line.new_line.is_some())
    );
    assert_eq!(added[0].new_line, Some(3));
    assert_eq!(added[1].new_line, Some(4));
    assert_eq!(added[2].new_line, Some(15));
    assert_rows_cover(&diff, old_doc.line_count(), new_doc.line_count());
    let added_rows: Vec<_> = diff
        .rows
        .iter()
        .filter(|row| row.kind == DiffRowKind::Added)
        .collect();
    assert_eq!(added_rows.len(), 3);
    assert!(
        added_rows
            .iter()
            .all(|row| row.left.is_none() && row.right.is_some())
    );
}

#[test]
fn spec16_02_deleted_lines() {
    let original = "line 01\nline 02\nline 03\nline 04\nline 05\nline 06\n";
    let modified = "line 01\nline 04\nline 05\nline 06\n";
    let repo = repo_with_files(&[("src/app.txt", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "删除行");
    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        write_bytes(&dir.join("src/app.txt"), modified.as_bytes());
    });

    let changes = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(
        changed_kind(&changes, "src/app.txt"),
        Some(ChangedKind::Modified)
    );
    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/app.txt",
        )
        .unwrap();
    let (diff, old_doc, new_doc) = diff_from_pair("src/app.txt", &pair, &DiffOptions::default());
    assert_eq!(diff.status, FileStatus::Modified);
    assert_eq!(diff.stats.deleted, 2);
    assert_eq!(diff.stats.added, 0);
    assert_eq!(diff.stats.modified, 0);
    assert_eq!(diff.hunks.len(), 1);
    let deleted: Vec<&rw_diff_engine::DiffLine> = diff
        .hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.kind == DiffLineKind::Deleted)
        .collect();
    assert_eq!(deleted.len(), 2);
    let contents: Vec<&str> = deleted.iter().map(|line| line.content.as_str()).collect();
    assert_eq!(contents, vec!["line 02", "line 03"]);
    assert_eq!(deleted[0].old_line, Some(2));
    assert_eq!(deleted[1].old_line, Some(3));
    assert!(deleted.iter().all(|line| line.new_line.is_none()));
    assert_rows_cover(&diff, old_doc.line_count(), new_doc.line_count());
    let deleted_rows: Vec<_> = diff
        .rows
        .iter()
        .filter(|row| row.kind == DiffRowKind::Deleted)
        .collect();
    assert_eq!(deleted_rows.len(), 2);
    assert!(
        deleted_rows
            .iter()
            .all(|row| row.left.is_some() && row.right.is_none())
    );
}

#[test]
fn spec16_03_modified_lines() {
    let original = "fn main() {\n    let count = 1;\n    println!(\"{}\", count);\n}\n";
    let modified = "fn main() {\n    let count = 42;\n    println!(\"count={}\", count);\n}\n";
    let repo = repo_with_files(&[("src/app.rs", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "修改行");
    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        write_bytes(&dir.join("src/app.rs"), modified.as_bytes());
    });

    let changes = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(
        changed_kind(&changes, "src/app.rs"),
        Some(ChangedKind::Modified)
    );
    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/app.rs",
        )
        .unwrap();
    let (diff, old_doc, new_doc) = diff_from_pair("src/app.rs", &pair, &DiffOptions::default());
    assert_eq!(diff.status, FileStatus::Modified);
    assert_eq!(diff.stats.modified, 2);
    assert_eq!(diff.stats.added, 0);
    assert_eq!(diff.stats.deleted, 0);
    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    let deleted: Vec<_> = hunk
        .lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Deleted)
        .collect();
    let added: Vec<_> = hunk
        .lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Added)
        .collect();
    assert_eq!(deleted.len(), 2);
    assert_eq!(added.len(), 2);
    assert_eq!(deleted[0].old_line, Some(2));
    assert_eq!(deleted[1].old_line, Some(3));
    assert_eq!(added[0].new_line, Some(2));
    assert_eq!(added[1].new_line, Some(3));
    assert_eq!(added[0].content, "    let count = 42;");
    assert_eq!(added[1].content, "    println!(\"count={}\", count);");
    for line in &hunk.lines {
        assert_char_boundaries(&line.content, &line.highlights);
    }
    let modified_rows: Vec<_> = diff
        .rows
        .iter()
        .filter(|row| row.kind == DiffRowKind::Modified)
        .collect();
    assert_eq!(modified_rows.len(), 2);
    for row in &modified_rows {
        assert!(row.left.is_some() && row.right.is_some());
        let left_text = old_doc.line(row.left.unwrap()).unwrap();
        let right_text = new_doc.line(row.right.unwrap()).unwrap();
        assert_char_boundaries(left_text, &row.left_highlights);
        assert_char_boundaries(right_text, &row.right_highlights);
        assert!(row.similarity.is_some());
    }
    assert!(
        modified_rows
            .iter()
            .any(|row| !row.left_highlights.is_empty() || !row.right_highlights.is_empty()),
        "modified rows should carry inline highlights"
    );
    assert_rows_cover(&diff, old_doc.line_count(), new_doc.line_count());
}

#[test]
fn spec16_04_blank_lines() {
    let original = "alpha\n\nbeta\n";
    let modified = "alpha\n\n\n\nbeta\n";
    let repo = repo_with_files(&[("src/blank.txt", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "空行");
    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        write_bytes(&dir.join("src/blank.txt"), modified.as_bytes());
    });

    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/blank.txt",
        )
        .unwrap();
    let (diff, old_doc, new_doc) = diff_from_pair("src/blank.txt", &pair, &DiffOptions::default());
    assert_eq!(diff.status, FileStatus::Modified);
    assert_eq!(old_doc.line_count(), 3);
    assert_eq!(new_doc.line_count(), 5);
    assert_eq!(old_doc.line(1), Some(""));
    assert_eq!(new_doc.line(1), Some(""));
    assert_eq!(diff.stats.added, 2, "two blank lines were added");
    assert_eq!(diff.stats.deleted, 0);
    assert_eq!(diff.stats.modified, 0);
    let added: Vec<_> = diff
        .hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.kind == DiffLineKind::Added)
        .collect();
    assert_eq!(added.len(), 2);
    assert!(
        added.iter().all(|line| line.content.is_empty()),
        "added lines must be blank: {added:?}"
    );
    assert!(added.iter().all(|line| line.new_line.is_some()));
    assert_rows_cover(&diff, old_doc.line_count(), new_doc.line_count());
    assert!(
        diff.rows
            .iter()
            .filter(|row| row.kind == DiffRowKind::Added)
            .all(|row| row.right.map(|index| new_doc.line(index)) == Some(Some("")))
    );
}

// ---------------------------------------------------------------------------
// 5–8 CRLF / LF、UTF-8 BOM、中文注释、大文件
// ---------------------------------------------------------------------------

#[test]
fn spec16_05_crlf_lf() {
    // HEAD 提交为 LF；工作区随后改为 CRLF（core.autocrlf=false，字节原样保留）。
    let repo = repo_with_files(&[("notes.txt", b"alpha\nbeta value\ngamma\n")]);
    let crlf_original = b"alpha\r\nbeta value\r\ngamma\r\n";
    write_bytes(&repo.path().join("notes.txt"), crlf_original);

    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "CRLF / LF");
    let meta = session.base().file("notes.txt").unwrap();
    assert_eq!(meta.eol_style, EolStyle::CrLf);
    assert!(meta.encoding.starts_with("UTF-8"));

    // HEAD 是 Git 存储形式（LF），Original 是工作区形式（CRLF）。
    let head_pair = service
        .load_pair(session.id(), Side::Head, Side::Original, "notes.txt")
        .unwrap();
    assert_eq!(
        head_pair.left.as_deref(),
        Some(&b"alpha\nbeta value\ngamma\n"[..])
    );
    assert_eq!(head_pair.right.as_deref(), Some(&crlf_original[..]));
    assert!(
        head_pair.eol_note.is_some(),
        "Git 形式与工作区形式之间应给出 EOL 提示"
    );
    let (strict, old_doc, new_doc) =
        diff_from_pair("notes.txt", &head_pair, &DiffOptions::default());
    assert!(!strict.is_identical(), "默认比较必须识别 CRLF/LF 差异");
    assert!(!strict.hunks.is_empty());
    assert_eq!(
        strict.stats.added + strict.stats.deleted + strict.stats.modified,
        3
    );
    assert_rows_cover(&strict, old_doc.line_count(), new_doc.line_count());
    let relaxed = diff_file(
        "notes.txt",
        None,
        FileStatus::Modified,
        &old_doc,
        &new_doc,
        &DiffOptions {
            ignore_eol: true,
            ..DiffOptions::default()
        },
    );
    assert!(
        relaxed.is_identical(),
        "ignore_eol=true 时不应有 hunk：{:?}",
        relaxed.hunks
    );
    assert_eq!(
        relaxed.stats.added + relaxed.stats.deleted + relaxed.stats.modified,
        0
    );

    // 版本保留 CRLF；修改一行后 diff 只显示该行变化，Apply 保持 CRLF 字节不转换。
    let modified = b"alpha\r\nbeta value changed\r\ngamma\r\n";
    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        let materialized = read_bytes(&dir.join("notes.txt"));
        assert_eq!(
            materialized, crlf_original,
            "版本物化目录必须保留 CRLF 字节"
        );
        write_bytes(&dir.join("notes.txt"), modified);
    });
    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "notes.txt",
        )
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(&crlf_original[..]));
    assert_eq!(pair.right.as_deref(), Some(&modified[..]));
    let (version_diff, _, _) = diff_from_pair("notes.txt", &pair, &DiffOptions::default());
    assert_eq!(version_diff.stats.modified, 1);
    assert_eq!(version_diff.stats.added, 0);
    assert_eq!(version_diff.stats.deleted, 0);
    assert_eq!(version_diff.hunks.len(), 1);

    approve_for_apply(&service, session.id(), a2.id());
    let preview = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(
        preview.preflight.is_ok(),
        "preflight: {:?}",
        preview.preflight
    );
    service.execute_apply(&preview.plan).unwrap();
    let applied = read_bytes(&repo.path().join("notes.txt"));
    assert_eq!(applied, modified, "Apply 必须逐字节保留 CRLF");
    assert_eq!(
        applied.windows(2).filter(|pair| *pair == b"\r\n").count(),
        3
    );
    for (index, byte) in applied.iter().enumerate() {
        if *byte == b'\n' {
            assert!(
                index > 0 && applied[index - 1] == b'\r',
                "found bare LF at byte {index} in applied CRLF file"
            );
        }
    }
}

#[test]
fn spec16_06_utf8_bom() {
    let original = b"\xEF\xBB\xBFpub fn main() {\n    println!(\"hi\");\n}\n";
    let modified = b"\xEF\xBB\xBFpub fn main() {\n    println!(\"hello\");\n}\n";
    let repo = repo_with_files(&[("src/bom.rs", original)]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "UTF-8 BOM");

    let original_doc = TextDocument::from_bytes(original).unwrap();
    assert!(original_doc.has_bom());
    let meta = session.base().file("src/bom.rs").unwrap();
    assert!(meta.encoding.starts_with("UTF-8"));
    let pair = service
        .load_pair(session.id(), Side::Original, Side::Original, "src/bom.rs")
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(&original[..]));

    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        let materialized = read_bytes(&dir.join("src/bom.rs"));
        assert_eq!(materialized, original, "物化目录必须保留 UTF-8 BOM 字节");
        assert!(TextDocument::from_bytes(&materialized).unwrap().has_bom());
        write_bytes(&dir.join("src/bom.rs"), modified);
    });
    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/bom.rs",
        )
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(&original[..]));
    assert_eq!(pair.right.as_deref(), Some(&modified[..]));
    assert_eq!(pair.right.as_deref().unwrap()[..3], [0xEF, 0xBB, 0xBF]);
    assert!(
        TextDocument::from_bytes(pair.right.as_deref().unwrap())
            .unwrap()
            .has_bom()
    );

    approve_for_apply(&service, session.id(), a2.id());
    let preview = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(preview.preflight.is_ok());
    let outcome = service.execute_apply(&preview.plan).unwrap();
    let applied = read_bytes(&repo.path().join("src/bom.rs"));
    assert_eq!(applied, modified, "Apply 必须保留 UTF-8 BOM 与内容");
    assert_eq!(applied[..3], [0xEF, 0xBB, 0xBF]);
    assert!(TextDocument::from_bytes(&applied).unwrap().has_bom());

    service.undo_apply(outcome.history_id).unwrap();
    let restored = read_bytes(&repo.path().join("src/bom.rs"));
    assert_eq!(restored, original);
    assert_eq!(restored[..3], [0xEF, 0xBB, 0xBF]);
}

#[test]
fn spec16_07_chinese_comments() {
    let original = "// 中文注释：问候语\npub fn greet() -> &'static str {\n    \"你好，世界\"\n}\n";
    let modified =
        "// 中文注释：问候语\npub fn greet() -> &'static str {\n    \"你好，世界！\"\n}\n";
    let repo = repo_with_files(&[("src/greet.rs", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "中文注释");
    let version_a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let dir_a = service
        .version_directory(session.id(), version_a.id())
        .unwrap();
    write_bytes(&dir_a.join("src/greet.rs"), modified.as_bytes());
    let a2 = service
        .ingest_version_round(session.id(), version_a.id())
        .unwrap();

    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/greet.rs",
        )
        .unwrap();
    let (diff, old_doc, new_doc) = diff_from_pair("src/greet.rs", &pair, &DiffOptions::default());
    assert_eq!(diff.status, FileStatus::Modified);
    assert_eq!(diff.stats.modified, 1);
    assert_eq!(diff.hunks.len(), 1);
    let hunk = &diff.hunks[0];
    for line in &hunk.lines {
        assert!(
            line.content.is_ascii() || !line.content.is_empty(),
            "line content: {:?}",
            line.content
        );
        assert_char_boundaries(&line.content, &line.highlights);
    }
    let deleted: Vec<&str> = hunk
        .lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Deleted)
        .map(|line| line.content.as_str())
        .collect();
    let added: Vec<&str> = hunk
        .lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Added)
        .map(|line| line.content.as_str())
        .collect();
    assert_eq!(deleted, vec!["    \"你好，世界\""]);
    assert_eq!(added, vec!["    \"你好，世界！\""]);
    let changed_row = diff
        .rows
        .iter()
        .find(|row| row.kind == DiffRowKind::Modified)
        .expect("one modified row");
    let left_text = old_doc.line(changed_row.left.unwrap()).unwrap();
    let right_text = new_doc.line(changed_row.right.unwrap()).unwrap();
    assert_eq!(left_text, "    \"你好，世界\"");
    assert_eq!(right_text, "    \"你好，世界！\"");
    assert_char_boundaries(left_text, &changed_row.left_highlights);
    assert_char_boundaries(right_text, &changed_row.right_highlights);
    assert!(
        !changed_row.left_highlights.is_empty() || !changed_row.right_highlights.is_empty(),
        "中文行内差异必须产生行内高亮"
    );
    let mut highlighted_right = String::new();
    for change in &changed_row.right_highlights {
        highlighted_right.push_str(&right_text[change.range()]);
    }
    assert!(
        highlighted_right.contains('！'),
        "right inline highlight should mark the CJK addition, got {highlighted_right:?}"
    );

    // 中文行上的批注锚点：正文、哈希与行号精确。
    let comment_ann = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                a2.id(),
                "src/greet.rs",
                AnchorSide::Version,
                1,
                "中文注释锚点",
            ),
        )
        .unwrap();
    let comment_anchor = comment_ann.target().anchor().unwrap();
    assert_eq!(comment_anchor.start_line, 1);
    assert_eq!(comment_anchor.end_line, 1);
    assert_eq!(comment_anchor.selected_text, "// 中文注释：问候语");
    assert_eq!(comment_anchor.content_hash.len(), 64);
    assert_eq!(comment_anchor.context_hash.len(), 64);
    assert!(!comment_anchor.blob_hash.is_empty());

    let range_ann = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::range(
                a2.id(),
                "src/greet.rs",
                AnchorSide::Version,
                1,
                3,
                "中文多行锚点",
            ),
        )
        .unwrap();
    let range_anchor = range_ann.target().anchor().unwrap();
    assert_eq!(
        range_anchor.selected_text,
        "// 中文注释：问候语\npub fn greet() -> &'static str {\n    \"你好，世界！\""
    );
    assert_eq!(range_anchor.start_line, 1);
    assert_eq!(range_anchor.end_line, 3);
    assert_eq!(range_anchor.content_hash.len(), 64);
}

#[test]
fn spec16_08_large_file() {
    const LINE_COUNT: usize = 100_000;
    let mut original = String::with_capacity(LINE_COUNT * 56);
    for index in 0..LINE_COUNT {
        writeln!(
            original,
            "let value_{index:06} = compute({index}); // 填充内容使行更长一些"
        )
        .unwrap();
    }
    let mut modified = String::with_capacity(LINE_COUNT * 56 + 64);
    for index in 0..LINE_COUNT {
        if index == 10 {
            modified.push_str("let inserted_near_start = true;\n");
        }
        if matches!(index, 100 | 5_000 | 50_000 | 99_999) {
            writeln!(
                modified,
                "let value_{index:06} = compute_updated({index}); // 修改行"
            )
            .unwrap();
        } else {
            writeln!(
                modified,
                "let value_{index:06} = compute({index}); // 填充内容使行更长一些"
            )
            .unwrap();
        }
    }
    let repo = repo_with_files(&[("src/large.rs", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "10 万行大文件");
    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        write_bytes(&dir.join("src/large.rs"), modified.as_bytes());
    });

    let changes = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(
        changed_kind(&changes, "src/large.rs"),
        Some(ChangedKind::Modified)
    );
    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "src/large.rs",
        )
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(original.as_bytes()));
    assert_eq!(pair.right.as_deref(), Some(modified.as_bytes()));

    let started = Instant::now();
    let (diff, old_doc, new_doc) = diff_from_pair("src/large.rs", &pair, &DiffOptions::default());
    let elapsed = started.elapsed();
    eprintln!(
        "spec16_08_large_file: decoded+diffed {} old lines / {} new lines in {:.3}s",
        old_doc.line_count(),
        new_doc.line_count(),
        elapsed.as_secs_f64()
    );
    assert_eq!(old_doc.line_count(), LINE_COUNT);
    assert_eq!(new_doc.line_count(), LINE_COUNT + 1);
    assert_eq!(diff.status, FileStatus::Modified);
    assert_eq!(diff.stats.added, 1);
    assert_eq!(diff.stats.modified, 4);
    assert_eq!(diff.stats.deleted, 0);
    assert_eq!(diff.stats.hunks, diff.hunks.len());
    assert_eq!(diff.hunks.len(), 5);
    assert_rows_cover(&diff, old_doc.line_count(), new_doc.line_count());
    assert_eq!(diff.rows.len(), LINE_COUNT + 1);
    assert!(
        elapsed < Duration::from_secs(30),
        "100k-line diff took too long: {elapsed:?}"
    );
}

// ---------------------------------------------------------------------------
// 9–10 文件重命名 / 二进制文件
// ---------------------------------------------------------------------------

#[test]
#[ignore = "defect MX-01: rw-service 版本/工作区对比不识别重命名（按删除+新增上报）"]
fn spec16_09_rename() {
    const OLD_SRC: &str = "pub fn alpha() -> i32 {\n    1\n}\n\npub fn beta() -> i32 {\n    2\n}\n";
    let repo = repo_with_files(&[
        ("src/old_name.rs", OLD_SRC.as_bytes()),
        ("src/keep.txt", b"keep\n"),
    ]);
    let initial_head = head_commit(repo.path());

    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "重命名");

    // 真实 Git 提交中的重命名：git-backend 应通过 TreeChange 报告 Renamed + old_path。
    git(repo.path(), &["mv", "src/old_name.rs", "src/new_name.rs"]);
    commit_all(repo.path(), "rename file");
    let renamed_head = head_commit(repo.path());
    let handle = service.open_repo(repo.path()).unwrap();
    let commit_changes = handle.commit_changes(&renamed_head).unwrap();
    let renamed = commit_changes
        .iter()
        .find(|change| change.path == "src/new_name.rs")
        .expect("renamed file present in commit changes");
    assert_eq!(renamed.kind, GitChangeKind::Renamed);
    assert_eq!(renamed.old_path.as_deref(), Some("src/old_name.rs"));
    let compared = handle
        .compare_commits(&initial_head, &renamed_head)
        .unwrap();
    let compared_rename = compared
        .iter()
        .find(|change| change.path == "src/new_name.rs")
        .expect("renamed file present in commit comparison");
    assert_eq!(compared_rename.kind, GitChangeKind::Renamed);
    assert_eq!(compared_rename.old_path.as_deref(), Some("src/old_name.rs"));

    // 版本侧：在物化目录里重命名文件，回写为 A2。
    let version_a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let annotation = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version_a.id(),
                "src/old_name.rs",
                AnchorSide::Version,
                2,
                "重命名前添加的批注",
            ),
        )
        .unwrap();
    let dir_a = service
        .version_directory(session.id(), version_a.id())
        .unwrap();
    fs::remove_file(dir_a.join("src/old_name.rs")).unwrap();
    write_bytes(&dir_a.join("src/new_name.rs"), OLD_SRC.as_bytes());
    let a2 = service
        .ingest_version_round(session.id(), version_a.id())
        .unwrap();

    // 批注重定位：旧路径在新版本中不存在 -> Stale，且绝不误绑到其他代码/路径。
    let outcomes = service
        .relocate_annotations(session.id(), version_a.id(), a2.id())
        .unwrap();
    assert_eq!(outcomes.len(), 1);
    let outcome = &outcomes[0];
    assert_eq!(outcome.annotation_id, annotation.id());
    assert!(
        matches!(
            outcome.relocation,
            Relocation::Stale {
                reason: rw_service::StaleReason::ContentNotFound,
                ..
            }
        ),
        "renamed file relocation got {:?}",
        outcome.relocation
    );
    assert!(outcome.annotation.is_stale());
    let anchor = outcome.annotation.target().anchor().unwrap();
    assert_eq!(anchor.file, "src/old_name.rs");
    assert_eq!(anchor.start_line, 2);
    assert_eq!(anchor.version_id, version_a.id());
    let persisted = service.get_annotation(annotation.id()).unwrap();
    assert!(persisted.is_stale());
    assert_eq!(persisted.target().anchor().unwrap().file, "src/old_name.rs");

    // spec §13 要求重命名识别：版本对比应把一个重命名报告为单个重命名变更（Renamed），
    // 而不是旧路径 Deleted + 新路径 Added。
    let changes = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(
        changes.len(),
        1,
        "spec §13 requires rename recognition in version comparison; got {changes:?}"
    );
}

#[test]
fn spec16_10_binary_file() {
    let original: Vec<u8> = vec![
        0x00, 0x01, 0x02, 0x03, 0xFE, 0xFF, b'A', b'B', 0x00, 0x07, 0x08,
    ];
    let modified: Vec<u8> = vec![
        0x00, 0x01, 0x02, 0x03, 0xFE, 0xFF, b'A', b'C', 0x00, 0x07, 0x09,
    ];
    let repo = repo_with_files(&[("assets/data.bin", &original)]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "二进制文件");

    let meta = session.base().file("assets/data.bin").unwrap();
    assert_eq!(meta.encoding, "binary");
    assert_eq!(meta.eol_style, EolStyle::None);

    let (version_a, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        let materialized = read_bytes(&dir.join("assets/data.bin"));
        assert_eq!(materialized, original, "版本物化必须逐字节保留二进制内容");
        write_bytes(&dir.join("assets/data.bin"), &modified);
    });

    let changes = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(
        changed_kind(&changes, "assets/data.bin"),
        Some(ChangedKind::Modified)
    );
    let pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "assets/data.bin",
        )
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(original.as_slice()));
    assert_eq!(pair.right.as_deref(), Some(modified.as_slice()));

    let diff = diff_bytes(
        "assets/data.bin",
        pair.left.as_deref().unwrap(),
        pair.right.as_deref().unwrap(),
        &DiffOptions::default(),
    );
    assert!(diff.is_binary(), "binary must not produce a text diff");
    assert_eq!(diff.status, FileStatus::Binary);
    assert!(diff.hunks.is_empty());
    assert!(diff.rows.is_empty());
    assert!(diff.is_identical());
    assert!(TextDocument::from_bytes(&original).is_err());

    let anchor_error = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version_a.id(),
                "assets/data.bin",
                AnchorSide::Version,
                1,
                "二进制文件不支持行锚点",
            ),
        )
        .unwrap_err();
    match anchor_error {
        ServiceError::InvalidInput(message) => assert!(message.contains("二进制")),
        other => panic!("expected InvalidInput for binary anchor, got {other:?}"),
    }

    approve_for_apply(&service, session.id(), a2.id());
    let preview = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(
        preview.preflight.is_ok(),
        "preflight: {:?}",
        preview.preflight
    );
    let outcome = service.execute_apply(&preview.plan).unwrap();
    assert_eq!(
        read_bytes(&repo.path().join("assets/data.bin")),
        modified,
        "Apply 必须逐字节复制二进制文件"
    );
    service.undo_apply(outcome.history_id).unwrap();
    assert_eq!(
        read_bytes(&repo.path().join("assets/data.bin")),
        original,
        "Undo 必须逐字节恢复二进制文件"
    );
}

// ---------------------------------------------------------------------------
// 11–14 多版本隔离、并发修改、批注定位与失效
// ---------------------------------------------------------------------------

#[test]
fn spec16_11_ab_version_switching() {
    let mut original = String::new();
    for index in 1..=12 {
        writeln!(original, "row {index:02}").unwrap();
    }
    let mut a_bytes = original.replacen("row 01", "A row 01", 1);
    let _ = &mut a_bytes;
    let b_bytes = original.replacen("row 12", "B row 12", 1);
    let repo = repo_with_files(&[("app.txt", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "A/B 切换");

    let a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    assert_eq!(a.label(), "A");
    let dir_a = service.version_directory(session.id(), a.id()).unwrap();
    write_bytes(&dir_a.join("app.txt"), a_bytes.as_bytes());
    write_bytes(&dir_a.join("only_a.txt"), b"created by A\n");
    let a2 = service.ingest_version_round(session.id(), a.id()).unwrap();
    assert_eq!(a2.label(), "A2");

    let b = service
        .create_version(session.id(), VersionParent::Base, "B")
        .unwrap();
    assert_eq!(b.label(), "B", "独立根版本应为 B，且不得继承 A 的修改");
    let dir_b = service.version_directory(session.id(), b.id()).unwrap();
    assert_eq!(
        read_bytes(&dir_b.join("app.txt")),
        original.as_bytes(),
        "B 必须从 Original 物化，而不是 A 的修改"
    );
    assert!(!dir_b.join("only_a.txt").exists());
    write_bytes(&dir_b.join("app.txt"), b_bytes.as_bytes());
    let b2 = service.ingest_version_round(session.id(), b.id()).unwrap();
    assert_eq!(b2.label(), "B2");

    // Original ↔ A / Original ↔ B / A ↔ B 的变更集合各自隔离。
    let orig_a = service
        .compare(session.id(), Side::Original, Side::Version(a2.id()))
        .unwrap();
    assert_eq!(
        changed_kind(&orig_a, "app.txt"),
        Some(ChangedKind::Modified)
    );
    assert_eq!(
        changed_kind(&orig_a, "only_a.txt"),
        Some(ChangedKind::Added)
    );
    assert_eq!(orig_a.len(), 2);

    let orig_b = service
        .compare(session.id(), Side::Original, Side::Version(b2.id()))
        .unwrap();
    assert_eq!(
        changed_kind(&orig_b, "app.txt"),
        Some(ChangedKind::Modified)
    );
    assert_eq!(changed_kind(&orig_b, "only_a.txt"), None);
    assert_eq!(orig_b.len(), 1);

    let a_b = service
        .compare(session.id(), Side::Version(a2.id()), Side::Version(b2.id()))
        .unwrap();
    assert_eq!(changed_kind(&a_b, "app.txt"), Some(ChangedKind::Modified));
    assert_eq!(changed_kind(&a_b, "only_a.txt"), Some(ChangedKind::Deleted));
    assert_eq!(a_b.len(), 2);

    let pair = |left: Side, right: Side, path: &str| {
        service.load_pair(session.id(), left, right, path).unwrap()
    };
    let original_pair = pair(Side::Original, Side::Version(a2.id()), "app.txt");
    assert_eq!(original_pair.left.as_deref(), Some(original.as_bytes()));
    assert_eq!(original_pair.right.as_deref(), Some(a_bytes.as_bytes()));
    let original_b_pair = pair(Side::Original, Side::Version(b2.id()), "app.txt");
    assert_eq!(original_b_pair.left.as_deref(), Some(original.as_bytes()));
    assert_eq!(original_b_pair.right.as_deref(), Some(b_bytes.as_bytes()));
    let between = pair(Side::Version(a2.id()), Side::Version(b2.id()), "app.txt");
    assert_eq!(between.left.as_deref(), Some(a_bytes.as_bytes()));
    assert_eq!(between.right.as_deref(), Some(b_bytes.as_bytes()));
    let added = pair(Side::Original, Side::Version(a2.id()), "only_a.txt");
    assert_eq!(added.left, None);
    assert_eq!(added.right.as_deref(), Some(&b"created by A\n"[..]));

    // 切换版本（物理物化目录与快照互相隔离）。
    assert_eq!(
        read_bytes(
            &service
                .version_directory(session.id(), a2.id())
                .unwrap()
                .join("app.txt")
        ),
        a_bytes.as_bytes()
    );
    assert_eq!(
        read_bytes(
            &service
                .version_directory(session.id(), b2.id())
                .unwrap()
                .join("app.txt")
        ),
        b_bytes.as_bytes()
    );
    assert_eq!(
        read_bytes(
            &service
                .version_directory(session.id(), a.id())
                .unwrap()
                .join("app.txt")
        ),
        a_bytes.as_bytes()
    );
}

#[test]
fn spec16_12_concurrent_same_file() {
    let mut original = String::new();
    for index in 1..=8 {
        writeln!(original, "shared line {index}").unwrap();
    }
    let a_bytes = original.replacen("shared line 1\n", "A version line 1\n", 1);
    let b_bytes = original.replacen("shared line 1\n", "B version line 1\n", 1);
    let repo = repo_with_files(&[("shared.txt", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "并发修改同一文件");

    let a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    write_bytes(
        &service
            .version_directory(session.id(), a.id())
            .unwrap()
            .join("shared.txt"),
        a_bytes.as_bytes(),
    );
    let a2 = service.ingest_version_round(session.id(), a.id()).unwrap();

    let b = service
        .create_version(session.id(), VersionParent::Base, "B")
        .unwrap();
    write_bytes(
        &service
            .version_directory(session.id(), b.id())
            .unwrap()
            .join("shared.txt"),
        b_bytes.as_bytes(),
    );
    let b2 = service.ingest_version_round(session.id(), b.id()).unwrap();

    // 两个版本快照各自保存自己的内容，互不覆盖。
    let a2_pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(a2.id()),
            "shared.txt",
        )
        .unwrap();
    assert_eq!(a2_pair.right.as_deref(), Some(a_bytes.as_bytes()));
    let b2_pair = service
        .load_pair(
            session.id(),
            Side::Original,
            Side::Version(b2.id()),
            "shared.txt",
        )
        .unwrap();
    assert_eq!(b2_pair.right.as_deref(), Some(b_bytes.as_bytes()));
    let a_vs_b = service
        .load_pair(
            session.id(),
            Side::Version(a2.id()),
            Side::Version(b2.id()),
            "shared.txt",
        )
        .unwrap();
    assert_eq!(a_vs_b.left.as_deref(), Some(a_bytes.as_bytes()));
    assert_eq!(a_vs_b.right.as_deref(), Some(b_bytes.as_bytes()));

    // 应用 A 后再看 B：工作区已是 A 的内容，B 的预检必须报告外部修改。
    approve_for_apply(&service, session.id(), a2.id());
    let preview_a = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(preview_a.preflight.is_ok());
    service.execute_apply(&preview_a.plan).unwrap();
    assert_eq!(
        read_bytes(&repo.path().join("shared.txt")),
        a_bytes.as_bytes()
    );

    let preview_b = service
        .plan_apply(session.id(), b2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(!preview_b.preflight.is_ok());
    let verdict = preview_b.preflight.verdict_for("shared.txt").unwrap();
    match verdict {
        FileVerdict::ExternalModification { expected, actual } => {
            assert_eq!(
                *expected,
                rw_apply::ExpectedState::from_bytes(original.as_bytes())
            );
            assert_eq!(
                actual.as_deref(),
                Some(rw_apply::sha256_hex(a_bytes.as_bytes()).as_str())
            );
        }
        other => panic!("expected ExternalModification for B, got {other:?}"),
    }

    // 即使人工重新批准 B，执行也会被预检拒绝且不产生任何写入。
    service
        .update_approval(session.id(), ApprovalAction::RevokeApproval)
        .unwrap();
    service
        .update_approval(session.id(), ApprovalAction::StartHumanReview)
        .unwrap();
    service
        .update_approval(
            session.id(),
            ApprovalAction::Approve {
                version_id: b2.id(),
            },
        )
        .unwrap();
    let error = service.execute_apply(&preview_b.plan).unwrap_err();
    assert!(
        matches!(
            error,
            ServiceError::Apply(ApplyError::PreflightFailed { .. })
        ),
        "unexpected error: {error:?}"
    );
    assert_eq!(
        read_bytes(&repo.path().join("shared.txt")),
        a_bytes.as_bytes()
    );
    assert_eq!(service.list_apply_history(session.id()).unwrap().len(), 1);
    assert_eq!(
        service.get_version(session.id(), b2.id()).unwrap().status(),
        VersionStatus::Active
    );
}

#[test]
fn spec16_13_annotation_relocation() {
    const ORIGINAL: &str = "pub fn alpha() -> i32 { 1 }\n\npub fn beta() -> i32 {\n    2\n}\n\npub fn gamma() -> i32 {\n    3\n}\n";
    let repo = repo_with_files(&[("src/lib.rs", ORIGINAL.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "批注定位");

    let a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let annotation = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                a.id(),
                "src/lib.rs",
                AnchorSide::Version,
                4,
                "beta 的返回值需要检查",
            ),
        )
        .unwrap();
    let original_anchor = annotation.target().anchor().unwrap().clone();
    assert_eq!(original_anchor.selected_text, "    2");
    assert_eq!(original_anchor.original_line, 4);

    let moved = format!("// 头部说明一\n// 头部说明二\n// 头部说明三\n{ORIGINAL}");
    let dir_a = service.version_directory(session.id(), a.id()).unwrap();
    write_bytes(&dir_a.join("src/lib.rs"), moved.as_bytes());
    let a2 = service.ingest_version_round(session.id(), a.id()).unwrap();

    let outcomes = service
        .relocate_annotations(session.id(), a.id(), a2.id())
        .unwrap();
    assert_eq!(outcomes.len(), 1);
    let outcome = &outcomes[0];
    assert_eq!(outcome.annotation_id, annotation.id());
    assert_eq!(
        outcome.relocation,
        Relocation::Moved { start: 7, end: 7 },
        "three inserted header lines move the anchor from 4 to 7"
    );
    assert!(!outcome.annotation.is_stale());
    let anchor = outcome.annotation.target().anchor().unwrap();
    assert_eq!(anchor.start_line, 7);
    assert_eq!(anchor.end_line, 7);
    assert_eq!(anchor.original_line, 4);
    assert_eq!(anchor.selected_text, "    2");
    assert_eq!(anchor.content_hash, original_anchor.content_hash);
    assert_eq!(anchor.version_id, a2.id());
    assert_ne!(anchor.blob_hash, original_anchor.blob_hash);
    assert!(!anchor.blob_hash.is_empty());
    assert!(
        outcome
            .annotation
            .audit()
            .iter()
            .any(|event| event.action == "anchor_relocated"),
        "relocation must be audited"
    );

    let persisted = service.get_annotation(annotation.id()).unwrap();
    let persisted_anchor = persisted.target().anchor().unwrap();
    assert_eq!(persisted_anchor.start_line, 7);
    assert_eq!(persisted_anchor.original_line, 4);
    assert!(!persisted.is_stale());
}

#[test]
fn spec16_14_annotation_invalidation() {
    // (a) 目标行被改写 -> Stale(ContentNotFound)，锚点保持原样、绝不自动改绑。
    {
        let original = "fn main() {\n    let unique_value = compute(42);\n    println!(\"{}\", unique_value);\n}\n";
        let rewritten = "fn main() {\n    let unique_value = compute(43);\n    // 新增的相似行，但不是同一段代码\n    println!(\"value={}\", unique_value);\n}\n";
        let repo = repo_with_files(&[("src/main.rs", original.as_bytes())]);
        let app = tempfile::tempdir().unwrap();
        let service = open_service(app.path());
        let session = new_session(&service, repo.path(), "批注失效");
        let a = service
            .create_version(session.id(), VersionParent::Base, "A")
            .unwrap();
        let annotation = service
            .add_annotation(
                session.id(),
                AddAnnotationRequest::line(
                    a.id(),
                    "src/main.rs",
                    AnchorSide::Version,
                    2,
                    "unique_value 的取值需要检查",
                ),
            )
            .unwrap();
        let before = annotation.target().anchor().unwrap().clone();

        let dir_a = service.version_directory(session.id(), a.id()).unwrap();
        write_bytes(&dir_a.join("src/main.rs"), rewritten.as_bytes());
        let a2 = service.ingest_version_round(session.id(), a.id()).unwrap();
        let outcomes = service
            .relocate_annotations(session.id(), a.id(), a2.id())
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        let outcome = &outcomes[0];
        assert!(
            matches!(
                outcome.relocation,
                Relocation::Stale {
                    reason: rw_service::StaleReason::ContentNotFound,
                    ..
                }
            ),
            "rewritten code must be Stale, got {:?}",
            outcome.relocation
        );
        assert!(outcome.annotation.is_stale());
        let after = outcome.annotation.target().anchor().unwrap();
        assert_eq!(after.start_line, before.start_line);
        assert_eq!(after.end_line, before.end_line);
        assert_eq!(after.original_line, before.original_line);
        assert_eq!(after.selected_text, before.selected_text);
        assert_eq!(after.content_hash, before.content_hash);
        assert_eq!(after.context_hash, before.context_hash);
        assert_eq!(after.blob_hash, before.blob_hash);
        assert_eq!(after.version_id, before.version_id);
        assert!(
            outcome.annotation.audit().iter().any(
                |event| event.action == "stale_changed" && event.details.contains("stale=true")
            ),
            "stale transition must be audited"
        );
        let persisted = service.get_annotation(annotation.id()).unwrap();
        assert!(persisted.is_stale());
        let persisted_anchor = persisted.target().anchor().unwrap();
        assert_eq!(persisted_anchor.start_line, before.start_line);
        assert_eq!(persisted_anchor.selected_text, before.selected_text);
    }

    // (b) 相同内容出现在两个等价上下文位置 -> Ambiguous，绝不任选其一。
    {
        let original = "// 重复代码块\nfn block() {\n    let value = compute();\n    let target_line = check(value);\n    use_value(value);\n}\n";
        let duplicated = "// 新头部\n// 新头部二\nlet alpha = 1;\nlet beta = 2;\n    let target_line = check(value);\nlet gamma = 3;\nlet delta = 4;\nlet epsilon = 5;\n    let target_line = check(value);\nlet zeta = 6;\nlet eta = 7;\n";
        let repo = repo_with_files(&[("src/dup.rs", original.as_bytes())]);
        let app = tempfile::tempdir().unwrap();
        let service = open_service(app.path());
        let session = new_session(&service, repo.path(), "歧义不自动绑定");
        let a = service
            .create_version(session.id(), VersionParent::Base, "A")
            .unwrap();
        let annotation = service
            .add_annotation(
                session.id(),
                AddAnnotationRequest::line(
                    a.id(),
                    "src/dup.rs",
                    AnchorSide::Version,
                    4,
                    "重复代码块中的处理步骤",
                ),
            )
            .unwrap();
        let before = annotation.target().anchor().unwrap().clone();

        let dir_a = service.version_directory(session.id(), a.id()).unwrap();
        write_bytes(&dir_a.join("src/dup.rs"), duplicated.as_bytes());
        let a2 = service.ingest_version_round(session.id(), a.id()).unwrap();
        let outcomes = service
            .relocate_annotations(session.id(), a.id(), a2.id())
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        let outcome = &outcomes[0];
        match &outcome.relocation {
            Relocation::Ambiguous { candidates } => {
                assert_eq!(
                    candidates,
                    &vec![
                        rw_service::LineRange::new(5, 5),
                        rw_service::LineRange::new(9, 9)
                    ]
                );
            }
            other => panic!("expected Ambiguous for duplicated context, got {other:?}"),
        }
        assert!(outcome.annotation.is_stale());
        let after = outcome.annotation.target().anchor().unwrap();
        assert_eq!(after.start_line, before.start_line);
        assert_eq!(after.selected_text, before.selected_text);
        assert_eq!(after.content_hash, before.content_hash);
        assert_eq!(after.version_id, before.version_id);
        assert_eq!(
            after.start_line, before.start_line,
            "Ambiguous must never auto-bind to one candidate"
        );
        let persisted = service.get_annotation(annotation.id()).unwrap();
        assert!(persisted.is_stale());
        assert_eq!(
            persisted.target().anchor().unwrap().start_line,
            before.start_line
        );
    }
}

// ---------------------------------------------------------------------------
// 15–19 AI 评估四态与人工 Override
// ---------------------------------------------------------------------------

#[test]
fn spec16_15_ai_accepted() {
    let fixture = math_fixture("请补充注释说明 0 也会返回 true，避免调用方误用。");
    let doc = accepted_doc(&fixture.annotation, "assess-accepted-001");
    let report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &doc.to_string())
        .unwrap();
    let annotation = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_valid_import(&annotation, &report, AssessmentVerdict::Accepted);
    assert_eq!(
        annotation.latest_assessment().unwrap().evidence.len(),
        2,
        "all fact evidence should be imported"
    );

    // 无效文档：证据行号越界 -> 返回无效报告且不落库。
    let mut bad = accepted_doc(&fixture.annotation, "assess-accepted-invalid-001");
    bad["evidence"] = json!([
        {"file": "src/math.rs", "start_line": 99, "end_line": 99,
         "description": "越界证据", "kind": "fact"}
    ]);
    let bad_report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &bad.to_string())
        .unwrap();
    assert!(!bad_report.is_valid());
    assert!(
        bad_report
            .error_codes()
            .contains(&"evidence_line_out_of_range"),
        "errors: {:?}",
        bad_report.error_codes()
    );
    let unchanged = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_eq!(unchanged.assessments().len(), 1);
    assert_eq!(unchanged.status(), AnnotationStatus::Assessed);

    // 严格解析拒绝：错误 schema、未知字段。
    let mut wrong_schema = accepted_doc(&fixture.annotation, "assess-accepted-002");
    wrong_schema["schema"] = json!("rw.assessment/9.9");
    let error = fixture
        .service
        .import_assessment(
            fixture.session,
            fixture.annotation.id(),
            &wrong_schema.to_string(),
        )
        .unwrap_err();
    assert!(
        matches!(error, ServiceError::Assessment(_)),
        "wrong schema should be a parse error, got {error:?}"
    );
    let mut unknown_field = accepted_doc(&fixture.annotation, "assess-accepted-003");
    unknown_field["human_decision"] = json!("agree_with_ai");
    let error = fixture
        .service
        .import_assessment(
            fixture.session,
            fixture.annotation.id(),
            &unknown_field.to_string(),
        )
        .unwrap_err();
    assert!(
        matches!(error, ServiceError::Assessment(_)),
        "unknown field should be rejected, got {error:?}"
    );
    let malformed = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), "{not json")
        .unwrap_err();
    assert!(matches!(malformed, ServiceError::Assessment(_)));

    // 非 Agent assessor 被服务层拒绝。
    let mut human_doc = accepted_doc(&fixture.annotation, "assess-accepted-004");
    human_doc["assessor"] = json!({"kind": "human", "name": "测试员"});
    let error = fixture
        .service
        .import_assessment(
            fixture.session,
            fixture.annotation.id(),
            &human_doc.to_string(),
        )
        .unwrap_err();
    assert!(
        matches!(error, ServiceError::InvalidInput(_)),
        "human assessor must be rejected, got {error:?}"
    );
    assert_eq!(
        fixture
            .service
            .get_annotation(fixture.annotation.id())
            .unwrap()
            .assessments()
            .len(),
        1
    );
}

#[test]
fn spec16_16_ai_partially_accepted() {
    let fixture = math_fixture("把 value % 2 == 0 改成显式分支，先判断 0 再取模。");
    let doc = partially_accepted_doc(&fixture.annotation, "assess-partial-001");
    let report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &doc.to_string())
        .unwrap();
    let annotation = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_valid_import(&annotation, &report, AssessmentVerdict::PartiallyAccepted);
    let assessment = annotation.latest_assessment().unwrap();
    assert_eq!(
        assessment.alternative.as_deref(),
        Some("保留 value % 2 == 0 逻辑，仅补充注释说明 0 是偶数，而不是增加显式分支")
    );
    assert!(!assessment.risks.is_empty());

    // 无效文档：缺 alternative 与 planned_changes。
    let mut bad = partially_accepted_doc(&fixture.annotation, "assess-partial-invalid-001");
    bad["alternative"] = Value::Null;
    bad["planned_changes"] = json!([]);
    let bad_report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &bad.to_string())
        .unwrap();
    assert!(!bad_report.is_valid());
    let codes = bad_report.error_codes();
    assert!(codes.contains(&"missing_alternative"), "errors: {codes:?}");
    assert!(
        codes.contains(&"missing_planned_changes"),
        "errors: {codes:?}"
    );
    let unchanged = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_eq!(unchanged.assessments().len(), 1);
    assert_eq!(unchanged.status(), AnnotationStatus::Assessed);
}

#[test]
fn spec16_17_ai_rejected() {
    let fixture =
        math_fixture("这里对 0 返回 true 有误：0 不是偶数，应改为 value != 0 && value % 2 == 0。");
    let doc = rejected_doc(&fixture.annotation, "assess-rejected-001");
    let report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &doc.to_string())
        .unwrap();
    let annotation = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_valid_import(&annotation, &report, AssessmentVerdict::Rejected);
    let assessment = annotation.latest_assessment().unwrap();
    assert!(!assessment.risks.is_empty());
    assert!(assessment.alternative.is_none());
    assert!(
        annotation.body().contains("0 不是偶数"),
        "AI rejection must not delete or rewrite the human annotation"
    );
    assert_eq!(annotation.assessments().len(), 1);

    // 无效文档：驳回缺风险且未回答替代方案。
    let mut bad = rejected_doc(&fixture.annotation, "assess-rejected-invalid-001");
    bad["risks"] = json!([]);
    bad["alternative"] = Value::Null;
    bad["reasoning_summary"] = json!("0 是偶数，批注假设错误。");
    let bad_report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &bad.to_string())
        .unwrap();
    assert!(!bad_report.is_valid());
    let codes = bad_report.error_codes();
    assert!(codes.contains(&"missing_risks"), "errors: {codes:?}");
    assert!(
        codes.contains(&"missing_alternative_statement"),
        "errors: {codes:?}"
    );
    let unchanged = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_eq!(unchanged.assessments().len(), 1);
    assert!(!unchanged.is_resolved());
    assert!(unchanged.human_decision().is_none());
}

#[test]
fn spec16_18_ai_need_clarification() {
    let fixture = math_fixture("这里处理得不对，调整一下。");
    let doc = need_clarification_doc(&fixture.annotation, "assess-clarify-001");
    let report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &doc.to_string())
        .unwrap();
    let annotation = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_valid_import(&annotation, &report, AssessmentVerdict::NeedClarification);
    let assessment = annotation.latest_assessment().unwrap();
    assert_eq!(assessment.questions.len(), 2);
    assert!(!assessment.questions.iter().any(|q| q.trim().is_empty()));
    assert!(
        annotation
            .audit()
            .iter()
            .any(|event| event.action == "assessment_added")
    );

    // 无效文档：没有澄清问题却给出计划修改。
    let mut bad = need_clarification_doc(&fixture.annotation, "assess-clarify-invalid-001");
    bad["clarification_questions"] = json!([]);
    bad["planned_changes"] = json!(["顺手重构 is_even 函数"]);
    let bad_report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &bad.to_string())
        .unwrap();
    assert!(!bad_report.is_valid());
    let codes = bad_report.error_codes();
    assert!(codes.contains(&"missing_questions"), "errors: {codes:?}");
    assert!(
        codes.contains(&"planned_change_on_clarification"),
        "errors: {codes:?}"
    );

    // 笼统问题同样无效。
    let mut vague = need_clarification_doc(&fixture.annotation, "assess-clarify-invalid-002");
    vague["clarification_questions"] = json!(["信息不足"]);
    let vague_report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &vague.to_string())
        .unwrap();
    assert!(!vague_report.is_valid());
    assert!(
        vague_report.error_codes().contains(&"vague_question"),
        "errors: {:?}",
        vague_report.error_codes()
    );
    let unchanged = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_eq!(unchanged.assessments().len(), 1);
    assert_eq!(unchanged.status(), AnnotationStatus::Assessed);
}

#[test]
fn spec16_19_human_override() {
    let fixture =
        math_fixture("这里对 0 返回 true 有误：0 不是偶数，应改为 value != 0 && value % 2 == 0。");
    let doc = rejected_doc(&fixture.annotation, "assess-override-001");
    let report = fixture
        .service
        .import_assessment(fixture.session, fixture.annotation.id(), &doc.to_string())
        .unwrap();
    let assessed = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_valid_import(&assessed, &report, AssessmentVerdict::Rejected);
    let original_assessment = assessed.latest_assessment().unwrap().clone();
    let original_risks = original_assessment.risks.clone();

    let instruction =
        "坚持修改：在第 3 行前增加显式判断 if value == 0 { return true; }，保留取模判断。";
    let decision = DecisionKind::Override {
        instruction: instruction.to_owned(),
        risks_acknowledged: vec!["与数学定义不一致".to_owned()],
    };
    let decided = fixture
        .service
        .record_decision(
            fixture.annotation.id(),
            decision.clone(),
            Some("已知悉 AI 驳回与风险，仍按人工指令执行".to_owned()),
        )
        .unwrap();
    assert_eq!(decided.status(), AnnotationStatus::Decided);
    assert_eq!(decided.human_decision().unwrap().kind, decision);
    assert_eq!(
        decided.human_decision().unwrap().decided_by,
        Actor::human("测试员")
    );
    assert_eq!(
        decided.human_decision().unwrap().assessment_index,
        Some(0),
        "override must reference the retained AI assessment"
    );
    assert_eq!(
        decided.assessments().len(),
        1,
        "AI 驳回不得删除原评估与批注"
    );
    assert_eq!(decided.assessments()[0], original_assessment);
    assert_eq!(decided.latest_assessment().unwrap().risks, original_risks);
    assert!(
        !decided.is_resolved(),
        "Override 不等于已解决，仍需修改与人工确认"
    );
    let audit = decided.audit();
    let decision_event = audit
        .iter()
        .find(|event| event.action == "decision_recorded")
        .expect("override must be audited");
    assert!(
        decision_event.details.contains("override:")
            && decision_event.details.contains(instruction),
        "audit details: {}",
        decision_event.details
    );
    assert!(decision_event.details.contains("risks acknowledged: 1"));
    assert_eq!(decision_event.actor, Actor::human("测试员"));

    // 修改计划从 Override 推导为 Modify，并使用人工最终指令作为描述。
    let target = fixture
        .service
        .create_version(
            fixture.session,
            VersionParent::Version {
                version_id: fixture.version,
            },
            "Agent 目标版本",
        )
        .unwrap();
    let stored = fixture
        .service
        .build_plan(fixture.session, fixture.version, target.id())
        .unwrap();
    assert_eq!(stored.plan.tasks().len(), 1);
    let task = &stored.plan.tasks()[0];
    assert_eq!(task.annotation_id, fixture.annotation.id());
    assert_eq!(task.action, PlanAction::Modify);
    assert_eq!(task.description, instruction);
    assert!(stored.plan.approved_by().is_none(), "计划需人工确认");
    let confirmed = fixture.service.confirm_plan(stored.id).unwrap();
    assert!(confirmed.plan.is_approved());
    assert_eq!(confirmed.plan.approved_by(), Some(&Actor::human("测试员")));
    assert_eq!(
        fixture.service.get_plan(stored.id).unwrap().plan,
        confirmed.plan
    );

    // 原批注仍保留原 AI 驳回评估与风险。
    let persisted = fixture
        .service
        .get_annotation(fixture.annotation.id())
        .unwrap();
    assert_eq!(persisted.assessments().len(), 1);
    assert_eq!(
        persisted.latest_assessment().unwrap().verdict,
        AssessmentVerdict::Rejected
    );
    assert_eq!(persisted.latest_assessment().unwrap().risks, original_risks);
    assert_eq!(persisted.human_decision().unwrap().kind, decision);
}

// ---------------------------------------------------------------------------
// 20–23 冲突检测、Apply 拒绝 / 回滚、异常退出恢复
// ---------------------------------------------------------------------------

#[test]
fn spec16_20_annotation_conflict() {
    const SRC: &str = "pub fn work() {\n    run_sync();\n}\n";
    let repo = repo_with_files(&[("src/work.rs", SRC.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "多批注冲突");
    let version = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let first = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version.id(),
                "src/work.rs",
                AnchorSide::Version,
                2,
                "这里应改为同步调用，并删除回调包装。",
            ),
        )
        .unwrap();
    let second = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version.id(),
                "src/work.rs",
                AnchorSide::Version,
                2,
                "这里应改为异步调用，并禁用阻塞等待。",
            ),
        )
        .unwrap();

    let relations = service.relations(session.id()).unwrap();
    assert_eq!(relations.len(), 1, "relations: {relations:?}");
    let relation = &relations[0];
    assert_eq!(relation.kind, RelationKind::Conflict);
    assert_eq!(relation.source_id, first.id());
    assert_eq!(relation.target_id, second.id());
    assert!(
        relation
            .conflicting_terms
            .iter()
            .any(|term| term == "同步/异步"),
        "conflicting terms: {:?}",
        relation.conflicting_terms
    );
    assert!(relation.similarity.is_some());
    assert!(!relation.reason.is_empty());

    // 关系只是建议：不得合并、改写或删除任何批注。
    let annotations = service
        .list_annotations(session.id(), Some(&rw_service::AnnotationFilter::default()))
        .unwrap();
    assert_eq!(annotations.len(), 2);
    let first_after = service.get_annotation(first.id()).unwrap();
    let second_after = service.get_annotation(second.id()).unwrap();
    assert_eq!(first_after.body(), first.body());
    assert_eq!(second_after.body(), second.body());
    assert!(first_after.human_decision().is_none());
    assert!(second_after.human_decision().is_none());
    assert!(!first_after.is_resolved());
    assert!(!second_after.is_resolved());
}

#[test]
fn spec16_21_apply_external_change() {
    let original_a = b"alpha original\n";
    let original_b = b"beta original\n";
    let repo = repo_with_files(&[("a.txt", original_a), ("b.txt", original_b)]);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "外部修改拒绝");

    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        write_bytes(&dir.join("a.txt"), b"a from version\n");
        write_bytes(&dir.join("b.txt"), b"b from version\n");
        write_bytes(&dir.join("c.txt"), b"c created by version\n");
    });
    approve_for_apply(&service, session.id(), a2.id());
    let preview = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(
        preview.preflight.is_ok(),
        "preflight: {:?}",
        preview.preflight
    );

    // 用户在会话开始后外部修改 b.txt。
    let external = b"beta edited by user after plan\n";
    write_bytes(&repo.path().join("b.txt"), external);

    let fresh = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(!fresh.preflight.is_ok());
    match fresh.preflight.verdict_for("b.txt").unwrap() {
        FileVerdict::ExternalModification { expected, actual } => {
            assert_eq!(*expected, rw_apply::ExpectedState::from_bytes(original_b));
            assert_eq!(
                actual.as_deref(),
                Some(rw_apply::sha256_hex(external).as_str())
            );
        }
        other => panic!("expected ExternalModification, got {other:?}"),
    }
    for path in ["a.txt", "c.txt"] {
        assert_eq!(fresh.preflight.verdict_for(path), Some(&FileVerdict::Ok));
    }

    let error = service.execute_apply(&preview.plan).unwrap_err();
    assert!(
        matches!(
            error,
            ServiceError::Apply(ApplyError::PreflightFailed { .. })
        ),
        "unexpected error: {error:?}"
    );
    // 不允许任何部分写入。
    assert_eq!(read_bytes(&repo.path().join("a.txt")), original_a);
    assert_eq!(read_bytes(&repo.path().join("b.txt")), external);
    assert!(!repo.path().join("c.txt").exists());
    assert!(no_temp_files(repo.path()).is_empty());
    assert!(service.list_apply_history(session.id()).unwrap().is_empty());
    assert_eq!(
        service.get_version(session.id(), a2.id()).unwrap().status(),
        VersionStatus::Active
    );
    // 不产生任何 journal。
    let mut journals = Vec::new();
    if let Ok(entries) = fs::read_dir(app.path().join("apply")) {
        for entry in entries.flatten() {
            if entry.path().join("journal.json").exists() {
                journals.push(entry.path());
            }
        }
    }
    assert!(journals.is_empty(), "no journal expected: {journals:?}");
}

#[test]
fn spec16_22_apply_midway_failure() {
    const FILE_COUNT: usize = 48;
    let originals: Vec<Vec<u8>> = (0..FILE_COUNT)
        .map(|index| format!("original content {index:02}\n").into_bytes())
        .collect();
    let files: Vec<(String, Vec<u8>)> = originals
        .iter()
        .enumerate()
        .map(|(index, bytes)| (format!("f{index:02}.txt"), bytes.clone()))
        .collect();
    let file_refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect();
    let repo = repo_with_files(&file_refs);
    let app = tempfile::tempdir().unwrap();
    let service = open_service(app.path());
    let session = new_session(&service, repo.path(), "Apply 中途失败回滚");

    let (_, a2) = edit_root_version(&service, session.id(), "A", |dir| {
        for index in 0..FILE_COUNT {
            write_bytes(
                &dir.join(format!("f{index:02}.txt")),
                format!("applied content {index:02}\n").as_bytes(),
            );
        }
    });
    approve_for_apply(&service, session.id(), a2.id());
    let preview = service
        .plan_apply(session.id(), a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(
        preview.preflight.is_ok(),
        "preflight: {:?}",
        preview.preflight
    );
    assert_eq!(preview.plan.changes.len(), FILE_COUNT);

    // 在 journal 出现后（即预检与准备完成）锁住最后一个目标（不含 FILE_SHARE_DELETE），
    // 使前面的文件已经替换后，最后一个文件的重命名失败并触发完整回滚。
    let apply_root: PathBuf = app.path().join("apply");
    let last_target: PathBuf = repo.path().join(format!("f{:02}.txt", FILE_COUNT - 1));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_watcher = Arc::clone(&stop);
    let (locked_tx, locked_rx) = mpsc::channel::<bool>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let watcher = thread::spawn(move || {
        use std::os::windows::fs::OpenOptionsExt;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut locked: Option<fs::File> = None;
        while !stop_watcher.load(Ordering::SeqCst) && Instant::now() < deadline {
            let journal_visible = fs::read_dir(&apply_root).ok().is_some_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| entry.path().join("journal.json").is_file())
            });
            if journal_visible {
                let handle = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    // FILE_SHARE_READ(0x1) | FILE_SHARE_WRITE(0x2)，故意不含 FILE_SHARE_DELETE。
                    .share_mode(0x1 | 0x2)
                    .open(&last_target)
                    .expect("open last target with delete-share lock");
                locked = Some(handle);
                break;
            }
            thread::sleep(Duration::from_micros(200));
        }
        let got = locked.is_some();
        let _ = locked_tx.send(got);
        if got {
            let _ = release_rx.recv_timeout(Duration::from_secs(30));
        }
        drop(locked);
    });

    let result = service.execute_apply(&preview.plan);
    stop.store(true, Ordering::SeqCst);
    let locked_ok = locked_rx
        .recv_timeout(Duration::from_secs(15))
        .unwrap_or(false);
    let _ = release_tx.send(());
    watcher.join().unwrap();
    assert!(
        locked_ok,
        "watcher failed to lock the last target after the journal appeared"
    );
    let error = result.expect_err("Apply must fail when a target is locked mid-commit");
    assert!(
        matches!(error, ServiceError::Apply(ApplyError::Io { .. })),
        "expected mid-commit IO error, got {error:?}"
    );

    // 全部文件回滚到原始字节，无残留临时文件，无历史记录，版本仍为 Active。
    for (index, original) in originals.iter().enumerate() {
        let path = repo.path().join(format!("f{index:02}.txt"));
        assert_eq!(
            &read_bytes(&path),
            original,
            "f{index:02}.txt must be rolled back to original bytes"
        );
    }
    assert!(
        no_temp_files(repo.path()).is_empty(),
        "leftover temps: {:?}",
        no_temp_files(repo.path())
    );
    assert!(service.list_apply_history(session.id()).unwrap().is_empty());
    assert_eq!(
        service.get_version(session.id(), a2.id()).unwrap().status(),
        VersionStatus::Active
    );

    // journal 记录 RolledBack。
    let mut journals: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(app.path().join("apply")).unwrap().flatten() {
        let dir = entry.path();
        if dir.join("journal.json").is_file() {
            journals.push(dir);
        }
    }
    assert_eq!(journals.len(), 1, "expected exactly one journal dir");
    let record = load_record(&journals[0]).unwrap().expect("journal file");
    assert_eq!(record.state, JournalState::RolledBack);
    assert!(
        !record.files.iter().any(|file| file.done),
        "rolled back record should clear done flags"
    );
}

#[test]
fn spec16_23_crash_recovery() {
    let f1_original = b"first original\n";
    let f2_original = b"second original\n";
    let f1_applied = b"first applied\n";
    let f2_applied = b"second applied\n";
    let repo = repo_with_files(&[("f1.txt", f1_original), ("f2.txt", f2_original)]);
    let app = tempfile::tempdir().unwrap();
    let session_id;
    let version_a;
    let version_a2;
    let annotation_id;
    let history_id;
    let journal_dir;

    {
        let service = open_service(app.path());
        let session = new_session(&service, repo.path(), "异常退出恢复");
        session_id = session.id();
        let a = service
            .create_version(session_id, VersionParent::Base, "A")
            .unwrap();
        version_a = a.id();
        let dir_a = service.version_directory(session_id, version_a).unwrap();
        write_bytes(&dir_a.join("f1.txt"), f1_applied);
        write_bytes(&dir_a.join("f2.txt"), f2_applied);
        let a2 = service.ingest_version_round(session_id, version_a).unwrap();
        version_a2 = a2.id();

        let annotation = service
            .add_annotation(
                session_id,
                AddAnnotationRequest::line(
                    version_a2,
                    "f1.txt",
                    AnchorSide::Version,
                    1,
                    "崩溃恢复后批注仍在",
                ),
            )
            .unwrap();
        annotation_id = annotation.id();
        let doc = json!({
            "schema": "rw.assessment/0.1",
            "assessment_id": "assess-recovery-001",
            "comment_id": annotation.id().to_string(),
            "assessment": "accepted",
            "confidence": 0.9,
            "intent": "在 f1.txt 第一行补充状态说明",
            "reasoning_summary": "第 1 行是文件的首行内容，补充状态说明合理。",
            "evidence": [{
                "file": "f1.txt",
                "start_line": 1,
                "end_line": 1,
                "description": "f1.txt 第一行可补充说明",
                "kind": "fact"
            }],
            "risks": [],
            "alternative": null,
            "requires_human_decision": true,
            "planned_changes": ["在第一行补充状态说明"],
            "clarification_questions": [],
            "inferences": [],
            "relations": [],
            "assessor": {"kind": "external_agent", "name": "review-agent"},
            "assessed_at": "2026-12-16T00:00:00Z"
        });
        let report = service
            .import_assessment(session_id, annotation_id, &doc.to_string())
            .unwrap();
        assert!(report.is_valid(), "errors: {:?}", report.error_codes());

        approve_for_apply(&service, session_id, version_a2);
        let preview = service
            .plan_apply(session_id, version_a2, ApplyScope::Whole)
            .unwrap();
        assert!(preview.preflight.is_ok());
        let outcome = service.execute_apply(&preview.plan).unwrap();
        history_id = outcome.history_id;
        journal_dir = PathBuf::from(
            &service.list_apply_history(session_id).unwrap()[0]
                .record
                .journal_path,
        );
    }
    assert_eq!(read_bytes(&repo.path().join("f1.txt")), f1_applied);
    assert_eq!(read_bytes(&repo.path().join("f2.txt")), f2_applied);

    // 模拟异常退出：f1 已替换、f2 尚未替换时进程消失（journal 处于 Committing，done 未落盘）。
    let mut record = load_record(&journal_dir).unwrap().expect("journal exists");
    record.state = JournalState::Committing;
    record.completed_at_unix_ms = None;
    for file in &mut record.files {
        file.done = false;
    }
    fs::write(
        journal_dir.join("journal.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    write_bytes(&repo.path().join("f2.txt"), f2_original);
    assert_eq!(read_bytes(&repo.path().join("f1.txt")), f1_applied);
    assert_eq!(read_bytes(&repo.path().join("f2.txt")), f2_original);

    // 在同一数据根上重新打开服务：恢复未完成事务，保留会话 / 版本 / 批注。
    let reopened = open_service(app.path());
    let recovery = reopened.startup_recovery();
    assert!(
        recovery.errors.is_empty(),
        "recovery errors: {:?}",
        recovery.errors
    );
    assert_eq!(recovery.recovered.len(), 1);
    assert_eq!(recovery.recovered[0].tx_id, record.id);
    assert_eq!(recovery.recovered[0].action, RecoveryAction::RolledBack);

    assert_eq!(
        read_bytes(&repo.path().join("f1.txt")),
        f1_original,
        "f1 must be rolled back to its original bytes"
    );
    assert_eq!(read_bytes(&repo.path().join("f2.txt")), f2_original);
    assert!(no_temp_files(repo.path()).is_empty());
    let recovered_record = load_record(&journal_dir).unwrap().expect("journal");
    assert_eq!(recovered_record.state, JournalState::RolledBack);
    let history = reopened.list_apply_history(session_id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, history_id);
    assert_eq!(history[0].record.state, "rolled_back");

    // 会话、版本、批注与评估均完整保留，快照内容可读。
    let session = reopened.get_session(session_id).unwrap();
    assert_eq!(session.title(), "异常退出恢复");
    let versions = reopened.list_versions(session_id).unwrap();
    let labels: Vec<&str> = versions.iter().map(|version| version.label()).collect();
    assert_eq!(labels, vec!["A", "A2"]);
    assert!(versions.iter().any(|version| version.id() == version_a));
    assert!(versions.iter().any(|version| version.id() == version_a2));

    let annotation = reopened.get_annotation(annotation_id).unwrap();
    assert_eq!(annotation.body(), "崩溃恢复后批注仍在");
    assert_eq!(annotation.author(), &Actor::human("测试员"));
    let anchor = annotation.target().anchor().unwrap();
    assert_eq!(anchor.file, "f1.txt");
    assert_eq!(anchor.start_line, 1);
    assert_eq!(anchor.selected_text, "first applied");
    assert_eq!(
        annotation.latest_assessment().unwrap().verdict,
        AssessmentVerdict::Accepted
    );
    assert_eq!(annotation.assessments().len(), 1);

    let pair = reopened
        .load_pair(
            session_id,
            Side::Original,
            Side::Version(version_a2),
            "f1.txt",
        )
        .unwrap();
    assert_eq!(pair.left.as_deref(), Some(&f1_original[..]));
    assert_eq!(pair.right.as_deref(), Some(&f1_applied[..]));

    // 再次启动不会重复恢复。
    drop(reopened);
    let reopened_again = open_service(app.path());
    assert!(reopened_again.startup_recovery().recovered.is_empty());
    assert!(reopened_again.startup_recovery().errors.is_empty());
}
