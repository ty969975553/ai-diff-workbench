//! Service-layer entry-point helper for the UI acceptance runner.
//!
//! The app's only UI entry for importing AI assessments and Agent Results is a native
//! file picker (`cx.prompt_for_paths`). On the locked acceptance desktop the native
//! dialog cannot be displayed (verified with an independent WinForms control), so the
//! runner performs the *same* `rw-service` calls the app invokes after a path is picked
//! and then verifies the UI end state after restart. This binary lives under
//! `tools/acceptance/` and is not part of the product workspace.

use std::env;
use std::fs;
use std::process::ExitCode;

use rw_service::{
    AnnotationId, HumanIdentity, ImplementationStatus, ReviewService, SessionId, VersionParent,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match refs.as_slice() {
        ["import-assessment", data_dir, session, annotation, json_path] => {
            run(import_assessment(data_dir, session, annotation, json_path))
        }
        ["import-result", data_dir, session, result_path] => {
            run(import_result(data_dir, session, result_path))
        }
        ["info", data_dir, session] => run(info(data_dir, session)),
        ["create-version", data_dir, session, parent, description] => {
            run(create_version(data_dir, session, parent, description))
        }
        _ => {
            eprintln!(
                "usage: rw-acceptance-helper import-assessment <data-dir> <session> <annotation> <json>\n\
                 \x20      rw-acceptance-helper import-result <data-dir> <session> <result.json>\n\
                 \x20      rw-acceptance-helper info <data-dir> <session>\n\
                 \x20      rw-acceptance-helper create-version <data-dir> <session> <base|version-id> <description>"
            );
            ExitCode::from(2)
        }
    }
}

fn run(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("ERROR: {message}");
            ExitCode::from(1)
        }
    }
}

fn open(data_dir: &str) -> Result<ReviewService, String> {
    let user = env::var("USERNAME").unwrap_or_else(|_| "user".to_owned());
    ReviewService::open(data_dir, HumanIdentity::new(user)).map_err(|error| error.to_string())
}

fn parse_session(raw: &str) -> Result<SessionId, String> {
    SessionId::parse(raw).map_err(|error| format!("bad session id: {error}"))
}

fn import_assessment(
    data_dir: &str,
    session: &str,
    annotation: &str,
    json_path: &str,
) -> Result<(), String> {
    let service = open(data_dir)?;
    let session_id = parse_session(session)?;
    let annotation_id =
        AnnotationId::parse(annotation).map_err(|error| format!("bad annotation id: {error}"))?;
    let json = fs::read_to_string(json_path).map_err(|error| format!("read {json_path}: {error}"))?;
    let report = service
        .import_assessment(session_id, annotation_id, &json)
        .map_err(|error| format!("import_assessment failed: {error}"))?;
    println!("valid={}", report.is_valid());
    println!("errors={}", report.errors.len());
    println!("warnings={}", report.warnings.len());
    for issue in &report.errors {
        println!(
            "error: {} | {} | field={:?}",
            issue.code.as_str(),
            issue.message,
            issue.field
        );
    }
    for issue in &report.warnings {
        println!(
            "warning: {} | {} | field={:?}",
            issue.code.as_str(),
            issue.message,
            issue.field
        );
    }
    Ok(())
}

fn import_result(data_dir: &str, session: &str, result_path: &str) -> Result<(), String> {
    let service = open(data_dir)?;
    let session_id = parse_session(session)?;
    let outcome = service
        .import_agent_result(session_id, std::path::Path::new(result_path))
        .map_err(|error| format!("import_agent_result failed: {error}"))?;
    println!("duplicate={}", outcome.duplicate);
    println!("package_id={}", outcome.package_id);
    println!("result_hash={}", outcome.result_hash);
    println!(
        "version={}",
        outcome
            .version
            .as_ref()
            .map(|version| version.label().to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    if let Some(version) = &outcome.version {
        println!("version_id={}", version.id());
        println!("version_description={}", version.description());
        println!("version_snapshot_ref={}", version.snapshot_ref());
        println!("version_status={:?}", version.status());
    }
    println!("warnings={}", outcome.warnings.len());
    for warning in &outcome.warnings {
        println!("warning: {warning}");
    }
    if let Some(plan) = &outcome.plan {
        println!("plan_assessments={}", plan.assessments.len());
        for update in &plan.assessments {
            println!(
                "assessment: annotation={} id={} verdict={:?} warnings={:?}",
                update.annotation_id, update.assessment_id, update.assessment.verdict,
                update.warnings
            );
        }
        println!("plan_implementation_updates={}", plan.implementation_updates.len());
        for update in &plan.implementation_updates {
            println!(
                "implementation_update: annotation={} change={:?} status={:?} files={:?}",
                update.annotation_id, update.change_status, update.status, update.files
            );
        }
        println!("plan_replies={}", plan.replies.len());
        for reply in &plan.replies {
            println!("reply: annotation={} body_len={}", reply.annotation_id, reply.body.chars().count());
        }
        println!("plan_tests={}", plan.test_records.len());
        for record in &plan.test_records {
            println!(
                "test: status={:?} executed={} flagged={} command={:?} exit_code={:?} summary={:?}",
                record.status, record.executed, record.flagged, record.command, record.exit_code,
                record.output_summary
            );
        }
        println!("plan_unresolved={}", plan.unresolved_items.len());
        for item in &plan.unresolved_items {
            println!("unresolved: annotation={} reason={}", item.annotation_id, item.reason);
        }
        println!("plan_warnings={}", plan.warnings.len());
        for warning in &plan.warnings {
            println!("plan_warning: {warning}");
        }
        if let Some(new_version) = &plan.new_version {
            println!(
                "new_version: label={} description={} modified={:?} deleted={:?}",
                new_version.target_label,
                new_version.description,
                new_version.modified_files,
                new_version.deleted_files
            );
        }
    }
    Ok(())
}

fn info(data_dir: &str, session: &str) -> Result<(), String> {
    let service = open(data_dir)?;
    let session_id = parse_session(session)?;
    let session_row = service.get_session(session_id).map_err(|e| e.to_string())?;
    println!("session id={} title={:?} status={:?}", session_row.id(), session_row.title(), session_row.status());
    let versions = service.list_versions(session_id).map_err(|e| e.to_string())?;
    println!("versions={}", versions.len());
    for version in &versions {
        println!(
            "version: label={} id={} status={:?} description={:?} snapshot_ref={}",
            version.label(),
            version.id(),
            version.status(),
            version.description(),
            version.snapshot_ref()
        );
    }
    let annotations = service.list_annotations(session_id, None).map_err(|e| e.to_string())?;
    println!("annotations={}", annotations.len());
    for annotation in &annotations {
        let location = match annotation.target() {
            rw_service::AnnotationTarget::Line { anchor }
            | rw_service::AnnotationTarget::Range { anchor }
            | rw_service::AnnotationTarget::Selection { anchor } => format!(
                "{}:{}-{} side={:?} version_id={} original_line={}",
                anchor.file,
                anchor.start_line,
                anchor.end_line,
                anchor.side,
                anchor.version_id,
                anchor.original_line
            ),
            rw_service::AnnotationTarget::File { file } => format!("file:{file}"),
            rw_service::AnnotationTarget::Global => "global".to_owned(),
        };
        let kind = match annotation.target() {
            rw_service::AnnotationTarget::Line { .. } => "line",
            rw_service::AnnotationTarget::Range { .. } => "range",
            rw_service::AnnotationTarget::Selection { .. } => "selection",
            rw_service::AnnotationTarget::File { .. } => "file",
            rw_service::AnnotationTarget::Global => "global",
        };
        println!(
            "annotation: id={} version_id={} kind={} location=({}) stale={} status={:?} body={:?}",
            annotation.id(),
            annotation.version_id(),
            kind,
            location,
            annotation.is_stale(),
            annotation.status(),
            annotation.body()
        );
        println!(
            "  implementation={:?} human_decision={:?} replies={}",
            annotation.implementation_status(),
            annotation.human_decision(),
            annotation.replies().len()
        );
        for assessment in annotation.assessments() {
            println!(
                "  assessment: verdict={:?} confidence={} intent={:?} reasons={} evidence={} risks={:?} alternative={:?} requires_human={} assessor={:?}",
                assessment.verdict,
                assessment.confidence,
                assessment.intent,
                assessment.reasoning_summary.chars().count(),
                assessment.evidence.len(),
                assessment.risks,
                assessment.alternative,
                assessment.requires_human_decision,
                assessment.assessor
            );
            for evidence in &assessment.evidence {
                println!(
                    "    evidence: file={} lines={}-{} kind={:?} description={:?}",
                    evidence.file,
                    evidence.start_line,
                    evidence.end_line,
                    evidence.kind,
                    evidence.description
                );
            }
        }
    }
    let relations = service.relations(session_id).map_err(|e| e.to_string())?;
    println!("relations={}", relations.len());
    for relation in &relations {
        println!(
            "relation: kind={} source={} target={} reason={:?} terms={:?} similarity={:?}",
            relation.kind.as_str(),
            relation.source_id,
            relation.target_id,
            relation.reason,
            relation.conflicting_terms,
            relation.similarity
        );
    }
    let approval = service.get_approval(session_id).map_err(|e| e.to_string())?;
    println!("approval: state={:?} approved_version={:?}", approval.state(), approval.approved_version());
    let history = service.list_apply_history(session_id).map_err(|e| e.to_string())?;
    println!("apply_history={}", history.len());
    for record in &history {
        println!(
            "apply: id={} version={} mode={:?} state={} tx_id={}",
            record.id, record.record.version_id, record.record.mode, record.record.state, record.record.tx_id
        );
    }
    Ok(())
}

fn create_version(
    data_dir: &str,
    session: &str,
    parent: &str,
    description: &str,
) -> Result<(), String> {
    let service = open(data_dir)?;
    let session_id = parse_session(session)?;
    let parent = if parent == "base" || parent == "original" {
        VersionParent::Base
    } else {
        let id = rw_service::VersionId::parse(parent)
            .map_err(|error| format!("bad version id: {error}"))?;
        VersionParent::Version { version_id: id }
    };
    let version = service
        .create_version(session_id, parent, description)
        .map_err(|error| error.to_string())?;
    println!("created label={} id={}", version.label(), version.id());
    Ok(())
}

#[allow(dead_code)]
fn _assert_reexports(status: &ImplementationStatus) -> String {
    format!("{status:?}")
}
