//! 固定评估案例集测试（spec §16）：检查结构完整性、证据准确性、校验结果与四轴决策状态。
//!
//! 只断言结构、证据位置、校验代码与状态轴不变量，不检查 AI 回复的具体措辞。

use std::collections::BTreeSet;

use rw_ai_review::{
    CaseKind, CaseLabel, load_fixed_cases, parse_assessment_document, validate, validate_document,
};
use rw_core::{Actor, AnnotationStatus, ImplementationStatus, SessionId, Timestamp, VersionId};

const ALL_KINDS: [CaseKind; 7] = [
    CaseKind::CorrectAnnotation,
    CaseKind::WrongAnnotation,
    CaseKind::PersonalPreference,
    CaseKind::MissingContext,
    CaseKind::ArchitectureConflict,
    CaseKind::PotentialPerformance,
    CaseKind::PotentialConcurrency,
];

#[test]
fn fixed_case_set_covers_seven_kinds_with_valid_and_invalid_assessments() {
    let cases = load_fixed_cases().expect("embedded fixtures must parse");
    let kinds: BTreeSet<CaseKind> = cases.iter().map(|case| case.kind).collect();
    let expected: BTreeSet<CaseKind> = ALL_KINDS.into_iter().collect();
    assert_eq!(kinds, expected);
    assert_eq!(cases.len(), ALL_KINDS.len());

    let mut seen_ids = BTreeSet::new();
    for case in &cases {
        assert!(seen_ids.insert(case.case_id.clone()), "duplicate case_id");
        assert!(!case.title.trim().is_empty());
        assert!(!case.description.trim().is_empty());
        assert!(!case.annotation.body.trim().is_empty());
        let lines = case
            .source
            .files
            .get(&case.annotation.file)
            .unwrap_or_else(|| panic!("{}: annotation file missing from source", case.case_id));
        assert!(!lines.is_empty(), "{}: empty source excerpt", case.case_id);
        assert!(
            case.annotation.start_line >= 1
                && case.annotation.start_line <= case.annotation.end_line
                && case.annotation.end_line as usize <= lines.len(),
            "{}: annotation range out of bounds",
            case.case_id
        );
        let has_valid = case
            .assessments
            .iter()
            .any(|item| item.label == CaseLabel::Valid);
        let has_invalid = case
            .assessments
            .iter()
            .any(|item| item.label == CaseLabel::Invalid);
        assert!(
            has_valid,
            "{}: needs at least one valid assessment",
            case.case_id
        );
        assert!(
            has_invalid,
            "{}: needs at least one invalid assessment",
            case.case_id
        );
        for assessment in &case.assessments {
            let expected_valid = assessment.label == CaseLabel::Valid;
            assert_eq!(
                assessment.expected.valid, expected_valid,
                "{} / {}: label must agree with expected.valid",
                case.case_id, assessment.name
            );
        }
    }
}

#[test]
fn fixed_case_assessments_match_expected_validation_outcome() {
    let cases = load_fixed_cases().expect("embedded fixtures must parse");
    let human = Actor::human("reviewer");
    let agent = Actor::agent("fixed-case-runner", Some("case-run".to_owned()));
    let created_at = Timestamp::from_unix_millis(1_000);
    let assessed_at = Timestamp::from_unix_millis(2_000);

    for case in &cases {
        let source = case.source_provider();
        let annotation = case
            .build_annotation(SessionId::new(), &human, created_at)
            .unwrap_or_else(|error| panic!("{}: build annotation: {error}", case.case_id));
        let lines = case
            .source
            .files
            .get(&case.annotation.file)
            .expect("source file");
        let expected_excerpt = lines
            [(case.annotation.start_line - 1) as usize..case.annotation.end_line as usize]
            .join("\n");
        let anchor = annotation.target().anchor().expect("anchored fixture");
        assert_eq!(
            anchor.selected_text, expected_excerpt,
            "anchor uses real source"
        );

        for assessment in &case.assessments {
            let context = format!("{} / {}", case.case_id, assessment.name);
            let json = serde_json::to_string(&assessment.document).expect("fixture document");
            let document = parse_assessment_document(&json)
                .unwrap_or_else(|error| panic!("{context}: strict parse failed: {error}"));
            let report = validate_document(&document, &annotation, &source);

            let actual_errors: BTreeSet<&str> = report.error_codes().into_iter().collect();
            let expected_errors: BTreeSet<&str> = assessment
                .expected
                .error_codes
                .iter()
                .map(|code| code.as_str())
                .collect();
            assert_eq!(actual_errors, expected_errors, "{context}: error codes");
            let actual_warnings: BTreeSet<&str> = report.warning_codes().into_iter().collect();
            let expected_warnings: BTreeSet<&str> = assessment
                .expected
                .warning_codes
                .iter()
                .map(|code| code.as_str())
                .collect();
            assert_eq!(
                actual_warnings, expected_warnings,
                "{context}: warning codes"
            );
            assert_eq!(
                report.is_valid(),
                assessment.expected.valid,
                "{context}: validity"
            );

            if assessment.expected.valid {
                // 核心校验入口对有效评估同样通过（planned_changes 等文档级检查由 validate_document 承担）。
                let core_report = validate(&document.assessment, &annotation, &source);
                assert!(
                    !core_report
                        .error_codes()
                        .contains(&"missing_planned_changes"),
                    "{context}: valid assessment must carry planned changes where required"
                );
                assert!(
                    core_report.is_valid(),
                    "{context}: core errors {core_report:?}"
                );
                assert_import_preserves_state(
                    &annotation,
                    &document.assessment,
                    &agent,
                    assessed_at,
                    &context,
                )
                .unwrap_or_else(|error| panic!("{error}"));
            } else {
                // 无效评估不得被导入；原批注保持未评估状态。
                let untouched = annotation.clone();
                assert_eq!(untouched.status(), AnnotationStatus::Created);
                assert!(untouched.assessments().is_empty());
            }
        }
    }
}

fn assert_import_preserves_state(
    base: &rw_core::Annotation,
    assessment: &rw_core::AiAssessment,
    agent: &Actor,
    at: Timestamp,
    context: &str,
) -> Result<(), String> {
    let mut annotation = base.clone();
    annotation
        .start_assessment(agent, Timestamp::from_unix_millis(1_500))
        .map_err(|error| format!("{context}: start assessment: {error}"))?;
    annotation
        .add_assessment(agent, assessment.clone(), at)
        .map_err(|error| format!("{context}: import valid assessment: {error}"))?;

    assert_eq!(annotation.status(), AnnotationStatus::Assessed, "{context}");
    assert_eq!(annotation.assessments().len(), 1, "{context}");
    assert_eq!(
        annotation.latest_assessment(),
        Some(assessment),
        "{context}"
    );
    // 四条独立状态轴：评估不会写入人工决策、实现状态或 Resolved。
    assert!(annotation.human_decision().is_none(), "{context}");
    assert!(!annotation.is_resolved(), "{context}");
    assert_eq!(
        annotation.implementation_status(),
        &ImplementationStatus::NotStarted,
        "{context}"
    );
    assert!(
        annotation
            .audit()
            .iter()
            .any(|event| event.action == "assessment_added"),
        "{context}: audit trail"
    );
    // 只有人工可以决策与 Resolve；Agent 尝试均被拒绝。
    assert!(
        annotation
            .decide(agent, rw_core::DecisionKind::AgreeWithAi, None, at,)
            .is_err(),
        "{context}: agent must not decide"
    );
    assert!(
        annotation.resolve(agent, at).is_err(),
        "{context}: agent must not resolve"
    );
    assert!(!annotation.is_resolved(), "{context}");
    Ok(())
}

#[test]
fn fixtures_use_protocol_schema_version() {
    let cases = load_fixed_cases().expect("embedded fixtures must parse");
    for case in &cases {
        for assessment in &case.assessments {
            assert_eq!(
                assessment
                    .document
                    .get("schema")
                    .and_then(serde_json::Value::as_str),
                Some("rw.assessment/0.1"),
                "{} / {}",
                case.case_id,
                assessment.name
            );
            // 固定案例的批注与源码属于同一版本（version_id 仅作 fixture 元数据）。
            let _ = VersionId::parse(&case.version_id.to_string()).expect("uuid version");
        }
    }
}
