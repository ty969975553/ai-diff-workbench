# Agent Prompt（pkg-01a27b27-68db-71d3-bdd2-e301e838b32d）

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

---

## 本次 Review 信息

- Package ID: `pkg-01a27b27-68db-71d3-bdd2-e301e838b32d`
- Package 类型: `modification`（修改代码）
- Session: `01a27b25-ec19-738b-a932-5cd5dda5df4c`（Agent 闭环验收）
- Base Snapshot（Original，只读）: `a4c051f1e51fed6939124252174e98d0087bad41`；commit: d0c352299b048ef09cbe3f44595ee30d90e050c5；branch: main
- Source Version: `01a27b26-1d10-768e-8004-51292d783eae`（标签 `A2`；快照 `4f0149d5e833efc37350f7ae33d7aa870c9a1a72`）
- Target Version: `01a27b27-564b-72b5-ad3e-5fa88d59bb02`（标签 `A3`；快照 `4f0149d5e833efc37350f7ae33d7aa870c9a1a72`）
- 目标工作目录（唯一可修改的代码目录）: `C:\Users\tengyang\AppData\Local\Temp\rw-p37-p6-agent-loop-e690f6ab\data\versions\01a27b25-ec19-738b-a932-5cd5dda5df4c\A3`
- 结构化结果路径（包内相对路径）: `results/agent-result.json`
- 导出时间: 2026-12-15T19:21:50.043Z

## 修改约束

- 只修改指定目标版本/工作目录：是
- 禁止修改 Original / BaseSnapshot：是
- 禁止设置 Resolved / Approved / 人工决策：是
- 禁止伪造测试结果：是
- 保留现有代码风格：是
- 保留编码 / BOM / 换行符：是
- 禁止无关代码修改：是
- 唯一可写目录：`C:\Users\tengyang\AppData\Local\Temp\rw-p37-p6-agent-loop-e690f6ab\data\versions\01a27b25-ec19-738b-a932-5cd5dda5df4c\A3`
- 结构化结果路径：`results/agent-result.json`
- 说明：只修改目标版本工作目录中与任务相关的文件，不得修改无关代码。
- 说明：修改后提供实际执行的测试命令、退出码 exit_code 与输出摘要。
- 说明：禁止设置 Resolved、Approved 或任何人工作出决策的字段。

- 只修改目标版本工作目录（constraints.writable_directory）中与任务相关的文件，不得修改无关代码。
- 禁止修改 Original、BaseSnapshot、源版本或只读上下文。
- 禁止覆盖或合并人工批注；禁止设置 Resolved、Approved 或 human_decision 等人工状态。
- 每个批注的 action 必须按计划执行：modify 按任务说明修改；skip 不修改并说明原因；clarify 不修改并提出说明。
- 保留现有代码风格、编码、BOM 与换行符，所有修改必须可以经 Diff 审查。
- tests 只记录实际执行过的命令，必须包含 command、exit_code 与 output_summary；禁止伪造测试结果。
- 结构化结果写入 results/agent-result.json，new_version 必须等于目标版本 ID。

## 修改任务列表

### 任务 1: `modify` — 批注 `01a27b26-7151-735c-a23d-03377f935fba`

- 任务说明：为 compute 的新初始参数补充单元测试，并在注释中说明计价规则。
- 执行要求：按任务说明修改目标工作目录中的代码，并在结果中记录 `modified`。
- 上下文文件：`context/01a27b26-7151-735c-a23d-03377f935fba.md`
- 位置头部：src/main.rs:3 at d0c35229 #01a27b26-7151-735c-a23d-03377f935fba
- 目标：行级批注：`src/main.rs`:3
- 批注正文：

> 请为 compute 增加边界说明并保留乘法实现。

- 锚点：`src/main.rs` 第 3–3 行（原始行 3），side=version
- 选中文本：
```text
    let total = compute(20);
```
#### 评估 #0：`accepted`（置信度 0.91）
- 意图：为 compute 的新初始参数补充单元测试，并在注释中说明计价规则。
- 理由：批注指出第 3 行把初始总量改为 compute(20) 后缺少对应单元测试；该修改目标明确、不改变函数签名，补充测试即可覆盖新参数与计价规则，结论合理。
- 需要人工决策：是
- 证据：
  - `src/main.rs`:3–3（fact）：第 3 行把初始调用改为 compute(20)，新参数需要对应的单元测试覆盖。
  - `src/main.rs`:8–8（fact）：compute 通过 n * 3 计算倍数，测试应覆盖该计算规则的边界。
- 风险：新增测试会增加测试套件的维护成本
- 评估时间：2026-12-15T12:00:00Z；评估者：agent:p5-acceptance-agent
- 决策类型：`agree_with_ai`；决策人：human:Acceptance Bot；时间：2026-12-15T19:21:12.921Z
- 引用评估下标：0
- 人工接受 AI 的技术判断。

### 任务 2: `skip` — 批注 `01a27b26-9538-7324-90ef-dee8df2152c2`

- 任务说明：人工接受了 AI 的技术驳回
- 执行要求：不要修改代码；在结果中记录 `skipped` 并说明原因（人工接受了 AI 的技术驳回）。
- 上下文文件：`context/01a27b26-9538-7324-90ef-dee8df2152c2.md`
- 位置头部：src/main.rs:8 at d0c35229 #01a27b26-9538-7324-90ef-dee8df2152c2
- 目标：行级批注：`src/main.rs`:8
- 批注正文：

> 这里请改为 n * 4 并补充边界测试。

- 锚点：`src/main.rs` 第 8–8 行（原始行 8），side=version
- 选中文本：
```text
    n * 3
```
#### 评估 #0：`rejected`（置信度 0.88）
- 意图：用户希望删除第 8 行的乘法运算并直接返回固定值，以避免重复计算。
- 理由：批注基于错误的技术假设：compute 的乘法运算直接决定 total 的结果；若删除乘法并返回固定值，会改变函数语义并破坏调用方的计算逻辑。建议保留 n * 3 的实现并补充边界测试。
- 需要人工决策：是
- 证据：
  - `src/main.rs`:8–8（fact）：第 8 行通过 n * 3 计算倍数，该返回值直接用于 total。
  - `src/main.rs`:3–3（fact）：第 3 行 compute(20) 依赖 compute 的乘法结果计算 total。
- 风险：删除乘法会让 compute 返回固定值，导致 total 计算错误；调用方依赖 compute 随输入变化的语义，固定返回值会破坏现有功能
- 替代方案：保留 n * 3 的乘法实现，并补充边界测试覆盖。
- 评估时间：2026-12-15T12:02:00Z；评估者：agent:p5-acceptance-agent
- 决策类型：`agree_with_ai`；决策人：human:Acceptance Bot；时间：2026-12-15T19:21:29.397Z
- 引用评估下标：0
- 人工接受 AI 的技术判断。

## 输出要求（必须遵守）

1. 在目标工作目录 `C:\Users\tengyang\AppData\Local\Temp\rw-p37-p6-agent-loop-e690f6ab\data\versions\01a27b25-ec19-738b-a932-5cd5dda5df4c\A3` 中完成代码修改；禁止修改该目录之外的文件。
2. 把结构化结果写入 `results/agent-result.json`（UTF-8 无 BOM JSON 对象），顶层 `schema` 必须为 `rw.agent-result/v1`。
3. `changes[]` 每项包含 `annotation_id`（包内批注 UUID）、`status`（只能是 `modified` / `skipped` / `failed` / `needs_clarification`）、`description`，可选 `files`。同一批注只能出现一次。
4. 禁止在结果中出现 `resolved`、`approved`、`human_decision`、`approval`、`implementation_status` 等状态或字段；Agent 永远不能把批注标为 Resolved 或把代码标为 Approved。
5. `modified_files` 列出所有修改或删除的文件（包内相对路径、`/` 分隔、安全相对路径；必须真实存在于目标工作目录或列入 `deleted_files`）。`deleted_files` 列出被删除的文件。
6. `tests[]` 只记录实际执行过的命令，必须给出 `command`、`exit_code`、`output_summary`（可选 `status`: `passed`/`failed`、`executed_at`）；缺少 `command` 或 `exit_code` 会被记为未执行并标记。
7. `new_version` 必须等于目标版本 ID `01a27b27-564b-72b5-ad3e-5fa88d59bb02`。
8. 包内 `rw.review-package/v1` 清单只可读取；不要修改清单、计划、批注或上下文文件。

### 结果 JSON 示例

```json
{
  "schema": "rw.agent-result/v1",
  "package_id": "pkg-01a27b27-68db-71d3-bdd2-e301e838b32d",
  "session_id": "01a27b25-ec19-738b-a932-5cd5dda5df4c",
  "source_version": "01a27b26-1d10-768e-8004-51292d783eae",
  "new_version": "01a27b27-564b-72b5-ad3e-5fa88d59bb02",
  "agent": {
    "name": "external-review-agent",
    "run_id": "run-001"
  },
  "changes": [
    {
      "annotation_id": "01a27b26-7151-735c-a23d-03377f935fba",
      "status": "modified",
      "description": "说明针对该批注实际做了什么修改",
      "files": [
        "src/example.rs"
      ]
    }
  ],
  "modified_files": [
    "src/example.rs"
  ],
  "deleted_files": [],
  "tests": [
    {
      "command": "cargo test -p example",
      "status": "passed",
      "exit_code": 0,
      "output_summary": "12 passed; 0 failed"
    }
  ],
  "unresolved_items": [],
  "assessments": [],
  "notes": "所有修改仅位于目标工作目录；未触碰 Original 与只读文件。"
}
```

