//! Review Panel 冒烟演示：使用真实领域类型构造若干不同状态的批注并展示面板。
//!
//! 用法：`cargo run -p rw-ui-review --example review_panel_demo`
//!
//! 示例数据包含：AI 技术驳回（带代码证据、风险与替代方案）、部分合理（带替代方案与
//! 校验提示）、人工 Override（含确认风险与关联实现版本）、已失效且需要澄清的批注、
//! 批注冲突关系、人工审查中的审批状态，以及带选中文本上下文的新建批注编辑器。

extern crate gpui_kit as gpui;

use gpui::{
    AppContext as _, Bounds, Context, Entity, ParentElement as _, QuitMode, Render, Styled as _,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};
use gpui_kit::TaskExt as _;
use gpui_kit::component::{Theme, ThemeMode};
use rw_ai_review::{AnnotationRelation, RelationKind, ValidationCode, ValidationIssue};
use rw_annotation::{LineRange, create_anchor};
use rw_core::{
    Actor, AiAssessment, AnchorSide, Annotation, AnnotationTarget, AssessmentVerdict, CodeAnchor,
    Evidence, EvidenceKind, ReviewApproval, SessionId, Timestamp, VersionId,
};
use rw_ui_review::{AnnotationEntry, NewAnnotationContext, ReviewPanel, ReviewPanelData};

fn ts(input: &str) -> Timestamp {
    Timestamp::parse_rfc3339(input).unwrap_or(Timestamp::EPOCH)
}

fn anchor_at(
    file: &str,
    version_id: VersionId,
    start_line: u32,
    end_line: u32,
    snippet: &[&str],
) -> CodeAnchor {
    let mut lines: Vec<String> = vec!["    // ...".to_string(); end_line as usize + 4];
    for (offset, text) in snippet.iter().enumerate() {
        let index = start_line as usize - 1 + offset;
        if let Some(slot) = lines.get_mut(index) {
            *slot = (*text).to_string();
        }
    }
    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    create_anchor(
        &line_refs,
        AnchorSide::Version,
        start_line,
        end_line,
        version_id,
        file,
        "demo-blob-hash",
    )
}

// 示例构造器直接映射 AiAssessment 的 9 个业务字段 + agent，参数较多属于预期。
#[allow(clippy::too_many_arguments)]
fn ai_assessment(
    verdict: AssessmentVerdict,
    confidence: f64,
    intent: &str,
    reasoning: &str,
    evidence: Vec<Evidence>,
    risks: Vec<&str>,
    alternative: Option<&str>,
    questions: Vec<&str>,
    at: &str,
    agent: &Actor,
) -> AiAssessment {
    AiAssessment {
        verdict,
        confidence,
        intent: intent.to_string(),
        reasoning_summary: reasoning.to_string(),
        evidence,
        risks: risks.into_iter().map(str::to_string).collect(),
        alternative: alternative.map(str::to_string),
        questions: questions.into_iter().map(str::to_string).collect(),
        requires_human_decision: true,
        assessed_at: ts(at),
        assessor: agent.clone(),
    }
}

fn build_rejected_annotation(
    session_id: SessionId,
    version_id: VersionId,
    human: &Actor,
    agent: &Actor,
) -> Result<Annotation, Box<dyn std::error::Error>> {
    let snippet = [
        "    let response = fetch_user_profile(&client).await;",
        "    if response.is_err() {",
        "        log_retry_error(&response);",
        "        return Err(response);",
        "    }",
        "    render_profile(&mut ui, response);",
    ];
    let mut annotation = Annotation::new(
        session_id,
        version_id,
        AnnotationTarget::Selection {
            anchor: anchor_at("src/network.cpp", version_id, 120, 125, &snippet),
        },
        "这里应该使用同步调用，避免异步回调带来的复杂度。",
        human,
        ts("2026-12-15T09:10:00Z"),
    )?;
    let assessment = ai_assessment(
        AssessmentVerdict::Rejected,
        0.91,
        "把用户资料请求改为同步调用，简化错误处理",
        "该请求运行在 UI 主线程；改为同步网络调用会在等待响应时阻塞整个窗口，且会丢失现有的超时与取消能力。",
        vec![
            Evidence {
                file: "src/network.cpp".to_string(),
                start_line: 120,
                end_line: 125,
                description: "请求由事件循环直接调度，位于 UI 线程".to_string(),
                kind: EvidenceKind::Fact,
            },
            Evidence {
                file: "src/ui/profile_view.rs".to_string(),
                start_line: 64,
                end_line: 70,
                description: "同步阻塞会导致窗口消息循环停止响应".to_string(),
                kind: EvidenceKind::Inference,
            },
        ],
        vec![
            "同步请求会阻塞 UI 消息循环，窗口可能长时间无响应",
            "失去超时 / 取消机制，弱网下请求无法中断",
        ],
        Some("保留异步接口，把结果处理抽成独立的 update_profile_view() 函数"),
        Vec::new(),
        "2026-12-15T09:12:00Z",
        agent,
    );
    annotation.add_assessment(agent, assessment, ts("2026-12-15T09:12:00Z"))?;
    annotation.add_reply(
        agent,
        "如需，我可以补充事件循环调度与超时取消路径的代码证据。",
        ts("2026-12-15T09:13:00Z"),
    )?;
    Ok(annotation)
}

fn build_partial_annotation(
    session_id: SessionId,
    version_id: VersionId,
    human: &Actor,
    agent: &Actor,
) -> Result<Annotation, Box<dyn std::error::Error>> {
    let snippet = [
        "    let response = fetch_user_profile(&client).await;",
        "    if response.is_err() {",
        "        log_retry_error(&response);",
        "        return Err(response);",
        "    }",
        "    render_profile(&mut ui, response);",
    ];
    let mut annotation = Annotation::new(
        session_id,
        version_id,
        AnnotationTarget::Selection {
            anchor: anchor_at("src/network.cpp", version_id, 120, 125, &snippet),
        },
        "保留异步调用，但把嵌套回调整理成更清晰的流程。",
        human,
        ts("2026-12-15T09:20:00Z"),
    )?;
    let assessment = ai_assessment(
        AssessmentVerdict::PartiallyAccepted,
        0.86,
        "简化异步结果处理，不改为同步",
        "问题确实存在，但建议方向应保留异步；可以提取结果处理函数，消除重复的错误分支。",
        vec![Evidence {
            file: "src/network.cpp".to_string(),
            start_line: 120,
            end_line: 125,
            description: "错误分支与成功渲染耦合在同一个回调内".to_string(),
            kind: EvidenceKind::Fact,
        }],
        vec!["重构可能影响现有取消语义，需要回归测试"],
        Some("保留异步接口，提取 update_profile_view() 并对错误分支统一处理"),
        Vec::new(),
        "2026-12-15T09:22:00Z",
        agent,
    );
    annotation.add_assessment(agent, assessment, ts("2026-12-15T09:22:00Z"))?;
    Ok(annotation)
}

fn build_override_annotation(
    session_id: SessionId,
    version_id: VersionId,
    human: &Actor,
    agent: &Actor,
) -> Result<Annotation, Box<dyn std::error::Error>> {
    let snippet = [
        "        let guard = self.shared_state.lock();",
        "        guard.counter += 1;",
        "        update_metrics(&guard);",
        "        let snapshot = guard.clone();",
        "        drop(guard);",
        "        notify_waiters(&snapshot);",
        "        log_state(&snapshot);",
        "        self.last_snapshot.store(snapshot);",
        "        Ok(())",
    ];
    let mut annotation = Annotation::new(
        session_id,
        version_id,
        AnnotationTarget::Range {
            anchor: anchor_at("src/worker/pool.rs", version_id, 88, 96, &snippet),
        },
        "删除这个锁，避免每次更新计数都要加锁的性能开销。",
        human,
        ts("2026-12-15T09:30:00Z"),
    )?;
    let risks = vec![
        "多线程并发写计数会导致数据竞争与计数丢失",
        "删除锁会破坏快照与其他字段的一致性",
    ];
    let assessment = ai_assessment(
        AssessmentVerdict::Rejected,
        0.95,
        "移除 shared_state 的互斥锁以降低计数更新开销",
        "shared_state 被多个工作线程并发读写；该锁同时保证数据竞争安全与内存可见性，直接删除可能破坏一致性。",
        vec![Evidence {
            file: "src/worker/pool.rs".to_string(),
            start_line: 88,
            end_line: 96,
            description: "锁保护计数与快照更新，多个线程共享该状态".to_string(),
            kind: EvidenceKind::Fact,
        }],
        risks.clone(),
        Some("先使用性能分析确认锁竞争，再考虑无锁原子计数或分片锁"),
        Vec::new(),
        "2026-12-15T09:32:00Z",
        agent,
    );
    annotation.add_assessment(agent, assessment, ts("2026-12-15T09:32:00Z"))?;
    annotation.decide(
        human,
        rw_core::DecisionKind::Override {
            instruction: "先按原方案删除锁，随后单独做并发压测与 TSAN 检查确认。".to_string(),
            risks_acknowledged: risks.into_iter().map(str::to_string).collect(),
        },
        Some("已与负责人确认压测计划".to_string()),
        ts("2026-12-15T09:40:00Z"),
    )?;
    annotation.update_implementation(
        agent,
        rw_core::ImplementationStatus::Implemented { version_id },
        ts("2026-12-15T10:05:00Z"),
    )?;
    Ok(annotation)
}

fn build_stale_annotation(
    session_id: SessionId,
    version_id: VersionId,
    human: &Actor,
    agent: &Actor,
) -> Result<Annotation, Box<dyn std::error::Error>> {
    let snippet = [
        "    fn switch_version(&mut self, version: VersionId) {",
        "        self.current = version;",
        "        self.reload_diff();",
        "        self.diff_view.reset_scroll();",
        "        self.review_panel.set_data(self.build_data());",
        "        self.status_bar.set_version(version);",
        "    }",
    ];
    let mut annotation = Annotation::new(
        session_id,
        version_id,
        AnnotationTarget::Range {
            anchor: anchor_at("src/ui/panel.rs", version_id, 42, 48, &snippet),
        },
        "切换版本后应该重置 Diff 的滚动位置与选中行，避免停留在旧上下文。",
        human,
        ts("2026-12-15T09:50:00Z"),
    )?;
    let assessment = ai_assessment(
        AssessmentVerdict::NeedClarification,
        0.62,
        "切换版本时重置 Diff 视图滚动位置",
        "批注未说明要重置的是 Diff 面板、代码面板还是整个工作区的滚动位置，需要澄清具体目标。",
        Vec::new(),
        Vec::new(),
        None,
        vec![
            "需要重置的是 Diff Viewer 的滚动位置，还是包含 Review Panel 在内的整个工作区滚动？",
            "如果当前选中的文件在新版本中不存在，应回退到哪个文件？",
        ],
        "2026-12-15T09:52:00Z",
        agent,
    );
    annotation.add_assessment(agent, assessment, ts("2026-12-15T09:52:00Z"))?;
    annotation.set_stale(true, human, ts("2026-12-15T10:10:00Z"));
    Ok(annotation)
}

fn build_demo_data() -> Result<(ReviewPanelData, String), Box<dyn std::error::Error>> {
    let human = Actor::human("alice");
    let agent = Actor::agent("reviewer", None);
    let session_id = SessionId::new();
    let version_id = VersionId::new();

    let rejected = build_rejected_annotation(session_id, version_id, &human, &agent)?;
    let rejected_id = rejected.id();
    let partial = build_partial_annotation(session_id, version_id, &human, &agent)?;
    let partial_id = partial.id();
    let override_annotation = build_override_annotation(session_id, version_id, &human, &agent)?;
    let stale = build_stale_annotation(session_id, version_id, &human, &agent)?;

    let partial_warning = ValidationIssue {
        code: ValidationCode::AlternativeDifferenceUnclear,
        message: "替代方案与原始批注的差异说明不够明确，请人工核对是否满足原始意图。".to_string(),
        field: Some("alternative".to_string()),
    };
    let entries = vec![
        AnnotationEntry::new(rejected),
        AnnotationEntry::new(partial).with_validation_warnings(vec![partial_warning]),
        AnnotationEntry::new(override_annotation),
        AnnotationEntry::new(stale)
            .with_stale_reason("原锚点代码在版本 B 中已被重写，无法唯一定位（content_not_found）"),
    ];
    let relations = vec![AnnotationRelation {
        kind: RelationKind::Conflict,
        source_id: rejected_id,
        target_id: partial_id,
        reason: "两条批注对同一段代码给出相反指令：一条要求同步调用，另一条要求保留异步。"
            .to_string(),
        similarity: Some(0.71),
        conflicting_terms: vec!["同步/异步".to_string()],
    }];

    let mut approval = ReviewApproval::new();
    approval.mark_ai_assessment_completed(&agent, ts("2026-12-15T10:20:00Z"))?;
    approval.mark_implementation_completed(&agent, ts("2026-12-15T10:25:00Z"))?;
    approval.mark_verification_completed(&agent, ts("2026-12-15T10:30:00Z"))?;
    approval.start_human_review(&human, ts("2026-12-15T10:35:00Z"))?;

    let data = ReviewPanelData::new()
        .with_annotations(entries)
        .with_relations(relations)
        .with_current_file("src/network.cpp")
        .with_current_version(version_id)
        .with_version_label(version_id, "B")
        .with_approval(approval)
        .with_selected_annotation(rejected_id)
        .with_composer(NewAnnotationContext::for_anchor(
            "src/network.cpp",
            AnchorSide::Version,
            LineRange::new(132, 140),
            "    let response = fetch_user_profile(&client).await;\n    render_profile(&mut ui, response);",
        ));
    let draft = "这里建议统一错误处理分支，并在请求失败时保留可取消的重试入口。".to_string();
    Ok((data, draft))
}

struct DemoView {
    panel: Entity<ReviewPanel>,
}

impl DemoView {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        data: ReviewPanelData,
        draft: String,
    ) -> Self {
        let panel = cx.new(|cx| ReviewPanel::new(window, cx));
        panel.update(cx, |panel, cx| {
            panel.set_data(data, cx);
            panel.set_composer_text(draft, window, cx);
        });
        Self { panel }
    }
}

impl Render for DemoView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full().child(self.panel.clone())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (data, draft) = build_demo_data()?;
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(840.0), px(1370.0)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("ReviewPanel Demo - rw-ui-review".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let data = data.clone();
            let draft = draft.clone();
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                Theme::change(ThemeMode::Dark, Some(window), cx);
                cx.new(|cx| DemoView::new(window, cx, data.clone(), draft.clone()))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    Ok(())
}
