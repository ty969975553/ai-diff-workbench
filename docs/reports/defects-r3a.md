# 统一测试第 1 轮（3a）缺陷清单

> 来源：spec §16 测试矩阵（MX）、性能测试（PF）、真实输入 UI 验收（UA / UB）、四维对抗代码复核（RS 安全 / RM 模型 / RC 正确性 / RQ 运行时与质量；每条都经独立复核者尝试反驳后确认）。
> 测试环境说明：测试期间工作站处于锁屏状态，真实 SendInput 输入、剪贴板读取、原生文件对话框无法自动化，已改用等价的投递消息与服务层校验，这三项列入人工验收。
> 严重级别：blocker = 违反验收项或安全保证；major = 功能缺陷或违反 spec §17；minor = 细节。重复的发现合并到同一条（括号内列出重复编号）。
去重后共 54 条：blocker 5、major 33、minor 16。原始记录与复现细节见 `docs/reports/spec16-matrix.md`、`performance.md`、`acceptance-ui.md` 与本轮工作流结果。


## 组 A：rw-apply（事务写入）

| 编号 | 级别 | 来源 | 问题 | 位置 |
|---|---|---|---|---|
| RS-1（RC-05） | blocker | 复核（safety，confirmed） | Hunk-level Apply corrupts EOL / trailing newline (drops an untouched line's CRLF and invents/removes trailing newline) | `crates/apply/src/compose.rs:132-157 (keeps_trailing_newline / normalize_eols; call at :61); hunk path crates/service/src/apply.rs:489` |
| RS-2 | blocker | 复核（safety，confirmed） | TOCTOU between prepare and commit: external modification after staging is silently overwritten and Apply reports Committed | `crates/apply/src/execute.rs:130-133 (prepare verification) and :335-365 (apply_file_step rename/delete); prepare at :112-147; preflight chec…` |
| RS-3 | major | 复核（safety，confirmed） | Crash during Undo leaves a half-restored workspace that restart recovery ignores and retry Undo refuses | `crates/apply/src/undo.rs:53-57 (verify_after_state → restore_before_state → write journal Undone), restore_before_state :113-142; crates/app…` |
| RS-5 | major | 复核（safety，confirmed） | Crash during prepare leaves staged .rwb-tmp files and created directories in user worktree with no journal to recover | `crates/apply/src/execute.rs:118-147 (prepare writes backups/temps/created dirs), :326 (Prepared journal only written in commit); crates/serv…` |
| RQ-15 | minor | 复核（runtime，confirmed） | Apply journal backups for failed/undone transactions are never reclaimed | `crates/service/src/apply.rs:188-200; crates/apply/src/undo.rs:58-68; crates/apply/src/execute.rs:101-109; crates/service/src/service.rs:235-…` |
| RS-12 | minor | 复核（safety，confirmed） | Prepared journal recovery refuses cleanup and stays Prepared forever if a target was externally edited (even though Apply never touched targets) | `crates/apply/src/recover.rs:65 (Prepared → roll_back) and :118-129; crates/apply/src/restore.rs:95-119 (rollback_one refuses content matchin…` |

## 组 B：rw-persistence / rw-git-backend / rw-annotation

| 编号 | 级别 | 来源 | 问题 | 位置 |
|---|---|---|---|---|
| RS-7 | blocker | 复核（safety，confirmed） | SnapshotStore path validation ignores Windows case collisions and reserved/illegal names: materialize silently overwrites/drops files and end-to-end Apply can delete the user's physical worktree file | `crates/persistence/src/snapshot/tree.rs:25-49 (validate_rel_path), crates/persistence/src/snapshot/mod.rs:130-156 (only exact duplicate chec…` |
| MX-01 | major | 测试 | 服务层版本/工作区对比不识别文件重命名：ReviewService::compare 对内容不变的旧路径→新路径重命名返回两条变更（Added 新路径 + Deleted 旧路径），且 ChangedKind 无 Renamed；而 git-backend 提交对比已能返回 Renamed + old_path，diff-engine 模型已有 FileStatus::Renamed。重命名前添加的批注重定位为 Stale(Conten… | `crates/service/src/compare.rs:47-54 (ChangedKind 仅 Added/Deleted/Modified，无 Renamed/old_path); crates/service/src/compare.rs:90-115 (compare…` |
| RC-08 | major | 复核（correctness，confirmed） | Session Original↔HEAD and Original↔Index comparisons list clean CRLF files as Modified under core.autocrlf=true despite empty git diff | `e:/codex_ws/ai-diff-rs/crates/service/src/session.rs:148-152; e:/codex_ws/ai-diff-rs/crates/git-backend/src/snapshot.rs:81-131; e:/codex_ws/…` |
| RS-11 | major | 复核（safety，confirmed） | A legitimate repository file named .workbench-version.json makes create_session fail for that repo | `crates/persistence/src/snapshot/mod.rs:137-139 (write_tree_from_files rejects MATERIALIZE_MARKER_FILE); crates/persistence/src/snapshot/mate…` |
| RC-10 | minor | 复核（correctness，confirmed） | Commit log summary rewrites backslashes in commit messages to forward slashes | `e:/codex_ws/ai-diff-rs/crates/git-backend/src/history.rs:272-273` |
| RS-10（RC-09） | minor | 复核（safety，confirmed） | Annotation line splitting does not treat bare CR as a line break, unlike TextDocument/diff line numbering | `crates/annotation/src/lines.rs:66-78 (split_lines splits only '\n'); used by crates/service/src/snapshot_source.rs:36-44; compare crates/dif…` |

## 组 C：rw-core / rw-ai-review / rw-agent-bridge

| 编号 | 级别 | 来源 | 问题 | 位置 |
|---|---|---|---|---|
| RM-02 | major | 复核（model，confirmed） | ModificationPlan confirmation and task list are not enforced when importing Agent Result | `crates/service/src/agent.rs:175` |
| RM-03 | major | 复核（model，confirmed） | Failed/unrelated test records disable fake-test-claim validation | `crates/ai-review/src/validation.rs:947` |
| RM-04 | major | 复核（model，confirmed） | AI assessments are accepted after a human decision and flip lifecycle status Decided->Assessed while retaining the human decision | `crates/core/src/annotation.rs:375` |
| RM-06 | major | 复核（model，confirmed） | Assessment/modification context never includes Original-vs-version diff | `crates/agent-bridge/src/export.rs:312` |
| RM-08 | major | 复核（model，confirmed） | Resolve succeeds from Decided using stale Implemented/Verified status after reassessment/Override | `crates/core/src/annotation.rs:625` |
| RM-09 | major | 复核（model，confirmed） | Editing an annotation overwrites its original body without retaining revision history | `crates/core/src/annotation.rs:474` |
| RM-07 | minor | 复核（model，confirmed） | Override accepts empty instruction and no risk acknowledgement in domain/service (only UI validates) | `crates/core/src/annotation.rs:420` |
| RM-10 | minor | 复核（model，confirmed） | Accepted assessment with requires_human_decision=false is accepted without any session authorization and is silently skipped by UI filter/plan | `crates/ai-review/src/validation.rs:609` |

## 组 D：rw-service（编排）

| 编号 | 级别 | 来源 | 问题 | 位置 |
|---|---|---|---|---|
| RC-01（RQ-02） | blocker | 复核（correctness，confirmed） | Multi-round annotation relocation silently skips annotations carried from earlier versions, leaving them unrelocated and not stale | `e:/codex_ws/ai-diff-rs/crates/service/src/annotation.rs:272 (also crates/persistence/src/store/annotations.rs:83-87)` |
| RC-02（RS-8、RQ-01） | blocker | 复核（correctness，confirmed） | Original-side annotations are relocated against the version snapshot and rebound to the wrong line on the Original pane | `e:/codex_ws/ai-diff-rs/crates/service/src/annotation.rs:349-394 (read at 360, side preserved at 383); consumer e:/codex_ws/ai-diff-rs/crates…` |
| PF-3 | major | 测试 | create_session takes 5,580 ms median on ai-diff-rs (601 files / 13.9 MB) and 8,278 ms median on lenz (1,023 files / 29.4 MB), reproducible across three runs. Breakdown: head_capture 1.63–1.69 s / 2.43–2.74 s, index_captu… | `crates/service/src/session.rs:115-160 (capture_layers writes HEAD/Index/Worktree separately), crates/service/src/session.rs:184-193 (build_f…` |
| RC-03 | major | 复核（correctness，confirmed） | Exact relocation does not refresh anchor.version_id/blob/context, so unchanged annotations lose gutter markers in the next-round comparison | `e:/codex_ws/ai-diff-rs/crates/service/src/annotation.rs:374-379; consumer e:/codex_ws/ai-diff-rs/crates/app/src/review_model.rs:335-350,403-…` |
| RC-06 | major | 复核（correctness，confirmed） | Hunk-scope Apply is rejected for added, deleted and renamed files | `e:/codex_ws/ai-diff-rs/crates/service/src/apply.rs:451-456 (build_hunk_change)` |
| RC-07 | major | 复核（correctness，confirmed） | copy_version records parent as the source Version instead of Base, so a copied version is treated as a child/next round rather than an independent root | `e:/codex_ws/ai-diff-rs/crates/service/src/version.rs:120-150 (VersionParent::Version at 142; docstring says 新的根版本)` |
| RM-01 | major | 复核（model，confirmed） | No human Resolve/Reopen (or manual implementation-status) path exists in service or UI | `crates/ui-review/src/model.rs:1221` |
| RM-05 | major | 复核（model，confirmed） | Relocated annotations keep stale annotation.version_id, breaking evidence validation, export and plan derivation for the new version | `crates/core/src/annotation.rs:690` |
| RQ-07 | major | 复核（runtime，confirmed） | Concurrent version-creation jobs can allocate the same label and share one materialized directory | `crates/service/src/version.rs:21-65, 70-118, 123-153, 213-238; crates/persistence/src/store/migrations.rs:59-73; crates/app/src/version_acti…` |
| RQ-08 | major | 复核（runtime，confirmed） | Service aggregate mutations are unlocked read-modify-write, so concurrent UI actions silently lose decisions, replies and approvals | `crates/service/src/assessment.rs:22-60; crates/service/src/agent.rs:170-191, 352-399; crates/service/src/approval.rs:34-76; crates/service/s…` |
| RS-4（RQ-11） | major | 复核（safety，confirmed） | Crash after workspace commit but before Apply history/version update leaves modified worktree with version Active, no Apply History and no Undo path | `crates/service/src/apply.rs:193-200 (execute → mark_applied/update_version → record_apply); crates/service/src/service.rs:252-253 (AlreadyCo…` |
| RS-6 | major | 复核（safety，confirmed） | execute_apply verifies only the approved version id, not that plan.changes belongs to that approved version; arbitrary plan writes are executed under an unrelated approval | `crates/service/src/apply.rs:165-193 (execute_apply_with_mode), verify_apply_approval :268-295; plan construction only in plan_apply :86-121` |
| RS-9（RC-04） | major | 复核（safety，confirmed） | Hunk Apply fails when a hunk is accepted while Ignore Whitespace is enabled: service recomputes hunks with DiffOptions::default() so the accepted Hunk ID does not exist | `crates/service/src/apply.rs:462-476 (build_hunk_change uses DiffOptions::default()); UI option source crates/ui-diff/src/diff_model.rs:609-6…` |
| PF-4 | minor | 测试 | compare(session, Original, CurrentWorkspace) re-captures the entire working tree and writes a fresh ephemeral unreferenced private commit on every call: 1,989.71 ms median on ai-diff-rs and 2,735.00 ms median on lenz (bo… | `crates/service/src/compare.rs:145-186 (effective_commit / capture_current_workspace), crates/service/src/compare.rs:188-205 (side_bytes Curr…` |
| RM-11 | minor | 复核（model，confirmed） | Deleting an approved-but-unapplied version leaves session approval Approved for the deleted version | `crates/service/src/version.rs:158` |
| UB-03 | minor | 测试 | After importing an Agent Result into placeholder A3, the version data and UI subtitle still report source 人工 (source_json {"kind":"human"}); apply_imported_version updates snapshot/description/change record but never cha… | `crates/service/src/agent.rs:263-349 (apply_imported_version), crates/app/src/session_model.rs:266-275 (source_label AgentResult branch unuse…` |

## 组 E：rw-diff-engine / rw-ui-diff / rw-ui-review

| 编号 | 级别 | 来源 | 问题 | 位置 |
|---|---|---|---|---|
| PF-1 | major | 测试 | compare mode highlights both entire documents synchronously in the background before showing the diff (SyntaxHighlighter::highlight_document_cancellable(..., MAX_SYNTAX_LINE_LIMIT=20_000)), instead of viewport-lazy highl… | `crates/app/src/diff_job.rs:244-256 (prepare_from_bytes calls highlight_side for both sides before returning), crates/app/src/diff_job.rs:320…` |
| RQ-03 | major | 复核（runtime，confirmed） | Hunk accept/reject decisions leak across versions for the same file path and into Apply 'accepted hunks' | `crates/ui-diff/src/diff_model.rs:402-422; crates/app/src/workbench.rs:862-873; crates/app/src/apply_actions.rs:66-108` |
| UA-03 | minor | 测试 | Hovering an active toggle/decision toolbar button replaces its blue active background with the dark hover background while keeping the dark active foreground (theme.primary_foreground), making the label nearly unreadable… | `crates/ui-diff/src/diff_render.rs:1150-1181 (toolbar_button: active uses dark button_active_fg; .hover(/style/ style.bg(hover_bg)) overrides…` |
| UB-02 | minor | 测试 | When at least one annotation already exists and the user creates a new annotation, the notice/status bar report creation at the new location, but the Review panel detail card and list highlight remain on the previous ann… | `crates/app/src/review_actions.rs:695-711 (create_annotation success ordering), 168-186 (push_review_panel_data overwrites selected_annotatio…` |

## 组 F：rw-app（主程序）与文档

| 编号 | 级别 | 来源 | 问题 | 位置 |
|---|---|---|---|---|
| PF-2 | major | 测试 | No diff result cache keyed by (left snapshot, right snapshot, path, options) and no syntax-span cache exist; only the shared SyntaxHighlighter instance is cached. Workbench::start_compare always re-runs diff_job::run_com… | `crates/app/src/workbench.rs:734-777; crates/app/src/diff_job.rs:161-264; crates/ui-diff/src/diff_model.rs:402-486` |
| RQ-04 | major | 复核（runtime，confirmed） | Changing the comparison does not invalidate an in-flight file-diff job, allowing stale diff and mis-anchored annotations | `crates/app/src/session_actions.rs:892-903, 1171-1211` |
| RQ-05 | major | 复核（runtime，confirmed） | In-flight Apply/Undo results are silently discarded when the overlay is closed or hidden | `crates/app/src/apply_actions.rs:198-204, 559-579, 833-853; crates/app/src/apply_ui.rs:38-51; crates/app/src/palette_actions.rs:429-457; crat…` |
| RQ-06 | major | 复核（runtime，confirmed） | Apply execution can be re-armed and run a second concurrent transaction from the same dialog | `crates/app/src/apply_actions.rs:315-358, 473-521; crates/app/src/apply_ui.rs:116-155, 270-315` |
| RQ-09 | major | 复核（runtime，confirmed） | Large-file limit is enforced only after reading full files; repo and session paths have no pre-read size cap | `crates/app/src/repo_job.rs:187-282; crates/app/src/diff_job.rs:210-227, 284-291; crates/service/src/compare.rs:117-141; crates/service/src/s…` |
| RQ-10 | major | 复核（runtime，confirmed） | Review panel approval state stays stale after creating a version resets approval to Draft | `crates/app/src/version_actions.rs:489-548; crates/service/src/version.rs:213-238; crates/app/src/review_actions.rs:72-103` |
| UA-01 | major | 测试 | Compare and repository modes permanently reserve a 440px 'Review 面板' placeholder on the right and refuse to hide it (Ctrl+Alt+R only shows red status '仅在会话模式显示 Review 面板'). At the default 1400x900 window the center Diff … | `crates/app/src/render.rs:1247 (non-session right panel = render_review_placeholder), crates/app/src/render.rs:1255-1274 (fixed left 300px / …` |
| UA-02 | major | 测试 | Resizing the window to 1000x700 produces an unusable relayout: geometry changes correctly (client 984x661) but the center Diff area collapses to roughly 364px (each pane ~182px, code cut off after ~10-15 chars), the Diff… | `crates/app/src/render.rs:1252-1274 (fixed panel sizes, no responsive collapse); crates/app/src/main.rs:108-112 (WindowOptions only sets init…` |
| UB-01 | major | 测试 | root_lineages matches lineages by `lineage.latest == root_id` instead of the immutable root id; once A2 updates latest, a subsequent A3 fails to match and pushes a duplicate lineage with root_label "A". Therefore with A,… | `crates/app/src/session_model.rs:453-477 (RootLineage/root_lineages), crates/app/src/session_model.rs:136-145 (comparison_presets)` |
| PF-5 | minor | 测试 | Before logging init, window creation and the `started` timer, run_app calls app_env::startup_config, which in compare mode resolves the human identity by synchronously spawning `git config --get user.name` in the current… | `crates/app/src/main.rs:80-85 (startup_config before logging init/started), crates/app/src/app_env.rs:27-59 (startup_config/resolve_human_nam…` |
| RQ-12 | minor | 复核（runtime，confirmed） | Evidence navigation targets the wrong diff side in cross-version comparisons | `crates/app/src/review_model.rs:287-357, 1317-1334; crates/app/src/review_actions.rs:1142-1208; crates/ai-review/src/validation.rs:574` |
| RQ-13 | minor | 复核（runtime，confirmed） | F1 does not close the help overlay although the UI says F1 toggles it | `crates/app/src/palette_actions.rs:429-435, 476-483; crates/app/src/palette_ui.rs:92` |
| RQ-14 | minor | 复核（runtime，confirmed） | README and docs index drift from actual CLI/UI/architecture behavior | `README.md:63-64, 174, 181, 227, 365-368` |
| UA-04 | minor | 测试 | With long file paths or long status messages the status bar overflows: left file path consumes width and pushes/truncates L/R encoding metadata, Scale, GPU and 任务 fields; the right-side message is hard-clipped at the win… | `crates/app/src/status.rs:107-150 (StatusBar left/right segments without min-width/truncation/priority)` |

