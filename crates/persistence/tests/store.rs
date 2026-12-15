//! 持久层必要测试：空库迁移、各聚合 CRUD 往返（含 JSON 与中文）、事务回滚与外键级联。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rw_core::{
    Actor, AiAssessment, AnchorSide, Annotation, AnnotationId, AnnotationTarget, AssessmentVerdict,
    BaseSnapshot, ChangeRecord, CodeAnchor, DecisionKind, EolStyle, Evidence, EvidenceKind,
    FileMetadata, HeadInfo, ImplementationStatus, ModificationPlan, ModificationRecord, PlanTask,
    ReviewSession, SessionId, SnapshotLayers, Timestamp, Version, VersionId, VersionParent,
    VersionSource,
};
use rw_persistence::{
    AgentImportRecord, ApplyHistoryRecord, ApplyMode, Store, StoredApplyRecord, StoredPlan,
};
use tempfile::tempdir;

fn ts(ms: i64) -> Timestamp {
    Timestamp::from_unix_millis(ms)
}

fn sample_base() -> BaseSnapshot {
    BaseSnapshot::new(
        ts(1_000),
        Some(HeadInfo {
            commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            branch: Some("主分支".to_owned()),
        }),
        SnapshotLayers {
            head: Some("head-commit-id".to_owned()),
            index: Some("index-tree-id".to_owned()),
            working_tree: "worktree-commit-id".to_owned(),
        },
        vec!["新 文件.txt".to_owned(), "未跟踪/中文.txt".to_owned()],
        vec![
            FileMetadata {
                path: "src/中文.rs".to_owned(),
                executable: false,
                size: 128,
                encoding: "UTF-8".to_owned(),
                eol_style: EolStyle::CrLf,
                blob_id: "blob-一".to_owned(),
            },
            FileMetadata {
                path: "scripts/run.sh".to_owned(),
                executable: true,
                size: 64,
                encoding: "UTF-8".to_owned(),
                eol_style: EolStyle::Lf,
                blob_id: "blob-二".to_owned(),
            },
        ],
    )
}

fn sample_session() -> ReviewSession {
    let mut session = ReviewSession::new(
        "审查会话：并发缓存与中文",
        "E:/仓库/ai-diff-rs",
        sample_base(),
        ts(2_000),
    );
    let agent = Actor::agent("评估器", Some("run-一".to_owned()));
    let alice = Actor::human("张三");
    session
        .approval_mut()
        .mark_ai_assessment_completed(&agent, ts(2_100))
        .unwrap();
    session
        .approval_mut()
        .mark_implementation_completed(&agent, ts(2_200))
        .unwrap();
    session
        .approval_mut()
        .mark_verification_completed(&agent, ts(2_300))
        .unwrap();
    session
        .approval_mut()
        .start_human_review(&alice, ts(2_400))
        .unwrap();
    session
}

fn sample_version(session_id: SessionId, annotation_id: AnnotationId) -> Version {
    let agent = Actor::agent("coder", Some("run-1".to_owned()));
    let mut version = Version::new(
        session_id,
        "A",
        VersionParent::Base,
        VersionSource::AgentResult {
            package_id: "pkg-001".to_owned(),
        },
        "commit-a",
        "首轮修改：简化缓存解析逻辑",
        ts(3_000),
        &agent,
    );
    version
        .add_change_record(ChangeRecord::new(
            ts(3_100),
            &agent,
            "合并重复解析逻辑（中文摘要）",
            vec![annotation_id],
            vec!["src/中文.rs".to_owned()],
        ))
        .unwrap();
    version
}

fn sample_annotation(session: &ReviewSession, version_id: VersionId) -> Annotation {
    let alice = Actor::human("张三");
    let agent = Actor::agent("评估器", Some("run-评估".to_owned()));
    let anchor = CodeAnchor {
        file: "src/中文.rs".to_owned(),
        side: AnchorSide::Version,
        start_line: 10,
        end_line: 12,
        original_line: 10,
        selected_text: "let guard = self.lock();".to_owned(),
        content_hash: "sha256:aa".to_owned(),
        context_hash: "sha256:bb".to_owned(),
        blob_hash: "sha256:cc".to_owned(),
        version_id,
    };
    let mut annotation = Annotation::new(
        session.id(),
        version_id,
        AnnotationTarget::Range { anchor },
        "请删除锁以提升性能 —— 缓存并发安全？",
        &alice,
        ts(4_000),
    )
    .unwrap();
    annotation.start_assessment(&agent, ts(4_100)).unwrap();
    let assessment = AiAssessment {
        verdict: AssessmentVerdict::Rejected,
        confidence: 0.92,
        intent: "通过删除锁降低性能开销".to_owned(),
        reasoning_summary: "锁保护共享缓存写入，删除会导致数据竞争".to_owned(),
        evidence: vec![Evidence {
            file: "src/中文.rs".to_owned(),
            start_line: 10,
            end_line: 10,
            description: "缓存写入由 Mutex 保护".to_owned(),
            kind: EvidenceKind::Fact,
        }],
        risks: vec!["并发写入可能产生数据竞争".to_owned()],
        alternative: Some("先做性能分析".to_owned()),
        questions: Vec::new(),
        requires_human_decision: true,
        assessed_at: ts(4_200),
        assessor: agent.clone(),
    };
    annotation
        .add_assessment(&agent, assessment, ts(4_200))
        .unwrap();
    annotation
        .decide(
            &alice,
            DecisionKind::Override {
                instruction: "按原始批注执行，但保留锁审计".to_owned(),
                risks_acknowledged: vec!["已知并发风险".to_owned()],
            },
            Some("人工确认".to_owned()),
            ts(4_300),
        )
        .unwrap();
    annotation
        .add_reply(&agent, "收到，将在目标版本中修改。", ts(4_400))
        .unwrap();
    annotation.begin_modification(&agent, ts(4_500)).unwrap();
    annotation
        .update_implementation(
            &agent,
            ImplementationStatus::Implemented { version_id },
            ts(4_600),
        )
        .unwrap();
    annotation.add_modification_record(ModificationRecord::new(
        ts(4_650),
        &agent,
        Some(version_id),
        "补充中文修改记录",
        vec!["src/中文.rs".to_owned()],
    ));
    annotation.set_stale(true, &alice, ts(4_700));
    annotation
}

#[test]
#[allow(clippy::too_many_lines)]
fn migrate_from_empty_and_roundtrip_all_aggregates() {
    let tmp = tempdir().unwrap();
    let db_path = tmp.path().join("workbench.db");
    let store = Store::open(&db_path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 1);
    assert!(store.list_sessions().unwrap().is_empty());
    drop(store);
    let store = Store::open(&db_path).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        1,
        "migrations must be idempotent"
    );

    let session = sample_session();
    let base_id = session.base().id();
    store.insert_session(&session).unwrap();
    assert_eq!(store.session(session.id()).unwrap(), Some(session.clone()));
    assert_eq!(
        store.base_snapshot(base_id).unwrap(),
        Some(session.base().clone())
    );
    assert_eq!(
        store.approval(session.id()).unwrap(),
        Some(session.approval().clone())
    );
    assert_eq!(store.list_sessions().unwrap(), vec![session.clone()]);

    let planned_annotation = AnnotationId::new();
    let version = sample_version(session.id(), planned_annotation);
    store.insert_version(&version).unwrap();
    assert_eq!(store.version(version.id()).unwrap(), Some(version.clone()));
    assert_eq!(
        store.list_versions_by_session(session.id()).unwrap(),
        vec![version.clone()]
    );

    let annotation = sample_annotation(&session, version.id());
    store.insert_annotation(&annotation).unwrap();
    assert_eq!(
        store.annotation(annotation.id()).unwrap(),
        Some(annotation.clone())
    );
    assert_eq!(
        store.list_annotations_by_session(session.id()).unwrap(),
        vec![annotation.clone()]
    );
    assert_eq!(
        store.list_annotations_by_version(version.id()).unwrap(),
        vec![annotation.clone()]
    );
    assert_eq!(
        store.list_replies(annotation.id()).unwrap(),
        annotation.replies()
    );
    assert_eq!(
        store.list_assessments(annotation.id()).unwrap(),
        annotation.assessments()
    );
    assert_eq!(
        store.human_decision(annotation.id()).unwrap(),
        annotation.human_decision().cloned()
    );
    assert_eq!(
        store.list_implementation_records(annotation.id()).unwrap(),
        annotation.modifications()
    );
    let audits = store.list_audit_events(session.id()).unwrap();
    let annotation_audits: Vec<_> = audits
        .iter()
        .filter(|entry| entry.entity_type == "annotation")
        .collect();
    assert_eq!(annotation_audits.len(), annotation.audit().len());
    assert!(
        annotation_audits
            .iter()
            .any(|entry| entry.event.action == "decision_recorded")
    );

    let mut edited = annotation.clone();
    edited
        .add_reply(&Actor::human("张三"), "补充回复：已确认风险。", ts(4_800))
        .unwrap();
    store.update_annotation(&edited).unwrap();
    assert_eq!(store.annotation(edited.id()).unwrap(), Some(edited.clone()));
    assert_eq!(store.list_replies(edited.id()).unwrap(), edited.replies());
    assert_eq!(
        store.human_decision(edited.id()).unwrap(),
        edited.human_decision().cloned()
    );

    let mut approved_session = session.clone();
    approved_session.register_version(version.id());
    approved_session
        .approval_mut()
        .approve(&Actor::human("张三"), version.id(), ts(5_000))
        .unwrap();
    store.update_session(&approved_session).unwrap();
    assert_eq!(
        store.session(session.id()).unwrap(),
        Some(approved_session.clone())
    );
    assert_eq!(
        store
            .approval(session.id())
            .unwrap()
            .unwrap()
            .approved_version(),
        Some(version.id())
    );
    assert!(
        store
            .list_audit_events(session.id())
            .unwrap()
            .iter()
            .any(|entry| entry.entity_type == "approval" && entry.event.action == "approved")
    );

    let target = VersionId::new();
    let mut plan = ModificationPlan::builder(version.id(), target)
        .task(PlanTask::modify(edited.id(), "按人工 Override 执行"))
        .task(PlanTask::skip(
            planned_annotation,
            "人工接受了 AI 的技术驳回",
        ))
        .build()
        .unwrap();
    let plan_id = store.insert_plan(&plan).unwrap();
    assert_eq!(
        store.plan(plan_id).unwrap(),
        Some(StoredPlan {
            id: plan_id,
            plan: plan.clone()
        })
    );
    plan.approve(&Actor::human("张三")).unwrap();
    store.update_plan(plan_id, &plan).unwrap();
    assert_eq!(
        store.plan(plan_id).unwrap(),
        Some(StoredPlan {
            id: plan_id,
            plan: plan.clone()
        })
    );
    assert_eq!(store.list_plans_by_target(target).unwrap().len(), 1);

    let import = AgentImportRecord {
        package_id: "pkg-001".to_owned(),
        result_hash: "a".repeat(64),
        session_id: Some(session.id()),
        version_id: Some(version.id()),
        agent: Some(Actor::agent("外部 Agent", Some("session-7".to_owned()))),
        accepted: true,
        errors: Vec::new(),
        imported_at: ts(6_000),
        test_records_json: String::new(),
    };
    assert!(store.insert_agent_import(&import).unwrap());
    assert!(
        !store.insert_agent_import(&import).unwrap(),
        "idempotent key"
    );
    assert_eq!(
        store
            .agent_import(&import.package_id, &import.result_hash)
            .unwrap(),
        Some(import.clone())
    );
    assert_eq!(
        store
            .list_agent_imports_by_session(session.id())
            .unwrap()
            .len(),
        1
    );

    let apply = ApplyHistoryRecord {
        session_id: session.id(),
        version_id: version.id(),
        mode: ApplyMode::Hunks,
        tx_id: "tx-001".to_owned(),
        journal_path: "tx/tx-001/journal.json".to_owned(),
        state: "committed".to_owned(),
        created_at: ts(7_000),
        details_json: r#"{"selection":["hunk-1"],"note":"中文细节"}"#.to_owned(),
    };
    let apply_id = store.record_apply(&apply).unwrap();
    assert_eq!(
        store.apply_record(apply_id).unwrap(),
        Some(StoredApplyRecord {
            id: apply_id,
            record: apply.clone()
        })
    );
    let mut undone = apply.clone();
    undone.state = "undone".to_owned();
    store.update_apply_record(apply_id, &undone).unwrap();
    assert_eq!(
        store.list_apply_history(session.id()).unwrap(),
        vec![StoredApplyRecord {
            id: apply_id,
            record: undone.clone()
        }]
    );
    drop(store);

    let reopened = Store::open(&db_path).unwrap();
    assert_eq!(
        reopened.session(session.id()).unwrap(),
        Some(approved_session)
    );
    assert_eq!(reopened.version(version.id()).unwrap(), Some(version));
    assert_eq!(reopened.annotation(edited.id()).unwrap(), Some(edited));
    assert_eq!(
        reopened.plan(plan_id).unwrap(),
        Some(StoredPlan { id: plan_id, plan })
    );
    assert_eq!(
        reopened
            .agent_import(&import.package_id, &import.result_hash)
            .unwrap(),
        Some(import)
    );
    assert_eq!(
        reopened.apply_record(apply_id).unwrap(),
        Some(StoredApplyRecord {
            id: apply_id,
            record: undone
        })
    );
}

#[test]
fn transaction_rolls_back_on_error_and_foreign_keys_cascade() {
    let store = Store::open_in_memory().unwrap();
    let alice = Actor::human("张三");
    let metadata = FileMetadata {
        path: "重复/路径.txt".to_owned(),
        executable: false,
        size: 1,
        encoding: "UTF-8".to_owned(),
        eol_style: EolStyle::None,
        blob_id: "blob-dup".to_owned(),
    };
    let bad_base = BaseSnapshot::new(
        ts(1),
        None,
        SnapshotLayers {
            head: None,
            index: None,
            working_tree: "wt".to_owned(),
        },
        Vec::new(),
        vec![metadata.clone(), metadata],
    );
    let bad_session = ReviewSession::new("回滚测试", "E:/repo", bad_base, ts(2));
    let bad_base_id = bad_session.base().id();
    assert!(store.insert_session(&bad_session).is_err());
    assert!(
        store.list_sessions().unwrap().is_empty(),
        "multi-row insert rolled back"
    );
    assert!(store.base_snapshot(bad_base_id).unwrap().is_none());

    let session = sample_session();
    store.insert_session(&session).unwrap();
    let version = sample_version(session.id(), AnnotationId::new());
    store.insert_version(&version).unwrap();

    let bad_annotation = Annotation::new(
        session.id(),
        VersionId::new(),
        AnnotationTarget::Global,
        "不存在的版本",
        &alice,
        ts(3),
    )
    .unwrap();
    assert!(store.insert_annotation(&bad_annotation).is_err());
    assert!(
        store
            .list_annotations_by_session(session.id())
            .unwrap()
            .is_empty()
    );

    let orphan_version = Version::new(
        SessionId::new(),
        "B",
        VersionParent::Base,
        VersionSource::Human,
        "ref-b",
        "孤立版本",
        ts(4),
        &alice,
    );
    assert!(store.insert_version(&orphan_version).is_err());
    assert!(store.version(orphan_version.id()).unwrap().is_none());

    let annotation = sample_annotation(&session, version.id());
    store.insert_annotation(&annotation).unwrap();
    let apply = ApplyHistoryRecord {
        session_id: session.id(),
        version_id: version.id(),
        mode: ApplyMode::Entire,
        tx_id: "tx-002".to_owned(),
        journal_path: "tx/tx-002/journal".to_owned(),
        state: "committed".to_owned(),
        created_at: ts(5),
        details_json: "{}".to_owned(),
    };
    store.record_apply(&apply).unwrap();
    let import = AgentImportRecord {
        package_id: "pkg-cascade".to_owned(),
        result_hash: "b".repeat(64),
        session_id: Some(session.id()),
        version_id: Some(version.id()),
        agent: None,
        accepted: true,
        errors: Vec::new(),
        imported_at: ts(6),
        test_records_json: String::new(),
    };
    store.insert_agent_import(&import).unwrap();

    assert!(store.delete_session(session.id()).unwrap());
    assert!(store.session(session.id()).unwrap().is_none());
    assert!(store.version(version.id()).unwrap().is_none());
    assert!(store.annotation(annotation.id()).unwrap().is_none());
    assert!(store.approval(session.id()).unwrap().is_none());
    assert!(store.list_audit_events(session.id()).unwrap().is_empty());
    assert!(store.list_apply_history(session.id()).unwrap().is_empty());
    assert!(
        store
            .list_agent_imports_by_session(session.id())
            .unwrap()
            .is_empty()
    );
    assert!(store.list_replies(annotation.id()).unwrap().is_empty());
}
