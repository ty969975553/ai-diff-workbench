//! rw-service 必要测试：Phase 6 端到端闭环 + 关键流程/算法聚焦测试（真实 git CLI 仓库）。

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::atomic::AtomicBool;

use common::{
    commit_all, fingerprint, git, head_commit, init_repo, read_bytes, repo_with_files, write_bytes,
};
use rw_diff_engine::{DiffOptions, FileStatus, TextDocument, diff_file};
use rw_service::{
    Actor, AddAnnotationRequest, AgentImportOutcome, Annotation, ApplyMode, ApplyScope,
    ApprovalAction, ApprovalState, AssessmentVerdict, ChangedKind, DecisionKind, EolStyle,
    HumanIdentity, ImplementationStatus, PackageKind, Relocation, ReviewService, ServiceError,
    SessionId, Side, VersionId, VersionParent, VersionStatus,
};
use serde_json::json;

const LIB_ORIGINAL: &str = "pub fn greeting(name: &str) -> String {\n    // 中文注释：拼接问候语\n    let prefix = \"你好\";\n    format!(\"{prefix}，{name}！\")\n}\n\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
const LIB_A2: &str = "pub fn greeting(name: &str) -> String {\n    // 中文注释：拼接问候语\n    let prefix = \"你好\";\n    format!(\"{prefix}，{name}\")\n}\n\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
const LIB_A3: &str = "pub fn greeting(name: &str) -> String {\n    // 中文注释：拼接问候语\n    let prefix = \"你好\";\n    format!(\"{prefix}，{name}。\")\n}\n\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
const NOTES_ORIGINAL: &str = "第一行中文\r\n第二行 line\r\n";

fn approve_for_apply(
    service: &ReviewService,
    session: SessionId,
    version: VersionId,
) -> rw_service::ReviewApproval {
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
    approval
}

fn valid_assessment_json(annotation: &Annotation) -> String {
    json!({
        "schema": "rw.assessment/0.1",
        "assessment_id": "assess-001",
        "comment_id": annotation.id().to_string(),
        "assessment": "accepted",
        "confidence": 0.9,
        "intent": "在问候语模板中补充中文句末标点",
        "reasoning_summary": "注释说明这是完整问候语，当前格式模板缺少句末标点，接受该批注有充分技术依据。",
        "evidence": [{
            "file": "src/lib.rs",
            "start_line": 4,
            "end_line": 4,
            "description": "第 4 行格式模板的 name 后没有句末标点",
            "kind": "fact"
        }],
        "risks": [],
        "alternative": null,
        "requires_human_decision": true,
        "clarification_questions": [],
        "planned_changes": ["修改 format! 模板，在 name 后补充中文句号"],
        "inferences": [],
        "relations": [],
        "assessor": {"kind": "external_agent", "name": "review-bot"},
        "assessed_at": "2026-12-15T00:00:00Z"
    })
    .to_string()
}

fn write_agent_result(
    path: &std::path::Path,
    package_id: &str,
    session: SessionId,
    source: VersionId,
    target: VersionId,
    annotation: &Annotation,
) {
    let content = json!({
        "schema": "rw.agent-result/v1",
        "package_id": package_id,
        "session_id": session.to_string(),
        "source_version": source.to_string(),
        "new_version": target.to_string(),
        "agent": {"name": "external-coder", "run_id": "run-1"},
        "changes": [{
            "annotation_id": annotation.id().to_string(),
            "status": "modified",
            "description": "已按批注在格式模板中补充中文句号",
            "files": ["src/lib.rs"]
        }],
        "modified_files": ["src/lib.rs", "src/agent_note.txt"],
        "deleted_files": [],
        "tests": [{
            "command": "cargo test",
            "exit_code": 0,
            "output_summary": "all tests passed",
            "status": "passed"
        }],
        "unresolved_items": [],
        "assessments": [],
        "notes": "Agent 第二轮修改"
    });
    write_bytes(
        path,
        serde_json::to_string_pretty(&content).unwrap().as_bytes(),
    );
}

fn assert_duplicate_import(
    service: &ReviewService,
    repo: &std::path::Path,
    session: SessionId,
    target: VersionId,
    annotation_id: rw_service::AnnotationId,
    result_path: &std::path::Path,
) {
    let outcome: AgentImportOutcome = service.import_agent_result(session, result_path).unwrap();
    assert!(outcome.duplicate, "重复导入应标记为 duplicate");
    assert!(outcome.plan.is_none());
    assert_eq!(outcome.version.as_ref().map(|v| v.id()), Some(target));
    assert_eq!(service.list_versions(session).unwrap().len(), 3);
    let annotation = service.get_annotation(annotation_id).unwrap();
    assert_eq!(annotation.replies().len(), 1, "重复导入不得重复追加回复");
    assert_eq!(
        annotation.modifications().len(),
        1,
        "重复导入不得重复追加修改记录"
    );
    assert_eq!(
        read_bytes(&repo.join("src/lib.rs")),
        LIB_ORIGINAL.as_bytes(),
        "重复导入不得写入用户工作区"
    );
}

#[test]
fn phase6_acceptance_loop_end_to_end() {
    let app = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    init_repo(repo.path());
    write_bytes(&repo.path().join("src/lib.rs"), LIB_ORIGINAL.as_bytes());
    write_bytes(&repo.path().join("notes.txt"), NOTES_ORIGINAL.as_bytes());
    write_bytes(&repo.path().join("README.md"), b"# Demo\n");
    commit_all(repo.path(), "initial commit");
    let initial_head = head_commit(repo.path());

    let service = ReviewService::open(app.path(), HumanIdentity::new("李雷")).unwrap();
    assert!(service.startup_recovery().recovered.is_empty());
    let before = fingerprint(repo.path());
    let session = service
        .create_session(repo.path(), "Phase 6 验收", &AtomicBool::new(false), None)
        .unwrap();
    let after = fingerprint(repo.path());
    assert_eq!(
        before, after,
        "create_session 必须对用户仓库字节与 mtime 零写入"
    );

    let version_a = service
        .create_version(session.id(), VersionParent::Base, "第一轮")
        .unwrap();
    assert_eq!(version_a.label(), "A");
    let dir_a = service
        .version_directory(session.id(), version_a.id())
        .unwrap();
    assert_eq!(
        read_bytes(&dir_a.join("notes.txt")),
        NOTES_ORIGINAL.as_bytes()
    );
    write_bytes(&dir_a.join("src/lib.rs"), LIB_A2.as_bytes());
    let version_a2 = service
        .ingest_version_round(session.id(), version_a.id())
        .unwrap();
    assert_eq!(version_a2.label(), "A2");
    assert_eq!(
        version_a2.parent(),
        VersionParent::Version {
            version_id: version_a.id()
        }
    );
    assert!(
        version_a2.change_records()[0]
            .files
            .contains(&"src/lib.rs".to_owned())
    );

    let annotation = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version_a2.id(),
                "src/lib.rs",
                rw_service::AnchorSide::Version,
                4,
                "问候语缺少句末标点，请在模板中保留中文句号。",
            ),
        )
        .unwrap();
    assert_eq!(annotation.author(), &Actor::human("李雷"));
    let anchor = annotation.target().anchor().unwrap();
    assert_eq!(anchor.start_line, 4);
    assert!(anchor.selected_text.contains("format!"));
    assert!(!anchor.content_hash.is_empty() && !anchor.blob_hash.is_empty());

    let report = service
        .import_assessment(
            session.id(),
            annotation.id(),
            &valid_assessment_json(&annotation),
        )
        .unwrap();
    assert!(report.is_valid(), "校验错误：{:?}", report.errors);
    let annotation = service.get_annotation(annotation.id()).unwrap();
    assert_eq!(
        annotation.latest_assessment().unwrap().verdict,
        AssessmentVerdict::Accepted
    );
    assert!(annotation.latest_assessment().unwrap().assessor.is_agent());

    let annotation = service
        .record_decision(
            annotation.id(),
            DecisionKind::AgreeWithAi,
            Some("同意".to_owned()),
        )
        .unwrap();
    assert_eq!(annotation.status(), rw_service::AnnotationStatus::Decided);

    let version_a3 = service
        .create_version(
            session.id(),
            VersionParent::Version {
                version_id: version_a2.id(),
            },
            "Agent 目标版本",
        )
        .unwrap();
    assert_eq!(version_a3.label(), "A3");
    let plan = service
        .build_plan(session.id(), version_a2.id(), version_a3.id())
        .unwrap();
    assert_eq!(plan.plan.tasks().len(), 1);
    let plan = service.confirm_plan(plan.id).unwrap();
    assert!(plan.plan.is_approved());

    let exported = service
        .export_package(
            session.id(),
            version_a2.id(),
            Some(version_a3.id()),
            PackageKind::Modification,
        )
        .unwrap();
    assert!(exported.directory.starts_with(app.path().join("packages")));
    assert!(exported.prompt.contains("不允许修改无关代码"));
    assert!(exported.prompt.contains("保留现有代码风格"));
    assert!(exported.prompt.contains("修改约束"));
    assert!(exported.prompt.contains(&annotation.body().to_owned()));
    let result_path = exported.directory.join("results/agent-result.json");

    let dir_a3 = service
        .version_directory(session.id(), version_a3.id())
        .unwrap();
    write_bytes(&dir_a3.join("src/lib.rs"), LIB_A3.as_bytes());
    write_bytes(
        &dir_a3.join("src/agent_note.txt"),
        "已处理批注\n".as_bytes(),
    );
    write_agent_result(
        &result_path,
        &exported.package_id,
        session.id(),
        version_a2.id(),
        version_a3.id(),
        &annotation,
    );

    let outcome = service
        .import_agent_result(session.id(), &result_path)
        .unwrap();
    assert!(!outcome.duplicate);
    let imported_version = outcome.version.clone().unwrap();
    assert_eq!(imported_version.id(), version_a3.id());
    assert_eq!(imported_version.label(), "A3");
    assert_ne!(imported_version.snapshot_ref(), version_a3.snapshot_ref());
    assert_eq!(imported_version.description(), "Agent 第二轮修改");
    assert!(
        imported_version.change_records()[0]
            .files
            .contains(&"src/lib.rs".to_owned())
    );
    assert!(
        imported_version.change_records()[0]
            .files
            .contains(&"src/agent_note.txt".to_owned())
    );
    let imported_plan = outcome.plan.as_ref().unwrap();
    assert_eq!(imported_plan.test_records.len(), 1);
    assert!(outcome.record.test_records_json.contains("cargo test"));
    let annotation = service.get_annotation(annotation.id()).unwrap();
    assert_eq!(
        annotation.implementation_status(),
        &ImplementationStatus::Implemented {
            version_id: version_a3.id()
        }
    );
    assert_eq!(annotation.replies().len(), 1);
    assert_eq!(annotation.modifications().len(), 1);
    assert!(!annotation.is_resolved(), "Agent 导入不能自动 Resolve 批注");
    assert!(!service.get_approval(session.id()).unwrap().is_approved());

    assert_duplicate_import(
        &service,
        repo.path(),
        session.id(),
        version_a3.id(),
        annotation.id(),
        &result_path,
    );

    let approval = approve_for_apply(&service, session.id(), version_a3.id());
    assert!(matches!(
        approval.state(),
        ApprovalState::Approved { version_id, .. } if *version_id == version_a3.id()
    ));

    let preview = service
        .plan_apply(session.id(), version_a3.id(), ApplyScope::Whole)
        .unwrap();
    assert!(
        preview.preflight.is_ok(),
        "预检应通过：{:?}",
        preview.preflight
    );
    assert_eq!(preview.mode, ApplyMode::Entire);
    let apply_outcome = service.execute_apply(&preview.plan).unwrap();
    assert_eq!(apply_outcome.history.mode, ApplyMode::Entire);
    assert_eq!(
        read_bytes(&repo.path().join("src/lib.rs")),
        LIB_A3.as_bytes()
    );
    assert_eq!(
        read_bytes(&repo.path().join("src/agent_note.txt")),
        "已处理批注\n".as_bytes()
    );
    assert_eq!(
        read_bytes(&repo.path().join("notes.txt")),
        NOTES_ORIGINAL.as_bytes()
    );
    assert_eq!(
        service
            .get_version(session.id(), version_a3.id())
            .unwrap()
            .status(),
        VersionStatus::Applied
    );
    assert_eq!(service.list_apply_history(session.id()).unwrap().len(), 1);
    assert_eq!(
        head_commit(repo.path()),
        initial_head,
        "Apply 不允许自动 Commit"
    );

    let undo = service.undo_apply(apply_outcome.history_id).unwrap();
    assert_eq!(undo.history.record.state, "undone");
    assert_eq!(
        read_bytes(&repo.path().join("src/lib.rs")),
        LIB_ORIGINAL.as_bytes()
    );
    assert!(!repo.path().join("src/agent_note.txt").exists());
    assert_eq!(
        read_bytes(&repo.path().join("notes.txt")),
        NOTES_ORIGINAL.as_bytes()
    );
    assert_eq!(
        head_commit(repo.path()),
        initial_head,
        "Undo 不允许自动 Reset/Checkout"
    );
    assert!(
        git(repo.path(), &["status", "--porcelain"])
            .trim()
            .is_empty()
    );
    assert_eq!(
        service.list_apply_history(session.id()).unwrap()[0]
            .record
            .state,
        "undone"
    );
}

#[test]
fn base_snapshot_layers_distinguish_head_index_worktree_and_untracked() {
    let repo = tempfile::tempdir().unwrap();
    init_repo(repo.path());
    write_bytes(&repo.path().join("tracked1.txt"), b"head-v1\n");
    write_bytes(&repo.path().join("tracked2.txt"), b"keep\n");
    write_bytes(&repo.path().join("tracked3.txt"), b"to-delete\n");
    write_bytes(
        &repo.path().join("crlf.txt"),
        "第一行\r\nsecond\r\n".as_bytes(),
    );
    write_bytes(&repo.path().join(".gitignore"), b"ignored.txt\n");
    commit_all(repo.path(), "initial commit");

    write_bytes(&repo.path().join("tracked1.txt"), b"worktree-v1\n");
    write_bytes(&repo.path().join("tracked2.txt"), b"staged-v2\n");
    git(repo.path(), &["add", "tracked2.txt"]);
    write_bytes(&repo.path().join("added_staged.txt"), b"added\n");
    git(repo.path(), &["add", "added_staged.txt"]);
    fs::remove_file(repo.path().join("tracked3.txt")).unwrap();
    write_bytes(&repo.path().join("untracked.txt"), b"new\n");
    write_bytes(&repo.path().join("ignored.txt"), b"ignored\n");

    let app = tempfile::tempdir().unwrap();
    let service = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
    let session = service
        .create_session(repo.path(), "layers", &AtomicBool::new(false), None)
        .unwrap();
    let base = session.base();
    assert_eq!(base.untracked_paths(), ["untracked.txt".to_owned()]);
    assert!(!base.untracked_paths().contains(&"ignored.txt".to_owned()));
    assert!(base.layers().head.is_some());
    assert!(base.layers().index.is_some());
    let crlf_meta = base.file("crlf.txt").unwrap();
    assert!(crlf_meta.encoding.starts_with("UTF-8"));
    assert_eq!(crlf_meta.eol_style, EolStyle::CrLf);
    assert_eq!(crlf_meta.size, "第一行\r\nsecond\r\n".len() as u64);
    assert!(!crlf_meta.blob_id.is_empty());

    let pair = |left: Side, right: Side, path: &str| {
        service.load_pair(session.id(), left, right, path).unwrap()
    };
    let head = Side::Head;
    let index = Side::Index;
    let original = Side::Original;
    assert_eq!(
        pair(head, original, "tracked1.txt").left.unwrap(),
        b"head-v1\n"
    );
    assert_eq!(
        pair(index, original, "tracked1.txt").left.unwrap(),
        b"head-v1\n"
    );
    assert_eq!(
        pair(original, original, "tracked1.txt").left.unwrap(),
        b"worktree-v1\n"
    );
    assert_eq!(
        pair(head, original, "tracked2.txt").left.unwrap(),
        b"keep\n"
    );
    assert_eq!(
        pair(index, original, "tracked2.txt").left.unwrap(),
        b"staged-v2\n"
    );
    assert_eq!(
        pair(original, original, "tracked2.txt").left.unwrap(),
        b"staged-v2\n"
    );
    assert!(pair(head, original, "tracked3.txt").left.is_some());
    assert!(pair(head, original, "tracked3.txt").right.is_none());
    assert!(pair(head, original, "untracked.txt").left.is_none());
    assert_eq!(
        pair(original, original, "untracked.txt").left.unwrap(),
        b"new\n"
    );
    assert!(pair(original, original, "ignored.txt").left.is_none());
    assert!(pair(head, original, "ignored.txt").left.is_none());
    assert!(pair(head, original, "added_staged.txt").left.is_none());
    assert_eq!(
        pair(index, original, "added_staged.txt").left.unwrap(),
        b"added\n"
    );
    assert!(pair(head, original, "crlf.txt").eol_note.is_some());

    let changed = service
        .compare(session.id(), Side::Head, Side::Original)
        .unwrap();
    let find = |path: &str| {
        changed
            .iter()
            .find(|item| item.path == path)
            .map(|item| item.kind)
    };
    assert_eq!(find("tracked1.txt"), Some(ChangedKind::Modified));
    assert_eq!(find("tracked2.txt"), Some(ChangedKind::Modified));
    assert_eq!(find("tracked3.txt"), Some(ChangedKind::Deleted));
    assert_eq!(find("added_staged.txt"), Some(ChangedKind::Added));
    assert_eq!(find("untracked.txt"), Some(ChangedKind::Added));
    assert_eq!(find("ignored.txt"), None);
    let index_changes = service
        .compare(session.id(), Side::Index, Side::Original)
        .unwrap();
    assert!(
        index_changes
            .iter()
            .any(|item| item.path == "tracked1.txt" && item.kind == ChangedKind::Modified)
    );
    assert!(
        index_changes
            .iter()
            .any(|item| item.path == "tracked3.txt" && item.kind == ChangedKind::Deleted)
    );
    assert!(!index_changes.iter().any(|item| item.path == "tracked2.txt"));
    assert!(
        !index_changes
            .iter()
            .any(|item| item.path == "added_staged.txt")
    );
}

#[test]
fn apply_refuses_when_user_changed_file_after_session_creation() {
    let repo = repo_with_files(&[("src/app.txt", b"line1\nline2\nline3\n")]);
    let app = tempfile::tempdir().unwrap();
    let service = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
    let session = service
        .create_session(
            repo.path(),
            "external change",
            &AtomicBool::new(false),
            None,
        )
        .unwrap();
    let version_a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let dir_a = service
        .version_directory(session.id(), version_a.id())
        .unwrap();
    write_bytes(&dir_a.join("src/app.txt"), b"line1\nVERSION\nline3\n");
    let version_a2 = service
        .ingest_version_round(session.id(), version_a.id())
        .unwrap();
    approve_for_apply(&service, session.id(), version_a2.id());
    let preview = service
        .plan_apply(session.id(), version_a2.id(), ApplyScope::Whole)
        .unwrap();
    assert!(preview.preflight.is_ok());

    write_bytes(
        &repo.path().join("src/app.txt"),
        b"USER EDIT AFTER SESSION\n",
    );
    let fresh = service
        .plan_apply(session.id(), version_a2.id(), ApplyScope::Whole)
        .unwrap();
    let verdict = fresh.preflight.verdict_for("src/app.txt").unwrap();
    assert!(matches!(
        verdict,
        rw_service::FileVerdict::ExternalModification { .. }
    ));
    assert!(!fresh.preflight.is_ok());
    let result = service.execute_apply(&preview.plan);
    assert!(matches!(result, Err(ServiceError::Apply(_))));
    assert_eq!(
        read_bytes(&repo.path().join("src/app.txt")),
        b"USER EDIT AFTER SESSION\n"
    );
    assert!(service.list_apply_history(session.id()).unwrap().is_empty());
    assert_eq!(
        service
            .get_version(session.id(), version_a2.id())
            .unwrap()
            .status(),
        VersionStatus::Active
    );
}

#[test]
fn hunk_scope_apply_writes_only_the_chosen_hunk() {
    let mut lines: Vec<String> = (1..=25).map(|index| format!("line {index:02}")).collect();
    let original: String = lines.join("\n") + "\n";
    let repo = repo_with_files(&[("calc.txt", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
    let session = service
        .create_session(repo.path(), "hunks", &AtomicBool::new(false), None)
        .unwrap();
    let version_a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let dir_a = service
        .version_directory(session.id(), version_a.id())
        .unwrap();
    lines[1] = "line 02 changed".to_owned();
    lines[19] = "line 20 changed".to_owned();
    let modified: String = lines.join("\n") + "\n";
    write_bytes(&dir_a.join("calc.txt"), modified.as_bytes());
    let version_a2 = service
        .ingest_version_round(session.id(), version_a.id())
        .unwrap();
    approve_for_apply(&service, session.id(), version_a2.id());

    let old_doc = TextDocument::from_bytes(original.as_bytes()).unwrap();
    let new_doc = TextDocument::from_bytes(modified.as_bytes()).unwrap();
    let diff = diff_file(
        "calc.txt",
        None,
        FileStatus::Modified,
        &old_doc,
        &new_doc,
        &DiffOptions::default(),
    );
    assert_eq!(diff.hunks.len(), 2, "应产生两个独立 Hunk");
    let chosen = diff.hunks[0].id.clone();
    let mut scope_map = BTreeMap::new();
    scope_map.insert("calc.txt".to_owned(), vec![chosen]);
    let preview = service
        .plan_apply(session.id(), version_a2.id(), ApplyScope::Hunks(scope_map))
        .unwrap();
    assert_eq!(preview.mode, ApplyMode::Hunks);
    assert!(preview.preflight.is_ok());
    let outcome = service.execute_apply(&preview.plan).unwrap();
    assert_eq!(outcome.history.mode, ApplyMode::Hunks);

    let applied = String::from_utf8(read_bytes(&repo.path().join("calc.txt"))).unwrap();
    let applied_lines: Vec<&str> = applied.lines().collect();
    assert_eq!(applied_lines.len(), 25);
    assert_eq!(applied_lines[1], "line 02 changed");
    assert_eq!(applied_lines[19], "line 20");
    assert_eq!(applied_lines[0], "line 01");
    assert_eq!(applied_lines[24], "line 25");
}

#[test]
fn annotation_relocation_marks_rewritten_code_stale_and_moves_unique_code() {
    let original = "pub fn value() -> i32 {\n    1\n}\n\npub fn other() -> i32 {\n    2\n}\n";
    let rewritten =
        "// new header\npub fn value() -> i32 {\n    42\n}\n\npub fn other() -> i32 {\n    2\n}\n";
    let repo = repo_with_files(&[("src/lib.rs", original.as_bytes())]);
    let app = tempfile::tempdir().unwrap();
    let service = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
    let session = service
        .create_session(repo.path(), "stale", &AtomicBool::new(false), None)
        .unwrap();
    let version_a = service
        .create_version(session.id(), VersionParent::Base, "A")
        .unwrap();
    let version_a2 = service
        .ingest_version_round(session.id(), version_a.id())
        .unwrap();
    let stale_ann = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version_a2.id(),
                "src/lib.rs",
                rw_service::AnchorSide::Version,
                2,
                "value 返回 1",
            ),
        )
        .unwrap();
    let moved_ann = service
        .add_annotation(
            session.id(),
            AddAnnotationRequest::line(
                version_a2.id(),
                "src/lib.rs",
                rw_service::AnchorSide::Version,
                6,
                "other 返回 2",
            ),
        )
        .unwrap();
    let dir_a2 = service
        .version_directory(session.id(), version_a2.id())
        .unwrap();
    write_bytes(&dir_a2.join("src/lib.rs"), rewritten.as_bytes());
    let version_a3 = service
        .ingest_version_round(session.id(), version_a2.id())
        .unwrap();
    assert_eq!(version_a3.label(), "A3");

    let outcomes = service
        .relocate_annotations(session.id(), version_a2.id(), version_a3.id())
        .unwrap();
    let stale = outcomes
        .iter()
        .find(|item| item.annotation_id == stale_ann.id())
        .unwrap();
    assert!(matches!(stale.relocation, Relocation::Stale { .. }));
    assert!(stale.annotation.is_stale());
    let moved = outcomes
        .iter()
        .find(|item| item.annotation_id == moved_ann.id())
        .unwrap();
    assert!(matches!(
        moved.relocation,
        Relocation::Moved { start: 7, end: 7 }
    ));
    assert!(!moved.annotation.is_stale());
    let moved_anchor = moved.annotation.target().anchor().unwrap();
    assert_eq!(moved_anchor.start_line, 7);
    assert_eq!(moved_anchor.original_line, 6);
    assert_eq!(moved_anchor.selected_text, "    2");
    assert!(
        moved
            .annotation
            .audit()
            .iter()
            .any(|event| event.action == "anchor_relocated")
    );
    assert!(service.get_annotation(stale_ann.id()).unwrap().is_stale());
    assert_eq!(
        service
            .get_annotation(moved_ann.id())
            .unwrap()
            .target()
            .anchor()
            .unwrap()
            .start_line,
        7
    );
}

#[test]
fn restart_keeps_sessions_versions_and_annotations() {
    let repo = repo_with_files(&[("main.txt", b"alpha\nbeta\n")]);
    let app = tempfile::tempdir().unwrap();
    let (session_id, version_id, annotation_id) = {
        let service = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
        let session = service
            .create_session(repo.path(), "restart", &AtomicBool::new(false), None)
            .unwrap();
        let version = service
            .create_version(session.id(), VersionParent::Base, "A")
            .unwrap();
        let annotation = service
            .add_annotation(
                session.id(),
                AddAnnotationRequest::range(
                    version.id(),
                    "main.txt",
                    rw_service::AnchorSide::Version,
                    1,
                    2,
                    "重启后仍应存在",
                ),
            )
            .unwrap();
        (session.id(), version.id(), annotation.id())
    };
    let reopened = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
    let session = reopened.get_session(session_id).unwrap();
    assert_eq!(session.title(), "restart");
    let versions = reopened.list_versions(session_id).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].id(), version_id);
    assert_eq!(versions[0].label(), "A");
    let annotations = reopened
        .list_annotations(session_id, Some(&rw_service::AnnotationFilter::default()))
        .unwrap();
    assert_eq!(annotations.len(), 1);
    assert_eq!(annotations[0].id(), annotation_id);
    assert_eq!(annotations[0].body(), "重启后仍应存在");
    let pair = reopened
        .load_pair(
            session_id,
            Side::Original,
            Side::Version(version_id),
            "main.txt",
        )
        .unwrap();
    assert_eq!(pair.left.unwrap(), b"alpha\nbeta\n");
    assert_eq!(pair.right.unwrap(), b"alpha\nbeta\n");
    assert!(reopened.startup_recovery().recovered.is_empty());
}

#[test]
fn startup_recovers_incomplete_prepared_apply_journal() {
    let app = tempfile::tempdir().unwrap();
    let journal_dir = app.path().join("apply").join("tx-crash");
    fs::create_dir_all(&journal_dir).unwrap();
    let record = rw_service::ApplyRecord {
        id: "tx-crash".to_owned(),
        workspace_root: app.path().join("workspace"),
        session_id: None,
        version_id: None,
        state: rw_service::JournalState::Prepared,
        created_at_unix_ms: 0,
        completed_at_unix_ms: None,
        created_dirs: Vec::new(),
        files: Vec::new(),
    };
    write_bytes(
        &journal_dir.join("journal.json"),
        &serde_json::to_vec(&record).unwrap(),
    );
    let service = ReviewService::open(app.path(), HumanIdentity::new("alice")).unwrap();
    let report = service.startup_recovery();
    assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
    assert_eq!(report.recovered.len(), 1);
    assert_eq!(report.recovered[0].tx_id, "tx-crash");
    assert_eq!(
        report.recovered[0].action,
        rw_service::RecoveryAction::RolledBack
    );
    let journal = fs::read_to_string(journal_dir.join("journal.json")).unwrap();
    assert!(journal.contains("rolled_back"));
}
