# spec §16 测试矩阵执行报告（spec16-matrix）

- 测试日期：2026-12-16
- 测试范围：spec §16 的 23 项真实 Git 仓库场景，以及 spec §16 末尾的 AI 评估固定案例集。
- 测试代码：`crates/service/tests/spec16_matrix.rs`（前缀 `MX` 仅用于缺陷编号）。
- 被测层：`rw-service`（会话 / 快照 / 版本 / 对比 / 批注 / AI 评估 / 冲突 / Apply / 恢复）、`rw-diff-engine`（Diff 模型与行 / 行内差异）、`rw-apply`（journal / 回滚结构只读断言）、`rw-git-backend`（经 `ReviewService::open_repo` 的提交对比）。未启动 GUI，所有 UI 展示 / 交互部分另见验收（acceptance）代理结果。
- 环境：Windows 11 Enterprise x64，仓库根 `e:\codex_ws\ai-diff-rs`；每个测试用 `tempfile` 创建独立临时 Git 仓库（`git` CLI 初始化、提交）与临时应用数据根目录，不触碰真实 `%LOCALAPPDATA%\ReviewWorkbench`，不写用户仓库（测试仓库仅作为被测对象）。

## 运行方法

```powershell
# 1) 常规套件：22 项通过，1 项因产品缺陷标记 ignored
cargo test -p rw-service --test spec16_matrix

# 2) 显示被 ignore 的缺陷项（预期失败：spec16_09_rename，缺陷 MX-01）
cargo test -p rw-service --test spec16_matrix -- --ignored

# 3) 运行 spec §16 末尾的 AI 评估固定案例集（rw-ai-review，7 类案例）
cargo test -p rw-ai-review --test assessment_cases

# 4) 查看 10 万行 Diff 的实测耗时（测试内 eprintln）
cargo test -p rw-service --test spec16_matrix spec16_08_large_file -- --nocapture
```

本次运行的原始输出日志：

- 常规套件：`target/spec16-matrix/suite.log`（`test result: ok. 22 passed; 0 failed; 1 ignored`，用时 109.07 s）
- ignored 缺陷复现：`target/spec16-matrix/ignored.log`（`spec16_09_rename` 失败，其余 22 项被过滤）
- AI 案例集：`target/spec16-matrix/ai-cases.log`（3 passed）

> 注：完整套件耗时主要来自 Windows 上用 `git` CLI 反复初始化 / 提交临时仓库的进程开销，不来自 Diff 或服务算法；大文件 Diff 自身的解码 + 计算耗时见第 8 项。

## 结果总表

结果取值：`通过`（全部断言在真实 Git 仓库 + 真实服务/引擎上通过）/ `缺陷 MX-NN`（保留测试并 `#[ignore]`，记录缺陷）/ `部分自动化 + UI 验证见 acceptance`。

| # | spec §16 项目 | 测试函数 | 结果 | 关键断言与证据 |
|---|---|---|---|---|
| 1 | 新增行 | `spec16_01_added_lines` | 通过 | 真实仓库 `src/app.txt` 经版本 A→A2 新增 3 行；`compare` 报告 Modified；`FileDiff` 2 个 hunk、`stats.added=3/deleted=0/modified=0`，Added 行内容为 `inserted A/B/C`、`old_line=None`、`new_line=3/4/15`；双栏 `rows` 覆盖旧 12 行、新 15 行各一次且 3 个 Added 行左侧为占位。 |
| 2 | 删除行 | `spec16_02_deleted_lines` | 通过 | 删除原文件第 2、3 行；`stats.deleted=2/added=0/modified=0`，1 个 hunk，Deleted 行内容 `line 02`/`line 03`、`old_line=2/3`、`new_line=None`；`rows` 覆盖旧 6 行 / 新 4 行，2 个 Deleted 行右侧为占位。 |
| 3 | 修改行 | `spec16_03_modified_lines` | 通过 | 同一文件修改 2 行；`stats.modified=2/added=0/deleted=0`，1 个 hunk 含 2 Deleted + 2 Added 且旧/新行号对应 2、3；2 个 Modified 行左右配对、`similarity` 有值、行内高亮非空且全部落在 UTF-8 字符边界；`rows` 完整覆盖两侧。 |
| 4 | 空行 | `spec16_04_blank_lines` | 通过 | `alpha\n\nbeta\n` → `alpha\n\n\n\nbeta\n`；旧 3 行 / 新 5 行，`stats.added=2` 且新增的 2 行 `content` 均为空字符串，`rows` 完整覆盖两侧，Added 行映射到新文件空行。 |
| 5 | CRLF / LF | `spec16_05_crlf_lf` | 通过 | HEAD 为 LF、工作区为 CRLF（`autocrlf=false`）；`load_pair(Head, Original)` 给出 `eol_note=Some`；默认比较识别 3 行差异，`ignore_eol=true` 时无 hunk（3 行全同）；版本物化保留 CRLF，改 1 行后默认 Diff 仅 1 行 Modified；Apply 后目标文件与版本字节逐字节相等（3 个 `\r\n`、无裸 LF）。 |
| 6 | UTF-8 BOM | `spec16_06_utf8_bom` | 通过 | 源文件带 `EF BB BF`；Base 元数据编码 `UTF-8`；版本 A 物化目录字节与 BOM 保留；A2 快照右字节带 BOM 且 `TextDocument::has_bom()=true`；Apply 后工作区字节与 A2 完全一致且 BOM 保留；Undo 恢复原始带 BOM 字节。 |
| 7 | 中文注释 | `spec16_07_chinese_comments` | 通过 | 中文注释行下的中文文案修改 `"你好，世界"` → `"你好，世界！"`；`stats.modified=1`，hunk 内容逐字正确；修改行的左右行内高亮区间全部通过 `is_char_boundary` 校验，右侧高亮包含 `！`；对中文行添加行级 / 多行批注，`selected_text`、行号、`content_hash`（64 hex）、`context_hash`、`blob_hash` 均精确。 |
| 8 | 大文件（10 万行） | `spec16_08_large_file` | 通过 | 100,000 行 → 100,001 行（插入 1 行 + 修改 4 处，间隔 > 2×上下文）；`FileDiff` 5 个 hunk、`stats.added=1/modified=4/deleted=0`；双栏 `rows` 共 100,001 行，左行覆盖 `0..100000`、右行覆盖 `0..100001` 各一次。解码 + Diff 计时：三次运行实测 0.245 s / 0.267 s / 0.328 s（最终日志为 0.328 s），断言上限 30 s。UI 虚拟化滚动帧时间不在本测试范围。 |
| 9 | 文件重命名 | `spec16_09_rename` | **缺陷 MX-01** | 已核实部分：真实 Git 提交重命名时 `rw-git-backend` 的 `commit_changes` 与 `compare_commits` 均报告 `Renamed` 且 `old_path=src/old_name.rs`（通过）。缺陷部分：版本 `Original ↔ A2` 对比返回 `[Added src/new_name.rs, Deleted src/old_name.rs]`，未识别为重命名；重命名文件上的批注重定位为 `Stale(ContentNotFound)` 且锚点保持原路径/行号不误绑（通过）。详见下文「缺陷 MX-01」。 |
| 10 | 二进制文件 | `spec16_10_binary_file` | 通过 | 含 NUL 的 11 字节二进制文件；Base 元数据 `encoding="binary"`、`eol_style=None`；`diff_bytes` 返回 `FileStatus::Binary`、无 hunk / 无 rows；`TextDocument::from_bytes` 拒绝；二进制文件行锚点被拒绝（`InvalidInput` 含“二进制”）；Apply 后字节与版本完全一致，Undo 恢复原始字节。 |
| 11 | A/B 版本切换 | `spec16_11_ab_version_switching` | 通过 | 根版本 A、B 标签正确（A→A2、B→B2），B 从 Original 物化且不含 A 的修改；`compare(Original,A2)`=app Modified + only_a Added，`compare(Original,B2)`=仅 app Modified，`compare(A2,B2)`=app Modified + only_a Deleted；三组 `load_pair` 字节分别精确；A2/B2/A 物化目录内容互相隔离。 |
| 12 | 相同文件并发修改 | `spec16_12_concurrent_same_file` | 通过 | 同一文件在 A/B 两个根版本中被改成不同内容，两版本快照及 `load_pair(A2,B2)` 各自保留；Apply A 后工作区为 A 版本字节；B 的 `plan_apply` 预检对 `shared.txt` 报告 `ExternalModification`（expected=Original SHA-256，actual=A 版本 SHA-256）；重新人工批准 B 后 `execute_apply` 仍以 `Apply(PreflightFailed)` 拒绝，工作区保持 A 版本字节，Apply 历史仍仅 1 条，B 版本仍为 Active。 |
| 13 | 批注定位 | `spec16_13_annotation_relocation` | 通过 | 在版本 A 第 4 行（`    2`）创建批注；A2 顶部插入 3 行后 `relocate_annotations(A→A2)` 返回 `Moved { start: 7, end: 7 }`；锚点 `start_line=7/end_line=7`、`original_line=4`、`selected_text` 与 `content_hash` 不变、`version_id=A2`、`blob_hash` 更新，审计含 `anchor_relocated`；持久化后再次读取一致。 |
| 14 | 批注失效 | `spec16_14_annotation_invalidation` | 通过 | (a) 目标行被改写（旁边存在相似行）：`Relocation::Stale { reason: ContentNotFound }`，批注 `is_stale=true`、审计 `stale_changed`，锚点行号 / 文本 / 内容哈希 / 上下文哈希 / blob 哈希 / 版本全部保持原值、不自动绑定；(b) 相同内容出现在两个上下文均不一致的位置：`Ambiguous` 候选恰为 `[5..5, 9..9]`，批注标记 Stale 但锚点仍保持在旧行 4，不任选一个候选。 |
| 15 | AI 合理接受批注 | `spec16_15_ai_accepted` | 通过 | 合法 `accepted` 文档导入返回 `ValidationReport::is_valid()=true` 并落库：`verdict=Accepted`、assessor 为 Agent、状态 `Assessed`、人工决策为空、未 Resolve、实现状态 `NotStarted`、审计含 `assessment_added`。无效文档（证据行 99 越界）返回 `evidence_line_out_of_range` 且评估数保持 1；错误 schema、未知字段、非法 JSON 均被严格解析拒绝（`ServiceError::Assessment`）；人工 assessor 被拒绝（`InvalidInput`）。 |
| 16 | AI 部分接受批注 | `spec16_16_ai_partially_accepted` | 通过 | 合法 `partially_accepted` 文档导入成功：`verdict=PartiallyAccepted`、`alternative` 与 `risks` 完整保留，四轴状态校验同第 15 项。无效文档（`alternative=null` 且 `planned_changes=[]`）返回 `missing_alternative` 与 `missing_planned_changes`，原评估数与状态不变。 |
| 17 | AI 技术驳回批注 | `spec16_17_ai_rejected` | 通过 | 合法 `rejected` 文档导入成功：`verdict=Rejected`、`risks` 非空、`alternative=null` 由理由中的“不存在替代方案”满足；人工批注正文未被删除或改写，未自动 Resolve，无人工决策。无效文档（空 risks + 未回答替代方案）返回 `missing_risks` 与 `missing_alternative_statement`，原评估保持 1 条。 |
| 18 | AI 请求澄清 | `spec16_18_ai_need_clarification` | 通过 | 合法 `need_clarification` 文档导入成功：`verdict=NeedClarification`、2 个具体澄清问题、无计划修改。无效文档（空问题 + 非空 `planned_changes`）返回 `missing_questions` 与 `planned_change_on_clarification`；笼统问题“信息不足”返回 `vague_question`；原评估保持 1 条。 |
| 19 | 人工 Override | `spec16_19_human_override` | 通过 | 先导入 AI `rejected` 评估，再记录 `DecisionKind::Override { instruction, risks_acknowledged: ["与数学定义不一致"] }`：状态 `Decided`、原 AI 评估与 risks 原样保留、批注未解决；`human_decision.assessment_index=Some(0)`；审计 `decision_recorded` 含 `override:`、完整人工指令与 `risks acknowledged: 1`；`build_plan` 推导 1 条 `PlanAction::Modify` 且 description 等于人工指令，确认前 `approved_by=None`，`confirm_plan` 后审批人为人类“测试员”并持久化。 |
| 20 | 多批注冲突 | `spec16_20_annotation_conflict` | 通过 | 同一版本 / 文件 / 第 2 行添加两条指令对立批注（“同步/删除” vs “异步/禁用”）；`relations()` 恰好返回 1 条 `RelationKind::Conflict`，`source_id`/`target_id` 对应两条批注，`conflicting_terms` 含 `同步/异步`，带 reason 与 similarity；两条批注仍存在、正文不变、无人工决策、未 Resolve（仅建议）。 |
| 21 | Apply 外部文件变化 | `spec16_21_apply_external_change` | 通过 | 版本修改 a.txt/b.txt 并新增 c.txt，预检通过；随后用户外部修改 b.txt。重新 `plan_apply` 对 b.txt 报告 `ExternalModification`（expected=Original SHA-256，actual=外部内容 SHA-256），a.txt/c.txt 为 Ok；按旧计划 `execute_apply` 返回 `Apply(PreflightFailed)`；a.txt 保持原字节、b.txt 保持用户外部内容、c.txt 未被创建、无 `.rwb-*` 临时文件、无 Apply 历史、无 journal.json、版本仍 Active。 |
| 22 | Apply 中途失败 | `spec16_22_apply_midway_failure` | 通过 | 48 个文件全部待更新；监视线程在 `journal.json` 出现后以 `FILE_SHARE_READ|FILE_SHARE_WRITE`（无 `FILE_SHARE_DELETE`）锁住最后一个目标，使前面文件已替换后最后一步 rename 失败。`execute_apply` 返回 `Apply(ApplyError::Io{..})`；48 个文件全部恢复原始字节、无残留临时文件、无 Apply 历史、版本仍 Active；journal 状态 `RolledBack` 且全部 `done=false`。该测试连续运行 3 次均通过。 |
| 23 | 异常退出恢复 Session | `spec16_23_crash_recovery` | 通过 | 正常 Apply 后把 journal 改为 `Committing`（`done=false`）并把 f2 恢复为原始字节，模拟 f1 已替换、f2 未替换时进程消失；在同一数据根重新 `ReviewService::open`：`startup_recovery` 报告 1 条 `RolledBack` 且 `errors=[]`，工作区 f1/f2 均回到原始字节，历史状态更新为 `rolled_back`，journal 为 `RolledBack`；会话标题、版本 A/A2、批注正文 / 作者 / 锚点（`first applied`）/ AI 评估 `Accepted` 全部保留，A2 快照仍可读；第三次打开不再重复恢复且无错误。 |

## spec §16 末尾：AI 评估固定案例集

运行 `cargo test -p rw-ai-review --test assessment_cases`（日志 `target/spec16-matrix/ai-cases.log`）：3 个测试全部通过。

- `fixed_case_set_covers_seven_kinds_with_valid_and_invalid_assessments`：固定案例恰好覆盖 7 类（正确批注 / 错误批注 / 个人偏好 / 缺少上下文 / 与架构冲突 / 潜在性能 / 潜在并发），每类均含合法与非法评估样例，批注范围在源码摘录内。
- `fixed_case_assessments_match_expected_validation_outcome`：逐份文档做严格解析 + `validate_document`，校验错误码集合、警告码集合、有效性结果与预期完全一致；有效评估保留四条独立状态轴（不写人工决策、不 Resolve、实现状态不变、审计含 `assessment_added`），并验证 Agent 不能决策或 Resolve；无效评估不落库、批注保持 Created。
- `fixtures_use_protocol_schema_version`：全部固定案例使用 `rw.assessment/0.1` schema。

该案例集验证的是结构化输出、证据位置准确性、校验结论与决策状态，而不是 AI 回复文本。

## 缺陷

### MX-01（major）：服务层版本 / 工作区对比不识别文件重命名

- 缺陷编号：`MX-01`
- 严重级别：major（spec §13 要求的“文件重命名识别”在服务层对比中缺失；不属于 §15 / §19 验收项，也不直接破坏写入安全，因此不是 blocker）。
- 模块 / 区域：`rw-service` 对比（`ReviewService::compare`）及 `rw-persistence` 快照树差异（`SnapshotStore::changed_paths`）；相关但正常的模块：`rw-git-backend` 提交对比（已识别重命名）、`rw-diff-engine` 模型（已有 `FileStatus::Renamed`）。
- spec 引用：spec §13「文件重命名识别」、spec §16 第 9 项「文件重命名」；ROADMAP Phase 2「重命名 … 正确映射到 Diff 模型」。
- 复现（自动化，真实 Git 仓库）：
  1. 在临时仓库提交 `src/old_name.rs` 与 `src/keep.txt`；
  2. `create_session` 后创建根版本 A，物化目录中把 `src/old_name.rs` 重命名为 `src/new_name.rs`（内容不变），`ingest_version_round` 得到 A2；
  3. 调用 `ReviewService::compare(session, Side::Original, Side::Version(A2))`；
  4. 另执行 `git mv src/old_name.rs src/new_name.rs` 并提交，用 `ReviewService::open_repo(...).compare_commits(old_head, new_head)` 对比。
- 观察到的结果：
  - 版本对比返回 2 条：`[ChangedPath { path: "src/new_name.rs", kind: Added }, ChangedPath { path: "src/old_name.rs", kind: Deleted }]`（测试断言 `left: 2, right: 1` 失败）。
  - 同一仓库真实 Git 提交对比返回 1 条：`TreeChange { path: "src/new_name.rs", old_path: Some("src/old_name.rs"), kind: Renamed, .. }`，`commit_changes` 同样为 `Renamed`。
  - 重命名前在 `src/old_name.rs` 上添加的批注经 `relocate_annotations(A→A2)` 得到 `Relocation::Stale { reason: ContentNotFound, suggestion: None }`，批注 `is_stale=true`，锚点仍指向 `src/old_name.rs:2`（未误绑到新路径或其他代码，安全）。
- 期望结果（按 spec §13）：版本 / 工作区对比应识别文件重命名并把 `old_name.rs → new_name.rs` 报告为单个重命名变更（或在对比结果中携带旧路径信息，使上层能把 `FileStatus::Renamed` / `old_path` 交给 Diff 模型），而不是无条件拆成“删除 + 新增”。`git-backend` 已具备重命名检测能力，说明能力在服务层丢失。
- 位置：
  - `crates/service/src/compare.rs:47-54`：`ChangedKind` 只有 `Added / Deleted / Modified`，没有 `Renamed`（也没有 `old_path` 字段）；
  - `crates/service/src/compare.rs:90-115`：`ReviewService::compare` 直接把 `SnapshotStore::changed_paths` 映射为上述三类；
  - `crates/persistence/src/snapshot/mod.rs:279-312`：`changed_paths` 按路径求差集，未做重命名 / 内容相似度识别；
  - 对照：`crates/git-backend/src/history.rs:155` 与 `:256`（`track_rewrites` / `ChangeKind::Renamed`）已识别重命名；`crates/diff-engine/src/model.rs:12-20` 已有 `FileStatus::Renamed`。
- 证据路径：
  - `crates/service/tests/spec16_matrix.rs` 的 `spec16_09_rename`（`#[ignore = "defect MX-01: ..."]`）；
  - `target/spec16-matrix/ignored.log`（完整失败输出，含上述 `ChangedPath` 列表与 `left: 2 / right: 1`）；
  - `target/spec16-matrix/suite.log`（常规套件 22 通过 / 1 ignored）。
- 补充说明（非缺陷）：重命名后批注不被自动绑定而标记 `Stale(ContentNotFound)`，符合 spec Phase 4 验收「代码移动后能正确定位或标记失效」中的安全要求；是否支持跨重命名路径映射可作为后续增强，但 spec 未强制。真正违反 spec §13 的是服务层对比完全不识别重命名。

## 说明与边界

- 本报告只声明实际运行过的结果：常规套件 22 个测试全部通过；`spec16_09_rename` 因 MX-01 保留为 ignored，并在 `-- --ignored` 下实际失败复现；`rw-ai-review` 固定案例集 3 个测试通过。
- 所有测试均未启动 GUI，不覆盖视觉 / 交互层（例如 Diff 行内高亮的实际绘制、Review Panel 的批注定位展示、切换版本后滚动位置保持、10 万行虚拟化滚动的帧时间等）；这些属于验收（acceptance）代理的 UI 验证范围，本报告不声称它们通过。
- 10 万行测试的计时仅为 `TextDocument::from_bytes` 解码 + `rw_diff_engine::diff_file`（含 `rows` 双栏对齐与行内分析）耗时，未包含临时 Git 仓库创建 / 物化 / 提交开销，也未包含 UI 渲染。
- 临时文件 / 进程：测试只使用 `tempfile::tempdir()` 创建的临时目录；未连接用户真实数据目录；`spec16_22_apply_midway_failure` 的锁由本测试线程持有并在断言前释放；未启动任何常驻进程。
