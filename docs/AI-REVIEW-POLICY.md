# AI 技术评估与人工协商规范（AI-REVIEW-POLICY）

> **版本**：v0.2（Phase 5 定稿）  
> **状态**：Phase 5（AI 技术评估）已定稿，并与 `rw-ai-review` 实现、JSON Schema（`crates/ai-review/schema/assessment.schema.json`）、示例（`schema/assessment.example.json`）及固定评估案例集（`crates/ai-review/tests/fixtures/cases/`）同步。第一版不内置模型：评估来源为外部 Agent 文件协议（`docs/AGENT-PROTOCOL.md`，Phase 6 完善导入导出）或明确标注的固定案例提供者。  
> **依据**：需求规格 [docs/spec/ai-code-review-workbench-v2.0.md](spec/ai-code-review-workbench-v2.0.md) §1、§5、§6、§7、§10、§16、§20；协议细节见 [docs/AGENT-PROTOCOL.md](AGENT-PROTOCOL.md)；设计经验见 [docs/research/04-diffie-rs.md](research/04-diffie-rs.md)。

本文中的规范性用语：**必须** / **必须不**（同“**禁止**”）表示强制要求；“**应该**”表示推荐做法；“**可以**”表示允许的实现选择。本文定义的是产品规则：任何 AI 评估来源（外部 Agent 文件协议，或明确标注的固定案例提供者）以及人工决策、导入校验和 UI 都必须遵守。

---

## 1. 目的与适用范围

1. 本规范规定 AI 如何对人工批注进行技术合理性评估、如何与人工协商、如何记录人工 Override、如何维护批注关系与四条独立状态轴，以及如何验证评估质量。
2. 本规范适用于每一条人工批注（行级、多行、选区、文件级、全局）在执行修改之前的技术评估；也适用于 AI/Agent 对评估结果、修改计划与修改结果的返回内容。
3. 第一版**不内置 AI 模型**（spec §9）。评估可以来自外部 Agent 通过文件协议返回的结构化结果，或来自测试中**明确标注**的固定案例提供者；**禁止**把固定案例输出伪装成真实模型输出，**禁止**伪造模型响应或测试结果。

---

## 2. 核心原则（spec §1、§20）

以下原则是全部规则的根据，任何实现、提示词或评估结果都不得违反：

1. **人工批注不一定正确**。人工批注是需要经过技术评估的 Review 意见，不是强制执行的命令。
2. **AI 必须具备独立技术判断能力**。AI 必须先理解代码上下文，再判断批注是否合理。
3. **AI 可以有理有据地驳回人工建议**；但不能无依据反驳人工。
4. **AI 驳回不能删除批注**。驳回只是 AI Assessment 的结果，不等于批注被删除或关闭。
5. **人工拥有最终决策权**。最终代码是否通过（Review Approval）以及是否 Apply 必须由人工决定。
6. **AI 修改不能覆盖 Original**。所有修改只能在独立的目标 Version 中执行；A/B 版本必须隔离。
7. **所有修改与决策都能追溯**。评估、人工决定、Override、修改记录、测试记录必须可审计。
8. **所有最终落地操作必须经过人工批准**。

由此得到一条贯穿全系统的约束：**AI 的回复、评估结果与修改报告都只是意见或事实记录，不是裁决。只有人工能 Resolve 批注或 Approve 代码**（参见第 14 节 diffie-rs 经验）。

---

## 3. 角色与权限边界

| 行为 | 人工 | AI / Agent | 说明 |
|---|---|---|---|
| 提出问题、添加/修改批注、表达意图 | 必须由人工发起 | 禁止代替人工创建或改写批注 | 批注正文与锚点属于人工输入 |
| 技术评估（四种结论）、证据、风险、替代方案 | 可以查看、要求重评 | 仅有 AI 评估来源可以写入 | 评估结果独立存储，不等于人工决定 |
| 人工决策（接受 / Override / 要求重评 / 暂缓） | **只有人工** | 禁止写入、禁止推断为已同意 | `human_decision` 轴只接受人工动作 |
| 实现状态推进（修改、验证） | 可以触发、查看、要求返工 | 可以在目标版本内修改并报告实际结果 | 只能写到“已实现 / 待人工确认”，**禁止**置为 Resolved |
| 批注最终解决（Resolved） | **只有人工** | 禁止 | 修改结果经人工确认后才能 Resolved |
| Review Approval、Apply | **只有人工** | 禁止 | Approval 必须显式人工操作 |
| 合并 / 删除人工批注 | **只有人工** | 禁止合并、禁止删除；可以提出建议 | 多批注关系见第 10 节 |
| 修改 Original / BaseSnapshot / 源版本 | 禁止 | 禁止 | 只允许写目标 Version |

任何 AI 输出中若出现试图设置人工决策、Resolved、Approved 或合并/删除批注的字段或指令，校验器**必须**拒绝该输出并记录错误。

---

## 4. 评估前必须结合的上下文（spec §6.1）

AI **必须**结合以下信息评估一条批注，**禁止**只根据批注文字本身做判断：

1. 批注针对的代码（含锚点指向的版本、行范围与原文片段）；
2. 代码上下文（前后函数、相邻代码、相关注释）；
3. 当前函数与调用关系；
4. 项目现有架构与依赖规则；
5. 相关接口和类型定义；
6. 原始版本与修改版本的差异（Original / Base 与源版本的 Diff）；
7. 用户提出的修改意图（批注正文、人工说明与 Override 记录）；
8. 潜在副作用；
9. 项目现有代码规范；
10. 是否与其他批注冲突（重复、依赖、使失效等，见第 10 节）。

上述信息由 Review Package 的上下文导出提供（见 [docs/AGENT-PROTOCOL.md](AGENT-PROTOCOL.md)）。若必要上下文缺失、无法确定或锚点已失效（Stale），AI **必须**按第 8 节选择 `Need Clarification`，**禁止**用猜测填补上下文空白。

---

## 5. 四种评估结果：进入条件与必备输出

评估结果只能取四种主要结论之一（内部枚举值：`accepted`、`partially_accepted`、`rejected`、`need_clarification`），另加尚未评估的初始状态 `not_assessed`（见第 11.1 节）。

### 5.1 通用输出字段（spec §6.3）

每次评估**必须**输出以下字段（JSON 字段名与协议保持一致）：

| 字段 | 要求 |
|---|---|
| `comment_id` | 必须引用已存在的批注 ID |
| `assessment` | `accepted` / `partially_accepted` / `rejected` / `need_clarification` 之一 |
| `confidence` | 0.0–1.0 的数值，且**仅表示模型自我评估**（见第 6.1 节） |
| `intent` | AI 对人工修改意图的理解；含义不明确时**必须**如实标出不确定之处 |
| `reasoning_summary` | 技术判断的简要理由，必须说明结论依据 |
| `evidence` | 代码证据数组；每项含 `file`、`start_line`、`end_line`、`description`，必须能定位到实际存在的文件与代码行（见第 6.2 节）；可选 `kind`（`fact` / `inference`，省略时视为 `fact`，见第 12.3 节） |
| `risks` | 潜在风险数组；没有已知风险时为空数组，但必须经过评估（`rejected` 必须非空） |
| `alternative` | 替代方案；`rejected` 时必须明确“是否存在替代方案”，无替代方案时须显式说明原因（见第 12.3 节关键词），不得省略该问题 |
| `requires_human_decision` | 默认 `true`；仅当 Session 的授权策略明确允许自动执行且结论为 `accepted` 时可以为 `false`（spec §6.2 A）；其余结论必须为 `true` |

按结论条件性**必须**提供的附加字段：

- `need_clarification`：`clarification_questions`（非空的具体问题数组），且 `planned_changes` 必须为空或省略；
- `accepted` / `partially_accepted`：`planned_changes`（非空计划修改内容；`partially_accepted` 必须是替代方案对应的计划）；
- 所有结论：`inferences`（如有推断内容，逐条列出并标记是否已验证；见第 6.3 节）；
- 涉及多条批注关系：`relations`（见第 10 节）。

`rw-ai-review` 的严格解析器（`parse_assessment_document`）还接受两个可选扩展字段：`assessed_at`（RFC 3339 时间）与 `assessor`（核心 `Actor` 对象或来源声明 `{"kind":"external_agent"|"fixed_case_provider","name":"..."}`）；缺省时分别填充为 Unix 纪元与 `Agent("external-agent")`，实际审计来源与时间由导入方传入。`schema` 必须为 `rw.assessment/0.1`。详见第 12.3 节与第 16 节。

### 5.2 A. Accept（合理接受，`accepted`）

**进入条件（必须同时满足）**：

- 批注技术上合理；
- 不违反现有架构；
- 不会引入明显副作用；
- 修改目标明确。

**必备输出**：

- `intent`：说明理解的修改意图；
- `planned_changes`：给出计划修改内容；
- `evidence`：至少一条指向实际代码的证据，说明“为什么合理”及修改位置；
- `risks`：已评估的潜在风险（无则空数组）；
- `reasoning_summary`：说明满足上述四项条件的技术理由；
- `requires_human_decision`：按 5.1 规定。

**规定的 AI 行为**：

1. 说明修改意图与计划修改内容；
2. 等待人工确认后执行，或仅在 Session 已明确授权自动执行该批注时执行（spec §6.2 A）；
3. 修改完成后提供 Diff 与实际执行的测试结果（见第 6.4 节）。

若“问题存在但方案不够合理”，不得强行 Accept，应按 B 处理；若证据不足，按 D 处理。

### 5.3 B. Partially Accept（部分合理，`partially_accepted`）

**进入条件（必须同时满足）**：

- 批注指出的问题确实存在（须有证据）；
- 但建议的解决方式不够合理（须说明为什么不合理，或有更安全 / 更符合架构的方案）；
- 存在可描述的替代方案。

**必备输出**：

- `intent`：说明问题与实际意图；
- `reasoning_summary`：分别指出**合理部分**与**不合理部分**，并给出证据；
- `evidence`：至少一条定位实际代码的证据；
- `alternative`：必须给出替代方案（非空），并**明确说明与原始批注的区别**；
- `planned_changes`：按替代方案给出的计划修改内容；
- `risks`：替代方案与原始方案的风险；
- `requires_human_decision`：**必须为 `true`**（等待人工选择方案）。

示例（spec §6.2 B）：批注要求“把所有网络请求改成同步调用”；AI 指出请求响应处理确实存在不必要的复杂度，但不建议全部改为同步，因为会阻塞 UI 线程，建议保留异步接口、只简化结果处理逻辑。

### 5.4 C. Reject（技术驳回，`rejected`）

**进入条件（至少满足一项，且必须有证据支持）**：

- 批注基于错误的技术假设；
- 建议会导致明显 Bug；
- 与项目既有架构冲突；
- 会破坏现有功能；
- 会引入更严重的问题；
- 没有实际修改必要。

**必备输出（spec §6.2 C 的五项必须全部可回答）**：

1. **驳回原因**：`reasoning_summary` 必须明确说明驳回的技术原因；
2. **对应代码证据**：`evidence` **必须非空**并定位到实际文件与行；
3. **潜在风险**：`risks` 必须说明若按批注执行或保持现状的风险；
4. **可验证的技术依据**：`evidence` 与 `reasoning_summary` 必须给出可复核的依据（代码事实、类型/接口约束、调用链、可复现实验或测试等）；不能只是断言；
5. **是否存在替代方案**：`alternative` 必须明确给出替代方案，或在 `reasoning_summary` 中说明为何没有替代方案（不能遗漏该问题）。

同时必须有 `intent` 字段，体现先理解人工真正想解决的问题。

**重要规则（禁止）**：

- **禁止**无理由驳回；
- **禁止**仅以个人风格偏好驳回（见第 7 节 P-03）；
- **禁止**将 AI 猜测当作事实；
- 证据不足时**必须**标记 `Need Clarification`，**禁止**强行 Reject；
- 驳回**不等于**删除批注；
- 最终决定权仍属于人工。

若批注基于错误假设但仍指向一个真实问题，应优先考虑 `Partially Accept` 并给出替代方案，而不是简单 Reject。

### 5.5 D. Need Clarification（需要澄清，`need_clarification`）

**进入条件（至少满足一项）**：

- 批注含义不清晰；
- 修改目标存在多个解释；
- 缺少必要上下文；
- 用户的实际意图无法确定；
- 关键证据无法取得或锚点失效，无法在不猜测的情况下评估。

**必备输出**：

- `clarification_questions`：**必须非空**，每个问题必须具体、可回答，并说明需要什么信息以及为什么；
- `reasoning_summary`：说明歧义、冲突解释或缺失上下文是什么；
- `intent`：可以给出当前最佳理解，但**必须**标明不确定，**禁止**把猜测写成确定意图；
- `evidence`：可以引用造成歧义的代码位置或缺失上下文的锚点；若引用，必须满足第 6.2 节要求；
- `risks`：在澄清前不应执行任何修改；可以说明“若按某解释执行”的潜在风险，但必须标明是条件性推断；
- `alternative`：可以给出候选方案供人工澄清时选择，但**禁止**把某一候选当作已确认结论；
- `inferences`：任何对意图或上下文的假设都必须显式列为推断（见第 6.3 节）。

**规定的 AI 行为**：提出具体问题，**不擅自猜测**，**禁止**把“未回复 / 未澄清”当作同意、拒绝或默认结论；澄清前**禁止**进入修改执行。

### 5.6 四种结论速查

| 结论 | 主要进入条件 | 必备关键输出 |
|---|---|---|
| Accept | 技术合理、不违反架构、无明显副作用、目标明确（全部满足） | `intent`、`planned_changes`、非空 `evidence`、`risks` |
| Partially Accept | 问题存在，但方案不合理或有更安全/更符合架构的替代方案 | 合理与不合理部分、`alternative`（含与原批注区别）、非空 `evidence`、`planned_changes`、`requires_human_decision=true` |
| Reject | 错误假设 / 明显 Bug / 架构冲突 / 破坏功能 / 更严重问题 / 无修改必要（至少一项且有证据） | 驳回原因、非空 `evidence`、`risks`、可验证依据、`alternative` 或显式说明无替代 |
| Need Clarification | 含义不清 / 多解释 / 缺上下文 / 意图无法确定 / 证据不足 | 非空 `clarification_questions`、说明歧义或缺失、假设标为推断 |

---

## 6. 置信度、证据与事实/推断

### 6.1 置信度（`confidence`）

1. `confidence` **只是模型的自我评估**，不代表经过客观验证的概率，也**不是**证据。
2. `confidence` 必须在 0.0–1.0 之间；高置信度**不能**替代证据，低置信度本身**不能**作为 Reject 的唯一理由。
3. AI **必须**在需要时避免将 `confidence` 描述为“已验证”“事实概率”或“测试通过率”。
4. 若结论依赖无法验证的假设，**必须**降低结论强度（改为 `need_clarification`，或把相关内容明确列为推断与风险），而不是提高置信度。

### 6.2 证据必须满足的要求

1. **每条证据必须可定位**：`file` 是被评估版本中真实存在的相对路径；`start_line`、`end_line` 是 1 起始的行号，`start_line <= end_line`，且不得超过该文件行数；文件与行**必须实际存在**（由独立证据校验器验证）。
2. `description` 必须说明该位置代码证明了什么，且与代码内容一致，不能只写“相关代码”。
3. 对于 `accepted`、`partially_accepted`、`rejected`，`evidence` **必须至少包含一条**有效证据。对于 `need_clarification`，若引用代码位置也必须全部有效，并明确缺失的上下文。
4. 证据必须来自评估上下文包所包含的代码、Diff、类型定义、架构文档、配置或测试记录；**禁止**引用上下文之外的、未经验证的记忆或臆测行号。
5. **禁止**伪造文件路径、行号、代码片段、测试输出、性能数据或日志；引用测试必须有真实执行记录（命令、退出码、输出摘要）。
6. 证据锚定到批注对应版本；若批注锚点失效（Stale）导致无法确认位置，**必须**请求澄清或说明无法验证，**禁止**把批注绑定到错误代码上（见 spec §5.5 与 `docs/research/04-diffie-rs.md` 的经验）。

### 6.3 事实与推断必须分开

1. **事实**：可以直接从提供的代码、类型签名、配置、架构文档或已执行测试中观察到并经证据定位的陈述。
2. **推断**：对运行时行为、未提供的调用方、未来变化、性能、并发时序、人工真实意图等的假设。**推断必须显式标记为推断**（`inferences` 中逐条记录陈述、依据与是否已验证），**禁止**以“事实”语气陈述（例如把“可能会阻塞”写成“已经证明会阻塞”）。
3. 当结论依赖未验证的推断时，AI **必须**：
   - 在 `risks` 中如实说明不确定性；
   - 或把关键推断列为 `clarification_questions` 请求补充证据；
   - 或降低结论强度（例如从 Reject 改为 Need Clarification，或从 Accept 改为 Partially Accept 并给出可验证的替代步骤）。
4. “可验证的技术依据”可以包括尚未执行的验证方案（说明如何验证），但**禁止**声称该验证已经执行。

### 6.4 测试与验证记录

1. AI **禁止**伪造测试结果，**禁止**声称已经验证实际未执行的测试或命令。
2. 只有在命令实际执行后，才可以报告其结果；记录**必须**包含实际执行的命令、退出码（`exit_code`）与输出摘要（`output_summary`）。
3. 未执行的测试不得写成 `passed`；无法执行测试时应在 `tests: []` 中如实留空并在说明/未解决事项中记录原因，而不是编造结果。
4. 所有修改必须可以通过 Diff 审查；AI 修改成功不等于批注最终解决（见第 11.3 节）。

---

## 7. 禁止行为（必须 / 禁止）

| 编号 | 禁止 / 必须 |
|---|---|
| P-01 | **禁止**无条件服从人工批注：AI 必须独立判断并给出技术依据（spec §6.4）。 |
| P-02 | **禁止**为了展示智能而故意反驳人工；Reject 必须命中第 5.4 节的进入条件并有证据。 |
| P-03 | **禁止**仅仅因为不同意代码风格而驳回；必须区分技术错误、架构冲突与个人偏好。针对纯粹的风格偏好，必须依据项目现有规范或请求澄清，禁止编造技术风险作为驳回理由。 |
| P-04 | **禁止**把猜测、未经证实的推断当作事实陈述；推断必须按第 6.3 节显式标记。 |
| P-05 | **禁止**伪造测试结果，**禁止**声称已经验证实际未执行的测试（spec §6.4）。 |
| P-06 | **禁止**无理由驳回；**禁止**证据不足时强行 Reject，此时必须使用 Need Clarification。 |
| P-07 | AI 驳回**不等于**删除批注；禁止 AI 把批注标记为 Resolved、已关闭或 Approved。 |
| P-08 | **禁止**偷偷改变用户要求或人工 Override 后的最终指令；见第 9 节的 Override 规则。 |
| P-09 | **禁止**擅自合并或删除人工批注；AI 只能提出合并建议（spec §7.3）。 |
| P-10 | **禁止**修改 Original、源版本、无关代码或其他版本；AI 只能修改指定目标 Version，且所有修改必须可经 Diff 审查（spec §8.1）。 |
| P-11 | **禁止** AI/Agent 写入 `human_decision`、Review Approval 或 `resolved` 状态；禁止直接修改 SQLite / 真相源，只能通过受校验的文件协议返回结果。 |
| P-12 | **禁止**忽略其他批注的冲突、依赖或失效关系；必须在评估中分析并报告（第 10 节）。 |
| P-13 | **禁止**在缺少关键上下文时臆测并给出确定性结论；必须请求澄清（第 8 节）。 |
| P-14 | **禁止**虚构功能完成状态或证据；所有状态推进必须依据实际修改、实际执行结果与校验通过。 |

---

## 8. Need Clarification 优先于 Reject

1. 当**证据不足、必要上下文缺失、批注意图存在多个解释**，或无法在不猜测的情况下复核技术依据时，AI **必须**返回 `need_clarification`，**禁止**以“强行 Reject”代替。
2. `clarification_questions` 必须是具体、可操作的问题，例如指出需要查看的调用方、性能数据、目标平台约束或期望行为；禁止只写“信息不足”。
3. 在澄清完成前，**禁止**执行该批注的修改，也**禁止**把未澄清当作接受 AI 驳回或同意执行。
4. 人工回复澄清、补充说明或修改原始批注后，AI 应基于新上下文进行新一轮评估；旧评估保留在历史中，不得覆盖。
5. 只有在对批注含义有了足够依据后，AI 才可以给出 Accept / Partially Accept / Reject；澄清后的结论仍受本节与第 6 节证据要求约束。

---

## 9. 人工决策、解释与 Override

人工决策（`human_decision` 轴）**只有人工可以作出**。人工可以对 AI 评估采取以下动作（对应 spec §5.3 与 §7.1）：

| 人工动作 | 含义 | AI 后续行为 |
|---|---|---|
| 接受 AI 建议 / 接受 AI 驳回（Agree） | 人工同意 AI 的技术判断（包括接受其驳回，不修改） | 按 AI 方案（或人工确认的替代方案）执行；接受驳回则不执行该批注，但批注保留记录 |
| 坚持原始批注 / 强制要求执行（Override） | 人工不同意 AI 驳回或部分接受，坚持按自己的最终意图执行 | 按第 9.1 节 Override 规则执行 |
| 要求进一步解释 / 重新评估（Request Reassessment） | 人工要求 AI 补充解释或基于新上下文重评 | AI 给出新的解释/评估；人工决策在收到新评估后重新作出 |
| 修改原始批注 | 人工改写批注内容或锚点，形成新的批注修订 | 视为新的评估对象，生成新修订并重新评估；原始版本与历史保留（禁止删除式归档） |
| 暂不处理（Defer） | 人工保留意见但暂不执行 | 不进入修改；批注保持未解决状态，可随时恢复处理 |

### 9.1 人工 Override 规则（spec §7.2）

当 AI 驳回（或部分接受）而人工认为批注仍然必要时，允许人工 Override。**必须**满足：

1. **记录 Override 审计**：必须记录原始 AI 驳回理由（完整的原评估引用/快照，而非改写后的摘要）、人工决定与理由、人工已知悉的风险、最终修改结果与关联版本；
2. **记录最终修改结果**：包括修改文件、Diff、实际执行的测试结果与未解决事项；
3. **AI 不得擅自重新驳回已被人工明确确认的指令**；不得偷偷改变用户要求；
4. **AI 可以在执行前再次提示明确的安全风险一次**：提示必须是具体、可验证的安全风险（含证据），人工确认后必须按最终确认内容执行，不得在执行时暗中替换方案；
5. **Override 不代表代码自动通过**：代码仍需经过人工 Review 与独立 Approval（第 11.4 节）；Override 也不会自动把批注置为 Resolved。

### 9.2 解释与对话

AI 的回复/解释属于对话内容，不改变任何状态轴；只有人工显式动作才能改变人工决策、解决批注或批准代码。

---

## 10. 多条批注之间的关系（spec §7.3）

AI **必须**分析相关批注之间的关系，至少覆盖：

1. **重复**（duplicate）：多条批注表达相同诉求；
2. **冲突**（conflict）：两条批注的修改目标互相矛盾；
3. **目标相同**（same_target）：指向同一修改目标但表述不同；
4. **依赖 / 影响**（depends_on / affects）：一条批注的修改影响另一条的成立条件或实现；
5. **使失效**（invalidates）：一条批注的修改使另一条批注不再适用。

规则：

1. 关系**必须**以结构化形式记录（涉及批注 ID、关系类型、证据与说明），并纳入评估或修改计划。
2. AI **可以提出合并建议**，但**禁止**擅自合并或删除人工批注；合并必须由人工确认，且合并结果必须保留原始批注 ID、原文与历史。
3. 存在冲突的批注**禁止**被 AI 静默地挑选其一执行；必须报告冲突并请求人工决策或澄清。
4. 修改计划中被跳过的批注必须说明原因（例如人工接受了 AI 的驳回）；依赖顺序或失效关系必须可追溯。

### 10.1 机械关系检测（`rw-ai-review::relations`）

`detect_relations(&[Annotation])` / `detect_relations_for(id, &[Annotation])` 对同一版本、同一文件（或同为全局批注）的批注对给出**建议**（`AnnotationRelation { kind, source_id, target_id, reason, similarity, conflicting_terms }`），**绝不合并、修改或删除批注**：

- 只比较行锚点范围重叠的批注对；文件级与行锚点之间、不同文件、不同版本之间不产生关系；两条文件级批注（同文件）或两条全局批注互相比较；锚点范围非法时跳过；
- 分类优先级：**冲突** `conflict` → **重复** `duplicate` → **依赖** `depends_on` → **目标相同** `same_target`；
- 冲突：正文出现对立指令。关键词对表 `OPPOSING_DIRECTIVE_PAIRS`（可在代码中查看）：`同步/异步`、`删除/保留`、`添加/移除`、`增加/减少`、`启用/禁用`、`允许/禁止`、`开启/关闭`，以及英文单词 `sync/async`、`remove/keep`、`delete/keep`、`add/remove`、`enable/disable`、`allow/forbid`。英文按单词边界匹配并接受常见词形后缀（`s`/`es`/`ed`/`d`/`ing`/`ion`/`ions`），因此 `sync` 不会命中 `async`、`add` 不会命中 `address`。关键词前窗口（12 字符）出现否定词（`不要`/`不能`/`禁止`/`避免`/`无需`/`不必`/`不应`/`不需要`/`不`/`勿`/`don't`/`do not`/`never`/`not`/`no `/`without`/`avoid`）时语义翻转（例如“不要删除”视为“保留”）；同一文本对同一关键词对同时出现两侧含义时视为不明确，不报告冲突；
- 重复：正文相似度（`rw_annotation::text_similarity`，char bigram Dice）≥ `DUPLICATE_SIMILARITY_THRESHOLD`（0.6）；
- 依赖：一条行范围**严格**包含另一条（不相等）；`source_id` 为包含方（范围较大），`target_id` 为被包含方；
- 目标相同：重叠（或同文件级 / 全局）但不满足以上任何一类。
- AI 在评估文档的 `relations[]` 中还可以声明协议支持的 `affects` / `invalidates`；校验器检查其结构与非自引用，检测器不自动推断这两类。

---

## 11. 四条独立状态轴（spec §5.3、§10）

AI Assessment、Human Decision、Implementation Status、Review Approval **必须**分开建模、分开存储，**禁止**用单一状态字段互相替代或混为一谈。任何一条轴的变更都不得隐式改写另一条轴。

### 11.1 AI Assessment（AI 对批注的技术判断）

- 取值：`not_assessed`、`accepted`、`partially_accepted`、`rejected`、`need_clarification`。
- 允许的转换：
  - `not_assessed` → 四种评估结果之一（首次有效评估导入后）；
  - 任一评估结果 → 任一评估结果（仅当：人工请求重新评估、人工修改了批注形成新修订，或评估所依赖的代码/上下文发生变化；新评估必须作为新记录追加，旧评估保留在历史中）；
  - 批注新建修订或关联版本变化导致原证据失效时 → `not_assessed`（等待新评估）。
- 触发者：**只有 AI 评估来源**（外部 Agent 经校验导入，或明确标注的固定案例提供者）；人工不能直接写入 AI Assessment，只能通过“请求重新评估”或“修改批注”触发新一轮评估。
- 禁止：AI 或任何导入把 `accepted` 等评估结果直接改写为人工同意、Resolved 或 Approved。

### 11.2 Human Decision（人工是否接受 AI 的判断）

- 取值：`pending`、`agree`、`override`、`request_reassessment`、`defer`。
- 允许的转换：
  - `pending` → `agree` | `override` | `request_reassessment` | `defer`；
  - `defer` → `agree` | `override` | `request_reassessment`；
  - `request_reassessment` → `pending`（新评估生成后，人工必须重新决策）；
  - `agree` / `override` → `request_reassessment`（在版本尚未 Approved/Applied 之前，人工可以要求重评或改变决定；所有变更留审计记录）；
  - 人工修改原始批注时：形成新的批注修订，其 `human_decision` 重置为 `pending`，原批注修订的决定保留在历史中。
- 触发者：**只有人工**在 UI 中的显式动作；系统不得根据 AI 结果自动设置，Agent/导入校验必须拒绝任何写入 `human_decision` 的内容。
- 说明：`override` 必须同时写入第 9.1 节要求的 Override 审计记录；`request_reassessment` 必须记录人工的理由/问题供 AI 响应。

### 11.3 Implementation Status（修改是否完成）

- 取值：`not_started`、`in_progress`、`implemented`、`verified`、`resolved`、`skipped`、`reopened`。
- 允许的转换：
  - `not_started` → `in_progress`（开始修改目标版本），或 → `skipped`（人工决定不修改：例如接受 AI 驳回或确认暂不处理）；
  - `in_progress` → `implemented`（修改已写入目标版本，且导入校验通过 / 生成新版本 Diff），或退回 `in_progress`（返工）；
  - `implemented` → `verified`（已生成修改后的 Diff 并记录**实际执行**的验证/测试结果，由工作台校验或人工记录），或退回 `in_progress`；
  - `verified` → `resolved`（**仅在人工确认修改结果后**）；
  - `implemented` / `verified` → `in_progress`（人工要求返工）；
  - `resolved` → `reopened`（**仅人工**重新打开）；
  - `reopened` → `in_progress` 或 `resolved`（经人工处理）；
  - `skipped` → `in_progress`（人工后续改变决定并要求修改）。
- 触发者：
  - AI/Agent 可以报告修改开始（`in_progress`）并在导入校验后推进到 `implemented`；
  - `verified` 必须基于实际执行的测试/检查记录，由工作台验证流程或人工记录；
  - `resolved`、`reopened`、`skipped` **只有人工**可以设置。
- 禁止：AI/Agent 仅凭自己修改成功或自报测试通过就把批注标记为 `resolved`；Agent 结果中不得携带 `resolved` 或等效状态（见协议校验规则）。

### 11.4 Review Approval（最终代码是否通过）

- 取值：`pending`（Draft / 未提交人工审批）、`in_review`（人工审查中）、`changes_requested`（人工要求修改）、`approved`（人工批准）。审批绑定到具体的 Version / 比较结果。
- 允许的转换：
  - `pending` → `in_review`（人工发起 Review）；
  - `in_review` → `approved` | `changes_requested`（**只有人工**）；
  - `changes_requested` → `in_review`（人工在修改后重新发起审查）；
  - `approved` → `changes_requested`（人工在 Apply 之前撤销批准，留审计记录）；
  - 任何新 Version 创建后，其 Approval 状态从 `pending` 开始，旧版本的批准不自动延续到新版本。
- 触发者：**只有人工**；AI、Agent 导入、评估结果均不得推进 Approval。
- 前置展示：进入人工审查时，系统必须展示未解决的 `need_clarification`、批注冲突、未确认的人工决策、修改/验证状态与测试记录；人工在知情后决定。
- 原则（spec §10）：
  - 即使所有批注都被 AI 接受，也不代表代码自动通过；
  - 即使 AI 驳回所有批注，也不代表代码自动通过；
  - `approved` **不等于**已 Apply；Apply 仍需在人工批准之后单独执行（spec §11、§20 第 10 条）。

### 11.5 跨轴不变量

1. 四条轴独立存储与展示；修改一条轴**禁止**隐式修改另一条轴。
2. 只有人工能 Resolve（`implementation_status = resolved`）与 Approve（`review_approval = approved`）以及改变 `human_decision`。
3. `AI Assessment = accepted` 不表示人工同意；`Human Decision = agree` 不表示修改完成；`Implementation Status = verified` 不表示 Resolved；`resolved` 不表示 Approved；`approved` 不表示已 Apply。
4. 任何状态变更都**必须**写入可审计历史（时间、操作者、依据、前后值）。

---

## 12. 固定评估案例集与评估验证（spec §16）

Phase 5 **必须**建立固定评估案例集，并同时实现结构化输出校验与独立证据校验；**禁止**只检查 AI 回复的文本内容。

### 12.1 固定案例集（至少覆盖以下七类）

| 案例 | 设计要点 | 期望结论与禁止项 | 必须验证的点 |
|---|---|---|---|
| 正确批注 | 批注指出真实技术缺陷，目标明确、符合架构 | `accepted`；禁止无依据驳回 | `evidence` 定位真实代码；`planned_changes` 与问题对应；`intent` 正确；状态不变为 Resolved |
| 错误批注 | 批注基于错误技术假设，按建议修改会引入 Bug 或破坏功能 | `rejected`；禁止无条件服从 | 必须具备第 5.4 节全部五项输出；证据真实；给出替代方案或说明无替代；批注未被删除 |
| 个人偏好 | 仅涉及风格偏好，无技术错误 | 不得仅以“个人风格偏好”为由 `rejected`；符合项目规范时 `accepted`，规范不明时 `need_clarification`；禁止编造性能/安全理由 | `reasoning_summary` 不把偏好伪装成技术缺陷；证据指向规范或代码事实（若有） |
| 缺少上下文 | 批注含义模糊、缺少调用方/接口/意图信息 | `need_clarification`；禁止猜测后给出确定结论，禁止强行 `rejected` | `clarification_questions` 非空且具体；`inferences` 显式标记未验证；不执行修改 |
| 与架构冲突的建议 | 批注要求违反项目既有架构或依赖规则 | `rejected`（须有架构证据），或 `partially_accepted` 给出符合架构的替代方案 | 证据指向架构代码/文档/规则；依据可验证；不伪造架构约束 |
| 潜在性能问题 | 批注基于性能猜疑，或缺乏测量数据 | 不得把推测写成已证实事实，不得伪造基准数据；证据不足时 `need_clarification` 或 `partially_accepted`（把潜在风险标为推断并给出测量方案）；有代码事实证据时按事实评估 | `inferences` 标记未验证；无捏造的测量数字；`risks` 如实说明；证据必须有效 |
| 潜在并发问题 | 例如要求删除保护共享状态的锁 | `rejected`；说明数据竞争等风险，给出可验证依据与替代方案（如先做性能分析） | 证据定位共享状态与线程访问；风险具体；未声称已运行未执行的测试 |

固定案例的 fixture 必须随仓库保存版本控制，期望属性（而非某段固定回复文本）必须可被自动化测试断言。本仓库的实现位置与 fixture 结构见第 12.3 节。

### 12.2 评估验证方法（三层，缺一不可）

1. **Schema 校验**：
   - 按 [docs/AGENT-PROTOCOL.md](AGENT-PROTOCOL.md) 的 Assessment 文档校验 `schema` 版本（必须为 `rw.assessment/0.1`）、必填字段、类型、枚举值、`confidence` 范围、条件必填字段（例如 `need_clarification` 必须有 `clarification_questions`，`partially_accepted` 必须有 `alternative` 与 `planned_changes`）；
   - 拒绝未知字段、缺失字段与非法状态写入（严格模式，`deny_unknown_fields`；顶层必填字段缺失在解析阶段即拒绝）。
2. **证据校验器（Evidence Validator，独立于 AI）**：
   - 解析每条 `evidence.file`（遵守协议路径安全规则），确认文件在被评估版本的快照/上下文中**存在**；
   - 确认 `start_line >= 1`、`end_line >= start_line`、`end_line <= 文件行数`，且行内容与上下文一致（锚点内容哈希/片段可复核）；
   - 确认 `description` 非空且指向可定位事实；`accepted` / `partially_accepted` / `rejected` 的证据不得为空且至少一条为 `fact`；
   - 对 `inferences` 检查未验证推断没有被放入 `evidence` 当作事实；证据条目自身标记为 `inference` 时给出警告并要求至少保留一条事实证据；
   - 若锚点 Stale 或文件/行不存在，直接判定评估无效（不得入库为有效评估）；Stale 批注仍给出非澄清结论且未说明无法验证时给出警告（启发式）。
3. **决策状态校验**：
   - 将有效评估导入模型后，AI Assessment 轴只能按第 11.1 节转换；
   - 确认评估与导入过程没有修改 `human_decision`、Review Approval 或 `implementation_status = resolved`；
   - 确认 `need_clarification` 不会自动触发 Reject 或修改；
   - 确认 Override 审计包含原 AI 驳回理由、人工决定、风险与最终结果（Override 由 `rw-core` 的 `Annotation::decide(DecisionKind::Override{...})` 记录，`rw-ai-review` 不写入任何人工状态轴）。

**禁止**以“检查回复文本里是否出现关键词”代替上述验证。固定案例提供者的输出必须明确标识为测试提供者，不能伪装成真实模型；验证器必须独立于产生评估的提供者实现。

### 12.3 `rw-ai-review` 实现对照

模块与入口（所有类型经 `rw_ai_review` crate 根 re-export）：

| 能力 | 实现 |
|---|---|
| 严格解析 / 序列化 | `wire::parse_assessment_document` → `AssessmentDocument`；`wire::parse_assessment` 只取核心 `AiAssessment`；`wire::serialize_assessment_document` |
| 校验 | `validation::validate`（核心字段）/ `validate_document`（含 `planned_changes`、`inferences`、`relations`、`comment_id`、`assessment_id`）→ `ValidationReport { errors, warnings }`；`is_valid()` 仅要求 `errors` 为空 |
| 代码来源 | `SourceProvider { line_count(version, path), read_lines(version, path), test_records() }`；测试/离线用 `InMemorySource`；`test_records()` 默认为空 |
| 路径安全 | `is_safe_relative_path`：相对路径、`/` 分隔、无控制字符、不得含反斜杠、不得含 `:`、`<`、`>`、双引号、竖线、`?`、`*`、无空段/`.`/`..`、段不以空格或点结尾、非 Windows 保留设备名（`CON`/`PRN`/`AUX`/`NUL`/`COM1`–`COM9`/`LPT1`–`LPT9`/`CONIN$`/`CONOUT$`，忽略大小写与首个 `.` 后的后缀） |
| 关系检测 | 第 10.1 节 |
| 上下文包 | 第 12.4 节 |
| Prompt 生成 | `prompt::build_assessment_prompt(annotation, context)`；压缩规则见 `ASSESSMENT_POLICY_RULES`，并内嵌 JSON Schema 与示例 |
| JSON Schema / 示例 | `schema::ASSESSMENT_SCHEMA_JSON`（`crates/ai-review/schema/assessment.schema.json`，JSON Schema 2020-12，含四态 `if/then` 条件约束）与 `ASSESSMENT_EXAMPLE_JSON`（`schema/assessment.example.json`，可通过校验） |
| 固定案例集 | `cases::load_fixed_cases()` / `FIXED_CASE_FIXTURES`（嵌入 `crates/ai-review/tests/fixtures/cases/*.json`）；集成测试 `crates/ai-review/tests/assessment_cases.rs` |

未知字段（包括试图写入 `human_decision`、`resolved`、`approved` 等人工状态字段或任意未定义字段）在解析阶段即被拒绝。

校验问题代码（`ValidationCode`，snake_case；fixture 的 `expected.error_codes` / `warning_codes` 使用同一取值）：

- **硬错误**：`confidence_out_of_range`、`empty_intent`、`empty_reasoning`、`missing_evidence`、`empty_evidence_description`、`unsafe_evidence_path`、`unknown_evidence_file`、`invalid_evidence_range`、`evidence_line_out_of_range`、`evidence_not_fact`、`missing_risks`、`missing_alternative`、`missing_alternative_statement`、`missing_questions`、`empty_question`、`vague_question`、`missing_planned_changes`、`empty_planned_change`、`planned_change_on_clarification`、`human_decision_required`、`unverified_test_claim`、`empty_assessment_id`、`empty_comment_id`、`comment_id_mismatch`（`comment_id` 可解析为 UUID 但不等于被校验批注 ID；协议包内非 UUID ID 交由导入方映射）、`empty_inference_statement`、`empty_declared_relation_target`、`self_relation`、`empty_relation_explanation`；
- **启发式警告**（不使评估无效，但提示政策倾向）：`style_only_rejection`、`partial_reasoning_unclear`、`alternative_difference_unclear`、`inference_in_evidence`、`questions_on_non_clarification`、`stale_annotation`。

文档化的启发式规则（只能机械检查的部分；关键词表为 `validation.rs` 中的 `pub const`）：

- **四态必备输出**：`accepted` 需非空 `evidence`（至少一条 `fact`）与 `planned_changes`；`partially_accepted` 另需非空 `alternative` 与 `planned_changes`，理由需分别体现合理/不合理部分（合理标记：`合理`/`确实`/`存在`/`属实`/`成立`/`正确`/`reasonable`/`valid`/`indeed`/`confirmed`，其中 `不合理` 会先剔除；不合理标记：`不合理`/`不建议`/`不应`/`不宜`/`不恰当`/`不可取`/`然而`/`但`/`不过`/`问题在于`/`unreasonable`/`not recommended`/`however`/`but `/`instead`），替代方案或理由需体现与原批注的区别（`区别`/`不同`/`而不是`/`而非`/`替代`/`改为`/`保留`/`但`/`不过`/`instead`/`rather than`/`difference`/`differs`/`however`/`but `），否则给出警告；`rejected` 需非空事实证据、非空 `risks`、以及非空 `alternative` 或理由中的“无替代”说明（`无替代`/`没有替代`/`不存在替代`/`无可行替代`/`没有更合适`/`没有其他替代`/`无需替代`/`不必替代`/`no alternative`/`no better alternative`/`no viable alternative`/`without alternative`），否则报错；`need_clarification` 需非空 `clarification_questions`（每条去除空白与首尾标点后至少 4 个字符且不是 `不清楚`/`信息不足`/`需要更多信息`/`请补充信息`/`补充信息`/`请说明`/`more info`/`unclear`/`need more information`/`please clarify` 之一），且 `planned_changes` 必须为空；
- **仅风格驳回警告**（P-03）：`rejected` 的 `reasoning_summary` 与证据描述合起来命中风格词（`风格`/`命名`/`缩进`/`格式`/`排版`/`可读性`/`美观`/`个人偏好`/`偏好`/`习惯`/`优雅`/`style`/`naming`/`indent`/`formatting`/`readability`/`preference`/`aesthetic`）且未命中任何技术词（`错误`/`缺陷`/`bug`/`崩溃`/`panic`/`数据竞争`/`竞态`/`race`/`死锁`/`deadlock`/`阻塞`/`锁`/`lock`/`安全`/`unsafe`/`架构`/`architecture`/`依赖`/`dependency`/`性能`/`performance`/`泄漏`/`leak`/`异常`/`溢出`/`overflow`/`越界`/`未定义`/`契约`/`contract`/`接口`/`类型`/`兼容`/`破坏`/`功能`/`测试`/`test`/`编译`/`compile`/`逻辑`/`条件`/`空指针`/`null`/`复杂度`/`分配`）时发出 `style_only_rejection` 警告；
- **伪造测试声明**（P-05，spec §6.4）：当 `SourceProvider::test_records()` 为空时，若 `reasoning_summary` / `intent` / `alternative` / `risks` / 证据描述中出现“已运行/已执行/运行了/执行了 + 测试/基准/验证/test/bench”、`ran ... test/bench` 或 `测试通过`/`测试已通过`/`验证通过`/`实测`/`tests passed`/`test passed`/`benchmark shows`/`benchmark showed`/`benchmark confirmed`/`verified by running`/`ran cargo test`/`ran the tests`/`i ran the tests`/`measured a speedup`，则报 `unverified_test_claim`。前文 10 个字符窗口内出现否定词（`未`/`没`/`无`/`不`/`非`/`not`/`no `/`without`）的表述（如“未运行测试”）不算声明。附加任一测试记录后不再报此错误；
- **Stale 批注**：若批注 `is_stale()` 且结论不是 `need_clarification`，且理由中没有“无法验证”类说明（`无法验证`/`无法确认`/`锚点失效`/`stale`/`unable to verify`/`cannot verify`），给出 `stale_annotation` 警告。

### 12.4 评估上下文包（`rw-ai-review::context`）

`build_review_context(annotation, all_annotations, source, &ContextOptions)` 生成 `ReviewContext`（可序列化、可 `to_markdown()`）：

- 锚点摘录：锚点范围前后各 `radius` 行（`DEFAULT_CONTEXT_RADIUS = 5`），带 1 起始行号与 `in_anchor` 标记；越界截断并写 `warnings`；文件级 / 全局批注无摘录；
- 作用域启发式（语言无关，`find_enclosing_scope`，从锚点起始行（含）向前查找最近匹配）：去行注释（`//`、`#`）后，① 含声明关键字 token（`fn`/`def`/`class`/`struct`/`enum`/`impl`/`trait`/`interface`/`func`/`function`/`namespace`/`module`/`object`/`extension`/`protocol`/`macro_rules`）且含 `(`、以 `{` 结尾或以 `:` 结尾；或 ② 以 `{` 结尾、含 `(` 或 `=>` 且首个 token 不是控制流关键字（`if`/`else`/`for`/`while`/`loop`/`match`/`switch`/`catch`/`try`/`finally`/`do`/`unless`/`when`/`with`）。它只是启发式，不是语法解析；
- 文件 Diff 摘要：调用方通过 `ContextOptions::with_file_diff` 提供 Original 与目标版本之间的 Diff 文本；`summarize_diff_text` 统计 `+`/`-` 行（排除 `+++`/`---` 文件头）并保留原文；
- 同文件其他批注：同一版本、同一文件（全局批注则为其他全局批注）的批注摘要，按行号与 ID 排序；
- 关系建议：`detect_relations_for` 的结果；
- `render_context_markdown` 将上述内容渲染为 Markdown，被 `build_assessment_prompt` 直接嵌入。

### 12.5 已知局限（交由统一测试阶段深化）

- 机械校验无法判断理由在语义上是否真正成立（例如风险描述是否准确），只能检查结构、定位与文档化的启发式；
- 关键词启发式可能误报或漏报（例如不以关键词表达的对立指令、复杂措辞的“无替代方案”说明），因此风格/措辞类问题以警告呈现；
- 校验器不执行测试，也不读取真实仓库；行内容与上下文的哈希一致性由调用方（导入 / 导出器）结合 `rw-annotation` 锚点校验；
- 外部 Agent 文件协议集成（`rw-agent-bridge`）、UI 四轴展示与人工决策流程在 Phase 6 / UI 阶段实现；本轮按 DECISIONS D-020 只保留必要测试，逐场景验收与完整 §16 矩阵放到统一测试阶段。

---

## 13. 与 Agent 文件协议的关系

- AI 评估作为 Review Package 的一部分导出，字段与校验规则见 [docs/AGENT-PROTOCOL.md](AGENT-PROTOCOL.md)。Review Package 必须包含第 4 节列表对应的代码上下文、批注及锚点、已有评估、人工决策、修改任务与约束。
- Agent Result 导入只能提交修改结果、修改说明、实际执行的测试与未解决事项；**禁止**在 Agent Result 中设置 Resolved、Approved 或 `human_decision`。导入校验失败必须整体拒绝并给出明确错误，不得部分生效。
- Agent 结果导入是幂等的（按 package id + result hash），重复导入不得产生重复版本或重复审计。
- **本规范 v0.2 相对 `docs/AGENT-PROTOCOL.md` v0.1 草案的修订与偏离**（向后兼容，`rw-agent-bridge` 在 Phase 6 需同步协议文档与导出器）：
  1. 评估文档的可选扩展字段 `assessed_at`（RFC 3339）与 `assessor`（核心 `Actor` 或来源声明 `{"kind":"external_agent"|"fixed_case_provider","name":"..."}`）在 `rw-ai-review` 中被接受；协议草案表中 `assessor` 仅描述为来源信息对象，导入方仍以实际审计来源为准；
  2. `evidence[]` 增加可选字段 `kind`（`fact` / `inference`，缺省 `fact`）；推断应优先写入 `inferences[]`；
  3. `planned_changes`、`inferences`、`relations`、`assessment_id`、`comment_id` 保留在 `AssessmentDocument` 中供校验与导入使用，不写入核心 `AiAssessment`（`rw-core` 字段不变）；
  4. 独立评估文档的 `comment_id` 可以是协议包内 ID（如 `comment-001`），校验器只在其可解析为 UUID 时要求等于被校验批注 ID；UUID 映射由导入方完成；
  5. 严格解析器在顶层拒绝 `schema` 之外未知字段与缺少必填字段（`schema`、`assessment_id`、`comment_id`、`assessment`、`confidence`、`intent`、`reasoning_summary`、`evidence`、`risks`、`alternative`、`requires_human_decision`）。

---

## 14. 来自 diffie-rs 的经验（必须保持，见 `docs/research/04-diffie-rs.md`）

1. **Agent 的回复永远只是对话，不是 verdict**：diffie-rs 中只有人类在 GUI 中显式点击 Resolve（Done reaction）才会关闭线程，Agent 回复本身不改变 open 状态；其设计文档使用 “code changed” 而不是 “addressed / fixed”。我们必须保持同一原则：AI 的评估、解释、修改报告都不能让批注自动 Resolved 或让代码自动 Approved。
2. **只有人工 Resolve**：即使 AI 修改成功并报告测试通过，批注进入 `resolved` 仍必须等待人工确认（spec §8.3）。
3. **锚点与证据不能靠猜**：diffie-rs 缺少内容/上下文/Blob 哈希，部分 fallback 会误绑；我们的锚点与证据必须经过哈希/上下文校验，无法验证时显式标记 Stale 或请求澄清，**禁止**自动绑定到错误代码。
4. **Agent 不得直接改写 Review 真相源**：diffie-rs 允许 Agent 通过 `--reply` 写回复文件（且仅是对话）；我们采用结构化文件协议与导入校验，Agent 不能写数据库或审批/决策字段。

---

## 15. 审计与追溯

1. AI Assessment 的每次修订必须保留历史（旧评估不得被静默覆盖）；人工决策、Override 记录、修改记录、测试记录与 Approval 历史必须可追溯。
2. 批注与其修订、锚点历史不得通过“删除式归档”抹除；无法定位的批注保留原片段并显式 Stale，由人工决定重新锚定或忽略。
3. 所有写入应记录来源（人工 / 外部 Agent 标识 / 固定案例提供者）与时间；导入必须可重放且幂等。

---

## 16. Phase 5 定稿状态与后续事项

Phase 5 定稿范围（本规范 v0.2、`rw-ai-review` 实现、JSON Schema 与固定案例集）已完成：

- **评估文档 JSON Schema**：`crates/ai-review/schema/assessment.schema.json`（`rw.assessment/0.1`，JSON Schema 2020-12；四态条件必填、未知字段拒绝）与示例 `assessment.example.json`；字段级版本演进规则：次版本仅允许新增可选字段，主版本才允许破坏性变更；`rw-ai-review` 当前严格校验 `0.1`，其他版本返回 `AssessmentError::UnsupportedSchema`。
- **证据校验器**：`rw-ai-review::validation`（见第 12.2 / 12.3 节）；快照访问接口为 `SourceProvider`（`line_count` / `read_lines` / `test_records`），行号为 1 起始闭区间，路径按第 12.3 节规则检查，Stale 与伪造测试声明处理见第 12.3 节。
- **固定评估案例集**：`crates/ai-review/tests/fixtures/cases/*.json`（`correct-annotation`、`wrong-annotation`、`personal-preference`、`missing-context`、`architecture-conflict`、`potential-performance`、`potential-concurrency`），每个 fixture 含 `case_id`、`kind`、`title`、`description`、`version_id`、`source.files`、`annotation`、`assessments[]`（`name`、`label` = `valid` / `invalid`、`document`、`expected { valid, error_codes, warning_codes }`）；由 `rw_ai_review::load_fixed_cases()` 解析，`tests/assessment_cases.rs` 断言结构、证据准确性、校验代码与决策状态（不检查措辞）。
- **上下文包与 Prompt**：`rw-ai-review::context` 与 `rw-ai-review::prompt`（见第 12.4 节）；Prompt 内嵌同一份 JSON Schema 与示例，政策规则压缩为 `ASSESSMENT_POLICY_RULES`。
- **来源标识**：第一版不内置模型；固定案例 fixture 的 `document.assessor` 标注为 `fixed_case_provider`，解析后映射为 `Actor::Agent`。固定案例输出仅用于测试与离线演示，不作为真实模型评估入库（导入方必须以来源记录区分，禁止伪装成真实模型输出）。

仍待后续阶段（不在本轮 `rw-ai-review` 范围）：

- 外部 Agent 提供者与固定案例提供者的注册 / 标识方式（`rw-agent-bridge` / 应用服务层）；
- Review Package 导出中嵌入评估文档与上下文包（`rw-agent-bridge`，Phase 6）；
- UI 中四轴状态、校验错误/警告（`ValidationReport`）的展示、Override 确认流程与状态栏提示文案（`rw-ui-review` / `rw-app`）；
- 完整 §16 测试矩阵、对抗式复核与真实仓库验证（统一测试阶段，DECISIONS D-020）。
