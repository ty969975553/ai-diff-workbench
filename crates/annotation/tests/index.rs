//! AnnotationIndex 的必要测试：按 (版本, 文件) 查询、行查询、重叠与 gutter 标记。
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rw_annotation::{AnnotationIndex, IndexedAnnotation, LineRange};
use rw_core::{
    Actor, AiAssessment, AnchorSide, Annotation, AnnotationTarget, AssessmentVerdict, CodeAnchor,
    DecisionKind, SessionId, Timestamp, VersionId,
};

fn human() -> Actor {
    Actor::human("reviewer")
}

fn anchor(file: &str, start: u32, end: u32, version: VersionId) -> CodeAnchor {
    CodeAnchor {
        file: file.to_owned(),
        side: AnchorSide::Version,
        start_line: start,
        end_line: end,
        original_line: start,
        selected_text: "x".to_owned(),
        content_hash: "content".to_owned(),
        context_hash: "context".to_owned(),
        blob_hash: "blob".to_owned(),
        version_id: version,
    }
}

fn new_annotation(version: VersionId, target: AnnotationTarget, body: &str) -> Annotation {
    Annotation::new(
        SessionId::new(),
        version,
        target,
        body,
        &human(),
        Timestamp::from_unix_millis(1),
    )
    .unwrap()
}

fn line_annotation(version: VersionId, file: &str, start: u32, end: u32) -> Annotation {
    new_annotation(
        version,
        AnnotationTarget::Range {
            anchor: anchor(file, start, end, version),
        },
        "body",
    )
}

fn resolve(annotation: &mut Annotation) {
    let agent = Actor::agent("assistant", None);
    let at = Timestamp::from_unix_millis(10);
    let assessment = AiAssessment {
        verdict: AssessmentVerdict::Accepted,
        confidence: 0.8,
        intent: "intent".to_owned(),
        reasoning_summary: "ok".to_owned(),
        evidence: Vec::new(),
        risks: Vec::new(),
        alternative: None,
        questions: Vec::new(),
        requires_human_decision: true,
        assessed_at: at,
        assessor: agent.clone(),
    };
    annotation.start_assessment(&agent, at).unwrap();
    annotation.add_assessment(&agent, assessment, at).unwrap();
    annotation
        .decide(&human(), DecisionKind::Defer, None, at)
        .unwrap();
    annotation.resolve(&human(), at).unwrap();
}

struct Fixture {
    v1: VersionId,
    v2: VersionId,
    a1: Annotation,
    a2: Annotation,
    a3: Annotation,
    a4_file: Annotation,
    a5_global: Annotation,
    a6_other: Annotation,
    a7_v2: Annotation,
    index: AnnotationIndex,
}

fn fixture() -> Fixture {
    let v1 = VersionId::new();
    let v2 = VersionId::new();
    let mut a1 = line_annotation(v1, "src/a.rs", 2, 2);
    a1.set_stale(true, &human(), Timestamp::from_unix_millis(2));
    let a2 = line_annotation(v1, "src/a.rs", 3, 5);
    let mut a3 = line_annotation(v1, "src/a.rs", 5, 6);
    resolve(&mut a3);
    let a4_file = new_annotation(
        v1,
        AnnotationTarget::File {
            file: "src/a.rs".to_owned(),
        },
        "file-level",
    );
    let a5_global = new_annotation(v1, AnnotationTarget::Global, "global");
    let a6_other = line_annotation(v1, "src/b.rs", 1, 1);
    let a7_v2 = line_annotation(v2, "src/a.rs", 1, 1);
    let index = AnnotationIndex::from_annotations(&[
        a1.clone(),
        a2.clone(),
        a3.clone(),
        a4_file.clone(),
        a5_global.clone(),
        a6_other.clone(),
        a7_v2.clone(),
    ]);
    Fixture {
        v1,
        v2,
        a1,
        a2,
        a3,
        a4_file,
        a5_global,
        a6_other,
        a7_v2,
        index,
    }
}

#[test]
fn query_file_orders_anchors_then_file_level() {
    let f = fixture();
    let entries = f.index.query_file(f.v1, "src/a.rs");
    let ids: Vec<_> = entries.iter().map(|entry| entry.annotation_id).collect();
    assert_eq!(ids, vec![f.a1.id(), f.a2.id(), f.a3.id(), f.a4_file.id()]);
    assert_eq!(f.index.len(), 7);
    assert!(!f.index.is_empty());
    assert!(f.index.query_file(f.v1, "missing.rs").is_empty());
    assert_eq!(f.index.files(f.v1), vec!["src/a.rs", "src/b.rs"]);
    assert_eq!(f.index.files(f.v2), vec!["src/a.rs"]);
}

#[test]
fn query_line_and_range_exclude_file_level_and_respect_versions() {
    let f = fixture();
    let line2: Vec<_> = f
        .index
        .query_line(f.v1, "src/a.rs", 2)
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(line2, vec![f.a1.id()]);
    let line5: Vec<_> = f
        .index
        .query_line(f.v1, "src/a.rs", 5)
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(line5, vec![f.a2.id(), f.a3.id()]);
    assert!(f.index.query_line(f.v1, "src/a.rs", 1).is_empty());
    assert!(f.index.query_line(f.v1, "src/a.rs", 99).is_empty());

    let range: Vec<_> = f
        .index
        .query_range(f.v1, "src/a.rs", LineRange::new(4, 4))
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(range, vec![f.a2.id()]);
    let touching: Vec<_> = f
        .index
        .query_range(f.v1, "src/a.rs", LineRange::new(5, 5))
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(touching, vec![f.a2.id(), f.a3.id()]);
    assert!(
        f.index
            .query_range(f.v1, "src/a.rs", LineRange::new(0, 3))
            .is_empty()
    );

    // 版本隔离：v2 的同名文件看不到 v1 的批注。
    let v2: Vec<_> = f
        .index
        .query_line(f.v2, "src/a.rs", 1)
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(v2, vec![f.a7_v2.id()]);
}

#[test]
fn file_level_and_global_annotations_are_indexed() {
    let f = fixture();
    let file_level: Vec<_> = f
        .index
        .file_level(f.v1, "src/a.rs")
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(file_level, vec![f.a4_file.id()]);
    let a4 = f.index.get(f.a4_file.id()).unwrap();
    assert_eq!(a4.file(), Some("src/a.rs"));
    assert!(a4.anchor().is_none());
    assert_eq!(a4.line_range(), None);
    assert!(!a4.covers_line(3));

    let globals: Vec<_> = f
        .index
        .globals(f.v1)
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(globals, vec![f.a5_global.id()]);
    assert!(f.index.globals(f.v2).is_empty());
    let global = f.index.get(f.a5_global.id()).unwrap();
    assert_eq!(global.file(), None);
    assert_eq!(global.target.kind_name(), "global");
}

#[test]
fn overlapping_detects_other_annotations_with_overlapping_ranges() {
    let f = fixture();
    let overlapping: Vec<_> = f
        .index
        .overlapping(f.a2.id())
        .iter()
        .map(|e| e.annotation_id)
        .collect();
    assert_eq!(overlapping, vec![f.a3.id()]);
    assert!(f.index.overlapping(f.a1.id()).is_empty());
    assert!(f.index.overlapping(f.a4_file.id()).is_empty());
    assert!(f.index.overlapping(f.a6_other.id()).is_empty());
}

#[test]
fn gutter_markers_merge_overlaps_and_keep_adjacent_separate() {
    let f = fixture();
    let markers = f.index.gutter_markers(f.v1, "src/a.rs");
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0].range(), LineRange::new(2, 2));
    assert_eq!(markers[0].annotation_ids, vec![f.a1.id()]);
    assert_eq!(markers[0].stale_count, 1);
    assert_eq!(markers[0].resolved_count, 0);
    assert_eq!(markers[1].range(), LineRange::new(3, 6));
    assert_eq!(markers[1].annotation_ids, vec![f.a2.id(), f.a3.id()]);
    assert_eq!(markers[1].stale_count, 0);
    assert_eq!(markers[1].resolved_count, 1);
    assert!(f.index.gutter_markers(f.v1, "missing.rs").is_empty());
}

#[test]
fn insert_replaces_existing_entry_and_remove_updates_index() {
    let f = fixture();
    let mut index = f.index.clone();
    let mut a1 = f.a1.clone();
    a1.set_stale(false, &human(), Timestamp::from_unix_millis(3));
    let previous = index.insert(&a1).expect("existing entry replaced");
    assert!(previous.stale);
    assert!(!index.get(a1.id()).unwrap().stale);
    assert_eq!(index.gutter_markers(f.v1, "src/a.rs")[0].stale_count, 0);
    assert_eq!(index.len(), 7);

    let removed = index.remove(f.a3.id()).expect("a3 exists");
    assert_eq!(removed.annotation_id, f.a3.id());
    assert!(!index.contains(f.a3.id()));
    assert_eq!(index.len(), 6);
    assert_eq!(index.gutter_markers(f.v1, "src/a.rs").len(), 2);
    assert!(index.remove(f.a3.id()).is_none());

    let removed_global = index.remove(f.a5_global.id()).expect("global exists");
    assert_eq!(removed_global.annotation_id, f.a5_global.id());
    assert!(index.globals(f.v1).is_empty());

    index.clear();
    assert!(index.is_empty());
    assert_eq!(index.len(), 0);
}

#[test]
fn indexed_annotation_projection_and_helpers() {
    let f = fixture();
    let entry = IndexedAnnotation::from_annotation(&f.a2);
    assert_eq!(entry.annotation_id, f.a2.id());
    assert_eq!(entry.version_id, f.v1);
    assert_eq!(entry.file(), Some("src/a.rs"));
    assert_eq!(entry.line_range(), Some(LineRange::new(3, 5)));
    assert!(entry.covers_line(5));
    assert!(!entry.covers_line(2));
    assert!(entry.overlaps(LineRange::new(5, 8)));
    assert!(!entry.overlaps(LineRange::new(6, 8)));
    assert!(!entry.is_resolved());

    let resolved = IndexedAnnotation::from_annotation(&f.a3);
    assert!(resolved.is_resolved());
}
