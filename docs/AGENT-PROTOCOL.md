# Agent 协作文件协议（AGENT-PROTOCOL）

> **版本**：v0.1（草案）  
> **状态**：Phase 0 起草；**Phase 6（AI 修改闭环）定稿**并随 `rw-agent-bridge`、JSON Schema 与导入校验器一起实现。当前仓库中的 `rw-agent-bridge` 只有 crate 骨架，尚未实现本协议。  
> **依据**：需求规格 [docs/spec/ai-code-review-workbench-v2.0.md](spec/ai-code-review-workbench-v2.0.md) §8.2、§9、§9.1–§9.3，以及 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md)；借鉴 diffie-rs 的编译器风格位置头部与“Agent 只回复、人工裁决”原则，见 [docs/research/04-diffie-rs.md](research/04-diffie-rs.md)。

**目标**：第一版不内置 AI 模型，也不直接控制 Claude Code、Codex 等 CLI。工作台通过**与 Agent 无关的文件协议**与外部 Agent 协作：导出 Review Package（JSON / Markdown / Copy Prompt），Agent 在隔离的目标 Version 中修改代码并返回结构化 Agent Result，工作台校验后导入。后续的 CLI、MCP 与本地 IPC 应复用本文定义的 JSON 文档，而不是另造格式。

**规范性用语**：**必须** / **禁止** 表示强制要求；**应该** 表示推荐；**可以** 表示允许的实现选择。

---

## 1. 设计原则

1. **工作台的 SQLite / 领域模型是唯一真相源**。Agent **禁止**读取或写入 SQLite、Session 数据库或审计表；Agent 只读取导出的 Review Package，只写入指定的结果文件与目标 Version 目录。
2. **版本隔离**：`source_version` / Original / BaseSnapshot 只读；Agent **只能修改 `target_version`**。修改结果由工作台导入后生成新 Version（见 `docs/DECISIONS.md` D-008）。
3. **人工权威**：Agent 结果**永远不能**设置 `Resolved`、`Approved` 或 `human_decision`；批注只能在人工确认修改结果后进入 `resolved`（spec §8.3、§10）。Agent 的回复不是 verdict（见 `docs/research/04-diffie-rs.md`：diffie-rs 中只有人类 Resolve，Agent 回复只是对话）。
4. **严格校验、全部或全不**：导入前完成 schema、ID 引用、路径安全、版本范围、测试记录与状态权限校验；任何一条失败则整体拒绝，不产生部分版本、部分状态或部分审计。
5. **幂等**：以 `(package_id, result_hash)` 为键，同一结果重复导入不产生重复版本或重复审计。
6. **可审计**：导出包、修改计划、Agent 结果与导入记录保存来源与哈希；Agent 的测试报告默认标记为“Agent 报告”，除非由工作台重新执行或人工确认。
7. **抗不可信输入**：Agent 及其生成的 CLI/Tool 输出视为不可信数据；路径、保留名、符号链接、schema 均按不可信输入校验。

---

## 2. 磁盘上的 Review Package 布局

导出目录位于工作台可配置的导出根目录下，包目录名 `<package-id>` 必须是安全 slug（`[A-Za-z0-9][A-Za-z0-9._-]*`，禁止 `..`、斜杠与 Windows 保留名）。

```text
review-package/
└── <package-id>/
    ├── manifest.json              ReviewPackage 文档（schema: rw.review-package/0.1）
    ├── plan.json                  ModificationPlan 文档（schema: rw.modification-plan/0.1）
    ├── prompt.md                  对 Agent 的 Copy Prompt（spec §9.2 渲染结果）
    ├── review.md                  Markdown 版 Review Package（人类可读导出）
    ├── context/
    │   ├── source/…               source_version 的只读文件副本（禁止 Agent 写入）
    │   ├── target/…               target_version 的物化工作文件（Agent 唯一可改代码的区域）
    │   └── excerpts/…             代码上下文摘录（Markdown/文本，只读）
    └── results/
        └── agent-result.json      Agent 返回的 AgentResult 文档（schema: rw.agent-result/0.1）
```

| 路径 | 所有者 | 读写权限 | 说明 |
|---|---|---|---|
| `manifest.json` | 工作台导出 | 只读 | Review Package 的机器可读主文档 |
| `plan.json` | 工作台导出（人工确认后） | 只读 | 修改前计划（spec §8.2）；`source_version`、`target_version`、`tasks` 必须与 `manifest.json` 一致 |
| `prompt.md` / `review.md` | 工作台导出 | 只读 | 供复制给 Agent / 人类阅读的渲染结果 |
| `context/source/**` | 工作台导出 | **只读** | 源版本文件，只用于参考与对照 |
| `context/excerpts/**` | 工作台导出 | **只读** | 上下文摘录（调用链、接口、架构、Diff 片段等） |
| `context/target/**` | 工作台导出，**Agent 可改** | **唯一可写的代码区域** | 目标版本物化文件；导入时与源版本比对生成新 Version |
| `results/agent-result.json` | **Agent 写入** | Agent 只能写结果文件 | 若需要多次尝试，可写 `results/<agent-id>-<attempt>.json`，但导入器按单次结果文件语义校验；推荐固定使用 `results/agent-result.json` 并由 Agent 覆盖后通知工作台 |

约束：

- 所有 JSON 文档均为 **UTF-8 无 BOM**；时间戳为 RFC 3339 UTC（例如 `2026-12-15T10:00:00Z`）；哈希写法为 `sha256:<64 位小写十六进制>`。
- 包内**所有路径字段**（`path`、`old_path`、`file`、`ref`、`modified_files` 等）都使用**相对路径 + `/` 分隔符**（POSIX 风格），并遵守第 7.3 节的路径安全规则。
- 不得在包内放置可执行文件或符号链接逃逸路径；导入时重新解析并确认所有路径位于允许根目录之内。
- 导出后工作台记录包目录的内容指纹；若人工在 Agent 工作期间修改了批注、评估或决策，旧包在导入时会被判为过期（见第 8.7 节）。

---

## 3. Schema 与版本化

每个 JSON 文档顶层**必须**包含 `"schema"` 字段，格式为 `rw.<文档类型>/<主版本>.<次版本>`：

| 文档类型 | `schema` 值 | 说明 |
|---|---|---|
| ReviewPackage | `rw.review-package/0.1` | `manifest.json`，内含嵌套的 Assessment / HumanDecision / Task 对象 |
| Assessment | `rw.assessment/0.1` | 评估文档；可单独导出，也可内嵌于 `manifest.json` 的 `assessments[]` |
| ModificationPlan | `rw.modification-plan/0.1` | `plan.json`（spec §8.2） |
| AgentResult | `rw.agent-result/0.1` | `results/agent-result.json`（spec §9.3 扩展） |

规则：

1. 导入器遇到未知 `schema` 或未知的主/次版本**必须**拒绝（`SCHEMA_UNSUPPORTED`）。
2. 次版本升级只允许增加可选字段；主版本升级才允许破坏性变更。v0.1 校验器采用严格模式：**未知字段必须被拒绝**（`additionalProperties: false`），避免 Agent 静默写入未定义的状态字段。
3. 缺失必填字段、类型错误、枚举值非法、数值越界、`null` 出现在不允许的位置，均拒绝导入（`SCHEMA_INVALID`）。
4. 本文中标注为“扩展字段”的字段不属于 spec §6.3 / §9.3 的最小示例，但属于 v0.1 协议的一部分，必须校验。

---

## 4. ReviewPackage（`manifest.json`）

### 4.1 字段

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `schema` | string | 是 | `rw.review-package/0.1` |
| `package_id` | string | 是 | 包唯一标识（安全 slug），与幂等键、目录名一致 |
| `created_at` | string | 是 | 导出时间（RFC 3339 UTC） |
| `session` | object | 是 | `id`、`title`、`authorization_policy`（`require_human_confirmation` 或受控的自动执行策略名称） |
| `base_snapshot` | object | 是 | Base Snapshot 引用：`snapshot_ref`、`kind`（`head` / `index` / `working_tree` / `untracked`）、`commit`（40 位十六进制 Git SHA；无提交时为 `null` 并需 `snapshot_ref` 唯一标识） |
| `source_version` | object | 是 | `id`、`label`、`path`（固定 `context/source`）、`read_only: true` |
| `target_version` | object | 是 | `id`、`label`、`path`（固定 `context/target`）、`writable: true`；必须不同于 `source_version.id`，且不得是 Original / BaseSnapshot |
| `files` | array | 是 | 涉及的文件及上下文摘录（见下表） |
| `annotations` | array | 是 | 人工批注及锚点（spec §5.2、§5.4） |
| `assessments` | array | 是 | 已有的有效 Assessment 文档（可为空）；每项带 `schema: rw.assessment/0.1` |
| `human_decisions` | array | 是 | 人工决策记录（可为空）；只有人工能产生 |
| `tasks` | array | 是 | 修改任务（与 `plan.json` 的 `tasks` 必须完全一致） |
| `constraints` | object | 是 | 修改约束（见 4.4） |

`files[]` 项：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `path` | string | 是 | 版本内相对路径（用于 context/source 与 context/target 下的相同相对位置） |
| `old_path` | string\|null | 是 | 重命名前的路径（无则 `null`） |
| `change_status` | string | 是 | `added` / `deleted` / `modified` / `renamed` / `unchanged` |
| `context_excerpts` | array | 是 | 上下文摘录列表，可为空；每项含 `description`、`ref`（相对包根的路径，必须位于 `context/` 下）、`line_ranges`（`[{start_line, end_line}]`） |

`annotations[]` 项：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `id` | string | 是 | 批注唯一 ID（如 `comment-001`） |
| `version_id` | string | 是 | 批注所属版本（`source_version.id` 或批注创建时的版本） |
| `file` | string | 是 | 相对路径，必须满足第 7.3 节路径规则 |
| `type` | string | 是 | `line` / `multi_line` / `selection` / `file` / `global` |
| `anchor` | object | 是 | `start_line`、`end_line`、`side`（`left` / `right`）、`selected_text`、`content_hash`、`context_hash`、`blob_hash`、可选 `origin_commit`、`snippet`；行号为 1 起始整数 |
| `comment` | string | 是 | 人工批注正文（可含中文、emoji） |
| `created_at` | string | 是 | 创建时间 |
| `author` | string | 否 | 人工作者标识（可选） |

`human_decisions[]` 项：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `comment_id` | string | 是 | 引用的批注 ID |
| `decision` | string | 是 | `agree` / `override` / `request_reassessment` / `defer` |
| `decided_by` | string | 是 | 固定为 `human`（校验器必须拒绝其他取值） |
| `decided_at` | string | 是 | 时间 |
| `note` | string | 否 | 人工说明 |
| `override` | object | 条件必填 | `decision = override` 时**必须**提供：`original_assessment_id`、`original_assessment`、`original_ai_reasoning`（原始 AI 理由原文/引用）、`human_rationale`、`acknowledged_risks`（字符串数组）、`final_instruction`（人工最终确认的要求）；后续可追加 `final_result_ref`（指向修改结果/审计记录） |

### 4.2 示例：`manifest.json`

```json
{
  "schema": "rw.review-package/0.1",
  "package_id": "pkg-20261215-0001",
  "created_at": "2026-12-15T10:00:00Z",
  "session": {
    "id": "session-001",
    "title": "网络请求与缓存并发 Review",
    "authorization_policy": "require_human_confirmation"
  },
  "base_snapshot": {
    "snapshot_ref": "base-001",
    "kind": "working_tree",
    "commit": "3f2a9c1d4e5b6a7c8d9e0f1a2b3c4d5e6f7a8b9c"
  },
  "source_version": {
    "id": "version-a",
    "label": "Version A",
    "path": "context/source",
    "read_only": true
  },
  "target_version": {
    "id": "version-a-2",
    "label": "Version A2",
    "path": "context/target",
    "writable": true
  },
  "files": [
    {
      "path": "src/network.rs",
      "old_path": null,
      "change_status": "modified",
      "context_excerpts": [
        {
          "description": "请求入口与 UI 线程调用链",
          "ref": "context/excerpts/network-callchain.md",
          "line_ranges": [
            { "start_line": 100, "end_line": 140 }
          ]
        }
      ]
    },
    {
      "path": "src/cache.rs",
      "old_path": null,
      "change_status": "modified",
      "context_excerpts": []
    }
  ],
  "annotations": [
    {
      "id": "comment-001",
      "version_id": "version-a",
      "file": "src/network.rs",
      "type": "multi_line",
      "anchor": {
        "start_line": 120,
        "end_line": 125,
        "side": "right",
        "selected_text": "async fn load_dashboard",
        "content_hash": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
        "context_hash": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
        "blob_hash": "sha256:3333333333333333333333333333333333333333333333333333333333333333",
        "origin_commit": "3f2a9c1d4e5b6a7c8d9e0f1a2b3c4d5e6f7a8b9c",
        "snippet": "pub async fn load_dashboard(ctx: &Ctx) -> Result<Dashboard>"
      },
      "comment": "这里应该使用同步调用，简化结果处理。",
      "created_at": "2026-12-15T09:30:00Z"
    },
    {
      "id": "comment-002",
      "version_id": "version-a",
      "file": "src/cache.rs",
      "type": "line",
      "anchor": {
        "start_line": 42,
        "end_line": 42,
        "side": "right",
        "selected_text": "let guard = self.inner.lock();",
        "content_hash": "sha256:4444444444444444444444444444444444444444444444444444444444444444",
        "context_hash": "sha256:5555555555555555555555555555555555555555555555555555555555555555",
        "blob_hash": "sha256:6666666666666666666666666666666666666666666666666666666666666666"
      },
      "comment": "删除这个锁，避免性能开销。",
      "created_at": "2026-12-15T09:35:00Z"
    }
  ],
  "assessments": [
    {
      "schema": "rw.assessment/0.1",
      "assessment_id": "assessment-001",
      "comment_id": "comment-001",
      "assessment": "partially_accepted",
      "confidence": 0.86,
      "intent": "简化网络请求结果处理逻辑",
      "reasoning_summary": "结果处理确实存在重复解析，但 load_dashboard 由 UI 线程调用，直接改为同步会阻塞界面；建议保留异步接口，只简化结果处理。",
      "evidence": [
        {
          "file": "src/network.rs",
          "start_line": 120,
          "end_line": 125,
          "description": "load_dashboard 以异步形式被 UI 事件循环调用并等待结果"
        },
        {
          "file": "src/network.rs",
          "start_line": 128,
          "end_line": 136,
          "description": "结果处理包含两段重复的解析逻辑"
        }
      ],
      "risks": [
        "在 UI 线程同步等待网络请求会导致界面卡顿"
      ],
      "alternative": "保留异步请求，调整结果处理方式并合并重复解析",
      "requires_human_decision": true,
      "planned_changes": [
        "保留 load_dashboard 的异步签名",
        "合并结果处理中的重复解析逻辑"
      ],
      "inferences": []
    },
    {
      "schema": "rw.assessment/0.1",
      "assessment_id": "assessment-002",
      "comment_id": "comment-002",
      "assessment": "rejected",
      "confidence": 0.9,
      "intent": "通过删除锁降低性能开销",
      "reasoning_summary": "该锁保护被多个工作线程访问的共享缓存状态；删除后并发写入可能产生数据竞争。目前没有性能分析证据表明锁竞争是瓶颈。",
      "evidence": [
        {
          "file": "src/cache.rs",
          "start_line": 42,
          "end_line": 42,
          "description": "缓存写入由 Mutex 保护"
        },
        {
          "file": "src/cache.rs",
          "start_line": 12,
          "end_line": 18,
          "description": "多个后台工作线程共享同一 Cache 实例并并发写入"
        }
      ],
      "risks": [
        "删除锁可能导致数据竞争与缓存损坏"
      ],
      "alternative": "先使用性能分析确认是否存在锁竞争，再考虑缩小锁粒度或分片",
      "requires_human_decision": true,
      "inferences": [
        {
          "statement": "锁竞争可能是当前性能瓶颈",
          "basis": "批注提出的性能担忧，但缺少 profiling 数据",
          "verified": false
        }
      ]
    }
  ],
  "human_decisions": [
    {
      "comment_id": "comment-001",
      "decision": "override",
      "decided_by": "human",
      "decided_at": "2026-12-15T09:50:00Z",
      "note": "调用方迁移后已运行在后台线程，按原始批注改为同步调用，同时保留结果处理简化。",
      "override": {
        "original_assessment_id": "assessment-001",
        "original_assessment": "partially_accepted",
        "original_ai_reasoning": "结果处理确实存在重复解析，但 load_dashboard 由 UI 线程调用，直接改为同步会阻塞界面；建议保留异步接口，只简化结果处理。",
        "human_rationale": "调用方已迁移到后台线程，不会阻塞 UI；要求按原始批注改为同步调用。",
        "acknowledged_risks": [
          "同步请求可能阻塞调用线程；若再次在 UI 线程调用需改回异步"
        ],
        "final_instruction": "将 load_dashboard 改为同步调用，同时简化结果处理逻辑。"
      }
    },
    {
      "comment_id": "comment-002",
      "decision": "agree",
      "decided_by": "human",
      "decided_at": "2026-12-15T09:55:00Z",
      "note": "接受 AI 的技术驳回，不删除锁。"
    }
  ],
  "tasks": [
    {
      "task_id": "task-001",
      "comment_id": "comment-001",
      "action": "modify",
      "description": "按人工 Override 的最终确认改为同步调用，并简化结果处理逻辑。"
    },
    {
      "task_id": "task-002",
      "comment_id": "comment-002",
      "action": "skip",
      "reason": "人工接受了 AI 的技术驳回，不修改。"
    }
  ],
  "constraints": {
    "writable_roots": ["context/target"],
    "read_only_roots": ["context/source", "context/excerpts"],
    "expected_result_path": "results/agent-result.json",
    "only_target_version_modifiable": true,
    "forbid_original_modification": true,
    "forbid_resolved_or_approval": true,
    "forbid_fabricated_tests": true,
    "preserve_code_style": true,
    "preserve_encoding_eol": true,
    "forbid_unrelated_changes": true,
    "notes": [
      "只修改目标版本中与 task 相关的代码。",
      "修改后提供实际执行的测试命令、退出码与输出摘要。"
    ]
  }
}
```

### 4.3 与 `plan.json` 的一致性

`manifest.json` 的 `tasks` 与 `plan.json` 的 `tasks` **必须深度相等**；`source_version.id`、`target_version.id` 必须分别等于 `plan.json` 的 `source_version`、`target_version`。不一致时拒绝导入（`PLAN_MISMATCH`）。导出包时由工作台从同一数据源生成两者，避免人工编辑造成漂移。

### 4.4 约束（`constraints`）

`constraints` 是给 Agent 的硬性修改约束，校验器/导入器必须执行：

- `only_target_version_modifiable` 必须为 `true`；`forbid_original_modification` 必须为 `true`；`forbid_resolved_or_approval` 必须为 `true`；`forbid_fabricated_tests` 必须为 `true`（若为 `false` 或缺失，拒绝该包）。
- `writable_roots` 必须只包含 `context/target`；`read_only_roots` 不得包含可写根。
- `expected_result_path` 必须是一个位于 `results/` 下的安全相对路径（默认 `results/agent-result.json`）。
- 其他约束（保持代码风格、保留编码与 EOL、不改无关代码、测试要求等）也应反映在 `prompt.md` 中。

---

## 5. Assessment 文档（`rw.assessment/0.1`）

字段基于 spec §6.3，并包含 v0.1 扩展字段。任何一条 `accepted` / `partially_accepted` / `rejected` 评估都必须遵守 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md) 第 5、6 节。

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `schema` | string | 是 | `rw.assessment/0.1` |
| `assessment_id` | string | 是 | 评估唯一 ID（同一批注可有多个历史评估，ID 不得重复） |
| `comment_id` | string | 是 | 必须引用包中已存在的批注 |
| `assessment` | string | 是 | `accepted` / `partially_accepted` / `rejected` / `need_clarification` |
| `confidence` | number | 是 | `0.0..=1.0`，仅表示模型自我评估，不代表客观概率 |
| `intent` | string | 是 | AI 理解的修改意图；不确定处必须标明 |
| `reasoning_summary` | string | 是 | 技术判断理由，须包含可复核依据 |
| `evidence` | array | 是 | `{file, start_line, end_line, description}`；`accepted` / `partially_accepted` / `rejected` 时必须非空 |
| `risks` | array of string | 是 | 潜在风险；无已知风险时为空数组 |
| `alternative` | string\|null | 是 | 替代方案；`rejected` 时必须回答问题，无方案时须在 `reasoning_summary` 中说明原因；`partially_accepted` 时必须为非空字符串 |
| `requires_human_decision` | boolean | 是 | 默认 `true`；仅 Session 明确预授权自动执行且结论为 `accepted` 时可为 `false`；`rejected` / `need_clarification` / `partially_accepted` 必须为 `true` |
| `planned_changes` | array of string | 条件必填 | `accepted` / `partially_accepted` 时必须非空 |
| `clarification_questions` | array of string | 条件必填 | `need_clarification` 时必须非空；其他结论省略或为空数组 |
| `inferences` | array of object | 否 | 推断列表：`{statement, basis, verified}`；任何推断必须显式标记，`verified` 默认 `false` |
| `relations` | array of object | 否 | 多批注关系：`{other_comment_id, relation, explanation}`；`relation` ∈ `duplicate` / `conflict` / `same_target` / `depends_on` / `affects` / `invalidates`；`other_comment_id` 必须引用包中另一条批注 |
| `assessor` | object | 否 | 评估来源信息（`kind`: `external_agent` / `fixed_case_provider` 等）；由导入器记录的实际来源为准，Agent 不得伪造 |

示例见 `manifest.json` 中的 `assessments[0]` / `assessments[1]`。独立导出时，Assessment 文档就是该对象本身（带 `schema` 字段）。校验规则（schema + 证据校验器）见 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md) 第 12 节。

---

## 6. ModificationPlan 文档（`plan.json`，spec §8.2）

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `schema` | string | 是 | `rw.modification-plan/0.1` |
| `plan_id` | string | 是 | 计划唯一 ID |
| `source_version` | string | 是 | 源版本 ID（必须与 manifest 一致） |
| `target_version` | string | 是 | 目标版本 ID（必须与 manifest 一致，且不等于 source / Original） |
| `confirmation` | object | 是 | `mode`（`human_confirmed` / `session_policy_authorized`）、`confirmed_by`（`human` 或 Session 策略标识）、`confirmed_at`；`human_confirmed` 时 `confirmed_by` 必须为 `human` |
| `tasks` | array | 是 | 任务列表（必须与 manifest 的 `tasks` 深度相等） |

`tasks[]` 项：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `task_id` | string | 是 | 任务唯一 ID |
| `comment_id` | string | 是 | 必须引用包中已存在的批注 |
| `action` | string | 是 | `modify` / `skip` / `clarify` |
| `description` | string | `modify` 时必填 | 修改说明（必须反映人工最终确认的指令，包括 Override） |
| `reason` | string | `skip` 时必填 | 跳过原因（例如人工接受 AI 驳回） |
| `question` | string | `clarify` 时必填 | 需要澄清的问题 |

规则：

- 只有人工确认计划（或 Session 明确授权自动执行，并在 `confirmation.mode = session_policy_authorized` 中记录）后，Agent 才可以开始修改；未确认的计划不得用于修改。
- 批注若为 `need_clarification` 或存在未解决冲突，不得在未获人工确认的情况下生成 `modify` 任务。
- `skip` 任务不得出现在 AgentResult 的 `modified_files` 中。

### 6.1 示例：`plan.json`

```json
{
  "schema": "rw.modification-plan/0.1",
  "plan_id": "plan-001",
  "source_version": "version-a",
  "target_version": "version-a-2",
  "confirmation": {
    "mode": "human_confirmed",
    "confirmed_by": "human",
    "confirmed_at": "2026-12-15T09:58:00Z"
  },
  "tasks": [
    {
      "task_id": "task-001",
      "comment_id": "comment-001",
      "action": "modify",
      "description": "按人工 Override 的最终确认改为同步调用，并简化结果处理逻辑。"
    },
    {
      "task_id": "task-002",
      "comment_id": "comment-002",
      "action": "skip",
      "reason": "人工接受了 AI 的技术驳回，不修改。"
    }
  ]
}
```

---

## 7. AgentResult 文档（`results/agent-result.json`，spec §9.3 扩展）

Agent 在 `context/target` 中完成修改后，把结果写入 `constraints.expected_result_path`（默认 `results/agent-result.json`）。

### 7.1 字段

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `schema` | string | 是 | `rw.agent-result/0.1` |
| `package_id` | string | 是 | 必须等于 manifest 的 `package_id` |
| `session_id` | string | 是 | 必须等于 manifest 的 `session.id` |
| `source_version` | string | 是 | 必须等于 manifest 的 `source_version.id` |
| `new_version` | string | 是 | 必须等于 manifest 的 `target_version.id`（Agent 不得自造版本 ID） |
| `agent` | object | 否 | `{name, session}` 等 Agent 自述信息；仅作记录，不能影响状态 |
| `changes` | array | 是 | 对每条任务/批注的处理结果（见下表） |
| `modified_files` | array of string | 是 | 实际修改的文件相对路径列表；必须与 `context/target` 中相对源版本的真实改动集合一致 |
| `tests` | array | 是 | **实际执行过**的测试/检查记录；未执行任何测试时为空数组且必须在 `notes` 说明原因（见第 7.4 节） |
| `unresolved_comments` | array | 是 | 未解决事项；每项 `{comment_id, reason}`，`comment_id` 必须引用包中批注 |
| `notes` | string | 否 | 其他说明；`tests` 为空时必填 |

`changes[]` 项：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `comment_id` | string | 是 | 必须引用包中已存在的批注 |
| `status` | string | 是 | 仅允许 `modified` / `skipped` / `unresolved`；**禁止** `resolved`、`approved` 或任何等效状态 |
| `description` | string | 是 | 实际做了什么，或为什么未修改；`modified` 时必须说明实际变更 |
| `files` | array of string | 否 | 该批注涉及的已修改文件（必须 ⊆ `modified_files`） |

同一 `comment_id` 在 `changes` 中至多出现一次；`unresolved_comments` 中的 `comment_id` 不得重复，且应同时出现在 `changes` 中（`status: unresolved`）或对于非批注阻塞在 `notes` 中说明。`modified_files` 中每个路径必须满足第 7.3 节路径规则，且不得包含任何只读区或禁止区路径。

### 7.2 示例：`agent-result.json`

```json
{
  "schema": "rw.agent-result/0.1",
  "package_id": "pkg-20261215-0001",
  "session_id": "session-001",
  "source_version": "version-a",
  "new_version": "version-a-2",
  "agent": {
    "name": "external-review-agent",
    "session": "agent-session-7f3a"
  },
  "changes": [
    {
      "comment_id": "comment-001",
      "status": "modified",
      "description": "按人工最终确认将 load_dashboard 改为同步调用，并合并重复的结果解析逻辑。",
      "files": ["src/network.rs"]
    },
    {
      "comment_id": "comment-002",
      "status": "skipped",
      "description": "人工接受了 AI 的技术驳回，未修改缓存锁。"
    }
  ],
  "modified_files": ["src/network.rs"],
  "tests": [
    {
      "command": "cargo test -p network",
      "status": "passed",
      "exit_code": 0,
      "output_summary": "12 passed; 0 failed; 0 ignored",
      "executed_at": "2026-12-15T12:34:56Z"
    },
    {
      "command": "cargo clippy -p network --all-targets -- -D warnings",
      "status": "passed",
      "exit_code": 0,
      "output_summary": "Finished `dev` profile; no warnings",
      "executed_at": "2026-12-15T12:35:20Z"
    }
  ],
  "unresolved_comments": [],
  "notes": "所有修改仅位于 context/target/src/network.rs；未触碰源版本与只读区域。"
}
```

### 7.3 路径安全规则（所有文档中的路径字段）

校验器必须对每个路径**独立**执行以下检查，任何一项失败即拒绝（`UNSAFE_PATH`）：

1. 类型为非空字符串，UTF-8，不含 NUL 或控制字符（U+0000–U+001F、U+007F）；
2. 必须使用 `/` 作为唯一分隔符；**禁止**出现 `\`；
3. **必须是相对路径**：禁止以 `/` 开头、禁止 Windows 盘符前缀（`C:` 等）、禁止 UNC 形式（`\\server\share`、`//server/share`）、禁止扩展长度/设备路径（`\\?\...`、`\\.\...`）；
4. **禁止遍历**：任何路径段不得为 `.` 或 `..`；不得有空的路径段（例如 `a//b`）或以斜杠结尾；
5. **禁止 ADS**：任何路径段不得包含 `:`（拒绝 `file.txt:stream`、`file:$DATA` 等）；
6. **禁止 Windows 保留设备名**：任何路径段（忽略大小写、忽略首个 `.` 之后的后缀、忽略结尾的空格与点）不得为 `CON`、`PRN`、`AUX`、`NUL`、`COM1`–`COM9`、`LPT1`–`LPT9`、`CONIN$`、`CONOUT$`；
7. **禁止 Windows 非法/别名形式**：路径段不得包含 `< > " | ? *`，不得以点或空格结尾；
8. 解析到包目录后，规范化（canonicalize）结果必须仍位于预期根目录之内（`context/source`、`context/target`、`context/excerpts`、`results` 等各自允许的根），不得通过符号链接 / junction / reparse point 逃逸；拒绝指向包外的符号链接；
9. 语义范围校验：
   - 证据或上下文引用路径必须存在于被评估版本上下文或对应 `context/` 目录中；
   - `context_excerpts[].ref` 必须位于 `context/` 下且为只读；
   - `modified_files` 与 `context/target` 下的实际改动必须位于目标版本内；
   - 批注、评估、决策、任务中的路径不得指向只读区以外的内容。

### 7.4 测试记录规则（禁止伪造）

1. `tests[]` **只允许记录实际执行过的命令**。每项必须包含：`command`（非空字符串）、`status`（`passed` 或 `failed`）、`exit_code`（整数）、`output_summary`（非空字符串）；`executed_at` 可选。校验规则：`status = passed` 当且仅当 `exit_code == 0`；`failed` 时 `exit_code != 0`。
2. 校验器**必须拒绝**没有 `exit_code`、`exit_code` 为 `null`、或状态与退出码矛盾的记录（`TEST_NOT_EXECUTED` / `TEST_INVALID`）；v0.1 不定义 `not_run` / `skipped` 的 tests 项——未运行的测试不得出现在 `tests` 中。
3. `tests` 为空数组仅表示“未执行任何测试”，此时 `notes` 必须说明原因；Agent **禁止**在 `notes`、`description` 或任何字段中声称未执行的测试已通过。
4. 工作台导入时应保留测试记录为“Agent 报告”的原始声明，直到工作台重新执行该命令（需人工授权）或人工确认；Agent 的测试报告**不能**作为 Review Approval 或 Resolved 的依据。
5. 导入器**禁止**自动执行 Agent 提交的任意命令；如提供“复跑测试”功能，必须由人工触发或受控沙箱执行，并记录真实退出码与输出。

### 7.5 状态权限规则

1. AgentResult 中**禁止**出现 `human_decision`、`approval`、`review_approval`、`implementation_status`、`resolved`、`approved` 等字段，也**禁止**在 `changes[].status` 中使用 `resolved` / `approved`；校验器必须拒绝（`FORBIDDEN_STATE_CHANGE`）。
2. 导入 AgentResult 最多把对应的 `implementation_status` 从 `not_started`/`in_progress` 推进到 `implemented`（并附带 Agent 报告的测试记录）；**禁止**推进到 `verified`、`resolved`，**禁止**修改 `human_decision` 或 Review Approval。
3. 批注进入 `resolved` 必须由人工在查看 Diff 与测试记录后显式确认（spec §8.3）；Approval 必须由人工单独操作（spec §10）。

### 7.6 版本一致性规则

1. `new_version` 必须等于包的 `target_version.id`；`target_version.id` 不得等于 `source_version.id`，也不得是 Original / BaseSnapshot。
2. 导入时工作台把 `context/target` 与 `context/source` 逐文件比较（使用真实字节/文本 Diff 引擎，不做猜测）：
   - 实际发生变化（新增/修改/删除/重命名）的文件路径集合必须等于 `modified_files` 集合，否则拒绝（`MODIFIED_FILES_MISMATCH`）；
   - 任何改动不得发生在目标版本之外；若发现只读区或包外文件被改，拒绝（`TARGET_VIOLATION`）；
   - 文件编码 / BOM / EOL 的变化须被检测并记录；若违反 `preserve_encoding_eol` 约束，拒绝或要求人工确认（v0.1 默认拒绝，`ENCODING_EOL_RULE`）。
3. 修改只有在计划已获人工确认（或 Session 明确授权）且与新 Version 关联后才生成新 Version；生成新 Version 后旧 Version 保留，批注状态按四条独立轴更新（见 `docs/AI-REVIEW-POLICY.md` 第 11 节）。

---

## 8. 人工可读与提示词渲染

### 8.1 `prompt.md`（Copy Prompt，spec §9.2）

“Copy Prompt”导出的内容与 `prompt.md` **逐字节相同**。`prompt.md` 包含：

1. spec §9.2 规定的固定中文提示词正文（原文如下）；
2. 本次 Review 的事实信息：`package_id`、Session ID、Base Snapshot 引用、Source Version / Target Version、导出时间；
3. 修改约束摘要（只写 `context/target`、不改 Original / 无关代码、保留代码风格与编码 EOL、不伪造测试、只输出结构化结果）；
4. 按文件分组的批注列表，使用 8.3 节的编译器风格位置头部，附批注原文、锚点片段、AI 评估摘要（含证据位置与风险）、人工决策（Override 必须展示最终指令与已确认风险）以及对应 `task`；
5. 输出说明：把修改写入 `context/target`，把结构化结果写入 `results/agent-result.json`（`schema: rw.agent-result/0.1`），说明不得设置 Resolved / Approved。

固定提示词正文（spec §9.2 原文）：

```text
你需要处理一个代码 Review Session。

目标：
根据人工批注和已经确认的 AI 技术评估修改代码。

注意：

1. 人工批注不一定完全正确。
2. AI 技术评估中被人工接受的驳回意见，不需要执行原始批注。
3. 对人工 Override 的意见必须按最终确认内容执行。
4. 不允许修改无关代码。
5. 不允许覆盖 Original。
6. 所有修改写入指定目标 Version。
7. 保留现有代码风格。
8. 修改完成后说明实际变更。
9. 不要伪造测试结果。
10. 输出结构化修改记录。

完成后提供：
- 修改文件列表。
- 对应批注 ID。
- 修改说明。
- 测试结果。
- 未处理事项。
- 新版本标识。
```

### 8.2 `review.md`（Markdown 导出）

`review.md` 供人类阅读与存档，至少包含以下章节：

1. 概要：Session、Base Snapshot、Source / Target Version、Package ID、生成时间；
2. 文件与上下文摘录索引；
3. 逐文件批注列表（使用 8.3 节头部、批注原文、锚点片段）；
4. 每条批注的 AI 技术评估（结论、置信度、意图、理由、证据、风险、替代方案、推断）；
5. 人工决策与 Override 审计（含原 AI 驳回理由、人工决定、确认风险、最终指令）；
6. 修改计划（任务表、确认方式与时间）；
7. 约束；
8. 追问/未解决事项（如有）。

### 8.3 编译器风格位置头部（借鉴 diffie-rs）

采纳 diffie-rs 的编译器风格头部（见 `docs/research/04-diffie-rs.md` 与 `docs/DECISIONS.md` D-015），便于 Agent 与人类快速解析位置：

```text
<path>:<start_line>-<end_line> at <short_commit> #<short_id>
```

规则：

- 单行批注：`path:line at short_commit #short_id`（或 `path:start-end` 且 `start == end`，二选一由导出器固定，不混用）；
- 文件级 / 全局批注：`path`（全局批注用 `(global)`）`at short_commit #short_id`；
- `<short_commit>` 为 Base Snapshot 或批注 `origin_commit` 的缩写（建议 7–12 位；无 commit 时写 `base:<snapshot_ref>`）；
- `<short_id>` 为批注 ID 的唯一短前缀（建议 8 位；冲突时取更长前缀或完整 ID）；
- `start_line` / `end_line` 为 1 起始行号，与 `anchor.start_line` / `anchor.end_line` 一致。

示例：

```text
src/network.rs:120-125 at 3f2a9c1d #comment-001
src/cache.rs:42 at 3f2a9c1d #comment-002
```

`prompt.md` 与 `review.md` 中的位置头部只是展示形式；校验以 JSON 中的结构化字段为准。

---

## 9. 校验规则汇总

### 9.1 Schema 与格式

1. 每个 JSON 文档必须声明支持的 `schema`（第 3 节），UTF-8 无 BOM；禁止未知字段、缺失必填字段、错误类型、非法枚举与越界数值。
2. 条件必填必须满足：Assessment 的 `clarification_questions` / `planned_changes` / `alternative`；HumanDecision 的 `override` 子对象；Task 的 `description` / `reason` / `question`；AgentResult 的 `notes`（当 `tests` 为空时）等。
3. 时间戳必须为合法 RFC 3339 时间；哈希字段必须符合 `sha256:<64 hex>`（若提供）；ID 必须为安全字符串。

### 9.2 ID 存在性与唯一性

1. `package_id`、`assessment_id`、`plan_id`、`task_id`、批注 `id` 在各范围内必须唯一；重复 ID 拒绝（`DUPLICATE_ID`）。
2. 所有引用必须解析到包内已存在的对象：
   - `assessments[].comment_id`、`human_decisions[].comment_id`、`tasks[].comment_id`、`changes[].comment_id`、`unresolved_comments[].comment_id`、`relations[].other_comment_id` 必须引用 `annotations[].id`；
   - `human_decisions[].override.original_assessment_id` 必须引用 `assessments[].assessment_id` 且该评估属于同一批注；
   - `changes[].files[]` 必须 ⊆ `modified_files`；
   - `tasks` 与 `plan.json` 的一致性。
3. 未知或重复 `comment_id`、未知 ID 引用一律拒绝（`UNKNOWN_ID`），不产生部分导入。

### 9.3 路径与写入范围

1. 所有路径字段必须通过第 7.3 节检查（相对、无遍历、无绝对 / UNC / 设备 / ADS / 保留名 / 符号链接逃逸）。
2. 只有目标版本 `context/target` 可以修改；`context/source`、`context/excerpts`、`manifest.json`、`plan.json`、`prompt.md`、`review.md` 只读；Agent 只能写入结果文件与 `context/target`。
3. `modified_files` 必须与目标版本相对源版本的实际改动一致；发现任何越界修改拒绝整个导入（`TARGET_VIOLATION`）。

### 9.4 状态权限

1. AgentResult 不得携带人工决策、Approval、Resolved 字段或取值；导入最多推进实现状态至 `implemented`（`FORBIDDEN_STATE_CHANGE`）。
2. 人工决策只能由人工界面动作产生；`decided_by` 必须为 `human`；评估/Agent 导入不得修改 `human_decision` 或 Review Approval。
3. 四条独立状态轴的合法转换按 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md) 第 11 节校验；非法转换拒绝（`ILLEGAL_STATE_TRANSITION`）。

### 9.5 测试记录

1. `tests` 中每一项必须是实际执行的记录：`command` 非空、`status` 与 `exit_code` 一致、`output_summary` 非空；未执行不得记入（`TEST_NOT_EXECUTED` / `TEST_INVALID`）。
2. `tests` 为空时必须由 `notes` 说明；不得在任何字段中声称未执行的测试已通过。
3. 导入器不得自动执行 Agent 提供的命令；保留 Agent 报告来源标记，不能把 Agent 测试声明当作 Approval 条件。

### 9.6 幂等导入

1. 导入键为 `(package_id, result_hash)`，其中 `result_hash` 是 AgentResult 的**规范化 JSON**（UTF-8、对象键按字典序排序、无多余空白、无 BOM）的 SHA-256 十六进制摘要。
2. 同一键重复导入时：
   - 必须重新执行校验（或验证存档校验结果），返回与首次相同的结果摘要，并标记 `deduplicated: true`；
   - **禁止**生成第二个 Version、重复追加审计记录或重复改变状态。
3. 同一 `package_id` 但 `result_hash` 不同的结果视为新的提交，仍须完整校验；若其对应的包/批注/锚点已经变化（内容哈希、任务或人工决策与导出时不一致），拒绝为过期提交（`STALE_PACKAGE`），不得覆盖较新状态。
4. 导入记录至少保存：`package_id`、`result_hash`、导入时间、Agent 来源信息（如有）、校验结果、创建/关联的 Version、以及被拒绝时的错误列表。

### 9.7 原子性与错误报告

1. 导入是**全有或全无**事务：先完成全部校验（schema、ID、路径、版本、状态、测试、哈希），全部通过后才写入 Version、更新实现状态与追加审计；任一失败不产生任何状态变化。
2. 失败结果必须返回结构化错误列表：`code`、`path`（JSON 指针或包内路径，如有）、`message`；至少支持以下错误码：

| 错误码 | 含义 |
|---|---|
| `SCHEMA_UNSUPPORTED` | 未知 `schema` 或版本 |
| `SCHEMA_INVALID` | 字段缺失、类型错误、枚举/数值非法、未知字段 |
| `DUPLICATE_ID` / `UNKNOWN_ID` | ID 重复 / 引用不存在 |
| `UNSAFE_PATH` | 路径命中绝对 / UNC / 设备 / ADS / 遍历 / 保留名 / 符号链接逃逸等规则 |
| `PLAN_MISMATCH` | `plan.json` 与 manifest 不一致 |
| `TARGET_VIOLATION` | 修改目标版本之外的内容 / 修改只读区 |
| `MODIFIED_FILES_MISMATCH` | `modified_files` 与实际 Diff 不一致 |
| `ENCODING_EOL_RULE` | 违反编码 / BOM / EOL 保留约束 |
| `FORBIDDEN_STATE_CHANGE` | 试图设置 Resolved / Approved / 人工决策等 |
| `ILLEGAL_STATE_TRANSITION` | 违反四条状态轴的合法转换 |
| `TEST_NOT_EXECUTED` / `TEST_INVALID` | 测试记录未执行或矛盾 |
| `STALE_PACKAGE` | 包或批注自导出后已变化 |
| `IO_ERROR` | 读取包 / 结果文件失败 |

3. 错误信息不得回显大段不可信文件内容；路径与 JSON 指针用于定位。

### 9.8 导入流程（Phase 6 实现）

1. 读取 `manifest.json` 与 `plan.json`，校验 schema 与一致性；
2. 校验所有 ID 引用、锚点与上下文路径；
3. 读取 `results/agent-result.json`，校验 schema、版本匹配、路径安全与测试记录；
4. 计算规范化 `result_hash`，检查 `(package_id, result_hash)` 幂等记录与包是否过期；
5. 比较 `context/source` 与 `context/target` 的真实 Diff，校验 `modified_files`、编码 / EOL 规则与只读区未被改动；
6. 全部通过后：创建新 Version（私有快照与物化目录，见 `docs/DECISIONS.md` D-008）、关联批注与任务、把对应实现状态推进至 `implemented`（附带 Agent 报告的测试，标记来源为 Agent）、追加审计；**不**修改 `human_decision`、**不**设置 `resolved` 或 `approved`；
7. 返回导入摘要：新 Version ID、修改文件、关联批注、Agent 报告测试、未解决事项、需要人工确认的事项（批注解决、验证与 Approval）。

---

## 10. 安全与信任边界

1. **Agent 输出不可信**：不得把 Agent 返回的任何字符串直接当作文件路径、命令或状态值使用；路径必须按 7.3 节校验，命令只记录不自动执行，状态只按固定枚举与状态机转换。
2. **工作区隔离**：导出包与目标版本位于工作台管理的目录；Agent 不得访问用户真实仓库或其他 Version（仅 `context/source` 只读副本与 `context/target` 可写副本被导出）。Phase 3 的私有快照与物化机制见 `docs/ARCHITECTURE.md` 与 `docs/DECISIONS.md` D-008。
3. **不泄露敏感信息**：导出包只包含任务所需的文件与上下文摘录；不包含 SQLite、凭据或无关文件。
4. **人工确认门禁**：计划确认、Agent Result 导入后的批注解决与最终 Approval 是三个独立的人工门禁；任何自动化都不得绕过。

---

## 11. 与后续接口的关系

- 后续 CLI、MCP、本地 IPC 应发送/接收与本文相同的 JSON 文档（`ReviewPackage`、`Assessment`、`ModificationPlan`、`AgentResult`），通过网络/管道传输时保持 schema 与校验规则一致；
- 第一版先把文件协议做稳定（spec §9.3），不直接控制外部 Agent CLI；
- 与评估规则的所有交互以 [docs/AI-REVIEW-POLICY.md](AI-REVIEW-POLICY.md) 为准；“Agent 回复/结果永远不设置 Resolved 或 Approved”是硬约束。

---

## 12. 待 Phase 6 定稿的事项

- ReviewPackage / Assessment / ModificationPlan / AgentResult 的正式 JSON Schema 文件与 JSON Schema 校验库选型；
- `result_hash` 规范化算法的确切实现与测试向量（建议采用 RFC 8785 JCS 或本文定义的确定性规范化形式并在文档中固定）；
- 导出包的目录位置、生命周期与清理策略；多次尝试结果文件的命名与选择规则；
- `context/source` / `context/target` 对大文件、二进制文件、重命名与删除的文件物化规则；
- 复跑测试的执行环境与沙箱策略（默认不自动执行 Agent 提供的命令）；
- 与 Phase 5 评估校验器共享的证据校验与状态轴校验代码边界（`rw-ai-review` / `rw-agent-bridge` / `rw-annotation` / `rw-core`）；
- UI 中的导入预览、错误呈现与人工确认流程。

Phase 6 完成后应删除“草案”标记，并将本文件与实现、JSON Schema 和测试保持同步。
