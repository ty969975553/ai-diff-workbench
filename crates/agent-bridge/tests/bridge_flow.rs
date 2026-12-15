//! rw-agent-bridge 必要测试：导出 → 导入往返、导入拒绝规则、幂等键稳定性与 Prompt 约束。

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use rw_agent_bridge::*;
use rw_ai_review::InMemorySource;
use rw_annotation::create_anchor;
use rw_core::{
    Actor, AiAssessment, AnchorSide, Annotation, AnnotationTarget, AssessmentVerdict, BaseSnapshot,
    DecisionKind, Evidence, EvidenceKind, HeadInfo, ModificationPlan, ReviewSession, SessionId,
    SnapshotLayers, Timestamp, Version, VersionId, VersionParent, VersionSource,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const SOURCE_RS: &str = "pub async fn load_dashboard(ctx: &Ctx) -> Result<Dashboard> {\n    let response = client.get(url).await?;\n    parse(&response)\n}\n\nfn helper() {\n    let lock = self.inner.lock();\n    drop(lock);\n}\n";

const MODIFIED_RS: &str = "pub fn load_dashboard(ctx: &Ctx) -> Result<Dashboard> {\n    let response = fetch(url)?;\n    parse_once(&response)\n}\n\nfn helper() {\n    let lock = self.inner.lock();\n    drop(lock);\n}\n";

fn ts(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis)
}

struct Scenario {
    session: ReviewSession,
    source_version: Version,
    target_version: Version,
    annotations: Vec<Annotation>,
    plan: ModificationPlan,
    source: InMemorySource,
}

fn accepted_assessment() -> AiAssessment {
    AiAssessment {
        verdict: AssessmentVerdict::Accepted,
        confidence: 0.9,
        intent: "简化网络请求结果处理".to_owned(),
        reasoning_summary: "批注合理：重复解析可以合并为一次。".to_owned(),
        evidence: vec![Evidence {
            file: "src/network.rs".to_owned(),
            start_line: 1,
            end_line: 3,
            description: "load_dashboard 存在重复解析".to_owned(),
            kind: EvidenceKind::Fact,
        }],
        risks: Vec::new(),
        alternative: None,
        questions: Vec::new(),
        requires_human_decision: true,
        assessed_at: ts(11),
        assessor: Actor::agent("reviewer", None),
    }
}

fn rejected_assessment() -> AiAssessment {
    AiAssessment {
        verdict: AssessmentVerdict::Rejected,
        confidence: 0.88,
        intent: "删除锁以降低性能开销".to_owned(),
        reasoning_summary: "锁保护共享状态，删除会导致数据竞争；不存在替代方案，保持现状。"
            .to_owned(),
        evidence: vec![Evidence {
            file: "src/network.rs".to_owned(),
            start_line: 7,
            end_line: 8,
            description: "共享状态由锁保护".to_owned(),
            kind: EvidenceKind::Fact,
        }],
        risks: vec!["删除锁可能导致数据竞争".to_owned()],
        alternative: None,
        questions: Vec::new(),
        requires_human_decision: true,
        assessed_at: ts(21),
        assessor: Actor::agent("reviewer", None),
    }
}

fn build_annotations(session: &ReviewSession, source: &Version) -> Vec<Annotation> {
    let human = Actor::human("alice");
    let agent = Actor::agent("reviewer", None);
    let lines: Vec<&str> = rw_annotation::split_lines(SOURCE_RS);
    let anchor = create_anchor(
        &lines,
        AnchorSide::Version,
        1,
        3,
        source.id(),
        "src/network.rs",
        "sha256:blob",
    );
    let mut first = Annotation::new(
        session.id(),
        source.id(),
        AnnotationTarget::Range { anchor },
        "这里应该使用同步调用，简化结果处理。",
        &human,
        ts(10),
    )
    .expect("create first annotation");
    first
        .start_assessment(&agent, ts(11))
        .expect("start assessment");
    first
        .add_assessment(&agent, accepted_assessment(), ts(11))
        .expect("add accepted assessment");
    first
        .decide(&human, DecisionKind::AgreeWithAi, None, ts(12))
        .expect("agree with ai");

    let mut second = Annotation::new(
        session.id(),
        source.id(),
        AnnotationTarget::Global,
        "删除这个锁，避免性能开销。",
        &human,
        ts(20),
    )
    .expect("create second annotation");
    second
        .start_assessment(&agent, ts(21))
        .expect("start assessment");
    second
        .add_assessment(&agent, rejected_assessment(), ts(21))
        .expect("add rejected assessment");
    second
        .decide(
            &human,
            DecisionKind::Override {
                instruction: "改为同步调用并增加缓存".to_owned(),
                risks_acknowledged: vec!["可能阻塞 UI 线程".to_owned()],
            },
            Some("调用方已迁移到后台线程".to_owned()),
            ts(22),
        )
        .expect("override");
    vec![first, second]
}

fn build_scenario() -> Scenario {
    let base = BaseSnapshot::new(
        ts(0),
        Some(HeadInfo {
            commit: "3f2a9c1d4e5b6a7c8d9e0f1a2b3c4d5e6f7a8b9c".to_owned(),
            branch: Some("main".to_owned()),
        }),
        SnapshotLayers {
            head: Some("ref-head".to_owned()),
            index: Some("ref-index".to_owned()),
            working_tree: "ref-worktree".to_owned(),
        },
        vec!["untracked.txt".to_owned()],
        Vec::new(),
    );
    let mut session = ReviewSession::new("网络请求 Review", "E:/repo", base, ts(1));
    let source_version = Version::new(
        session.id(),
        "A",
        VersionParent::Base,
        VersionSource::Human,
        "snap-a",
        "第一版修改",
        ts(2),
        &Actor::human("alice"),
    );
    let target_version = Version::new(
        session.id(),
        "A2",
        VersionParent::Version {
            version_id: source_version.id(),
        },
        VersionSource::Human,
        "snap-a2",
        "计划中的第二轮修改",
        ts(3),
        &Actor::human("alice"),
    );
    session.register_version(source_version.id());
    session.register_version(target_version.id());
    let annotations = build_annotations(&session, &source_version);
    let mut plan =
        ModificationPlan::from_annotations(source_version.id(), target_version.id(), &annotations)
            .expect("derive plan");
    plan.approve(&Actor::human("alice")).expect("approve plan");
    let source = InMemorySource::new(source_version.id()).with_text("src/network.rs", SOURCE_RS);
    Scenario {
        session,
        source_version,
        target_version,
        annotations,
        plan,
        source,
    }
}

fn scenario() -> Scenario {
    build_scenario()
}

fn write_target_work(parent: &Path) -> PathBuf {
    let work = parent.join("target-work");
    fs::create_dir_all(work.join("src")).expect("create target work");
    fs::write(work.join("src/network.rs"), MODIFIED_RS).expect("write target file");
    work
}

fn export_scenario(
    dir: &Path,
    scenario: &Scenario,
    package_id: &str,
) -> (ExportedPackage, PathBuf) {
    let work = write_target_work(dir);
    let package_dir = dir.join(package_id);
    let request = ModificationPackageRequest::new(
        package_id,
        &scenario.session,
        &scenario.source_version,
        &scenario.target_version,
        &work,
        &scenario.annotations,
        &scenario.plan,
        &scenario.source,
        ts(1_000),
    );
    let exported = export_review_package(&request, &package_dir).expect("export package");
    (exported, work)
}

fn base_result(scenario: &Scenario) -> Value {
    let first = scenario.annotations[0].id().to_string();
    let second = scenario.annotations[1].id().to_string();
    json!({
        "schema": AGENT_RESULT_SCHEMA,
        "package_id": "pkg-test",
        "session_id": scenario.session.id().to_string(),
        "source_version": scenario.source_version.id().to_string(),
        "new_version": scenario.target_version.id().to_string(),
        "agent": {"name": "coder-agent", "run_id": "run-1"},
        "changes": [
            {
                "annotation_id": first,
                "status": "modified",
                "description": "合并重复解析逻辑",
                "files": ["src/network.rs"]
            },
            {
                "annotation_id": second,
                "status": "modified",
                "description": "按 Override 指令改为同步并增加缓存",
                "files": ["src/network.rs"]
            }
        ],
        "modified_files": ["src/network.rs"],
        "deleted_files": [],
        "tests": [
            {
                "command": "cargo test -p demo",
                "status": "passed",
                "exit_code": 0,
                "output_summary": "5 passed; 0 failed"
            }
        ],
        "unresolved_items": [
            {"annotation_id": second, "reason": "缓存策略待人工确认"}
        ],
        "notes": "修改位于目标工作目录"
    })
}

fn write_result(package_dir: &Path, value: &Value) -> PathBuf {
    let path = package_dir.join(RESULT_RELATIVE_PATH);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create results dir");
    }
    fs::write(
        &path,
        serde_json::to_string_pretty(value).expect("serialize result"),
    )
    .expect("write result");
    path
}

fn import_modified(
    package_dir: &Path,
    value: &Value,
    scenario: &Scenario,
) -> Result<ImportPlan, BridgeError> {
    let path = write_result(package_dir, value);
    import_agent_result(package_dir, &path, &scenario.source)
}

fn expect_code(result: Result<ImportPlan, BridgeError>, code: ErrorCode) {
    match result {
        Err(error) => {
            assert!(error.has_code(code), "expected code {code}, got: {error}");
        }
        Ok(plan) => panic!("expected rejection {code}, got plan: {plan:?}"),
    }
}

#[test]
fn export_import_roundtrip_modification() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (exported, work) = export_scenario(tmp.path(), &scenario, "pkg-test");
    let package_dir = exported.directory.clone();
    assert!(package_dir.join(MANIFEST_FILE).is_file());
    assert!(package_dir.join(ANNOTATIONS_FILE).is_file());
    assert!(package_dir.join(PLAN_FILE).is_file());
    assert!(package_dir.join(PROMPT_FILE).is_file());
    assert!(package_dir.join(REVIEW_MARKDOWN_FILE).is_file());
    assert!(package_dir.join(RESULTS_DIR).is_dir());
    for annotation in &scenario.annotations {
        assert!(
            package_dir
                .join(CONTEXT_DIR)
                .join(format!("{}.md", annotation.id()))
                .is_file()
        );
    }
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(package_dir.join(MANIFEST_FILE)).expect("read"))
            .expect("parse manifest");
    assert_eq!(manifest["schema"], REVIEW_PACKAGE_SCHEMA);
    assert_eq!(manifest["kind"], "modification");
    assert_eq!(manifest["package_id"], "pkg-test");
    assert_eq!(
        manifest["target_version"]["working_directory"],
        work.to_string_lossy().as_ref()
    );
    assert_eq!(
        manifest["base_snapshot"]["snapshot_ref"], "ref-worktree",
        "Original must be working_tree rather than HEAD"
    );
    let prompt_text = fs::read_to_string(package_dir.join(PROMPT_FILE)).expect("read prompt");
    assert_eq!(exported.render_prompt(), prompt_text);
    assert_eq!(exported.package.render_prompt(), prompt_text);

    let result = base_result(&scenario);
    let path = write_result(&package_dir, &result);
    let plan = import_agent_result(&package_dir, &path, &scenario.source).expect("import");
    assert_eq!(plan.package_id, "pkg-test");
    assert_eq!(plan.package_kind, PackageKind::Modification);
    assert_eq!(plan.result_hash.len(), 64);
    assert_eq!(
        plan.idempotency_key,
        format!("pkg-test:{}", plan.result_hash)
    );
    assert_eq!(plan.session_id, scenario.session.id());
    assert_eq!(plan.source_version_id, scenario.source_version.id());
    assert_eq!(
        plan.agent.as_ref().map(|agent| agent.name.as_str()),
        Some("coder-agent")
    );
    let new_version = plan.new_version.as_ref().expect("new version plan");
    assert_eq!(new_version.target_version_id, scenario.target_version.id());
    assert_eq!(new_version.source_version_id, scenario.source_version.id());
    assert_eq!(
        new_version.modified_files,
        vec!["src/network.rs".to_owned()]
    );
    assert_eq!(plan.implementation_updates.len(), 2);
    assert!(matches!(
        plan.implementation_updates[0].status,
        Some(rw_core::ImplementationStatus::Implemented { version_id })
            if version_id == scenario.target_version.id()
    ));
    assert!(plan.assessments.is_empty());
    assert_eq!(plan.replies.len(), 2);
    assert_eq!(plan.test_records.len(), 1);
    assert!(plan.test_records[0].executed);
    assert_eq!(plan.test_records[0].status, TestStatus::Passed);
    assert_eq!(plan.test_records[0].exit_code, Some(0));
    assert_eq!(plan.unresolved_items.len(), 1);
    assert!(plan.warnings.is_empty(), "warnings: {:?}", plan.warnings);

    let review_md =
        fs::read_to_string(package_dir.join(REVIEW_MARKDOWN_FILE)).expect("read review.md");
    for section in [
        "## 1. 概要",
        "## 3. 批注与 AI 技术评估",
        "## 4. 人工决策与 Override 审计",
        "## 5. 修改计划",
        "## 6. 协议约束",
        "改为同步调用并增加缓存",
    ] {
        assert!(review_md.contains(section), "review.md missing: {section}");
    }
    let summary_path = tmp.path().join("summary.md");
    let input = ReviewSummaryInput {
        session: &scenario.session,
        source_version: &scenario.source_version,
        target_version: Some(&scenario.target_version),
        annotations: &scenario.annotations,
        plan: Some(&scenario.plan),
        constraints: None,
    };
    export_review_markdown(&input, &summary_path).expect("export markdown");
    assert!(
        fs::read_to_string(summary_path)
            .expect("read summary")
            .contains("Review Session 摘要")
    );
}

#[test]
fn prompt_contains_required_constraints() {
    let scenario = scenario();
    let tmp = TempDir::new().expect("tempdir");
    let work = write_target_work(tmp.path());
    let request = ModificationPackageRequest::new(
        "pkg-prompt",
        &scenario.session,
        &scenario.source_version,
        &scenario.target_version,
        &work,
        &scenario.annotations,
        &scenario.plan,
        &scenario.source,
        ts(1_000),
    );
    let package = build_review_package(&request).expect("build package");
    let prompt = package.render_prompt();
    assert_eq!(prompt, package.prompt);
    assert!(prompt.contains(SPEC_AGENT_PROMPT));
    for needle in [
        "人工批注不一定完全正确",
        "AI 技术评估中被人工接受的驳回意见，不需要执行原始批注",
        "对人工 Override 的意见必须按最终确认内容执行",
        "不允许修改无关代码",
        "不允许覆盖 Original",
        "所有修改写入指定目标 Version",
        "保留现有代码风格",
        "不要伪造测试结果",
        "输出结构化修改记录",
        "Resolved",
        "Approved",
        AGENT_RESULT_SCHEMA,
        RESULT_RELATIVE_PATH,
        &scenario.target_version.id().to_string(),
        &work.to_string_lossy(),
        "改为同步调用并增加缓存",
        "可能阻塞 UI 线程",
        "context/",
    ] {
        assert!(prompt.contains(needle), "prompt missing: {needle}");
    }
}

#[test]
fn idempotency_key_is_stable_and_canonical() {
    let compact = r#"{"b":1,"a":{"y":[1,2],"x":"值"},"schema":"rw.agent-result/v1"}"#;
    let pretty = "{\n  \"schema\": \"rw.agent-result/v1\",\n  \"a\": {\"x\": \"值\", \"y\": [1, 2]},\n  \"b\": 1\n}\n";
    let first = result_hash_from_json(compact).expect("hash compact");
    let second = result_hash_from_json(pretty).expect("hash pretty");
    assert_eq!(first, second);
    assert_eq!(first.len(), 64);
    assert!(first.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_eq!(
        canonical_result_json(pretty).expect("canonical"),
        r#"{"a":{"x":"值","y":[1,2]},"b":1,"schema":"rw.agent-result/v1"}"#
    );
    assert_eq!(idempotency_key("pkg-1", &first), format!("pkg-1:{first}"));
    let changed = result_hash_from_json(&compact.replace("\"b\":1", "\"b\":2")).expect("hash");
    assert_ne!(first, changed);

    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (_, _) = export_scenario(tmp.path(), &scenario, "pkg-idem");
    let package_dir = tmp.path().join("pkg-idem");
    let mut result = base_result(&scenario);
    result["package_id"] = json!("pkg-idem");
    let path = write_result(&package_dir, &result);
    let plan_a = import_agent_result(&package_dir, &path, &scenario.source).expect("import a");
    let compact_text = serde_json::to_string(&result).expect("compact result");
    fs::write(&path, compact_text).expect("write compact");
    let plan_b = import_agent_result(&package_dir, &path, &scenario.source).expect("import b");
    assert_eq!(plan_a.result_hash, plan_b.result_hash);
    assert_eq!(plan_a.idempotency_key, plan_b.idempotency_key);
    let mut changed_result = result.clone();
    changed_result["notes"] = json!("不同的结果");
    let plan_c = import_modified(&package_dir, &changed_result, &scenario).expect("import c");
    assert_ne!(plan_a.result_hash, plan_c.result_hash);
}

#[test]
fn rejects_schema_ids_and_states() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (_, _) = export_scenario(tmp.path(), &scenario, "pkg-test");
    let package_dir = tmp.path().join("pkg-test");

    let mut value = base_result(&scenario);
    value["schema"] = json!("rw.agent-result/v99");
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::SchemaUnsupported,
    );

    let mut value = base_result(&scenario);
    value["unexpected"] = json!(true);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::SchemaInvalid,
    );

    let mut value = base_result(&scenario);
    value["human_decision"] = json!({"kind": "agree_with_ai"});
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::ForbiddenStateChange,
    );

    let mut value = base_result(&scenario);
    value["changes"][0]["status"] = json!("resolved");
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::ForbiddenStateChange,
    );

    let mut value = base_result(&scenario);
    value["changes"][0]["status"] = json!("approved");
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::ForbiddenStateChange,
    );

    let mut value = base_result(&scenario);
    value["package_id"] = json!("pkg-other");
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::IdMismatch,
    );

    let mut value = base_result(&scenario);
    value["session_id"] = json!(SessionId::new().to_string());
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::IdMismatch,
    );

    let mut value = base_result(&scenario);
    value["source_version"] = json!(VersionId::new().to_string());
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::IdMismatch,
    );

    let mut value = base_result(&scenario);
    value["new_version"] = json!(VersionId::new().to_string());
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::IdMismatch,
    );
}

#[test]
fn rejects_bad_annotation_refs_and_unsafe_paths() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (_, _) = export_scenario(tmp.path(), &scenario, "pkg-test");
    let package_dir = tmp.path().join("pkg-test");

    let mut value = base_result(&scenario);
    value["changes"][0]["annotation_id"] = json!(rw_core::AnnotationId::new().to_string());
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::UnknownId,
    );

    let mut value = base_result(&scenario);
    value["changes"][1]["annotation_id"] = value["changes"][0]["annotation_id"].clone();
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::DuplicateId,
    );

    let mut value = base_result(&scenario);
    value["unresolved_items"][0]["annotation_id"] = json!(rw_core::AnnotationId::new().to_string());
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::UnknownId,
    );

    for bad in [
        "../escape.rs",
        "C:/abs.rs",
        "/abs.rs",
        "a\\b.rs",
        "CON",
        "file.txt:$DATA",
        "dir//x.rs",
        "trail./x.rs",
        "file.txt:stream",
    ] {
        let mut value = base_result(&scenario);
        value["modified_files"] = json!([bad]);
        expect_code(
            import_modified(&package_dir, &value, &scenario),
            ErrorCode::UnsafePath,
        );
    }
}

#[test]
fn validates_modified_and_deleted_files() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (_, work) = export_scenario(tmp.path(), &scenario, "pkg-test");
    let package_dir = tmp.path().join("pkg-test");

    let mut value = base_result(&scenario);
    value["modified_files"] = json!(["src/missing.rs"]);
    value["changes"][0]["files"] = json!(["src/missing.rs"]);
    value["changes"][1]["files"] = json!([]);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::ModifiedFilesMismatch,
    );

    let mut value = base_result(&scenario);
    value["changes"][0]["files"] = json!(["src/other.rs"]);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::ModifiedFilesMismatch,
    );

    fs::write(work.join("src/old.rs"), "old").expect("write old file");
    let mut value = base_result(&scenario);
    value["modified_files"] = json!(["src/network.rs", "src/old.rs"]);
    value["deleted_files"] = json!(["src/old.rs"]);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::ModifiedFilesMismatch,
    );

    fs::remove_file(work.join("src/old.rs")).expect("remove old file");
    let plan = import_modified(&package_dir, &value, &scenario).expect("deleted file accepted");
    let new_version = plan.new_version.expect("new version");
    assert_eq!(new_version.deleted_files, vec!["src/old.rs".to_owned()]);
}

#[test]
fn normalizes_test_records_and_flags_not_executed() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (_, _) = export_scenario(tmp.path(), &scenario, "pkg-test");
    let package_dir = tmp.path().join("pkg-test");

    let mut value = base_result(&scenario);
    value["tests"] = json!([
        {"command": "cargo test", "output_summary": "all green"},
        {"exit_code": 0, "output_summary": "missing command"},
        {"command": "cargo clippy", "status": "passed", "exit_code": 0, "output_summary": "no warnings"}
    ]);
    let plan = import_modified(&package_dir, &value, &scenario).expect("import");
    assert_eq!(plan.test_records.len(), 3);
    assert_eq!(plan.test_records[0].status, TestStatus::NotExecuted);
    assert!(!plan.test_records[0].executed);
    assert!(plan.test_records[0].flagged);
    assert_eq!(plan.test_records[1].status, TestStatus::NotExecuted);
    assert!(!plan.test_records[1].executed);
    assert_eq!(plan.test_records[2].status, TestStatus::Passed);
    assert!(plan.test_records[2].executed);
    assert!(
        plan.warnings
            .iter()
            .any(|item| item.contains("not_executed")),
        "warnings: {:?}",
        plan.warnings
    );

    let mut value = base_result(&scenario);
    value["tests"] = json!([
        {"command": "cargo test", "status": "passed", "exit_code": 1, "output_summary": "fail"}
    ]);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::TestInvalid,
    );
}

fn valid_assessment(scenario: &Scenario) -> Value {
    json!({
        "schema": "rw.assessment/0.1",
        "assessment_id": "assessment-001",
        "comment_id": scenario.annotations[0].id().to_string(),
        "assessment": "accepted",
        "confidence": 0.9,
        "intent": "简化网络请求结果处理",
        "reasoning_summary": "批注合理：函数内的重复结果解析可以合并，修改范围明确。",
        "evidence": [
            {
                "file": "src/network.rs",
                "start_line": 1,
                "end_line": 3,
                "description": "load_dashboard 内部存在重复的结果解析逻辑",
                "kind": "fact"
            }
        ],
        "risks": [],
        "alternative": null,
        "requires_human_decision": true,
        "planned_changes": ["合并重复的结果解析逻辑"],
        "clarification_questions": [],
        "inferences": [],
        "relations": [],
        "assessor": {"kind": "external_agent", "name": "assessor-agent"},
        "assessed_at": "2026-12-15T10:00:00Z"
    })
}

#[test]
fn assessment_request_export_and_import() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let package_dir = tmp.path().join("pkg-assess");
    let request = AssessmentPackageRequest::new(
        "pkg-assess",
        &scenario.session,
        &scenario.source_version,
        &scenario.annotations,
        &scenario.source,
        ts(2_000),
    );
    let exported = export_assessment_request_package(&request, &package_dir).expect("export");
    assert!(package_dir.join(MANIFEST_FILE).is_file());
    assert!(!package_dir.join(PLAN_FILE).exists());
    assert!(package_dir.join(PROMPT_FILE).is_file());
    let prompt = fs::read_to_string(package_dir.join(PROMPT_FILE)).expect("read prompt");
    assert_eq!(exported.render_prompt(), prompt);
    for needle in [
        "不要修改任何代码",
        "rw.assessment/0.1",
        "comment_id",
        AGENT_RESULT_SCHEMA,
        "人工批注不一定正确",
        "禁止设置 Resolved、Approved",
    ] {
        assert!(
            prompt.contains(needle),
            "assessment prompt missing: {needle}"
        );
    }
    let result = json!({
        "schema": AGENT_RESULT_SCHEMA,
        "package_id": "pkg-assess",
        "session_id": scenario.session.id().to_string(),
        "source_version": scenario.source_version.id().to_string(),
        "agent": {"name": "assessor"},
        "changes": [],
        "modified_files": [],
        "deleted_files": [],
        "tests": [],
        "unresolved_items": [],
        "assessments": [valid_assessment(&scenario)],
        "notes": "仅评估，未修改代码"
    });
    let path = write_result(&package_dir, &result);
    let plan = import_agent_result(&package_dir, &path, &scenario.source).expect("import");
    assert_eq!(plan.package_kind, PackageKind::AssessmentRequest);
    assert!(plan.new_version.is_none());
    assert!(plan.implementation_updates.is_empty());
    assert_eq!(plan.assessments.len(), 1);
    assert_eq!(
        plan.assessments[0].annotation_id,
        scenario.annotations[0].id()
    );
    assert_eq!(
        plan.assessments[0].assessment.verdict,
        AssessmentVerdict::Accepted
    );
    assert_eq!(plan.assessments[0].planned_changes.len(), 1);
}

#[test]
fn rejects_invalid_assessments_and_assessment_code_changes() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let package_dir = tmp.path().join("pkg-assess");
    let request = AssessmentPackageRequest::new(
        "pkg-assess",
        &scenario.session,
        &scenario.source_version,
        &scenario.annotations,
        &scenario.source,
        ts(2_000),
    );
    export_assessment_request_package(&request, &package_dir).expect("export");
    let base = json!({
        "schema": AGENT_RESULT_SCHEMA,
        "package_id": "pkg-assess",
        "session_id": scenario.session.id().to_string(),
        "source_version": scenario.source_version.id().to_string(),
        "changes": [],
        "modified_files": [],
        "deleted_files": [],
        "tests": [],
        "unresolved_items": [],
        "assessments": [valid_assessment(&scenario)]
    });

    let mut value = base.clone();
    value["assessments"][0]["evidence"][0]["file"] = json!("src/unknown.rs");
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::AssessmentInvalid,
    );

    let mut value = base.clone();
    value["assessments"][0]["evidence"][0]["end_line"] = json!(999);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::AssessmentInvalid,
    );

    let mut value = base.clone();
    value["assessments"][0]["comment_id"] = json!("not-a-uuid");
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::UnknownId,
    );

    let mut value = base.clone();
    let duplicate = value["assessments"][0].clone();
    value["assessments"] = json!([duplicate, duplicate]);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::DuplicateId,
    );

    let mut value = base.clone();
    value["modified_files"] = json!(["src/network.rs"]);
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::TargetViolation,
    );

    let mut value = base.clone();
    value["new_version"] = json!(VersionId::new().to_string());
    expect_code(
        import_modified(&package_dir, &value, &scenario),
        ErrorCode::IdMismatch,
    );
}

#[test]
fn package_load_rejects_manifest_and_plan_mismatch() {
    let tmp = TempDir::new().expect("tempdir");
    let scenario = scenario();
    let (_, _) = export_scenario(tmp.path(), &scenario, "pkg-test");
    let package_dir = tmp.path().join("pkg-test");

    let plan_path = package_dir.join(PLAN_FILE);
    let original_plan = fs::read_to_string(&plan_path).expect("read plan");
    let mut plan: Value = serde_json::from_str(&original_plan).expect("parse plan");
    plan["target_version"] = json!(VersionId::new().to_string());
    fs::write(
        &plan_path,
        serde_json::to_string_pretty(&plan).expect("serialize"),
    )
    .expect("write plan");
    let path = write_result(&package_dir, &base_result(&scenario));
    let error = import_agent_result(&package_dir, &path, &scenario.source).expect_err("reject");
    assert!(error.has_code(ErrorCode::PlanMismatch), "error: {error}");
    fs::write(&plan_path, original_plan).expect("restore plan");

    let manifest_path = package_dir.join(MANIFEST_FILE);
    let original_manifest = fs::read_to_string(&manifest_path).expect("read manifest");
    let mut manifest: Value = serde_json::from_str(&original_manifest).expect("parse manifest");
    manifest["schema"] = json!("rw.review-package/v99");
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).expect("serialize"),
    )
    .expect("write manifest");
    let error = import_agent_result(&package_dir, &path, &scenario.source).expect_err("reject");
    assert!(
        error.has_code(ErrorCode::SchemaUnsupported),
        "error: {error}"
    );
}
