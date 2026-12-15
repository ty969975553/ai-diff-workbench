# Agent 协作文件协议（AGENT-PROTOCOL）

> **版本**：v0.2（实现版，Phase 6）  
> **状态**：已定稿，与 `rw-agent-bridge` 实现同步；协议变更需同时更新本文件与 `crates/agent-bridge`。  
> **依据**：需求规格 [docs/spec/ai-code-review-workbench-v2.0.md](spec/ai-code-review-workbench-v2.0.md) §8.2、§9、§9.1–§9.3、§15 Phase 6，以及 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md) v0.2；借鉴 diffie-rs 的编译器风格位置头部与“Agent 只回复、人工裁决”原则（见 `docs/research/04-diffie-rs.md`）。

**目标**：第一版不内置 AI 模型，也不直接控制 Claude Code、Codex 等 CLI。工作台通过**与 Agent 无关的文件协议**与外部 Agent 协作：导出 Review Package，Agent 在隔离的目标 Version 工作目录中修改代码（或只进行 AI 技术评估），并返回结构化 Agent Result，工作台严格校验后生成导入计划。后续 CLI、MCP 与本地 IPC 应复用本文定义的 JSON 文档，而不是另造格式。

**规范性用语**：**必须** / **禁止** 表示强制要求；**应该** 表示推荐；**可以** 表示允许的实现选择。

**实现位置**：`crates/agent-bridge`（包名 `rw-agent-bridge`，依赖 `rw-core`、`rw-annotation`、`rw-ai-review`，不依赖 GPUI / Git / SQLite；导入不访问数据库）。评估文档 `rw.assessment/0.1` 由 `rw-ai-review` 定义与校验。

---

## 1. 设计原则

1. **工作台的 SQLite / 领域模型是唯一真相源**。Agent **禁止**读取或写入 SQLite、Session 数据库或审计表；Agent 只读取导出的 Review Package，只写入指定的结果文件与目标 Version 工作目录。
2. **版本隔离**：`source_version` / Original / BaseSnapshot 只读；Agent **只能修改 `target_version.working_directory`**。修改结果由工作台导入后生成新 Version（见 `docs/DECISIONS.md` D-008）。
3. **人工权威**：Agent 结果**永远不能**设置 `Resolved`、`Approved`、`human_decision` 或其他人工状态；批注只能在人工确认修改结果后进入 `resolved`（spec §8.3、§10）。Agent 的回复不是 verdict（见 `docs/AI-REVIEW-POLICY.md` 第 14 节）。
4. **严格校验、全部或全不**：导入前完成 schema、ID 匹配、批注引用、状态权限、路径安全、目标目录文件、测试记录与评估校验；任何一条失败则整体拒绝，不产生部分版本、部分状态或部分审计。
5. **幂等**：以 `(package_id, result_hash)` 为键；`result_hash` 为规范化 JSON 的 SHA-256。同一结果重复导入不产生重复版本或重复审计（由应用层按 `ImportPlan.result_hash` 检查持久层幂等记录）。
6. **可审计**：包 ID、修改计划、Agent 结果与哈希随导入计划返回；Agent 的测试报告默认标记为“Agent 报告”。
7. **抗不可信输入**：Agent 及其产生的输出视为不可信数据；路径、保留名、符号链接、schema 均按不可信输入校验。

---

## 2. 磁盘上的 Review Package 布局

包目录由调用方指定（推荐 `<export-root>/<package-id>/`）；`package_id` 必须是安全 slug：非空（≤128 字符）、首字符为 ASCII 字母或数字、其余仅含 ASCII 字母 / 数字 / `.` / `_` / `-`、不含 `..`、不是 Windows 保留设备名（`is_safe_package_id`）。

```text
<package-dir>/
├── manifest.json                 Review Package 清单（schema: rw.review-package/v1）
├── annotations.json              批注完整状态（schema: rw.annotations/v1）
├── plan.json                     ModificationPlan（仅修改代码包；由 rw-core 序列化）
├── prompt.md                     Agent Prompt（修改代码包 = spec §9.2 固定提示词 + 任务 + 结果格式 + 示例）
├── review.md                     人类可读 Markdown 摘要（spec §9 Markdown 导出）
├── context/
│   └── <annotation-id>.md        每条批注的 rw-ai-review ReviewContext（只读）
└── results/
    └── agent-result.json         Agent Result（schema: rw.agent-result/v1；由 Agent 写入）
```

| 路径 | 所有者 | 读写权限 | 说明 |
|---|---|---|---|
| `manifest.json` | 工作台导出 | 只读 | 包清单、版本信息、目标工作目录与约束 |
| `annotations.json` | 工作台导出 | 只读 | 批注锚点、AI 评估历史、人工决策、实现状态 |
| `plan.json` | 工作台导出 | 只读 | 修改计划（仅 `kind = modification`） |
| `prompt.md` / `review.md` | 工作台导出 | 只读 | Copy Prompt / Markdown 摘要 |
| `context/<annotation-id>.md` | 工作台导出 | **只读** | 评估上下文 Markdown；不得修改 |
| `results/agent-result.json` | **Agent 写入** | 唯一可写的结果文件 | 默认结果路径（`constraints.expected_result_path`） |
| `target_version.working_directory` | 工作台提供，**Agent 可改** | 唯一可写的代码目录 | 目标版本物化工作目录（位于包目录之外，由调用方提供） |

约束：

- 所有 JSON 文档均为 **UTF-8 无 BOM**；时间戳为 RFC 3339 UTC（例如 `2026-12-15T10:00:00Z`）；哈希写法为 64 位小写十六进制（`rw_core::Timestamp` 序列化结果）。
- 包内**所有路径字段**（`modified_files`、`deleted_files`、`changes[].files`、证据 `file` 等）都使用**相对路径 + `/` 分隔符**（POSIX 风格），并遵守第 9 节路径安全规则。
- v0.2 **不把** `source` / `target` 的完整文件树复制进包：目标版本物化工作目录由调用方通过 `target_version.working_directory` 提供；上下文摘录与代码片段写入 `context/*.md`。这样避免复制大文件与编码差异，并沿用 D-008 的独立物化目录。
- 导出后工作台应将 `package_id` 与导出时批注/计划状态关联保存，由应用层判断结果是否过期（见第 13 节未实现项）。

---

## 3. Schema 与版本化

每个 JSON 文档顶层**必须**包含 `"schema"` 字段（`plan.json` 例外，见第 6 节），格式为 `rw.<文档类型>/<版本>`：

| 文档类型 | `schema` 值 | 位置 | 定义方 |
|---|---|---|---|
| ReviewPackage | `rw.review-package/v1` | `manifest.json` | `rw-agent-bridge` |
| Annotations | `rw.annotations/v1` | `annotations.json` | `rw-agent-bridge` + `rw-core::Annotation` |
| ModificationPlan | `rw.modification-plan/v1`（标识；JSON 内不写 `schema` 字段） | `plan.json` | `rw-core::ModificationPlan` |
| AgentResult | `rw.agent-result/v1` | `results/agent-result.json` | `rw-agent-bridge` |
| Assessment | `rw.assessment/0.1` | 内嵌于 Agent Result 的 `assessments[]` | `rw-ai-review` |

规则：

1. 导入器遇到未知 `schema` 或未知版本**必须**拒绝（`SCHEMA_UNSUPPORTED`）。
2. v1 校验器采用严格模式：**未知字段必须被拒绝**（`deny_unknown_fields`），避免 Agent 静默写入未定义字段或状态。
3. 缺失必填字段、类型错误、枚举值非法、数值越界，均拒绝（`SCHEMA_INVALID`）。
4. 版本化策略：次版本升级只增加可选字段；主版本升级才允许破坏性变更。

---

## 4. `manifest.json`（ReviewPackage）

### 4.1 字段

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `schema` | string | 是 | 固定 `rw.review-package/v1` |
| `package_id` | string | 是 | 包唯一标识（安全 slug） |
| `kind` | string | 是 | `modification`（修改代码）或 `assessment_request`（只评估批注） |
| `created_at` | string | 是 | 导出时间（RFC 3339 UTC） |
| `session` | object | 是 | `{id, title}`；`id` 为 `SessionId` UUID |
| `base_snapshot` | object | 是 | `{id, snapshot_ref, commit?, branch?, captured_at, untracked_paths}`；`snapshot_ref` = Original 的 `layers.working_tree`，**不是** HEAD；`commit` 为 HEAD 完整 SHA（无提交时省略） |
| `source_version` | object | 是 | `{id, label, snapshot_ref, description}` |
| `target_version` | object\|省略 | 修改包必填 | `{id, label, snapshot_ref, description, working_directory}`；`working_directory` 为调用方提供的目标版本物化目录；评估请求包**禁止**包含 |
| `constraints` | object | 是 | 协议约束（见 4.2） |

`constraints` 字段：

| 字段 | 类型 | 说明 |
|---|---|---|
| `only_target_version_modifiable` | bool | 修改包必须为 `true`；评估请求包为 `false` |
| `forbid_original_modification` | bool | 必须为 `true` |
| `forbid_resolved_or_approval` | bool | 必须为 `true` |
| `forbid_fabricated_tests` | bool | 必须为 `true` |
| `preserve_code_style` | bool | 建议 `true` |
| `preserve_encoding_eol` | bool | 建议 `true` |
| `forbid_unrelated_changes` | bool | 建议 `true` |
| `writable_directory` | string\|省略 | 修改包为 `working_directory`；评估请求包省略 |
| `expected_result_path` | string | 必须为 `results/` 下的安全相对路径；固定 `results/agent-result.json` |
| `notes` | string array | 给 Agent 的补充说明 |

### 4.2 校验

导入 `manifest.json` 时校验：schema、安全 `package_id`、`expected_result_path` 位于 `results/` 下且路径安全、`forbid_*` 约束为 `true`、修改包有 `target_version` 且 `target_version.id != source_version.id` 且 `working_directory` 非空、评估请求包无 `target_version`。

---

## 5. `annotations.json`

```json
{
  "schema": "rw.annotations/v1",
  "package_id": "pkg-...",
  "annotations": [
    {
      "id": "019...",
      "session_id": "019...",
      "version_id": "019...",
      "target": { "type": "range", "anchor": { "file": "src/network.rs", "side": "version", "start_line": 1, "end_line": 3, "original_line": 1, "selected_text": "...", "content_hash": "...", "context_hash": "...", "blob_hash": "...", "version_id": "019..." } },
      "body": "人工批注正文",
      "author": { "kind": "human", "name": "alice" },
      "created_at": "2026-12-15T09:30:00Z",
      "edited_at": null,
      "status": "decided",
      "stale": false,
      "replies": [],
      "assessments": [],
      "human_decision": { "kind": { "type": "agree_with_ai" }, "decided_by": { "kind": "human", "name": "alice" }, "decided_at": "2026-12-15T09:50:00Z", "note": null, "assessment_index": 0 },
      "implementation_status": { "status": "in_progress" },
      "modifications": [],
      "audit": []
    }
  ]
}
```

`annotations[]` 直接使用 `rw-core::Annotation` 的 JSON 形式，完整包含：

- 锚点（`target`，`type` 标签：`line` / `range` / `selection` / `file` / `global`；代码锚点含文件、side、行范围、选中文本、`content_hash`、`context_hash`、`blob_hash`、`version_id`）；
- `status`（`created` / `assessing` / `assessed` / `decided` / `modifying` / `verifying` / `resolved` / `reopened`）；
- `stale`；
- `assessments[]`（AI 评估历史，`AiAssessment` JSON：`verdict`、`confidence`、`intent`、`reasoning_summary`、`evidence[]`、`risks[]`、`alternative`、`questions[]`、`requires_human_decision`、`assessed_at`、`assessor`）；
- `human_decision`（`kind`、`decided_by`、`decided_at`、`note`、`assessment_index`）；
- `implementation_status`（`status` 标签：`not_started` / `planned` / `in_progress` / `implemented` / `verified` / `failed` / `skipped`）；
- `replies[]`、`modifications[]`、`audit[]`。

导入校验：`schema` 必须为 `rw.annotations/v1`；`package_id` 必须等于 manifest 的 `package_id`（`ID_MISMATCH`）；每一条批注的 `session_id` 必须等于 manifest 的 `session.id`（`ID_MISMATCH`）；批注 ID 不得重复（`DUPLICATE_ID`）。

---

## 6. `plan.json`（ModificationPlan）

`plan.json` 直接序列化 `rw_core::ModificationPlan`（**不包含**顶层 `schema` 字段；`rw.modification-plan/v1` 为概念版本标识）：

```json
{
  "source_version": "019...",
  "target_version": "019...",
  "tasks": [
    {
      "annotation_id": "019...",
      "action": { "action": "modify" },
      "description": "按人工 Override 最终确认改为同步调用"
    },
    {
      "annotation_id": "019...",
      "action": { "action": "skip", "reason": "人工接受了 AI 的技术驳回" },
      "description": "人工接受了 AI 的技术驳回"
    }
  ],
  "approved_by": { "kind": "human", "name": "alice" }
}
```

精确字段（与 `rw-core` 序列化一致）：

- `source_version`：源版本 ID；
- `target_version`：目标版本 ID；
- `tasks[]`：每项 `{annotation_id, action, description}`；`action` 为以 `action` 为标签的内部标签枚举：`{"action":"modify"}`、`{"action":"skip","reason":"..."}`、`{"action":"clarify"}`；`description` 为修改说明 / 跳过原因（与 `skip.reason` 相同）/ 澄清问题；
- `approved_by`：人工确认者（`Actor`）；未确认时省略。

规则与校验：

- 修改代码包**必须**有 `plan.json`；评估请求包**不得**有 `plan.json`（否则 `PLAN_MISMATCH`）。
- `plan.source_version` 与 `plan.target_version` 必须分别等于 manifest 的 `source_version.id` 与 `target_version.id`（否则 `PLAN_MISMATCH`）。
- `approved_by` 为空时导入允许但会在 `ImportPlan.warnings` 中提示“修改计划尚未经人工确认”；应用层负责在确认前不执行修改（spec §8.2）。

---

## 7. `context/*.md`

每条批注对应一个 `context/<annotation-id>.md`（`<annotation-id>` 为批注 UUID），内容为 `rw-ai-review::build_review_context` 生成的 `ReviewContext::to_markdown()` 渲染结果，前加一行 `# 评估上下文：<annotation-id>`。内容包括：

- 锚点范围前后各 `radius`（默认 `DEFAULT_CONTEXT_RADIUS = 5`）行的带行号摘录与 `in_anchor` 标记；
- 启发式包围作用域声明头（若可识别）；
- 同文件 / 同版本其他批注摘要与批注关系建议；
- 构建警告（文件不存在、范围越界等）。

`context/*.md` 只读；Agent 不得修改。评估请求包的 Prompt 会直接内嵌同一份上下文。

---

## 8. `prompt.md` 与 Copy Prompt

### 8.1 修改代码包 Prompt

`prompt.md` 由以下部分组成（`rw_agent_bridge::prompt` 模块生成；固定常量 `SPEC_AGENT_PROMPT` / `MODIFICATION_RULES`）：

1. 标题与 **spec §9.2 固定中文提示词正文**（逐字保留：目标、10 条注意事项、完成后提供内容）；
2. `## 本次 Review 信息`：Package ID、类型、Session、Base Snapshot（Original）、Source / Target Version、目标工作目录、结果路径、导出时间；
3. `## 修改约束`：manifest `constraints` 摘要与固定规则（只改工作目录、禁止 Original、禁 Resolved/Approved、保留风格与编码 EOL、禁止伪造测试等）；
4. `## 修改任务列表`：按 `plan.tasks()` 逐条列出任务动作、任务说明、位置头部（`<path>:<start>-<end> at <base-short> #<annotation-id>`，借鉴 diffie-rs 的编译器风格）、目标说明、批注正文、锚点选中文本（含 Stale 提示）、最近一次 AI 评估摘要、人工决策（Override 必须展示最终指令与已确认风险）、上下文文件路径；
5. `## 输出要求（必须遵守）`：结果写到哪里、schema、`changes[]` 允许状态、禁止状态字段、`modified_files` / `deleted_files` 规则、`tests[]` 必须实际执行且给 `command` / `exit_code` / `output_summary`、`new_version` 等于目标版本 ID；
6. `### 结果 JSON 示例`：合法 JSON 示例（使用真实 package / session / version ID）。

**Copy Prompt**：`ReviewPackage::render_prompt() -> String`（与 `ExportedPackage::render_prompt()`）返回与 `prompt.md` **逐字节相同**的文本。

### 8.2 评估请求包 Prompt

评估请求包的 `prompt.md`：

1. 说明本任务只做 AI 技术评估、禁止修改任何代码；
2. Review 信息、评估约束（`ASSESSMENT_RULES`）；
3. 对每条批注嵌入 `rw_ai_review::build_assessment_prompt(annotation, context)` 的完整输出（政策规则、待评估批注、已有状态、上下文 Markdown、输出格式、`rw.assessment/0.1` JSON Schema 与示例）；
4. 输出要求：结果 schema、必填 ID 匹配字段、`assessments[]` 每项为完整 `rw.assessment/0.1` 文档、`comment_id` 为批注 UUID、不得包含 `new_version` / `changes` / `modified_files` / `deleted_files`、禁止人工状态字段；
5. JSON 示例（嵌入 `ASSESSMENT_EXAMPLE_JSON`，并把 `comment_id` 替换为包内第一条批注 ID）。

---

## 9. Agent Result（`results/agent-result.json`，`rw.agent-result/v1`）

### 9.1 字段

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `schema` | string | 是 | 固定 `rw.agent-result/v1` |
| `package_id` | string | 是 | 必须等于 manifest 的 `package_id` |
| `session_id` | string | 是 | 必须等于 manifest 的 `session.id`（UUID） |
| `source_version` | string | 是 | 必须等于 manifest 的 `source_version.id`（UUID） |
| `new_version` | string\|省略 | 修改包必填 | 修改包必须等于 manifest 的 `target_version.id`；评估请求包**禁止**提供 |
| `agent` | object | 否 | `{name, run_id?}`；仅作记录与来源标识，映射为 `Actor::Agent`；缺省导入时记为 `external-agent` |
| `changes` | array | 否（默认空） | 每项 `{annotation_id, status, description, files?}`（见 9.2） |
| `modified_files` | array of string | 否（默认空） | 修改或删除的文件相对路径（安全相对路径）；每个路径必须存在于目标工作目录，或列入 `deleted_files` |
| `deleted_files` | array of string | 否（默认空） | 被删除的文件相对路径；列出的文件不得仍存在于目标工作目录 |
| `tests` | array | 否（默认空） | 测试记录（见 9.4） |
| `unresolved_items` | array | 否（默认空） | 每项 `{annotation_id, reason}`；`annotation_id` 必须在包内 |
| `assessments` | array | 否（默认空） | 可选评估文档数组；每项为完整 `rw.assessment/0.1` 对象（见第 10 节） |
| `notes` | string | 否 | 其他说明；修改包用作新版本说明（缺省为“Agent 修改结果”） |

严格解析：顶层与 `changes[]` / `tests[]` / `unresolved_items[]` / `agent` 中**禁止未知字段**（`SCHEMA_INVALID`）；顶层与 `changes[]` 中禁止出现 `human_decision`、`human_decisions`、`review_approval`、`approval`、`approved`、`resolved`、`implementation_status`、`decisions`、`resolutions` 等字段（`FORBIDDEN_STATE_CHANGE`）。

### 9.2 `changes[]`

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `annotation_id` | string | 是 | 必须引用 `annotations.json` 中存在的批注（UUID；否则 `UNKNOWN_ID`）；同一 `annotation_id` 在 `changes` 中至多出现一次（否则 `DUPLICATE_ID`） |
| `status` | string | 是 | 仅允许 `modified` / `skipped` / `failed` / `needs_clarification`；`resolved` / `approved` / `verified` / `closed` / `done` 返回 `FORBIDDEN_STATE_CHANGE`；其他值 `SCHEMA_INVALID` |
| `description` | string | 是 | 实际修改说明或未修改原因；非空时作为 Agent 回复写入 `ImportPlan.replies` |
| `files` | array of string | 否 | 该批注涉及的文件；每个路径必须安全且属于 `modified_files ∪ deleted_files`（否则 `MODIFIED_FILES_MISMATCH`） |

映射到 `ImportPlan.implementation_updates`（仅修改代码包）：

| `status` | `ImplementationUpdate.status` |
|---|---|
| `modified` | `Some(Implemented { version_id: target_version.id })` |
| `failed` | `Some(Failed { reason: description })` |
| `skipped` | `None`（不自动设置 `Skipped`——该状态只有人工可设置，见 AI-REVIEW-POLICY §11.3） |
| `needs_clarification` | `None`（不修改实现状态，仅记录回复与说明） |

### 9.3 路径安全规则

所有路径字段（`modified_files`、`deleted_files`、`changes[].files`、评估证据 `file`、上下文引用等）**必须**满足（`rw_ai_review::is_safe_relative_path`）：

1. 非空字符串，UTF-8，不含 NUL/控制字符（U+0000–U+001F、U+007F）；
2. 必须使用 `/` 作为唯一分隔符，**禁止** `\`；
3. **必须是相对路径**：禁止以 `/` 开头、禁止 Windows 盘符（`C:` 等）、禁止 UNC（`//server/share`、`\\server\share`）、禁止扩展长度/设备路径（`\\?\...`、`\\.\...`）；
4. **禁止遍历**：任何路径段不得为 `.` 或 `..`；不得有空路径段（`a//b`）或以 `/` 结尾；
5. **禁止 ADS**：任何路径段不得包含 `:`（拒绝 `file.txt:stream`、`file:$DATA` 等）；
6. **禁止 Windows 保留设备名**：任何路径段（忽略大小写、忽略首个 `.` 之后的后缀、忽略结尾空格与点）不得为 `CON`、`PRN`、`AUX`、`NUL`、`COM1`–`COM9`、`LPT1`–`LPT9`、`CONIN$`、`CONOUT$`；
7. **禁止 Windows 非法/别名形式**：路径段不得包含 `< > " | ? *`，不得以点或空格结尾；
8. 路径解析到目标工作目录后必须是普通文件（符号链接视为非法/非普通文件）；文件必须位于目标工作目录内，不得通过符号链接 / junction / reparse point 逃逸；
9. 导入时 `modified_files` / `deleted_files` 必须与目标工作目录一致（见 9.5）；违规返回 `UNSAFE_PATH` 或 `MODIFIED_FILES_MISMATCH` / `TARGET_VIOLATION`。

### 9.4 测试记录规则（禁止伪造）

`tests[]` 每项：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `command` | string | **必须非空** | 实际执行的命令 |
| `exit_code` | integer | **必须存在** | 进程退出码 |
| `output_summary` | string | 应为非空 | 输出摘要 |
| `status` | string | 否 | `passed` / `failed`；若提供必须与 `exit_code` 一致（`passed` 当且仅当 `exit_code == 0`），否则 `TEST_INVALID` |
| `executed_at` | string | 否 | RFC 3339 时间 |

规则：

1. **未执行标记**：缺少 `command`（或为空）或缺少 `exit_code` 的记录不会导致整体拒绝，而是规范化为 `status = not_executed`、`executed = false`、`flagged = true`，并在 `ImportPlan.warnings` 中加入 `"tests[i] 缺少 ...，已记为未执行（not_executed）并标记"`。`output_summary` 缺失时仍按退出码判定状态，但 `flagged = true` 并追加警告。
2. 已执行记录（`command` 与 `exit_code` 均存在）的规范化状态由 `exit_code` 决定：`0 -> passed`，非 0 -> `failed`。
3. 若 `status` 取值非 `passed` / `failed` 返回 `SCHEMA_INVALID`；若与 `exit_code` 矛盾返回 `TEST_INVALID`。
4. `tests` 为空时在 `warnings` 中提示“未报告任何实际执行的测试”。
5. Agent 的测试报告保持为“Agent 报告”来源；导入器**禁止**自动执行 Agent 提交的命令，测试记录不能作为 Approval 或 Resolved 的依据；批注进入 `resolved` 仍须人工确认（spec §8.3）。

### 9.5 版本与目标目录一致性

1. `session_id`、`package_id`、`source_version` 与 manifest 不一致返回 `ID_MISMATCH`；修改包的 `new_version` 不等于 `target_version.id`（或缺失）返回 `ID_MISMATCH`。
2. 目标工作目录从 `manifest.target_version.working_directory` 读取（相对路径按包目录解析）；不存在或不是目录返回 `TARGET_VIOLATION`。
3. `modified_files` 中每个路径：若列入 `deleted_files`，则目标目录中不得仍存在；否则必须是目标目录中的普通文件（不存在 / 非普通文件返回 `MODIFIED_FILES_MISMATCH`，符号链接逃逸返回 `UNSAFE_PATH`）。
4. `deleted_files` 中每个路径不得仍存在于目标目录（否则 `MODIFIED_FILES_MISMATCH`）。
5. `modified_files` 为空允许（例如全部任务 `skipped`），但会在 `warnings` 中提示；不进行源目录与目标目录的逐字节 Diff 校验（见第 13 节，由应用层结合快照库完成）。
6. 评估请求包：`modified_files` / `deleted_files` / `changes` 必须为空（否则 `TARGET_VIOLATION`），且不得提供 `new_version`（否则 `ID_MISMATCH`）。

### 9.6 状态权限规则

1. Agent Result 中**禁止**出现人工决策、Approval、Resolved 字段或取值（`FORBIDDEN_STATE_CHANGE`）。
2. 导入最多把对应批注的实现状态推进到 `implemented`（`modified`）或 `failed`；**禁止**推进到 `verified` / `resolved`，**禁止**修改 `human_decision`；`skipped` 不自动设置（只有人工可设置 `Skipped`）。
3. 批注进入 `resolved` 必须由人工在查看 Diff 与测试记录后显式确认（spec §8.3）；Approval 必须由人工单独操作（spec §10）。

### 9.7 幂等键

- 规范化 `canonical_result_json`：对象键按 UTF-8 字节序升序排列，无多余空白，数组保持顺序，紧凑编码，UTF-8 无 BOM（实现见 `rw_agent_bridge::canonical_json`）。
- `result_hash = SHA-256(canonical_result_json 的 UTF-8 字节)`，64 位小写十六进制。
- 幂等键为 `(package_id, result_hash)`；`ImportPlan.idempotency_key` 提供组合字符串 `<package_id>:<result_hash>`。
- 同一结果内容无论文件名、空白、对象键顺序如何，`result_hash` 完全相同；`package_id` 或结果内容变化则不同。应用层应将 `(package_id, result_hash)` 写入 `rw_persistence::AgentImportRecord`；重复导入命中时不得创建第二个 Version、重复审计或重复改状态。
- 本 crate 为纯校验/规划层，不查询持久层；“同结果重复导入返回 `deduplicated`”由应用层实现。

### 9.8 错误报告

导入失败返回 `BridgeError::Rejected(Vec<ImportIssue>)`，每项 `{code, path?, message}`；也可用 `BridgeError::has_code(code)` 检查。其他错误为 `BridgeError::Io { path, source }`、`Domain`、`Assessment`、`InvalidInput`、`InvalidPackageId`、`Json`。

| 错误码 | 含义 |
|---|---|
| `SCHEMA_UNSUPPORTED` | 未知 `schema` 或版本（manifest / annotations / agent-result） |
| `SCHEMA_INVALID` | JSON 非法、字段缺失/类型错误、未知字段、非法枚举值、约束不合法 |
| `DUPLICATE_ID` | 批注 ID、`changes`、`unresolved_items` 或 `assessments` 中同一批注重复出现 |
| `UNKNOWN_ID` | 引用了包中不存在的批注，或评估 `comment_id` 不是批注 UUID |
| `ID_MISMATCH` | 结果 / annotations 中的 package、session、source_version、new_version 与包清单不一致 |
| `UNSAFE_PATH` | 路径未通过第 9.3 节安全规则，或符号链接逃逸 |
| `PLAN_MISMATCH` | 修改包缺少 `plan.json`、评估请求包包含 `plan.json`，或计划版本与 manifest 不一致 |
| `TARGET_VIOLATION` | 目标工作目录不存在，或评估请求包试图修改代码 |
| `MODIFIED_FILES_MISMATCH` | `modified_files` / `deleted_files` 与目标目录状态不一致，或 `changes[].files` 越界 |
| `FORBIDDEN_STATE_CHANGE` | 试图设置 Resolved / Approved / 人工决策等禁止 Agent 写入的状态 |
| `TEST_INVALID` | 测试 `status` 与 `exit_code` 矛盾 |
| `ASSESSMENT_INVALID` | 评估文档严格解析或 `rw-ai-review` 校验失败，或 `assessor` 不是 Agent |

说明：v0.1 草案中的 `ENCODING_EOL_RULE`、`ILLEGAL_STATE_TRANSITION`、`STALE_PACKAGE`、`TEST_NOT_EXECUTED` 错误码在 v0.2 暂不作为拒绝发出：测试缺字段按 9.4 记为 `not_executed` + 警告；状态机转换由 `rw-core` 方法在应用时校验；编码/EOL 与包过期检查由应用层结合快照库完成（见第 13 节）。

---

## 10. 评估文档（`rw.assessment/0.1`）与评估请求包

### 10.1 评估文档

评估文档由 `rw-ai-review` 严格解析与校验（字段与 `docs/AI-REVIEW-POLICY.md` §12 一致）：

- `schema`：`rw.assessment/0.1`；
- `assessment_id`、`comment_id`（**必须为包内批注 ID 的完整 UUID**；与 `rw-core::AnnotationId` 对应）；
- `assessment`（`accepted` / `partially_accepted` / `rejected` / `need_clarification`）、`confidence`、`intent`、`reasoning_summary`、`evidence[]`（`file`、`start_line`、`end_line`、`description`、可选 `kind`）、`risks[]`、`alternative`、`requires_human_decision`、`clarification_questions[]`、`planned_changes[]`、`inferences[]`、`relations[]`、可选 `assessor` / `assessed_at`。

导入校验（`validate_assessments`）：

1. 严格解析失败 -> `ASSESSMENT_INVALID`；
2. `comment_id` 必须是 UUID 且指向包内批注 -> 否则 `UNKNOWN_ID`；同一批注在 `assessments` 中至多一条 -> 否则 `DUPLICATE_ID`；
3. `assessment.assessor` 必须为 Agent -> 否则 `ASSESSMENT_INVALID`；
4. 调用 `rw_ai_review::validate_document(document, annotation, source)`：
   - `source` 由调用方传入（`SourceProvider`）并包装为“测试感知来源”：`test_records()` 返回本次已执行测试的 `command` / `exit_code` / `output_summary`，因此只有结果中实际报告了测试，评估才允许声称测试通过；
   - 硬错误（证据文件/行号、四态必备字段、伪造测试声明等）-> `ASSESSMENT_INVALID`；
   - 启发式警告（风格、部分接受理由、Stale 批注等）保留在 `AssessmentUpdate.warnings` 与 `ImportPlan.warnings`。

`ImportPlan.assessments[]` 每项 `AssessmentUpdate { annotation_id, assessment_id, assessment, planned_changes, inferences, relations, warnings }`；应用层将 `assessment` 交给 `Annotation::add_assessment(agent_actor, assessment, at)`（保留历史、只追加）。

### 10.2 评估请求包（`kind = assessment_request`）

用于让外部 Agent 只做 AI 技术评估，不修改代码：

- 导出使用 `AssessmentPackageRequest` + `export_assessment_request_package`（或 `build_assessment_request_package`）；
- `manifest.json` 无 `target_version`、无 `plan.json`；`constraints.only_target_version_modifiable = false` 且 `writable_directory` 省略；
- `prompt.md` 使用第 8.2 节的 `rw-ai-review` 评估 Prompt；
- Agent 返回同样的 `rw.agent-result/v1`，`changes` / `modified_files` / `deleted_files` 为空，`assessments[]` 中给出评估文档；
- 导入计划：`new_version = None`、`implementation_updates = []`、`assessments[]` 非空时给出评估更新；`tests` 可为空（警告提示）。

---

## 11. Markdown 摘要导出（spec §9 Markdown 导出）

`rw_agent_bridge::render_review_markdown(&ReviewSummaryInput)` 生成人类可读 Markdown；`export_review_markdown(input, path)` 写入文件；导出包同时写入 `review.md`。章节：

1. 概要（Session、Base Snapshot / Original 引用与 HEAD、批注/任务数量）；
2. 版本信息（Source / Target Version、父级、来源、状态、修改记录）；
3. 批注与 AI 技术评估（按文件分组，位置头部、正文、锚点、实现状态、全部评估历史、回复）；
4. 人工决策与 Override 审计（决策、Override 最终指令与已确认风险、被引用评估）；
5. 修改计划（源/目标版本、确认状态、任务表）；
6. 协议约束；
7. 待澄清 / 未解决事项（`need_clarification`、Reopened、Failed）。

---

## 12. 实现对照与公共 API

| 能力 | `rw-agent-bridge` 公共 API |
|---|---|
| 导出请求 | `ModificationPackageRequest::new(...).with_context_radius(n)` / `AssessmentPackageRequest::new(...)` |
| 构建内存包 | `build_review_package(&req)` / `build_assessment_request_package(&req)` → `ReviewPackage { manifest, annotations, plan, contexts, prompt, review_markdown }`；`ReviewPackage::render_prompt() -> String` |
| 写盘导出 | `write_package(&package, dir)`；`export_review_package(&req, dir)` / `export_assessment_request_package(&req, dir)` → `ExportedPackage { directory, package }`（`render_prompt()` 同 `prompt.md`） |
| 包清单与批注文档 | `ReviewPackageManifest`、`PackageConstraints`、`PackageKind`、`PackageSessionRef`、`BaseSnapshotRef`、`PackageVersionRef`、`TargetVersionRef`、`AnnotationsDocument` |
| 加载包 | `load_package(dir) -> LoadedPackage { directory, manifest, annotations, plan }` |
| 解析结果 | `parse_agent_result(json) -> AgentResult`（严格解析、路径安全、测试规范化、评估文档解析；不检查包引用） |
| 导入 | `import_agent_result(package_dir, result_path, &dyn SourceProvider) -> ImportPlan` |
| 导入计划 | `ImportPlan { package_id, package_kind, result_hash, idempotency_key, session_id, source_version_id, agent, new_version: Option<NewVersionPlan>, implementation_updates, assessments, replies, test_records, unresolved_items, warnings }` |
| 幂等工具 | `canonical_json(&Value)`、`canonical_result_json(&str)`、`canonical_result_bytes(&str)`、`result_hash_from_json(&str)`、`idempotency_key(package_id, result_hash)`、`sha256_hex(bytes)` |
| Markdown | `ReviewSummaryInput`、`render_review_markdown`、`export_review_markdown` |
| 代码来源 | `DirectorySource::new(version_id, root)` 实现 `rw_ai_review::SourceProvider` |
| 其他 | `is_safe_package_id`、`generate_package_id`、`BridgeError`、`ErrorCode`、`ImportIssue`、`SPEC_AGENT_PROMPT`、`MODIFICATION_RULES`、`ASSESSMENT_RULES` |

导入计划应用提示（应用层）：

- `ImportPlan.new_version`：以 `working_directory` 为目标目录调用快照库（`SnapshotStore::snapshot_dir`），创建 `Version { parent: Version{source_version_id}, source: AgentResult{package_id}, label: target_label, description, created_by }`；`result_hash` / `idempotency_key` 用于写入 `AgentImportRecord(package_id, result_hash, ...)`；若持久层已存在相同键则不重复应用。
- `implementation_updates`：用 `status = Some(...)` 的条目调用 `Annotation::update_implementation(actor, status, at)`；`None` 的条目只追加回复或保留状态。
- `assessments`：对每条调用 `Annotation::add_assessment(actor, update.assessment, at)`。
- `replies`：调用 `Annotation::add_reply(author, body, at)`。
- `test_records`：按来源“Agent 报告”记录。
- **不得**根据导入自动设置 `Resolved`、`Approved` 或 `human_decision`。

---

## 13. 相对 v0.1 草案 / spec §9.3 的偏离与未实现项

### 13.1 明确偏离（实现为准）

1. **schema 版本**：包 / 批注 / 结果文档使用 `/v1`（`rw.review-package/v1`、`rw.annotations/v1`、`rw.agent-result/v1`），草案为 `/0.1`；评估文档仍为 `rw.assessment/0.1`（由 `rw-ai-review` 定义）。
2. **批注引用字段**：包与 Agent Result 使用 `annotation_id`（对应 `rw-core::AnnotationId` UUID），替代草案 / spec §9.3 的 `comment_id`；评估文档（`rw-ai-review`）保留 `comment_id`，导入时要求它是包内批注的完整 UUID。
3. **未解决事项字段**：`unresolved_items[]`（`{annotation_id, reason}`）替代草案的 `unresolved_comments[]`。
4. **`changes[].status`**：`modified` / `skipped` / `failed` / `needs_clarification`（草案为 `modified` / `skipped` / `unresolved`）；`resolved` / `approved` 等明确禁止。
5. **单文件拆分**：manifest 不内嵌 `files` / `annotations` / `assessments` / `human_decisions` / `tasks`；批注（含锚点、评估历史、人工决策、实现状态）在 `annotations.json`，修改计划在 `plan.json`。
6. **`plan.json`**：直接使用 `rw-core::ModificationPlan` 的 serde 形式，无顶层 `schema` 字段，无 `plan_id` / `task_id` / `confirmation` 包装；人工确认记录为 `approved_by`；任务字段为 `annotation_id` / `action` / `description`（`PlanAction` 以 `action` 标签表示）。
7. **包内不复制源码树**：没有 `context/source`、`context/target`、`context/excerpts` 文件副本；只有 `context/<annotation-id>.md` 上下文渲染；目标版本物化目录由 manifest `target_version.working_directory` 指向调用方提供的路径。
8. **测试记录**：缺少 `command` / `exit_code` / `output_summary` 的记录不再整包拒绝，而是规范化为 `not_executed` 并标记 / 警告；仅在 `status` 与 `exit_code` 矛盾时返回 `TEST_INVALID`。
9. **`deleted_files` 扩展字段**：新增 `deleted_files[]` 以表达删除文件（`modified_files` 中的路径可以列入 `deleted_files`，此时文件不得存在于目标目录）。
10. **错误码**：新增 `ID_MISMATCH`、`ASSESSMENT_INVALID`；`ENCODING_EOL_RULE`、`ILLEGAL_STATE_TRANSITION`、`STALE_PACKAGE`、`TEST_NOT_EXECUTED` 暂不发出（见第 9.8 节）。
11. **评估请求包**：新增 `kind = assessment_request` 变体（草案未定义）。
12. **JSON Schema 文件**：v0.2 未为 manifest / annotations / plan / agent-result 提供独立 `.schema.json` 文件；严格校验由 `serde`（`deny_unknown_fields`）+ 显式校验实现。评估文档 Schema 仍在 `crates/ai-review/schema/assessment.schema.json`。

### 13.2 未实现 / 由应用层负责（统一测试阶段或后续完善）

- **源/目标真实 Diff 校验**：导入校验 `modified_files` 与 `deleted_files` 是否与目标目录文件存在性一致，但不比较源版本与目标版本逐文件字节 Diff、不检测未在 `modified_files` 中列出的目标目录改动；应用层可结合快照库完成（`MODIFIED_FILES_MISMATCH` 的完整语义）。
- **编码 / BOM / EOL 保留规则**：`constraints.preserve_encoding_eol` 仅导出并在提示词中要求，导入不检测违规（`ENCODING_EOL_RULE` 未实现）。
- **包过期检查**：不保存导出时包内容指纹；`STALE_PACKAGE` 检测由应用层根据持久化状态完成。
- **幂等去重执行**：本 crate 只计算 `result_hash` / `idempotency_key`，不查询/写入 SQLite；重复导入的 `deduplicated` 行为由应用层实现。
- **状态转换合法性**：导入只校验 Agent 状态权限并给出 `ImplementationUpdate`；具体 `Annotation::update_implementation` / `add_assessment` 转换是否合法由 `rw-core` 在应用时校验。
- **命令执行与沙箱**：不自动执行 Agent 提交的测试命令；复跑测试功能不在本 crate。
- **CLI / MCP / 本地 IPC**：不在本 crate；后续接口应复用本文 JSON 文档。
- **UI 导入预览 / 错误呈现**：由 `rw-app` / `rw-ui-review` 展示 `ImportPlan` 与 `ImportIssue`。

---

## 14. 安全与信任边界

1. **Agent 输出不可信**：不得把 Agent 返回的字符串直接当作文件路径、命令或状态值使用；路径必须按第 9.3 节校验，命令只记录不自动执行，状态只按固定枚举与状态机转换。
2. **工作区隔离**：Agent 只读包内只读文件，只写 `results/agent-result.json` 与目标版本物化目录；不接触用户真实仓库、SQLite 或私有快照库。
3. **应用层核对目标目录**：`ImportPlan.new_version.working_directory` 来自包清单；应用层在把该目录交给快照库前，应确认它与本会话目标版本的物化目录一致，并检查 `ImportPlan.session_id` / `source_version_id` 属于当前工作台状态，避免被篡改的包重定向到其他目录。
4. **不泄露敏感信息**：导出包只包含任务所需批注、上下文摘录与计划，不包含数据库、凭据或无关文件。
5. **人工确认门禁**：计划确认、Agent Result 导入后的批注解决与最终 Approval 是三个独立的人工门禁；任何自动化都不得绕过。

---

## 15. 与后续接口的关系

- 后续 CLI、MCP、本地 IPC 应发送/接收与本文相同的 JSON 文档（`rw.review-package/v1`、`rw.annotations/v1`、`ModificationPlan`、`rw.agent-result/v1`、`rw.assessment/0.1`），保持 schema 与校验规则一致。
- 第一版先把文件协议做稳定（spec §9.3），不直接控制外部 Agent CLI。
- 评估规则与四态输出以 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md) v0.2 为准；“Agent 回复/结果永远不设置 Resolved 或 Approved”是硬约束。
