# AI 工作流与审查交互设计（AI-WORKFLOW）

> **版本**：v0.2（草案）  
> **日期**：2026-12-16  
> **状态**：草案：设计问题（第 11 节）待用户确认  
> **依据**：需求规格 [docs/spec/ai-code-review-workbench-v2.0.md](spec/ai-code-review-workbench-v2.0.md)（下称 spec §x.y）；[AI-REVIEW-POLICY](AI-REVIEW-POLICY.md) v0.2；[AGENT-PROTOCOL](AGENT-PROTOCOL.md) v0.2；[DECISIONS](DECISIONS.md) D-007、D-008、D-021、D-022；当前实现 HEAD `a6e9eb2`。  
> **与其他文档的关系**：本文说明阶段一与阶段二如何分工、阶段二的 AI 审查闭环、角色与状态模型、界面交互以及多轮延续规则，是 round-3b 修复的交互依据。评估结论、四轴规则、Override、批注关系以 AI-REVIEW-POLICY 为准；包格式、字段与导入校验以 AGENT-PROTOCOL 为准；本文只概括交互所需内容并链接到对应章节，不复制其规范。本文与政策冲突之处在正文标注「待统一」，并在第 11 节请示；未获确认前，正文其他条款以本文建议为准，跨轴重置（§6.3、Q14）默认以政策为准，政策修订项待确认后同批回写。

## 阅读指引与术语

**范围提示**：本文的「阶段一 / 阶段二」指**产品形态**（无 AI 的对比工具 / AI 审查工作流），不是 spec §15 的开发阶段 Phase 0–7。

**五分钟摘要**：阶段一解决「两份代码哪里不同」，不建会话、不调用 AI、Hunk 选择不落盘；阶段二围绕会话里的受控版本运行：人工先写批注意图，外部 AI 只作技术评估与修改代理，人工决定接受 / Override / 澄清 / 暂不处理，Agent 只改目标版本物化目录并经文件协议返回结果，人工确认修改计划与批准版本后，Apply 才单独、预览预检地把改动写入用户工作区。贯穿始终的三条主线是：**人工主导决策**、**版本隔离与不可变基准**、**每次评估 / 修订 / 导入 / 审批 / Apply 可追溯**。

| 术语 | 含义 |
|---|---|
| 会话 `ReviewSession` | 阶段二的容器，固定一个仓库与 BaseSnapshot，持有版本、批注与审批 |
| 版本 / 根版本 / 轮次 | 版本是私有快照库中的不可变代码单元；A、B、C… 是并列方案根，A2、A3… 是方案 A 的后续轮次 |
| 基线版本 / 源版本 | 修改计划与评估请求所针对的已有版本；当前修改任务必须由它派生下一轮 |
| Original / BaseSnapshot | 会话创建时冻结的 HEAD / Index / WorkingTree 三层；Original 指 WorkingTree 层，只读 |
| 私有快照库 / 物化目录 | 应用数据目录内独立 bare 仓库保存快照；`versions/<session>/<label>/` 是供 Agent 修改的普通目录 |
| 锚点 / 重定位 / Stale | 带内容与上下文哈希的代码定位；版本变化时重定位为 Exact / Moved / Ambiguous / Stale；后两者不改写锚点并显式失效 |
| Hunk 决策 | Diff 中对单个变更块接受 / 拒绝的审查选择，只服务 Apply 选择集，不改文件 |
| Review 包 / 结果文件 | 导出给外部 Agent 的 JSON + Prompt 包；Agent 只写 `results/agent-result.json` |
| AI 评估 / 人工决策 | AI 的 Accepted / PartiallyAccepted / Rejected / NeedClarification；人工的 Agree / Override / RequestReassessment / Defer / 修改正文 |
| Override | 人工坚持原始批注，需填写最终指令并确认 AI 风险 |
| 审批 / Apply | 审批人工确认某个具体版本；Apply 独立预览、预检并事务写入工作区，可撤销 |
| 四轴 / 聚合生命周期 | AI Assessment、Human Decision、Implementation Status、Review Approval 四轴独立；`Annotation.status` 是供列表与按钮推导的聚合状态 |

**约定**：**必须** / **禁止** 表示强制要求；**应该** 表示推荐；**可以** 表示允许的实现选择。规范沉默而当前实现已有合理做法时，本文采纳该做法并标注「实现选择」。当前实现与本文不一致之处以短编号标注「当前实现：……（缺陷编号，状态）」，汇总在第 10 节；需要产品拍板的点集中在第 11 节，本文不代作决定。

---

## 1. 两个阶段与衔接

### 1.1 阶段一：无 AI 的对比工具

阶段一只回答「两份代码哪里不同」。它不创建会话、版本、批注或 AI 评估，不需要会话数据，也不调用任何 AI。

| 模式 | 能做什么（当前实现） | 不做什么 |
|---|---|---|
| 欢迎 | 「打开仓库」（`Ctrl+Shift+O`）、「比较两个文件」（`Ctrl+O`）、「打开示例」 | 不显示文件列表与 Review 面板 |
| 比较 | 两个文件、单文件与空文档、内置示例、虚拟化演示；`F5` 重新读取；左右标题与 `+added -deleted ~modified` 统计 | 无版本、无批注、无审批 |
| 仓库 | 只读 Git（D-007）：更改分组（已暂存 / 未暂存 / 未跟踪 / 冲突）、提交历史、提交变更、提交 A ↔ 提交 B、文件历史；比较范围 HEAD ↔ 工作区、HEAD ↔ 暂存区、暂存区 ↔ 工作区 | 不写 `.git`、不写工作区、不执行 Commit / Push / Reset / Checkout |
| Diff 视图（共用） | 默认双栏同步，可切独立 / 统一；行内 Word / Char / Grapheme / Off；显示 / 忽略空白；语法高亮；查找、跳转行、字号；Hunk 导航与接受 / 拒绝 / 撤销 / 重做；复制代码 / 选区 / 位置 | 不自动回写文件；Hunk 接受 / 拒绝只是当前应用会话内的审查选择 |

阶段一的关键边界：**Hunk 接受 / 拒绝 / 撤销不会修改任何磁盘文件**。它们只维护应用会话内的 Hunk 决策集与撤销栈；真正落盘属于阶段二的 Apply（见 spec §11）。当前实现：Hunk 决策只在应用会话内存中保存，但**不按完整作用域清理**：比较 / 仓库模式按文件路径存于 `decision_memory`（仅打开仓库 / 会话或打开新会话时清空）；会话的 `Original ↔ 版本` 对比按 `(version_id, path)` 存于 `apply_hunks`，切换文件时经 `apply_prepared` 恢复；同一路径跨对比切换时 `DiffViewModel::apply_diff` 也保留决策。只有路径变化（`!same_file`）或裁剪当前 Diff 后不再存在的 Hunk ID 才丢弃。该行为与本节设计目标不一致：规范见 §7.2，缺陷见 RQ-03（部分修复）及第 10 节。比较 / 仓库模式的 Hunk 决策不跨应用会话持久化。

### 1.2 阶段二：AI 工作流

阶段二在阶段一之上增加一个贯穿始终的对象——**会话**（`ReviewSession`）。会话把「看两份代码的差异」变成「围绕一组受控版本进行审查、协商、批准与落地」。

| 阶段二新增 | 交互含义 |
|---|---|
| 会话与 BaseSnapshot | 固定 Original 基准（HEAD / Index / WorkingTree 三层，含未跟踪且未忽略文件），之后所有比较与版本都相对它可追溯 |
| 版本与多轮谱系 | A、B、C… 根版本与 A2、A3… 轮次；独立私有快照库保存，物化为普通目录供 Agent 修改，不污染用户仓库 |
| 批注与锚点 | 行级、多行、选区、文件级、全局五类批注；锚点带内容 / 上下文 / Blob 哈希，跨版本时重定位或显式失效 |
| AI 技术评估 | 外部 AI 评估者通过文件协议返回 `accepted` / `partially_accepted` / `rejected` / `need_clarification`，只追加不覆盖 |
| 人工决策 | 「接受 AI 建议」「坚持原始批注（Override）」「要求进一步解释」「修改批注」「暂不处理」，只有人工可作 |
| Agent 修改与多轮 | 导出修改任务 → 人工确认修改计划 → Agent 只改目标版本物化目录 → 导入结果填充下一轮版本 |
| 审批与 Apply | 人工按阶段批准具体版本；批准后另行预览、预检、确认并事务写入用户工作区，支持历史与撤销 |
| 审计与追溯 | 每次评估、决策、修订、导入、审批、Apply 都带操作者与时间；导入按 `(package_id, result_hash)` 幂等 |

阶段二**必须**复用同一套 Diff 视图、编码解码、语法高亮、查找导航与 Hunk 决策界面，而不是另造一个审查窗口；差异仅在于会话模式额外接通 Review 面板、批注行标记、版本对比预设与 Agent / Apply 操作。阶段二不取代阶段一：不建会话时，比较与仓库浏览仍可独立使用。

### 1.3 从阶段一到阶段二

- 进入阶段二的唯一入口是**创建会话**：打开 Git 仓库（「打开仓库」或命令行目录）→ 顶栏「会话 ▾」→「新建会话」→ 输入标题 →「创建」。当前实现：`create_session` 要求目标为非 bare 且带工作区的 Git 仓库；比较模式下的两个独立文件不能升级为会话（BaseSnapshot 依赖 Git 的 HEAD / Index / WorkingTree 三层）。如果将来需要「任意两个文件的 AI 审查」，必须另行定义基准快照类型，本文不擅自扩展。
- 创建会话后，当前仓库会话出现在「会话（N）」列表；可随时从仓库模式重新打开、关闭或新建。关闭入口为「会话 ▾」选择器或命令面板「关闭会话」，服务层 `close_session` 把 `Active` 转为 `Closed`；关闭不删除版本与批注。设计上关闭应永久只读（见 Q10），关闭后界面显示「已关闭」徽标并禁用写入口且说明原因，仍可浏览版本、查看批注与导出包；若选 A 且不提供重开，提示「需要继续写入时请新建会话」。当前实现：其他服务接口不检查 `Closed`，关闭后仍可建版本、批注、决策与审批。
- 比较 / 仓库模式与阶段二共享同一 DiffView，但「添加批注」在非会话模式不可用。当前实现：在比较 / 仓库模式点击「添加批注」提示「批注仅在会话模式的 Review 面板中可用」；「查看批注」提示「没有可查看批注的文件」（README 误写为同一文案，RQ-14，未修复）。

**首次进入 AI 流程（阻塞项）**：当前「新建版本(Original)」分配根标签但快照恒等于 Original，因此 `Original ↔ 版本 A` 没有文件变更，用户按「新建 A → 审阅 Diff → 行批注」无法起步；v1 也没有从 Original 直接由 AI 生成根版本的路径。v1 必须选定一种可用首轮入口（Q1）：首选 B（以 Original 为源导出修改任务，由外部 Agent 产出根版本 A/B 后再人工 Diff Review）；若 v1 暂选 A，则明确首轮入口为在用户工作区制造改动后用 `Original ↔ HEAD / 当前工作区` 审阅并批注（若工作区与 Original 相同则同样无 Diff，界面必须提示先产生基线版本或切换入口），或打开版本物化目录外部修改后「回收目录修改」生成 A2 再审阅 `A ↔ A2`。无文件变更时，对比区显示「{label}：没有文件变更」，版本栏提示「请在目标版本目录产生改动并回收，或从已有差异版本开始」，Review 面板的新建批注入口在无可用文件目标时禁用并解释原因。

### 1.4 总览

```text
阶段一（无需会话 / AI）                         阶段二（会话内）
┌──────────────────────────────┐              ┌────────────────────────────────────────────┐
│ 欢迎 ──打开仓库──> 仓库模式   │              │ 打开仓库 → 会话 ▾ → 新建会话                 │
│   └──比较文件──> 比较模式     │              │   └─ 捕获 HEAD / Index / WorkingTree        │
│            │                 │              │        = BaseSnapshot（Original 只读）      │
│            v                 │              │   └─ 版本 A / B / A2…（私有快照 + 物化目录） │
│      DiffView（同一组件）     │<───会话对比───┤   └─ 对比预设：Original↔版本、父↔子、A↔B     │
│  显示模式 / 行内 / 空白 / 查找 │              │        │                                    │
│  Hunk 导航 / 接受 / 拒绝 / 撤销│              │        v                                    │
│  仅内存选择，不写文件          │              │   批注（锚点/关系/失效/重定位）              │
└──────────────────────────────┘              │        │                                    │
                                               │        ├── 导出评估请求包 ⇄ 外部 AI 评估者   │
                                               │        │      └─ 导入 agent-result（assessments[]）│
                                               │        │        或单条 rw.assessment/0.1     │
                                               │        │            └─ 人工决策               │
                                               │        ├── 导出修改任务 → 人工确认计划       │
                                               │        │      → 外部 Agent 改目标版本物化目录 │
                                               │        │      → 导入结果 → 新轮次版本         │
                                               │        ├── 人工审批（绑定具体版本）           │
                                               │        └── Apply（预览/预检/事务）→ 工作区   │
                                               │               └─ Apply 历史 / Undo           │
                                               └──────────── 审计与追溯贯穿全部步骤 ──────────┘
```

---

## 2. 设计思路

### 2.1 要解决的问题与约束

1. **人工主导**：批注是需要技术评估的 Review 意见，不是命令；AI 可以接受、部分接受、驳回或请求澄清，但最终代码是否通过、是否写入工作区只由人工决定（spec §1、AI-REVIEW-POLICY §2、§3）。
2. **AI 不能直接改用户文件或真相源**：Agent 只写包内的结果文件与目标版本的物化目录；不能访问 SQLite、私有快照库、用户仓库或审批 / 决策字段。
3. **版本隔离**：Original 只读；所有修改在独立目标版本中进行；不同方案 A / B 与同一方案多轮 A / A2 / A3 互不覆盖。
4. **可追溯**：每次评估（追加式）、人工决策、Override、批注修订、修改记录、导入结果、审批与 Apply 都带操作者、时间、依据与前后值。
5. **不静默失败**：校验错误阻止导入；冲突禁止静默覆盖；锚点无法确定时显式 Stale，禁止绑定到猜测的行；导入全部或全不；过期后台结果不得覆盖新状态。
6. **不做 Git 写操作**：用户仓库始终只读（D-007）；唯一写用户工作区的组件是 `rw-apply`（D-021），且不执行 Commit / Push / Reset / Checkout。
7. **不可信输入**：Agent 的包与结果视为不可信数据，路径、状态、测试声明、ID 全部校验；第一版不内置模型，避免把模型调用和供应商耦合进核心。

### 2.2 关键设计选择及理由

1. **文件协议，而不是内置模型。**
   - **问题**：第一版要支持不同 Agent，又不希望把 API Key、网络、供应商提示词和不确定性引入核心；同时要能离线验证与复现。
   - **选择**：工作台只导出 Review 包（JSON + Markdown + Prompt），由外部 Agent 返回结构化结果；不直接控制 CLI，也不调用模型 API（spec §9、AGENT-PROTOCOL §1、§13.1）。
   - **理由**：协议是稳定边界，Agent 可替换；导出包、Prompt、结果哈希可追踪；严格校验让不可信输出在进入领域模型前被统一拦截；测试不需要真实模型。
   - **代价**：用户要手动导出、复制 Prompt、运行 Agent、再选择结果文件；没有实时进度；包可能过期（当前没有 `STALE_PACKAGE` 检查，见 AGENT-PROTOCOL §13.2）；格式演进需要同步文档。

2. **独立私有快照库 + 物化目录，而不是在用户仓库创建 Git worktree。**
   - **问题**：spec §4.3 倾向 Git Worktree 和 Snapshot Store，但又不允许因创建版本污染用户真实工作区（D-008）。
   - **选择**：在应用数据目录维护完全独立的私有 bare 仓库保存 BaseSnapshot 与每个 Version 的私有提交；版本物化为普通目录 `versions/<session>/<label>/` 供 Agent 编辑，回收时再提交为下一轮（D-008，偏离 spec §4.3 字面措辞）。
   - **理由**：调研证明 linked worktree 会写用户 `.git/worktrees` 并共享对象库；alternates 借对象在用户 `git gc` 后会失效。独立库彻底隔离，既不写用户 `.git`，也能为任意版本建立快照；Agent 面对的是普通目录，不接触 Git 内部结构。
   - **代价**：要自行实现快照引用、物化、保留与（尚未实现的）GC；磁盘占用翻倍；必须处理编码 / EOL / 可执行位 / 路径安全；物化目录可能被外部改动，需在导入 / Apply 时校验。

3. **四条状态轴分离，另加聚合生命周期供界面使用。**
   - **问题**：AI 的判断、人工的接受、修改是否完成、代码是否通过是四件不同的事；一条「已完成」会掩盖「AI 接受但人工还没决策」「实现了但没验证」「批准了但没 Apply」等真实状态。
   - **选择**：`AI Assessment`、`Human Decision`、`Implementation Status`、`Review Approval` 分开存储与展示（AI-REVIEW-POLICY §11）；同时保留领域字段 `Annotation.status`（8 态生命周期）作为列表排序、筛选与按钮推导的聚合状态（实现选择）。
   - **理由**：避免 `accepted = 同意 = 已解决 = 已批准` 的错误捷径；每轴可独立审计；界面按钮可以由状态机直接推导，不需要额外布尔标志。
   - **代价**：状态组合多，用户需要理解徽标；聚合生命周期与四轴之间必须明确同步规则（见 §6.3），否则会出现看似矛盾的组合；规范名称与实现枚举存在命名差异（见 §6.1、第 10 节）。

4. **审批与 Apply 分开。**
   - **问题**：代码审查通过（Review Approval）与把改动写进用户当前工作区（Apply）是两种不同风险；批准时工作区可能已被外部修改。
   - **选择**：只有人工能批准具体版本；`approved` 不等于 `applied`；Apply 必须另行预览、预检、人工确认并事务执行（spec §10、§11）；仅当批准恰好指向目标版本时才可执行。
   - **理由**：批准是评审结论，Apply 是事务操作；分开后既能防止误写未批准内容，也能在 Apply 前发现外部修改、冲突、只读或占用文件；两者分别留历史并支持撤销。
   - **代价**：多一次确认步骤；批准绑定到版本还是比较结果、Apply 后能否撤销批准、Undo 后版本状态都需要明确规定（见 §11）；新版本必须重置审批，否则界面容易显示陈旧批准（RQ-10）。

5. **Original 不可变。**
   - **问题**：AI 修改不能覆盖原始代码；审查需要一个稳定基准；会话开始后用户继续编辑工作区不应悄悄改变基准。
   - **选择**：会话创建时冻结 BaseSnapshot 三层，Original 指 WorkingTree 层；所有 Version 是其后代快照；Original、BaseSnapshot 与源版本禁止任何角色修改（人工与 AI 都禁止），唯一允许写用户工作区的路径是 Apply。
   - **理由**：稳定 Diff 基准、可复现证据、可审计回溯；Agent 没有路径能碰 Original；通过 `Original ↔ HEAD`、`Original ↔ Index`、`Original ↔ 当前工作区` 对比仍能看到外部变化。
   - **代价**：创建会话要捕获并物化大仓库（已有性能修复 PF-3，但每次对比 CurrentWorkspace 仍会重捕获，PF-4）；Original 不跟随用户后续修改；Original 侧批注在版本切换时的处理需要单独规则（见 §8、§11）。

6. **批注锚点与显式失效：重定位绝不猜。**
   - **问题**：AI 修改后行号会漂移；只按行号重绑会把批注挂到错误代码上，误导后续评估与修改。
   - **选择**：锚点保存原始行号、选中行文本哈希、前后各至多 3 行上下文哈希、文件 Blob 哈希、所属版本与侧；版本变化时按内容精确匹配 → 全文移动匹配 → 上下文消歧 → 模糊建议，结果分为 `Exact` / `Moved` / `Ambiguous` / `Stale`，后两者不改写锚点，显式标记失效（spec §5.5、AI-REVIEW-POLICY §8、§14）。
   - **理由**：内容与上下文哈希把「真移动」和「碰巧行号相同」区分开；失效保留原文，由人工决定重新锚定或忽略；AI 在失效锚点上必须请求澄清或说明无法验证，不得假装有效。
   - **代价**：大改动后失效批注会增多，需要人工重新锚定入口（当前未实现）；多轮迁移、Original 侧锚点、Exact 刷新元数据等边界复杂，当前仍有 RC-01 / RC-02 / RC-03 / RM-05 缺陷；模糊建议必须人工确认，不能自动采纳。

7. **多轮版本谱系与隔离。**
   - **问题**：需要同时比较多个方案（A / B / C）与多个修改轮次（A / A2 / A3），又不能覆盖已审查的结果；审批必须针对具体版本。
   - **选择**：根版本分配 A、B、C…，同一基线后续轮次分配 A2、A3…；每个 Version 保存不可变快照、父版本、来源、说明与修改记录；修改任务总是基于源版本创建下一轮目标版本；复制生成独立方案；仅未应用（`Active`）版本可删除；新版本审批从 `Draft` 开始。
   - **理由**：支持方案对比与逐轮收敛；旧版本可回看，批准不会从 A 自动延续到 A2；删除限制保护已落地内容。
   - **代价**：版本谱系与对比预设更复杂（当前有 UB-01 重复谱系、RC-07 复制父级错误、RM-11 删除已批准版本未清审批）；磁盘与快照对象增长；批注迁移、审批重置、默认对比与 Hunk 作用域都必须按版本处理。

8. **不可信 Agent 输出：全量校验、全部或全不、幂等。**
   - **问题**：外部 Agent 可能给出越界状态、错误路径、伪造测试或重复提交；半应用会留下无法解释的混合状态。
   - **选择**：导入前校验 schema、ID、目标版本与目录、路径安全、状态白名单、测试声明与评估；先在内存预演批注变更，全部成功后才写库；以 `(package_id, result_hash)` 去重；Agent 测试只记作报告，不自动执行（AGENT-PROTOCOL §9、§13.2）。
   - **理由**：保护唯一真相源；任何拒绝都不产生部分版本 / 部分状态；重复导入不产生重复版本、审计或状态变化；Agent 报告不能冒充工作台验证。
   - **代价**：合法但非规范的结果也会被拒；错误信息需要清晰展示；被拒绝的导入当前不写记录（不可事后追溯）；跨聚合没有单一事务，进程崩溃仍可能留下部分持久化结果。

---

## 3. 角色与权限

### 3.1 角色

- **人工**：领域 `Actor::Human{name}`，应用启动时从 Git `user.name` / 环境变量解析为固定 `HumanIdentity`；是批注意图、人工决策、审批、Apply 与 Undo 的唯一发起者。
- **AI 评估者**：外部 Agent（经评估文档导入）或测试用固定案例提供者；只提交技术评估、证据、风险、替代方案与澄清问题，不修改代码，不写人工状态。按协议 v0.2，它没有回复字段，评估请求结果禁止非空 `changes`，因此**禁止**回复批注（若要允许需扩展协议）。
- **修改 Agent**：外部 Agent；读取 Review 包，只修改目标版本物化目录并写 `results/agent-result.json`；可以提出评估、以 `changes[].status` 报告结果（`modified` 导入为 `Implemented`、`failed` 导入为 `Failed`，`skipped` / `needs_clarification` 不改实现状态并写入回复）、提交 `unresolved_items` 与测试报告；但不能写人工决策、Resolved、Approved、合并 / 删除批注，协议没有 `Planned` / `InProgress` / `Verified` 报告字段。
- **系统**：`Actor::System` 与 `rw-service` 的机械职责——捕获快照、校验、导入、自动重定位与标 Stale、重置审批、生成计划、事务 Apply、Undo、写审计。系统不能替人作决策，也不能在没有人类显式指令时推进审批或 Apply。

### 3.2 权限矩阵

「允许」表示可以发起该动作；「经校验」表示外部 Agent 只能提交，由服务层校验后落库；「机械」表示系统仅在确定性规则或人类已授权动作内执行。

| 动作 | 人工 | AI 评估者 | 修改 Agent | 系统 |
|---|---|---|---|---|
| 创建批注（行 / 多行 / 选区 / 文件 / 全局） | 允许 | 禁止 | 禁止 | 禁止（仅持久化人工请求） |
| 修改批注正文 / 锚点 | 允许（形成新修订） | 禁止 | 禁止 | 机械：仅 `Exact` / `Moved` 自动重定位与标 Stale，不改正文 |
| 回复批注 | 允许 | 禁止（评估文档无回复字段；评估请求结果禁止非空 `changes`） | 经校验（修改包 `changes[].description` 非空写入回复） | 禁止（`System` 回复被拒） |
| 删除批注 | 允许（已解决不可删，需先重新打开） | 禁止 | 禁止 | 禁止（仅持久化人工删除） |
| 提交 AI 技术评估 | 禁止直接写入；可请求评估 / 修改批注触发 | 允许（经评估文档导入） | 经校验（Agent Result 中的评估） | 机械：严格校验后追加，不覆盖历史 |
| 人工决策：Agree（接受 AI 建议 / 接受驳回） | 允许（仅显式动作） | 禁止 | 禁止 | 禁止（不得推断为已同意） |
| 人工决策：Override（坚持原始批注） | 允许（需指令与风险确认） | 禁止 | 禁止 | 禁止 |
| 人工决策：请求重评（RequestReassessment） | 允许（需填写问题） | 禁止 | 禁止 | 禁止 |
| 人工决策：Defer（暂不处理） | 允许 | 禁止 | 禁止 | 禁止 |
| 修改原始批注（修改正文） | 允许（`edit_body`，新修订） | 禁止 | 禁止 | 禁止 |
| 合并批注（人工确认） | 允许最终确认（保留原 ID 与历史） | 可以提建议，禁止执行 | 禁止 | 仅机械检测关系并展示建议，禁止合并 |
| 更新实现状态（人工兜底：全部实现状态，见 Q9） | 允许（可手动推进 / 回退全部状态；须写操作者、原因与可选证据） | 禁止 | 经校验（仅 `modified` → `Implemented`、`failed` → `Failed`；无 Planned / InProgress 报告字段） | 机械：应用已校验的导入 |
| Verified / Skipped / 返工（Implemented·Verified → InProgress） | 允许（Verified 需符合 Q9 证据规则） | 禁止 | 禁止（协议不提供） | 机械：仅应用人工动作 |
| Resolve / Reopen | 允许 | 禁止 | 禁止 | 禁止 |
| 确认修改计划（`approved_by`） | 允许 | 禁止 | 禁止 | 禁止（可创建待确认计划） |
| 推进审批阶段 / 开始人工审查 | 允许 | 禁止 | 禁止 | 禁止（新版本重置审批是机械副作用） |
| 批准 / 请求修改 / 撤销批准 | 允许 | 禁止 | 禁止 | 禁止 |
| Apply / Undo | 允许 | 禁止 | 禁止 | 机械：在人工确认并满足门禁后执行与记录 |
| 自动重定位 / 标 Stale | 可手动重新锚定或忽略（待实现） | 禁止 | 禁止 | 机械：按算法结果执行并审计 |
| 导出 Review 包 / 导入 Agent 结果 | 发起 | 禁止 | 禁止（仅写结果文件与目标目录） | 机械：执行导出 / 校验导入 |
| 修改 Original / BaseSnapshot / 源版本 | 禁止 | 禁止 | 禁止 | 禁止 |

**当前实现（权限守卫差异，无缺陷编号）**：

- 领域层对 `require_human` / `require_agent` 的执行并不完整：`ReviewApproval` 的三个阶段完成方法（`mark_ai_assessment_completed`、`mark_implementation_completed`、`mark_verification_completed`）与 `restart_for_new_version` 没有角色守卫；服务层目前统一以人工身份调用，但领域 API 可被绕过。按本文，审批阶段推进必须仅限人工。
- `Annotation::update_implementation` 只对 `Skipped` 强制人工；Agent 目前也能设置 `Verified`，也能把 `Implemented` / `Verified` 退回 `InProgress`。按本文，Agent 经协议导入最多设置 `Implemented` / `Failed`（协议无 Planned / InProgress / Verified 字段；未来若增加 in_progress 报告再升版并明确映射），`Verified`、人工兜底的全部状态与返工回退只允许人工。
- `set_stale`、`relocate_anchor`、`add_modification_record` 没有角色守卫；服务层当前传人工身份，但领域 API 允许 Agent / System 调用。按本文，这些路径只能由人工或系统的机械重定位触发。
- `resolve` / `reopen` / 人工实现状态更新：`rw-ui-review` 已实现按钮、启用规则与 `ReviewPanelLifecycleEvent`，但 `rw-service` 无对应接口、`rw-app` 未订阅，按钮目前无效果（RM-01，部分修复）。

---

## 4. 核心对象

### 4.1 交互所需的对象与字段

下表只列交互与状态展示需要的字段；完整定义见 `crates/core`、`crates/annotation`、`crates/ai-review`、`crates/agent-bridge` 与 AGENT-PROTOCOL。

| 对象 | 关键字段 / 取值 | 交互含义 |
|---|---|---|
| 会话 `ReviewSession` | `id`、`title`、`repo_root`、`created_at`、`base`、`version_ids`、`approval`、`authorization`、`status`（`Active` / `Closed`） | 会话是阶段二的容器；一个会话对应一个仓库；`authorization` 默认 `HumanConfirmationRequired`，另有 `AutoExecuteAuthorized{annotation_ids, authorized_by, authorized_at}` |
| BaseSnapshot（Original） | `Head` / `Index` / `WorkingTree` 三层；文件内容、状态、路径与 Git 元数据；Original = WorkingTree 层，含未跟踪且未忽略文件 | 会话创建时冻结；Original 只读；三层都能作为对比端（`Original` / `Head` / `Index` / `CurrentWorkspace`） |
| 版本 `Version` | `id`、`session_id`、`label`（A、B、A2…）、`parent`（`Base` 或 `Version{version_id}`）、`source`（`Human` / `AgentResult{package_id}` / `Copy{from}`）、`snapshot_ref`、`description`、`created_at`、`created_by`、`status`（`Active` / `Applied` / `Deleted`）、`change_records` | 可审查、可批准、可 Apply 的代码单元；快照不可变，物化目录可被 Agent 编辑后再回收 |
| 对比与预设 | 左右端：`Original` / `Head` / `Index` / `Version(version_id)` / `CurrentWorkspace`；预设：`Original ↔ 各版本`、`父 ↔ 子`、`根血缘两两`、`Original ↔ 当前工作区` | 决定中间 Diff 展示什么；默认 `Original ↔ 最新版本`，无版本时 `Original ↔ 当前工作区`；切换时尽量保留当前文件与滚动位置 |
| 批注 `Annotation` | `id`、`session_id`、`version_id`、目标（`Line` / `Range` / `Selection` / `File` / `Global`）、`body`、`body_revisions`、`replies`、`assessments`、`human_decision`、`implementation_status`、`decision_revision`、`implementation_decision_revision`、`stale`、`modifications`、`audit`、`status`（生命周期聚合） | 审查的基本单元；`version_id` 表示当前归属版本；`assessments` 只追加；`stale` 与四轴正交 |
| 批注锚点 `CodeAnchor` | `file`、`side`（`Original` / `Version`）、`start_line`、`end_line`、`original_line`、`selected_text`、`content_hash`、`context_hash`、`blob_hash`、`version_id`；行号 1 起始闭区间 | 文件级与全局批注没有锚点；行 / 多行 / 选区批注必须有锚点；锚点不可只靠行号 |
| 批注修订 `AnnotationRevision` | 正文、编辑者、时间、`status_before`、`previous_decision` | 保留原始正文与每次修改；界面「修改批注」产生新修订，禁止删除式归档 |
| 回复 `Reply` | `author`、`body`、`created_at` | 纯对话；不改变任何状态轴或生命周期 |
| AI 评估 `AiAssessment` | `verdict`（`Accepted` / `PartiallyAccepted` / `Rejected` / `NeedClarification`）、`confidence`、`intent`、`reasoning_summary`、`evidence[]`（`file`、`start_line`、`end_line`、`description`、`kind`：`Fact` / `Inference`）、`risks[]`、`alternative`、`questions[]`、`requires_human_decision`、`assessor`、`assessed_at`；评估文档另含 `planned_changes`、`inferences`、`relations[]`、`assessment_id`、`comment_id` | 只追加的评估历史；界面展示最新一次；`confidence` 是模型自评，不是客观概率；证据必须可定位 |
| 人工决策 `HumanDecision` | `kind`：`AgreeWithAi` / `Override{instruction, risks_acknowledged}` / `RequestReassessment{question}` / `EditAnnotation`（历史兼容）/ `Defer`；`decided_by`、`decided_at`、`note`、`assessment_index`；待决策用 `None` 表示 | 只有人工可写；界面上的「修改批注」走正文修订而不是 `EditAnnotation` 决策；`note` 保存补充说明 |
| 批注关系 `AnnotationRelation` | `kind`：`Duplicate` / `Conflict` / `SameTarget` / `Dependency`（序列化/协议为 `duplicate` / `conflict` / `same_target` / `depends_on`，AI 声明还支持 `affects` / `invalidates`）；`source_id`、`target_id`、`reason`、`similarity`、`conflicting_terms` | 机械检测只给建议，不合并 / 修改 / 删除；冲突可由 AI 声明；界面在「关联批注」展示四类机械关系及 AI 声明的 `affects` / `invalidates`；合并是否纳入 v1 见 Q13 |
| 实现状态 `ImplementationStatus` | `NotStarted`、`Planned`、`InProgress`、`Implemented{version_id}`、`Verified{version_id}`、`Failed{reason}`、`Skipped{reason}` | 记录修改进展；不含 `Resolved`（解决在生命周期轴）；`Implemented` / `Verified` 关联目标版本 |
| 审批 `ReviewApproval` | `state`：`Draft`、`AiAssessmentCompleted`、`ImplementationCompleted`、`VerificationCompleted`、`HumanReview`、`RequestChanges`、`Approved{version_id, by, at}`；`audit` | 绑定具体版本；当前会话只保存一个审批对象，批准 B 即替换 A 的批准（是否改为按版本保存见 Q3）；`approved` 不等于已 Apply；新版本重置为 `Draft`；界面把 `approved` 称为「已批准 版本 X」 |
| 修改计划 `ModificationPlan` | `source_version`、`target_version`、`tasks[]`（`annotation_id`、`action`：`Modify` / `Skip{reason}` / `Clarify`、`description`）、`approved_by`（`Option<Actor>`） | 导出修改任务前必须生成并由人工确认；确认页应列出源版本全部批注及处置状态（纳入 / 未纳入原因），允许人工纳入 / 排除、切换动作、编辑说明与原因（见 Q11）；跳过必须有原因 |
| Review 包 | `manifest.json`、`annotations.json`、`plan.json`（仅修改包）、`prompt.md`、`review.md`、`context/<id>.md`、Agent 写入的 `results/agent-result.json`；类型 `modification` / `assessment_request` | 文件协议的交换单元；`prompt.md` 与「复制 Prompt」逐字节一致；不复制完整源码树，目标工作目录另行指向；评估请求不创建目标版本、无 `plan.json` |
| Agent 结果 `rw.agent-result/v1` | `session_id`、`source_version`、`new_version`（修改包必填，评估请求包禁止）、`agent`、`changes[]`（`annotation_id`、`status`：`modified` / `skipped` / `failed` / `needs_clarification`、`description`、`files`）、`modified_files`、`deleted_files`、`tests[]`、`unresolved_items[]`、`assessments[]`（完整 `rw.assessment/0.1` 数组）、`notes` | 禁止 `resolved` / `approved` / 人工状态字段；评估请求包结果要求 `changes` / `modified_files` / `deleted_files` 为空、`assessments[]` 给出评估文档；导入前严格校验；重复导入按幂等键识别；目标版本物化目录必须匹配 |
| Apply 记录 | `ApplyScope`（`Whole` / `Files(Vec<String>)` / `Hunks(BTreeMap<String, Vec<String>>)`）、`ApplyMode`（`Entire` / `Files` / `Hunks`，持久化与历史展示用）、`ApplyPlanPreview`、预检结果、`ApplyHistoryRecord`（`version_id`、`mode`、`tx_id`、`journal_path`、`state`、`created_at`）、journal / 备份 | 仅人工触发；先预览后执行；成功后版本 `Applied`；可撤销；不写 Git |

### 4.2 概念关系

```text
                         ┌──── BaseSnapshot（只读）────┐
                         │ HEAD / Index / WorkingTree  │
                         └──────────────┬──────────────┘
                                        │ 会话创建时捕获
                                        v
 ReviewSession 1 ──拥有──> Version（谱系：A → A2 → A3；B → B2）
      │                          │ 1
      │                          │
      │                          ├──< 对比预设 / 对比端 >
      │                          │            │
      │                          │            v
      │                          │        DiffView（复用阶段一）
      │                          │            │ 添加批注
      │                          v            v
      │                     Annotation 1 ──< 锚点 / 修订 / 回复 / 关系
      │                          │
      │              ┌───────────┼───────────────────────────┐
      │              v           v                           v
      │      AI Assessment   Human Decision          ImplementationStatus
      │      （只追加历史）   （只有人工）             （可实现/验证/跳过/失败）
      │              │           │                           │
      │              └─────人工决策后───────────> ModificationPlan
      │                                              │
      │                                              v
      │                         Review 包（文件协议）⇄ 外部 Agent
      │                                              │
      │                              结果导入 → 目标版本填充 / 新轮次
      │                                              │
      │                                              v
      │                     ReviewApproval（绑定版本）──批准──> Apply（工作区）
      │                                                              │
      │                                                              ├─ ApplyHistory / Undo
      │                                                              └─ journal / 启动恢复
      │
      └──────────────── 审计事件 / 导入记录 / 版本变更记录 ────────────────┘
```

---

## 5. 端到端交互流程

### 5.1 主流程总图

```text
人工                         工作台（rw-service / 状态机）                外部 Agent
 │                                   │                                      │
 ├─1 新建会话 ──────────────────────>│ 捕获 HEAD/Index/WorkingTree          │
 │<─ 打开会话（Original + 版本栏）────┤ BaseSnapshot；approval = Draft        │
 ├─2 建立版本（新建/复制/回收）──────>│ Version A / B / A2…（物化目录）        │
 ├─3 选对比、看 Diff、接受/拒绝 Hunk─>│ Diff + 批注/行标记（不写文件）         │
 ├─4 从行/选区/工具栏加批注 ─────────>│ 锚点哈希 + Created + 审计            │
 ├─5 导出评估请求包 ────────────────>│ assessment_request 包（无 plan）      │
 │──────────── 复制 Prompt / 打开目录 ──────────────── 运行 Agent ─────────>│
 │<─────────────────────── 写 results/agent-result.json（assessments[]）────┤
 ├─6 导入 Agent 结果（或单条 rw.assessment/0.1）──>│ 严格校验；错误阻止；警告随评估显示    │
 │<─ AI 卡展示（证据/风险/替代/问题）─┤ 追加 assessment，不覆盖旧评估         │
 ├─7 人工决策（Agree/Override/…）───>│ 写 human_decision、审计、重置实现轴  │
 ├─8 导出修改任务 ──────────────────>│ 建下一轮占位目标版本 + 生成计划       │
 ├─9 确认修改计划 ──────────────────>│ approved_by = 人工；写 plan.json      │
 │──────────── 复制 Prompt / 打开目录 ──────────────── 修改目标版本目录 ────>│
 │<────────────────────────────── 写目标目录 + agent-result.json ───────────┤
 ├─11 导入 Agent 结果 ──────────────>│ 校验、幂等、应用占位版本与批注        │
 │<─ 新版本（A3）+ 摘要（文件/状态/测试/警告）─┤ 新审批 Draft；触发重定位     │
 ├─12 重新 Review + 第 N 轮 ────────>│ 更新/标记失效；保留历史               │
 ├─13 推进阶段并批准版本 ───────────>│ HumanReview → Approved（具体版本）     │
 ├─14 Apply 预览 → 执行应用 ────────>│ 预检 + 事务写入工作区 + Apply History │
 └─15 Apply 历史 → 撤销 ────────────>│ 校验哈希 → 恢复文件 → 状态 undone     │
```

### 5.2 主流程走查

**1）创建会话。**
- **用户**：在欢迎页点「打开仓库」或按 `Ctrl+Shift+O` 选择 Git 仓库；顶栏「会话 ▾」→「新建会话」，输入标题（占位「输入会话标题（支持中文）」），点「创建」。
- **看到**：会话选择器「会话（N）」与新建表单；任务「创建会话：…」、状态「正在创建会话：…」；成功后进入会话模式，版本栏只有 `Original`，提示「已打开会话：{标题}（N 个版本）」。
- **系统**：`create_session` 捕获 HEAD / Index / WorkingTree 三层到私有快照库，WorkingTree 层包含未跟踪且未忽略文件；创建 `ReviewSession`（`Active`、审批 `Draft`、授权默认 `HumanConfirmationRequired`）并持久化。不写用户 `.git` 或工作区。
- **下一步**：建立版本，或先比较 `Original ↔ 当前工作区` 查看已有改动。

**2）得到第一个版本。**
- **用户**：用「新建版本(Original)」或「新建版本(选中)」创建版本（填写说明或留空）；或用「复制」建立新方案，或用「回收目录修改」把已有版本的物化目录提交为它的下一轮；修改任务导出也会自动创建下一轮目标版本。当前没有从 Original 直接由 AI 生成根版本的入口（§1.3，Q1）。
- **看到**：版本芯片 `Original`、`版本 A`；内联表单（「输入版本说明（可留空）」「创建」「取消」）；新版本按 `Original ↔ 新版本` 或 `父版本 ↔ 新版本` 打开对比；若快照没有变化，提示「{label}：没有文件变更」。因新建根版本快照恒等于 Original，首次新建后通常无 Diff 可审，界面应按 §1.3 提示下一步入口。
- **系统**：`create_version` 在 `parent = Base` 时分配根标签（A、B、C…）且快照等于 Original；`parent = Version` 时分配下一轮标签（A→A2→A3）且快照等于父版本；物化到 `versions/<session>/<label>/`；新版本创建会把非 `Draft` 审批重置为 `Draft` 并记 `approval_restarted`。根版本**只能**由「新建版本(Original)」（快照等于 Original，无改动）或「复制」产生；当前 `copy_version` 分配新根标签（A→B 等）但把 `parent` 错记为源版本并把来源写成 `Copy`（RC-07，未修复；设计应为 `Base`，见 Q1）。「回收目录修改」必须先有选中的活跃版本，调用 `allocate_round(source.label())` 并写 `VersionParent::Version`，只能把该版本物化目录提交为它的下一轮（A→A2），不能直接生成根版本。
- **下一步**：在对比中审阅差异、接受 / 拒绝 Hunk、添加批注。**设计选择**：`A`、`B` 是并列方案根，`A2`、`A3` 是同一方案的多轮；复制版本只复制快照，不复制批注（确认提示应说明「仅复制代码快照，不复制批注与评估」，是否改为携带见 Q1）。

**3）Diff Review。**
- **用户**：选择对比预设或直接用「左: …」「右: …」选端；左侧点变更文件；切换「双栏 / 独立 / 统一」、行内模式、显示 / 忽略空白；用 Hunk 导航或 `Alt+Down` / `Alt+Up` 定位，再接受 / 拒绝；需要时查找、跳转行、复制。
- **看到**：左侧对比变更列表；中间标题与 `+added -deleted ~modified`、`Hunk i/N`、行号栏 Hunk / 批注标记；当前 Hunk 的接受 `✓` / 拒绝 `✕`；状态「已加载 {path}：{stats}」；当对比两侧分别为 Git 存储形式（HEAD / Index）与工作区形式（Original / Version / CurrentWorkspace）时，给出换行提示并自动启用 `ignore_eol`（按侧的类型触发，不比较内容实际 EOL；状态栏固定显示「EOL: 已忽略（两侧换行形式不同）」，两侧同为 LF 也会触发）。
- **系统**：按对比端经 `load_pair` 读取两侧字节并后台计算 Diff；按当前对比涉及的版本及其祖先版本组装批注行标记；Hunk 决策按作用域保存在内存，不写版本、不改批注。当前实现：切换对比时未取消在途 Diff，旧结果可能落到新对比（RQ-04，未修复）；Hunk 决策未按版本作用域接入（RQ-03，部分修复）。
- **下一步**：添加批注、调整 Hunk 选择，或切换对比 / 文件继续看。

**4）添加批注。**
- **用户**：悬停代码行点「添加批注」；或拖选行范围后点「添加批注」；或用审阅工具条「文件批注」「全局批注」；在面板底部「新建批注」选择类型并输入正文，点「创建批注」。
- **看到**：右侧 Review 面板自动展开并滚到底部；上下文标签如 `src/pricing.rs : 120-125`、`…（文件级）`、`全局 Review 意见`；类型 chip 行 / 多行 / 选区 / 文件 / 全局；创建后提示「已创建批注：{location}（{kind_label}）」并应选中新批注。当前实现：创建后列表与详情仍停留旧批注（UB-02，部分修复）。
- **系统**：以人工身份 `Annotation::new`；对行 / 多行 / 选区从对应快照（Original 或 Version 侧）取行文本，用 `try_create_anchor` 生成带哈希的 `CodeAnchor`；文件级只记文件；全局无文件无锚点。批注初始生命周期 `Created`、无评估、`human_decision=None`、实现状态 `NotStarted`，写 `created` 审计并持久化。
- **下一步**：继续加批注，或进入 AI 评估（步骤 5）。当前实现：点击版本侧锚点归属该版本；点击 Original 侧归属当前审查版本（右版本优先，其次左版本，其次版本栏选中）；`HEAD` / `Index` / `当前工作区` 侧不支持锚点，提示「当前对比侧（HEAD / 暂存区 / 当前工作区）不支持批注锚点；请切换到 Original 或版本侧」。

**5）导出并让 AI 评估。**
- **用户**：在「导出 Review 包」中包类型选「评估请求」、选源版本，点「导出评估请求包」或按 `Enter`；完成后点「复制 Prompt」并把 Prompt 交给外部 Agent。**设计**：面板单条 AI 卡上的「请求 AI 评估」打开评估请求导出流程并预选当前批注所在版本（不是直接选 JSON）；顶栏 / 工具条「导出 Review 包」与面板头同名入口打开同一导出对话框。评估请求包导出所选源版本的**全部批注**（含已有评估与人工决策，随 `annotations.json` 导出；导入只追加评估，不覆盖人工状态）；是否增加「全部 / 仅未评估 / 已选」范围选择列为设计项（Q11 附带确认）。无版本或无批注时提示并禁用导出。
- **看到**：配置阶段显示包类型与源版本；导出中显示忙碌与「取消」；完成页显示包标识、包目录、来源版本、包含内容、逐行 Prompt，以及「复制 Prompt」（复制后变「已复制 Prompt ✓」）、「打开目录」、「完成」。评估请求不创建目标版本，也没有 `plan.json`。
- **系统**：`export_package(..., AssessmentRequest)` 生成 `manifest.json`、`annotations.json`、`context/<id>.md`、`prompt.md`、`review.md`；Prompt 要求 AI 只做技术评估、不修改任何代码、不写人工状态字段（[AGENT-PROTOCOL §8.2](AGENT-PROTOCOL.md)）。按协议 v0.2，Agent 返回同目录 `results/agent-result.json`（`rw.agent-result/v1`，`assessments[]` 内嵌完整 `rw.assessment/0.1`，`comment_id` 为批注 UUID；`changes` / `modified_files` / `deleted_files` 必须为空，禁止 `new_version`）。
- **下一步**：在「导入 Agent 结果」选择评估请求包的 `results/agent-result.json`（步骤 6）；仅当只评估单条批注且拿到独立 `rw.assessment/0.1` JSON 时走「导入 AI 评估」。

**6）导入 AI 技术评估。**
- **用户**：首选入口为「导入 Agent 结果」（顶栏或面板头），选择评估请求包目录下的 `results/agent-result.json`，按选中批注绑定多份评估并写入；备选入口为 Review 面板选中一条批注后点工具条「导入 AI 评估」，选择单个 `rw.assessment/0.1` JSON（按当前选中批注绑定）。
- **看到**：单条导入校验通过且无警告提示「校验通过：无错误、无警告」；有警告提示「校验通过，N 条警告（已保存评估）：…」，警告同时显示在 AI 评估卡「AI 评估校验提示（rw-ai-review）」下；有错误提示「校验未通过（N 个错误，导入已阻止）：…」且不保存。成功后评估卡显示评估序号：仅一条评估时「第 1 次评估」，多条时「第 {N} 次评估（共 {N} 次，展示最新）」。评估请求包经「导入 Agent 结果」时使用导入摘要（见 §7.6），按包幂等。
- **系统**：`import_assessment` 严格解析并校验（schema、必填字段、证据文件与行号、结论必备项、伪造测试声明、Stale 警告、状态可接受性），评估者必须是 Agent 语义；校验失败不改批注；通过后追加 `assessments`，不覆盖旧评估；生命周期按当前状态进入 `Assessed` 或保留（见 §6.2）。评估请求包的 `validate_assessment_request_result` 强制 `changes` / `modified_files` / `deleted_files` 为空，协议要求 `assessments[]` 给出评估文档；导入幂等键 `(package_id, result_hash)`，不创建版本。`requires_human_decision=false` 仅当 `accepted` 且会话显式授权才可能通过；服务层默认不授权，该值实际被拒（RM-10，已修复；授权入口见第 11 节 Q2）。当前实现：校验警告只存在内存，重开会话后不恢复显示（无缺陷编号）；「请求 AI 评估」仍直接打开单条 JSON 选择框（无缺陷编号，见 §10）。
- **下一步**：人工决策（步骤 7）、要求重评，或补充批注后重导。

**7）人工决策。**
- **用户**：查看 AI 评估与证据，在「人工决策」区点「接受 AI 建议」「坚持原始批注」「要求进一步解释」「修改批注」或「暂不处理」；Override 需填写指令并逐项确认风险；要求进一步解释需填写问题；修改批注进入正文编辑。
- **看到**：评估卡显示结论 pill、自评置信度、意图、意见、「技术依据（点击定位）」、风险、替代方案、澄清问题；决策卡显示当前决策摘要与提示，例如「请选择：接受 AI 建议、坚持原始批注、要求进一步解释、修改批注或暂不处理。」；成功后提示「已记录人工决策：{标签}」。
- **系统**：`record_decision` 以人工身份调用 `Annotation::decide`：至少一条评估；校验 Override 指令非空与风险确认、重评问题非空；按当前状态决定是否允许；写 `human_decision`、递增 `decision_revision`、把实现状态重置为 `NotStarted`（清空 `implementation_decision_revision`；该跨轴重置偏离政策 §11.5「不得隐式改写另一轴」，待与政策统一，见 §6.3、Q14）、写 `decision_recorded` 审计。`AgreeWithAi` 接受驳回只表示不修改，不删除批注；Override 记录完整原评估引用、人工指令、已确认风险与最终执行关联（[AI-REVIEW-POLICY §9.1](AI-REVIEW-POLICY.md)）。当前实现：核心只校验风险确认至少一条非空，界面要求逐项确认全部风险（RM-07，部分修复）；Override 目前对所有评估结论都启用，且已批准版本的批注仍可决策、未被 UI 禁用（见第 11 节 Q8、Q4）；核心允许 Agree / Override / Defer 之间任意直接切换，未按政策 §11.2 限制为先「要求进一步解释」（见 §6.2.2、Q8）。
- **下一步**：导出修改任务（步骤 8），或对接受驳回 / 暂不处理人工解决，或要求重新评估。

**8）导出修改任务。**
- **用户**：点「导出 Review 包」，包类型选「修改任务」，选择源版本，点「下一步：生成修改计划」或按 `Enter`。
- **看到**：进入 `PreparingPlan`，任务「创建占位版本…」「生成修改计划…」，此阶段只提供「取消」；随后进入修改计划确认页，显示源版本、目标版本（例如 `版本 A2 → 版本 A3`）与任务列表。**设计**：确认页必须逐条列出源版本全部批注及处置状态——「纳入（修改 / 跳过 / 澄清）」或「未纳入（原因：未决策 / 已解决 / 失效 / 冲突）」；默认按推导规则填充，但允许人工勾选纳入 / 排除、切换动作、编辑说明或跳过原因；空计划、含未决策批注、含冲突批注显示黄色 / 红色警告并解释原因（未决策与冲突不得静默略过，政策 §10）。当前实现：确认页只读展示自动推导任务（`derive_from` 静默忽略未决策与已解决批注），无逐条选择与编辑，空计划只显示黄色警告；计划可编辑性与范围见 Q11。
- **系统**：后台 `create_version(parent = Version(source))` 创建下一轮占位目标版本（快照先等于源版本，物化目录就绪；若原审批非 `Draft` 会重置审批）；`build_plan` 按源版本批注的默认推导规则生成 `ModificationPlan` 并存库。**设计**：目标版本创建与审批重置应推迟到确认页人工确认计划时，或在取消 / 返回修改时删除占位版本并恢复原审批（见 Q11）。当前实现：占位版本立即出现在版本栏，界面可能尚未刷新审批状态（RQ-10，未修复）。
- **下一步**：核对任务并确认计划（步骤 9）。

**9）确认修改计划。**
- **用户**：在修改计划确认页检查任务、处置状态与警告，确认前可在设计允许范围内调整纳入项、动作与说明，点「确认修改计划并导出」或按 `Enter`；若需改源版本 / 包类型，点「返回修改」。
- **看到**：`Exporting` 忙碌态；完成后 `Done` 页显示包标识、包目录、来源 / 目标版本、包含内容、Prompt 全文与「复制 Prompt」「打开目录」「完成」。取消导出或返回修改时须明确提示占位版本与原审批的处置（Q11）。
- **系统**：`confirm_plan` 以人工身份调用 `ModificationPlan::approve` 写入 `approved_by`（重复确认被拒）；`export_package` 生成 `manifest.json`、`annotations.json`、`plan.json`、`prompt.md`、`review.md`、`context/*.md`，`prompt.md` 与「复制 Prompt」逐字节一致。设计上 Modification 包必须已由人工确认；当前服务层只要求存在已保存计划、由 UI 先确认；导入端在计划未确认时默认拒绝（RM-02，已修复；协议 §6 文案与实现不一致见步骤 11）。当前实现：导出中按「取消」或 `Esc` 只递增代次关闭对话框，后台无法中止，可能留下已创建但界面未刷新的占位版本（无缺陷编号）。
- **下一步**：把包与 Prompt 交给外部 Agent（步骤 10）。

**10）Agent 修改。**
- **用户**：复制 Prompt、打开目标版本目录（「打开目录」）；在外部 Agent 中执行修改任务。
- **看到**：工作台不提供实时进度；占位版本目录 `versions/<session>/<label>/` 是唯一可改代码目录，包目录内 `results/agent-result.json` 是唯一结果文件。
- **系统**：不调用模型、不控制 Agent CLI。Prompt 规定：批注不是命令；已接受驳回不执行；Override 按人工最终确认指令执行；不改无关代码、不覆盖 Original / 源版本；只写目标版本目录；保留风格与编码 EOL；不伪造测试；返回结构化修改记录（[AGENT-PROTOCOL §8.1](AGENT-PROTOCOL.md)）。结果中 `changes[].status` 只能是 `modified` / `skipped` / `failed` / `needs_clarification`，测试记录只作为 Agent 报告。
- **下一步**：导入 `results/agent-result.json`（步骤 11）。

**11）导入结果，得到新版本。**
- **用户**：点「导入 Agent 结果」或面板右上「导入结果」，选择 `results/agent-result.json`（修改包或评估请求包）。
- **看到**：失败弹出「导入 Agent 结果失败」与红色横幅「导入被拒绝：Agent Result 未通过协议校验或包清单校验，未修改任何数据」，摘要列出可操作错误；成功弹出「Agent Result 导入结果」摘要：包标识、结果哈希、Agent 来源、新版本轮次、文件变更、实现状态更新、AI 评估、测试记录（未实际执行或缺少字段标黄并带 `⚠ `）、警告、未解决事项；重复导入时摘要黄色横幅为「重复导入：该 Agent Result 已经导入过，本次未重复应用任何修改（幂等保护）」；成功后版本栏选中该轮次并刷新对比与 Review 面板。
- **系统**：定位包目录、核对会话、计算规范化结果哈希；若 `(package_id, result_hash)` 已存在则直接返回 `duplicate`，不创建 / 不重复审计 / 不改状态，服务层警告为「重复导入：该 Agent Result 已经导入，本次未重复应用」。否则按包类型校验：修改包要求 `plan.json` 已由人工确认（仅会话显式授权全部任务时才允许未确认计划）、目标版本 `Active` 且未获人工批准、目标工作目录等于工作台物化目录、变更只引用 `modify` 任务；评估请求包要求 `changes` / `modified_files` / `deleted_files` 为空且 `assessments[]` 给出评估文档；共同校验状态白名单、路径安全、测试声明与评估；先在内存预演批注变更，全部通过后写库。将目标版本目录回写为快照（同一版本 ID 被填充，不新增第二个版本记录——实现选择），更新说明与修改记录，写入导入记录。测试声明区分硬错误与警告：缺 `command` / `exit_code` / `output_summary` 规范化为 `not_executed` + 警告 + 摘要标黄并仍导入；`status` 与 `exit_code` 矛盾为 `TEST_INVALID` 整包拒绝；评估自称测试通过而无测试记录为 `ASSESSMENT_INVALID`（`unverified_test_claim`）。当前实现：AGENT-PROTOCOL §6 仍写「计划未确认允许导入并警告」，与 §10.2 及 `verify_plan_tasks` 校验不一致，本文以校验实现为准并应同步修订协议；版本来源仍显示人工（UB-03，未修复）；未做源 / 目标逐字节 Diff 校验与包过期（`STALE_PACKAGE`）检查；被拒导入不写记录；取消导出 / 计划确认后的占位版本清理未定义（Q11）。
- **下一步**：在新轮次继续 Review（步骤 12）。导入失败时摘要应给出下一步：按错误修正结果文件或目标目录后重试、保留或删除占位版本、或放弃该轮；包过期应拒绝并列出变化项，提供重新导出或在仅无关变化时显式确认继续（设计，见 §7.6）。

**12）重新 Review 与修改后验证。**
- **用户**：查看自动切换的新对比（通常是 `父版本 ↔ 新版本`；需要看整体方案时手动切 `Original ↔ 新版本`；复制来源为 `Original ↔ 新版本`），逐条检查批注、失效提示、实现状态、测试记录与新的 AI 评估；按需新增批注、重新锚定 / 忽略失效批注、重新决策，或再发起一轮修改。
- **看到**：版本芯片如 `版本 A3`；若右侧从旧轮次切到后代轮次，提示「重定位 {from} → {to}：精确 a，移动 b（已更新锚点），模糊 c（已标记失效），失效 d（保留并警告）」；失效批注保留原文并显示「已失效」与原因（候选 / 相似度建议）；新版本审批为「草稿」。导入后应展示相对源版本的变更文件 / 行摘要与实现状态列表，并分区列出测试记录：Agent 报告（只读：命令、退出码、来源=Agent 报告、状态 passed / failed / not_executed / flagged）与工作台 / 人工验证记录（若实现）；v1 不自动执行或复跑 Agent 提交的测试命令，Verified 门槛见 Q9。`skipped` / `needs_clarification` 批注不改实现状态，保持待人工决策或人工跳过；`failed` 进入 `Failed` 并可带原因。
- **系统**：刷新版本与 Review 快照；若新右侧是旧右侧的后代则调用 `relocate_annotations`（当前实现有 RC-01 / RC-02 / RC-03 / RM-05 缺陷）；更新审批为 `Draft`；加载新版本变更列表与 Diff；为每条批注更新实现状态、追加评估 / 回复。当前实现：版本列表刷新后未主动刷新审批快照，界面可能仍显示旧批准（RQ-10，未修复）；修改前后差异未提供一键对比（默认 `父版本 ↔ 新版本`，手动可切 `Original ↔ 新版本`）；测试报告只展示在导入摘要中。
- **下一步**：继续人工处理，或推进审批（步骤 13）。

**13）审批。**
- **用户**：在审批阶段条按状态推进：「标记 AI 评估完成」→「标记修改已实现」→「标记验证已完成」→「开始人工审查」；进入「人工审查中」后，在面板底部「最终审批（人工）」查看审查摘要并点「批准此版本（{版本}）」或「请求修改」；已批准时「请求修改」等价于撤销批准。**设计**：前两个阶段按钮应按数据门禁（至少一条评估 / 至少一条实现或验证记录，缺失项列明），验证阶段按 Q9 证据规则；阶段按钮前置条件与批准门禁见 Q4；会话当前只保存一个审批，批准 B 会替换 A 的批准，是否改为按版本保存见 Q3。
- **看到**：审批标签依次为「草稿」「AI 评估已完成」「实现已完成」「验证已完成」「人工审查中」「已要求修改」「已批准 版本 X」；提示如「等待 AI 评估完成。」「人工审查中：可批准当前版本或请求修改。」「版本已获人工批准，但尚未自动落地；Apply 仍需单独人工确认。」；已批准显示「已批准：{版本} · 批准人 {by} · {at}」；固定提示审批绝不自动完成。当前实现：审批卡未渲染审批审计，也没有前置核对清单（无缺陷编号）；设计应在批准前展示并确认（见 §7.7、第 11 节 Q3、Q4）。
- **系统**：`update_approval` 以人工身份执行状态机转换并写审计；`approve` 记录 `{version_id, by, at}`，要求版本属于会话且非删除；任何新版本创建都把审批重置回 `Draft`（旧批准不延续）。AI、导入与评估都不能推进审批。当前实现：删除已批准但未应用的版本不会清理审批（RM-11，未修复）。
- **下一步**：Apply（步骤 14）；或请求修改后回到 Review / 导出下一轮。

**14）Apply 到工作区。**
- **用户**：点「应用到工作区」；选择目标版本与范围（「整个版本」「选中文件」「已接受的 Hunk」）；查看逐文件预检；点「执行应用」；若审批未就绪点「打开审批面板」。
- **看到**：预览列出每个文件的操作、预检结论（`OK` / 外部修改 / 冲突 / 只读 / 占用 / 非法路径 / 父路径为文件 / IO 错误）与说明、写入 / 删除数量与字节数；审批门禁显示「审批：已批准版本 {label} ✓（批准人：{name}）」或「审批：尚未批准该版本」/「审批：已批准的是其他版本」；未满足条件时「执行应用」禁用并解释缺哪一步。预检失败时列出受影响文件与外部差异，提供「重新预检 / 重新对比」或取消，禁止继续执行。成功后显示历史行号、模式与写入 / 删除文件列表，状态提示「{message}（未执行 Commit / Push / Reset / Checkout；可在 Apply 历史中撤销）」，版本芯片显示 `✓`。
- **系统**：`plan_apply` + `preflight` 只读检查，不写工作区；`execute_apply_preview` 必须从 `Approved{version_id}` 指向版本的不可变快照出发，按选定 `ApplyScope` 重新推导并校验待写变更：逐文件确认变更集合与批准版本、范围及 DiffOptions 一致，任何不一致或外部传入的任意 plan 一律拒绝且不写任何文件（RS-6 的规范依据）；再次校验批准人为当前人工；创建 journal 目录并调用 `rw-apply` 事务写入（同目录临时文件、备份、SHA 校验、失败回滚、启动恢复）；版本标记 `Applied`；写入 `ApplyHistoryRecord`；保留编码 / BOM / EOL。执行中关闭覆盖层不得丢失结果，必须刷新版本与历史（RQ-05 / RQ-06 的设计要求）。当前实现：只校验批准版本 id、不校验 `plan.changes` 属于该版本（RS-6，未修复）；执行中关闭覆盖层会静默丢弃结果（RQ-05，未修复），可重新武装并发执行（RQ-06，未修复）；崩溃在「工作区已改、历史未记」窗口仍存在（RS-4 / RQ-11，未修复）；预览未展示完整写入内容（无缺陷编号）。
- **下一步**：查看 Apply 历史 / 撤销（步骤 15），或继续审查其他版本。

**15）Undo。**
- **用户**：点「Apply 历史」，在已提交行点「撤销」，在二次确认中点「确认撤销」。
- **看到**：确认文案「确认撤销」「取消」；成功后提示「已撤销 Apply #N（状态：…）：恢复 M 个文件 — …」；失败红色提示「撤销 Apply #N 失败：…」并保留历史视图。当前实现：撤销后版本仍为 `Applied`、审批不变，界面不重读版本（无缺陷编号；见第 11 节 Q4）。
- **系统**：`undo_apply` 不要求审批门禁；读取 Apply 历史与 journal，撤销前校验每个文件当前哈希等于记录中的 Apply 前或 Apply 后内容：等于 Apply 后则恢复原始字节与元数据，已等于 Apply 前则跳过（支持上次 Undo 崩溃后的幂等重试），二者都不匹配（外部修改 / 缺失 / 出现）才返回 `UndoConflict`、拒绝撤销且不写任何文件；完成后把历史状态置为 `undone`。不执行 Git 写操作。
- **下一步**：重新 Apply、创建新版本，或继续处理尚未批准的版本。

### 5.3 分支场景

1. **AI 驳回后 Override**。AI 返回 `rejected`（含证据、风险、替代方案或说明无替代）。人工点「坚持原始批注」打开 Override 表单：填写指令（标签「Override 指令（人工最终确认，AI 不得改写）」，占位「说明为什么仍需坚持原始批注（AI 不得改写该指令）…」），逐项勾选「风险确认（已确认 x/y）：必须逐项确认后方可 Override」；无风险时显示「AI 未列出风险；本次 Override 仍会被记录。」。点「确认坚持原始批注」后发出 `Decide(Override{instruction, risks_acknowledged})`，按钮要求指令非空且全部风险已确认。计划推导为 `Modify(instruction)`；Prompt 必须展示最终指令与已确认风险；AI 不得再次驳回已确认指令；Override 不自动 Resolved，也不代表代码通过。政策 §9.1.4 允许 AI 在执行前再提示一次具体安全风险，人工确认后必须按最终指令执行；**v1 推迟该回传机制**：当前只在 Prompt 中展示已确认风险，不接收执行前二次警告，AI 不得借警告再次驳回或替换方案（若未来实现，需定义回传载体、证据展示、人工确认与审计进入 Prompt，且不得改变最终指令）。当前实现：界面逐项确认全部风险（比核心校验更严格），核心只要求至少一条非空（RM-07，部分修复）；Override 对所有 verdict 可用，与政策 §9.1「AI 驳回（或部分接受）」不一致（见 Q8）。
2. **AI 需要澄清（`need_clarification`）**。AI 不给出 Reject，而是给出具体问题；澄清前不执行修改，也不把未回复视为同意或驳回。人工可以：在「回复」区补充上下文（当前只追加对话，不自动触发重评）；或在「要求进一步解释」中提出明确问题；或「修改批注」改写意图；随后重新导出评估请求 / 导入新评估。旧评估保留，新评估追加；新评估到达后人工重新决策。当前实现：缺少专门的「回复澄清」动作与自动重评触发（见 Q6）；若人工对 `need_clarification` 选择「接受 AI 建议」，摘要显示「接受 AI 的澄清需求」，计划推导为 `Clarify(questions)`，不算执行修改，也不能据此直接 Resolve（需先澄清、重评或选择暂不处理）。
3. **请求重新评估（RequestReassessment）**。人工点「要求进一步解释」，填写「向 AI 提出的问题 / 需要补充的上下文」（占位「向 AI 提出的问题或补充上下文…」），点「发送问题」。决策记录为 `RequestReassessment{question}`，生命周期进入 `Assessing`，清空当前待定决策记录；旧评估与旧决策保留历史（实现 `assessments` 仍保留旧评估，界面仍展示旧评估而不显示「未评估」，见 §6.1、Q5）；新评估追加后回到 `Assessed` 且人工决策为待决策，必须重新选择。当前实现：人工在 `Modifying` / `Verifying` 也可「要求进一步解释」；核心允许在部分状态下未经人工触发重复追加评估（无缺陷编号）。
4. **Defer（暂不处理）**。人工点「暂不处理」：决策为 `Defer`，生命周期 `Decided`，不进入修改，批注保持未解决；计划推导为 `Skip("人工暂不处理")`；依据政策 §11.2，可随后改为 Agree / Override / RequestReassessment（Defer → 任意直接改选按政策允许，Agree / Override 之后按 §11.2 只能先 RequestReassessment，见 §6.2.2、Q8）。当前实现：`Defer` 不自动把实现状态设为 `Skipped`；域允许从 `Decided + Defer` 由人工 Resolve；Defer 后若再次导入评估只记历史、保持 `Decided + Defer`（RM-04，部分修复）；Defer 与接受驳回、`Skipped` 的终态关系待确认（见 Q7）。
5. **多条批注冲突 / 重复 / 依赖**。机械检测只比较同版本、同文件（或同为全局）且行范围重叠的批注对，优先级 `Conflict` → `Duplicate` → `Dependency`（协议名 `depends_on`）→ `SameTarget`；冲突用对立指令关键词表识别，重复要求文本相似度 ≥ 0.6，依赖要求严格包含。界面「关联批注」区显示「重复批注」「相互冲突」「修改目标相同」「依赖关系」与原因；AI 也可在评估文档 `relations[]` 声明 `conflict` / `affects` / `invalidates`。**设计**：`affects` / `invalidates` 在关联区显示来源、目标与原因，并作为警告出现在修改计划确认页与人工审查核对清单中，触发人工确认但不自动改写目标批注；`conflict` 阻断审批前需人工处置（见 Q4）。冲突批注**禁止** AI 静默择一执行，必须由人工分别决策、修改或合并；修改计划确认页逐条列出未纳入原因。合并须人工确认并保留原 ID / 原文 / 历史；**v1 是否提供合并控件见 Q13**（建议 v1 仅展示关系与合并建议、不提供合并动作）。当前实现：关联批注可点击跳转，但目标被当前筛选隐藏时不会切回「全部」，不存在目标也会发出选择事件（无缺陷编号）；没有 AI 声明关系的专门展示；没有合并控件；审批前不阻断未解决冲突（见 Q4）。
6. **多轮 A → A2 → A3**。每轮由源版本派生下一轮，修改结果填充目标版本；右侧切到后代轮次时触发批注重定位；审批重新从 `Draft` 开始。未解决批注随轮次迁移并重定位；已解决批注留在原版本，不自动带入新轮次重新开启。当前实现：多轮携带到后续轮次的批注可能被重定位跳过（RC-01，未修复）；版本谱系在 A3 时可能出现重复根预设（UB-01，未修复）；具体迁移与重置规则见 §8 与第 11 节 Q5。
7. **批注失效后重定位**。重定位返回 `Exact` / `Moved` / `Ambiguous` / `Stale`：`Exact` 在相同内容位置；`Moved` 在全文中唯一匹配或上下文唯一消歧；`Ambiguous` 有多处候选且上下文无法区分；`Stale` 找不到内容或文件不可读，可带相似度 ≥ 0.6 的建议。当前实现：`Moved` 在新版本重建锚点并清 stale；`Exact` 只清除 stale 标记、不改写锚点（设计应刷新版本 / Blob / 上下文，RC-03，未修复）；`Ambiguous` / `Stale` 只标失效、不改写锚点。批注保留原片段并显示原因与候选，**设计**由人工决定「重新锚定」或「忽略」（见 Q12）：重新锚定在 Diff 中选择新侧 / 新行范围，预览新旧位置与内容差异后确认，更新锚点与归属版本并写 `anchor_relocated` 审计；忽略不删除批注，记录原因并进入明确的非阻塞状态（Defer 或带 dismissed 标记的终态，不得悬空）；确认时说明是否重置当前评估 / 决策 / 实现状态。若 v1 推迟重锚 / 忽略，失效批注在计划与审批中暂时按「未决策 / 需人工确认」处理，不得静默纳入修改。当前实现：Original 侧锚点被按目标版本快照重定位而绑错行（RC-02）；`Moved` 后 `Annotation.version_id` 仍是旧版本（RM-05）；缺少人工重新锚定 / 忽略入口（无缺陷编号）。
8. **Partially Accept（部分合理）**。AI 指出合理与不合理部分，给出 `alternative` 替代方案及与原批注的区别；人工可选择接受 AI 替代方案（`AgreeWithAi`，计划推导 `Modify(alternative 或 intent)`），或坚持原批注（`Override`，计划推导 `Modify(instruction)`）。当前实现：面板只有笼统的「接受 AI 建议」与「坚持原始批注」，没有针对「原方案 / 替代方案」的明确选择控件；建议见 Q8。
9. **重复导入 / 导入失败 / 包过期**。同一结果文件再次导入：命中 `(package_id, result_hash)`，返回 `duplicate=true`，不重复创建版本、审计或改状态，保留已存测试记录。重复提示按界面位置区分：摘要对话框黄色提示为「重复导入：该 Agent Result 已经导入过，本次未重复应用任何修改（幂等保护）」；服务层警告为「重复导入：该 Agent Result 已经导入，本次未重复应用」；「重复导入：包 {pkg} 的相同结果已存在，未重复应用」仅出现在状态栏消息中。硬错误（schema、ID、计划未确认、目标目录不匹配、目标已批准、路径不安全、`TEST_INVALID`、评估无效如 `ASSESSMENT_INVALID` / `unverified_test_claim`、状态越权）整包拒绝，不落库、不应用修改；失败对话框显示红色「导入被拒绝：Agent Result 未通过协议校验或包清单校验，未修改任何数据」，并列出可操作错误与重试 / 放弃步骤。测试缺字段属于警告而非拒绝：规范化为 `not_executed`、标黄并写入摘要，仍导入。**设计（包过期）**：导出时持久化包内容指纹与源状态（来源版本快照、相关批注的评估 / 决策版本），导入前比较；过期时拒绝并列出变化项，提供重新导出，或在仅无关变化时由人工显式确认继续。当前实现：被拒导入不写记录；包导出内容指纹与过期检测未实现（AGENT-PROTOCOL §13.2），旧包若目标目录 / 状态仍匹配不会被主动识别为过期（无缺陷编号）。

---

## 6. 状态模型

### 6.1 状态轴与用户可见名称

四条状态轴按 [AI-REVIEW-POLICY §11](AI-REVIEW-POLICY.md) 独立存储；`Annotation.status` 是额外的聚合生命周期字段，`stale` 是与各轴正交的布尔标记。

| 轴 / 字段 | 取值与界面显示 | 写入者 | 说明 |
|---|---|---|---|
| AI Assessment（`assessments`，追加式） | 无评估「未评估」；`accepted`「合理接受」；`partially_accepted`「部分合理」；`rejected`「技术驳回」；`need_clarification`「需要澄清」 | AI 评估来源；服务层校验后追加 | 界面只展示最近一次，序号：仅一条评估时「第 1 次评估」，多条时「第 {N} 次评估（共 {N} 次，展示最新）」；`confidence` 是自评，不是客观概率 |
| Human Decision（`human_decision`） | `None`「待决策」；`AgreeWithAi`「接受 AI 建议」；`Override`「坚持原始批注」；`RequestReassessment`「要求进一步解释」；`EditAnnotation`「修改批注」（历史兼容）；`Defer`「暂不处理」 | 仅人工 | `None` 等价于政策中的 `pending`；`Override` 带指令与已确认风险；`RequestReassessment` 带问题；`note` 是补充说明 |
| Implementation Status（`implementation_status`） | `NotStarted`「未开始」；`Planned`「已计划」；`InProgress`「进行中」；`Implemented{version_id}`「已实现 · 版本 X」；`Verified{version_id}`「已验证 · 版本 X」；`Failed{reason}`「失败」；`Skipped{reason}`「已跳过」 | 人工（全部状态兜底，记录原因与来源）；Agent 经导入仅 `Implemented` / `Failed`；系统机械应用 | 不含 `Resolved`；`Implemented` / `Verified` 必须关联版本；界面应标注来源「人工声明 / Agent 报告」（Q9） |
| Review Approval（`ReviewApproval.state`） | `Draft`「草稿」；`AiAssessmentCompleted`「AI 评估已完成」；`ImplementationCompleted`「实现已完成」；`VerificationCompleted`「验证已完成」；`HumanReview`「人工审查中」；`RequestChanges`「已要求修改」；`Approved{version_id, by, at}`「已批准 版本 X」 | 仅人工；新版本由系统重置 | 绑定具体版本；会话当前仅存单个审批（Q3）；`approved` 不等于已 Apply |
| 批注生命周期（`Annotation.status`，聚合） | `Created`「已创建（待评估）」；`Assessing`「AI 评估中」；`Assessed`「已评估（待人工决策）」；`Decided`「已作人工决策」；`Modifying`「修改中」；`Verifying`「待验证」；`Resolved`「已解决」；`Reopened`「已重新打开」 | 各领域方法联动更新 | 实现选择：用于列表排序、筛选、按钮推导和历史展示，不得用它替代四轴 |
| 正交标记 | `stale`（布尔）、失效原因（服务 / 应用展示用）、`decision_revision`、`implementation_decision_revision` | 系统重定位 / 人工重锚；决策与实现更新 | 失效不删除批注、不自动改决策；revision 用于判断实现是否仍对应当前决策 |

**规范名称与实现枚举的对应（文档漂移，见第 10 节）**：

- 政策 §11.1 的 `not_assessed` 在核心没有独立枚举值；`assessments` 为空时界面显示「未评估」。请求重评（`decide(RequestReassessment)` 只把生命周期改为 `Assessing`）或被编辑（`edit_body`）后旧评估仍保留在 `assessments` 中，`rw-ui-review` 始终以最后一条评估作为最新评估展示，并不显示「未评估」。实现尚未区分「当前有效评估」与历史评估；**设计**：只有 `assessments` 为空才显示「未评估」，并应在评估卡标注「旧评估（针对旧修订 / 已失效上下文）」且禁用决策，直到新评估到达（见 §6.2.1、Q5、Q12）。
- 政策 §11.2 的 `pending` 对应 `human_decision = None`；核心另有 `EditAnnotation`，当前面板不发出它（修改正文走 `edit_body`，见 §6.2、§7.4）。
- 政策 §11.3 把 `resolved` / `reopened` 放在 Implementation Status 中；实现把二者放在生命周期 `AnnotationStatus`，实现状态另有 `Planned` / `Failed`。本文以实现的四轴 + 聚合生命周期为准描述交互，不重命名持久化枚举。
- 政策 §11.4 的 `pending` / `in_review` / `changes_requested` / `approved` 在实现中细化为 7 态审批阶段，用于驱动界面阶段条与审计。

### 6.2 转换表

#### 6.2.1 AI Assessment

| 转换 | 触发者 | 前置条件 | 副作用 | 审计 |
|---|---|---|---|---|
| 未评估 → 四种结论之一 | 修改 Agent 或 AI 评估者（经 `import_assessment` / Agent 导入） | 生命周期可接受新评估（`Created` / `Assessing` / `Reopened` / `Assessed` / `Decided`），且当前决策不是 `AgreeWithAi` 或 `Override`；校验通过；`requires_human_decision=false` 仅限 `accepted` 且会话显式授权 | 追加一条 `AiAssessment`，旧评估保留；生命周期置 `Assessed`（`Decided` 时保持，见下） | `assessment_started`、`assessment_added` |
| 任一结论 → 另一结论 | 同上 | 政策要求：人工请求重评、人工修改形成新修订，或依赖的代码 / 上下文变化；实现还允许 `Assessed` / `Reopened` 且无 `AgreeWithAi` / `Override` 时追加 | 新评估追加在末尾；若原决策为 `RequestReassessment` 或 `EditAnnotation`，清除该待定决策；若原状态为 `Decided`（只可能是 `Defer`），仅记历史，保持 `Decided` 与 `Defer` | `assessment_added` |
| 有效评估 → 待重评（政策 `not_assessed`） | 人工修改正文 / 修订 / 重定位导致原证据失效 | 政策要求新修订或关联版本变化使证据失效时进入 `not_assessed`（等待新评估）；**设计**：正文新修订、锚点 Stale / Ambiguous、版本变化导致上下文改变时，旧评估转为历史（评估卡标注、禁用决策），Exact / Moved 且内容未变保留有效 | 实现无 `not_assessed` 字段，旧评估仍是 `assessments` 末项，界面仍显示旧评估；需由界面 / 服务定义「当前有效评估」并禁止在无新评估时决策（见第 11 节 Q5、Q12） | 修订 / 重定位审计；评估历史不改写 |

**当前实现**：`Defer` 后追加评估仍被接受（只记历史），与政策允许重评的条件存在差异（RM-04，部分修复）；领域层未强制要求「人工请求 / 修订 / 上下文变化」才能追加新评估；证据失效后的 `not_assessed` 语义尚未落地（无缺陷编号）。

#### 6.2.2 Human Decision

所有转换仅人工；`Annotation::decide` 要求至少一条评估（否则 `MissingAssessment`），并针对最新评估校验负载。

| 转换 | 触发者 | 前置条件 | 副作用 | 审计 |
|---|---|---|---|---|
| 待决策（`None`）→ AgreeWithAi / Override / RequestReassessment / Defer | 人工显式动作 | 生命周期 ∈ `Assessed` / `Reopened`；`Override` 指令 trim 非空且（评估含非空风险时）至少一条风险确认非空；`RequestReassessment` 问题 trim 非空；界面另要求原因 / 全部风险 | 写 `human_decision`（带 `assessment_index`、`decided_by`、`decided_at`、`note`）；`Agree/Override/Defer` → 生命周期 `Decided`；`RequestReassessment` → `Assessing`；递增 `decision_revision`；实现状态重置为 `NotStarted` 并清空 `implementation_decision_revision`（跨轴重置，待统一，见 §6.3） | `decision_recorded` |
| Defer（`Decided`）→ AgreeWithAi / Override / RequestReassessment | 人工显式动作 | 同上；政策 §11.2 仅允许这三种目标 | 新决策覆盖（历史在审计与旧记录中）；重置实现状态；递增 `decision_revision` | `decision_recorded` |
| RequestReassessment → 待决策 | 系统在新评估通过后 | 新评估已追加 | 清除 `human_decision=None`，生命周期 `Assessed`；人工必须重新决策 | `assessment_added`（上下文） |
| AgreeWithAi / Override → RequestReassessment | 人工显式动作 | 政策：仅在版本尚未 Approved / Applied 之前，且 Agree / Override 后必须先 RequestReassessment 才能改变决定；当前实现允许在 `Assessed` / `Decided` / `Reopened`（以及 `Modifying` / `Verifying` 请求重评），且可从 Agree / Override 直接改选其他决策 | 写新决策与问题；生命周期 `Assessing`；重置实现状态；保留旧决策审计 | `decision_recorded` |
| 修改正文（形成新修订） | 人工 `edit_body` | 非 `Resolved`；**设计 / 界面层**要求新正文 trim 非空（`rw-ui-review` 强制，领域与服务层未校验，可接受空正文）；设计另要求旧评估标记为针对旧修订、不得作为当前决策依据 | 追加 `AnnotationRevision`（含新正文、编辑者、时间、`status_before`、`previous_decision`）；替换正文、更新 `edited_at`；生命周期置 `Created`；清空 `human_decision`；重置实现状态；保留全部评估（与政策 §11.1「新修订使原证据失效」待统一，见 §6.3、Q14） | `annotation_edited` |

**再决策矩阵**：按政策 §11.2，`Agree` / `Override` 之后只能在未批准 / 未应用前先「要求进一步解释」（`RequestReassessment`），不能直接切换到另一结论；`Defer` 可直接改为其余三种。当前领域与 UI 以 `Decided` 为统一前置条件，允许任意直接改选；设计要么收紧 UI（隐藏不允许的按钮）并对齐领域校验，要么把直接改选作为政策修订提议写入 Q8，不得以「`Decided`」笼统放行。修改正文走 `edit_body`，不发出历史兼容的 `DecisionKind::EditAnnotation`。

**当前实现**：UI 的「修改批注」复用正文修订流程，不发出 `DecisionKind::EditAnnotation`；该枚举仅保留历史兼容，不应作为新交互入口。政策规定 `Agree/Override` 后仅在版本未批准 / 未应用前可改变决定，领域与 UI 当前不检查审批状态（无缺陷编号）。`DecisionKind::validate_for` 只检查风险确认非空，不核对是否逐条覆盖评估列出的风险（RM-07，部分修复）。

#### 6.2.3 实现状态与批注生命周期

| 动作 / 转换 | 触发者 | 前置条件 | 副作用 | 审计 |
|---|---|---|---|---|
| `Created` / `Reopened` → `Assessing` | AI 评估者（`start_assessment`） | 生命周期为 `Created` 或 `Reopened` | 生命周期 `Assessing` | `assessment_started` |
| `update_implementation`：`NotStarted` / `Planned` / `InProgress` → `Planned` / `InProgress` / `Implemented` / `Failed` / `Skipped` | 人工（全部状态兜底，见 Q9）；修改 Agent 经导入仅 `modified` → `Implemented`、`failed` → `Failed`（`skipped` / `needs_clarification` 不改实现状态） | 生命周期 ∈ `Decided` / `Modifying` / `Verifying` / `Reopened`；目标与当前不同；`Skipped` 仅人工；`Implemented{version}` 关联当前或选定版本；**设计 / 界面层**要求失败 / 跳过带非空原因（领域 `update_implementation` / `validate_implementation_transition` 与 `service::edit_annotation` 不校验原因与正文非空） | `Planned` / `InProgress` / `Failed` → 生命周期 `Modifying`；`Implemented` / `Verified` → 生命周期 `Verifying` 并写入 `ModificationRecord`、把 `implementation_decision_revision` 设为当前 `decision_revision`；`NotStarted` / `Skipped` → `Decided`；写实现状态 | `implementation_updated`、`modification_recorded` |
| `Implemented → Verified` | 人工（设计）；`Verified` 需实际验证 / 测试记录（Q9） | 当前为 `Implemented{v}` 且目标 `Verified{v}` 为同一版本；Agent 禁止设置 `Verified` | 生命周期 `Verifying`；设置 revision 匹配；追加 `ModificationRecord` | `implementation_updated` |
| `Implemented` / `Verified` → `InProgress`（返工） | 人工（设计）；Agent 禁止 | 生命周期 `Modifying` / `Verifying` 可接受；目标 `InProgress` | 生命周期回到 `Modifying`；不自动清除已有 modification 记录 | `implementation_updated` |
| `Failed` → `Planned` / `InProgress` / `Failed` / `Skipped`；`Skipped` → `InProgress`；`Verified` → `Verified` | 人工 | 按实现转换表；`Skipped` 仅人工；**设计 / 界面层**要求失败 / 跳过带非空原因（实现层缺口见下） | 生命周期按 `update_implementation` 映射 | `implementation_updated` |
| 人工解决（Resolve） | 仅人工 | `Verifying` 且实现为 `Implemented` / `Verified` 且 `implementation_matches_current_decision()`；**或** `Decided` 且（实现完成匹配当前决策，或决策为 `Defer`，或决策为 `AgreeWithAi` 且其依据评估 verdict 为 `Rejected`） | 生命周期 `Resolved`；不修改 `implementation_status` 与 `human_decision` | `resolved` |
| 重新打开（Reopen） | 仅人工 | 生命周期 `Resolved` | 生命周期 `Reopened`；清空 `human_decision`；实现状态重置 `NotStarted` 并清空 `implementation_decision_revision`（跨轴重置，待统一，见 §6.3）；保留评估、stale、修订历史 | `reopened` |
| 自动重定位 / 标 Stale | 系统（机械）或人工（待实现） | 有锚点的批注；从版本切换到后代版本；`Exact` / `Moved` / `Ambiguous` / `Stale` | 当前实现：`Moved` 用新位置、文本、哈希、Blob 与版本重建锚点并清 stale；`Exact` 仅在原先 stale 时清除 stale、**不改写锚点**（设计应刷新版本 / Blob / 上下文，RC-03）；`Ambiguous` / `Stale` 只标记 stale、不改写锚点；均不改决策、实现状态、正文（设计对人工重锚 / 忽略的影响见 Q12） | `stale_changed`、`anchor_relocated` |

**当前实现**：`update_implementation` 只限制 `Skipped` 为人工，Agent 可设置 `Verified` 与返工回退（无缺陷编号）；`Failed{reason}` / `Skipped{reason}` 的 reason 非空只由 `rw-ui-review` 强制，`agent-bridge` 可把空 `description` 映射为 `Failed{reason: ""}`，领域不校验；`resolve` 不能直接从 `Reopened` 出发，必须重新决策或更新实现（与政策 §11.3 文案有差异，见第 10 节）；`relocate_anchor` 不校验新锚点合法性、不更新 `Annotation.version_id`（RM-05，未修复）；Original 侧锚点仍被按目标版本快照重定位（RC-02，未修复）。

#### 6.2.4 Review Approval

| 转换 | 触发者 | 前置条件 | 副作用 | 审计 |
|---|---|---|---|---|
| `Draft` → `AiAssessmentCompleted` | 人工（设计；服务层以人工调用） | 当前 `Draft`；设计按数据门禁：当前版本至少一条评估，缺失项列明（Q4） | 更新审批状态 | `ai_assessment_completed` |
| `AiAssessmentCompleted` → `ImplementationCompleted` | 人工（设计） | 当前 `AiAssessmentCompleted`；设计按数据门禁：至少一条实现 / 修改记录（Q4） | 更新审批状态 | `implementation_completed` |
| `ImplementationCompleted` → `VerificationCompleted` | 人工（设计） | 当前 `ImplementationCompleted`；设计按 Q9 证据规则（测试记录 / 人工验证声明） | 更新审批状态 | `verification_completed` |
| `VerificationCompleted` / `RequestChanges` → `HumanReview` | 人工 | 当前为对应状态；设计应展示核对清单（§7.7） | 更新审批状态；进入人工审查 | `human_review_started` |
| `HumanReview` → `Approved{version_id, by, at}` | 人工 | 当前 `HumanReview`；版本属于会话、未删除；设计应满足核对清单确认 | 记录批准版本、批准人与时间；**不**改变版本状态、不写工作区 | `approved` |
| `HumanReview` → `RequestChanges` | 人工 | 当前 `HumanReview` | 更新审批状态 | `changes_requested` |
| `Approved` → `RequestChanges`（撤销批准） | 人工 | 当前 `Approved`；政策要求在 Apply 之前 | 审批回到 `RequestChanges`；设计应在 Apply 后冻结 | `approval_revoked` |
| 任意状态 → `Draft` | 系统（新版本创建）或人工 | 任何新版本（含占位目标版本）创建；设计上删除被批准版本也应清理 | 重置审批为 `Draft`；旧批准不延续 | `approval_restarted` |

**当前实现**：`ReviewSession` 只保存单个 `ReviewApproval`，批准 B 会替换 A 的批准，切回 A 不再显示已批准（是否按版本保存见 Q3）；三个 `mark_*_completed` 与 `restart_for_new_version` 无角色守卫（服务层统一传人工）；`revoke_approval` 不检查版本是否已 Apply；`Version::mark_applied` 只要求人工与 `Active`，不检查审批绑定（服务层 `execute_apply` 有额外门禁）；`ReviewSession::register_version` 不自动重置审批，依赖服务层调用；删除版本不清理审批（RM-11，未修复）；阶段按钮当前无数据前置条件，可零评估 / 零实现直接点到人工审查（Q4）。

### 6.3 跨轴不变量

1. **AI 不得写人工轴**：AI / Agent 输出中出现 `human_decision`、Approval、`resolved` / `approved`、合并 / 删除批注的字段或取值，校验必须拒绝（`FORBIDDEN_STATE_CHANGE`）。
2. **禁止直接等价**：`AI Assessment = accepted` 不代表人工同意；`Human Decision = agree` 不代表修改完成；`Implementation = implemented / verified` 不代表 Resolved；`Resolved` 不代表 Approved；`Approved` 不代表已 Apply（[AI-REVIEW-POLICY §11.5](AI-REVIEW-POLICY.md)）。
3. **显式跨轴重置（偏离政策，待统一）**：当前实现为避免旧实现状态被新决策误用，人工重新决策、修改正文或重开批注时显式把实现状态重置为 `NotStarted` 并清空 `implementation_decision_revision`；`reopen` 同时清空 `human_decision`。该副作用必须在交互说明与审计中可见，不得被描述为「只改了一轴」。但 AI-REVIEW-POLICY §11.5 规定任何一条轴变更**禁止**隐式改写另一条轴，§11.3 也未定义 `implemented / verified → not_started`（只允许退回 `in_progress`），§11.1 要求新修订使旧评估进入 `not_assessed`；因此本规则与政策冲突，待用户在 Q14 拍板：要么在政策新增显式转换并审计，要么只允许 `implemented / verified → in_progress` 并说明理由。round-3b 默认按政策（Q14 选项 B）处理；判断能否 Resolve 时必须要求实现状态匹配当前 `decision_revision`。
4. **Original / 源版本不可变**：所有角色禁止修改 Original、BaseSnapshot 与源版本；Agent 只写目标版本物化目录；应用唯一写用户工作区的路径是满足门禁的 Apply。
5. **审批绑定版本**：审批只对 `Approved{version_id}` 指向的具体版本有效；新版本创建后从 `Draft` 开始；`approved` 不自动推进任何批注的实现 / 解决状态。当前会话只保存一个审批对象，多方案批准语义待 Q3 确认（建议按版本分别保存，或在单状态设计下明确切换提示）。
6. **Stale 正交**：失效只影响锚点可信度，不删除批注、不改人工决策、不改实现状态；AI 在失效锚点上必须请求澄清或说明无法验证，评估校验对失效锚点给警告（非澄清结论时 `stale_annotation`）。重定位 / 重新锚定必须显式记录，不猜。
7. **默认人工确认**：`requires_human_decision=false` 仅在 `accepted` 且有显式会话授权时允许；默认 `HumanConfirmationRequired`；人工决策轴始终由人工写入，不因自动执行字段而消失。「待人工决策」筛选不应隐藏任何尚未决策的批注释例（当前筛选把 `requires_human_decision=false` 排除，见 §7.3、Q2）。
8. **只读边界**：设计上 `Closed` 会话应拒绝所有写操作（见 Q10）；当前服务层除 `close_session` 外不检查 `Closed`。
9. **Apply 只来自批准版本**：`execute_apply` 必须从 `Approved{version_id}` 指向版本的不可变快照按 `ApplyScope` 推导或校验待写变更，逐文件确认与批准版本、范围及 DiffOptions 一致；任何不一致或外部传入的任意 plan 必须拒绝且不写任何文件（RS-6 的规范依据）。

### 6.4 界面按钮如何由状态推导

以下为面板与 Diff 的主要动作及启用条件；定义 `has_ai = latest_assessment().is_some()`，`decidable = status ∈ {Assessed, Decided, Reopened}`，`impl_done = implementation ∈ {Implemented, Verified} 且匹配当前 decision_revision`。

| 按钮 / 动作 | 启用条件 | 发出的领域动作 / 事件 |
|---|---|---|
| Diff「添加批注」 | 有批注目标行（选区存在时优先选区；见 §7.2） | `DiffViewEvent::AddAnnotation{side, line_range}` |
| Diff「查看批注」 | 该行某侧存在批注标记 | `DiffViewEvent::ViewAnnotations{side, line_range}` |
| 「接受 Hunk」「拒绝 Hunk」 | 当前 Hunk 存在（头部作用于当前 Hunk；悬停条作用于该行 Hunk） | `HunkDecisionChanged{hunk_id, decision}` |
| 「创建批注」 | 上下文与类型合法且正文 trim 非空 | `ReviewPanelEvent::CreateAnnotation` |
| 「编辑」→「保存修改」 | 非 Resolved；编辑模式且正文 trim 非空 | `ReviewPanelEvent::EditAnnotation`（宿主调用 `edit_body`） |
| 「删除」 | 非 Resolved（设计需确认；当前无确认） | `ReviewPanelEvent::DeleteAnnotation` |
| 「接受 AI 建议」 | `has_ai` 且 `decidable` | `ReviewPanelEvent::Decide{AgreeWithAi}` |
| 「坚持原始批注」→「确认坚持原始批注」 | `has_ai` 且 `decidable`；设计仅 `rejected` / `partially_accepted`；指令非空；全部风险逐项确认 | 打开 Override 表单；确认发 `Decide{Override}` |
| 「要求进一步解释」→「发送问题」 | `has_ai` 且 status ∈ {Assessed, Decided, Reopened, Modifying, Verifying}；问题非空 | 打开表单；发送 `Decide{RequestReassessment}` |
| 「修改批注」 | `!Resolved`（与人工批注卡「编辑」共用流程，`edit_annotation` 动作可用） | 打开正文编辑；保存发 `EditAnnotation`，不记录 `DecisionKind::EditAnnotation` |
| 「暂不处理」 | `has_ai` 且 `decidable` | `ReviewPanelEvent::Decide{Defer}` |
| 「请求 AI 评估」 | status ∈ {Created, Reopened, Assessed, Decided} | 设计为打开评估请求导出流程（预选 `assessment_request` 与批注所在版本，导出该版本全部批注）；返回的 `agent-result.json` 走「导入 Agent 结果」，单条 `rw.assessment/0.1` 走「导入 AI 评估」。当前映射到单条 JSON 选择框（无缺陷编号） |
| 「人工解决」 | `Verifying && impl_done`；或 `Decided && (impl_done 或 Defer 或 AgreeWithAi && verdict == Rejected)` | `ReviewPanelLifecycleEvent::ResolveAnnotation` |
| 「重新打开」 | `status == Resolved` | `ReviewPanelLifecycleEvent::ReopenAnnotation` |
| 「列入计划 / 开始修改 / 标记已实现 / 标记已验证 / 标记失败 / 人工跳过」 | status ∈ {Decided, Modifying, Verifying, Reopened}；目标≠当前且满足实现转换表；失败 / 跳过要求原因非空（设计 / UI 层）；标记已实现 / 已验证需要 `current_version`，已验证优先沿用已实现版本；人工可推进全部状态（Q9） | `ReviewPanelLifecycleEvent::UpdateImplementation` |
| 「导出 Review 包」「导入结果」 | 会话模式（面板头部始终可用；非会话通过命令 / 顶栏被拒） | `ExportPackage` / `ImportResult` |
| 「批准此版本（{version}）」 | 审批 `HumanReview` 且 `current_version` 存在 | `ApprovalAction::Approve{version_id}` |
| 「请求修改」 | 审批 `HumanReview`（→ `RequestChanges`）或 `Approved`（→ `RevokeApproval`） | `ApprovalAction::RequestChanges` |
| 审批阶段条按钮 | 审批状态为 `Draft` / `AiAssessmentCompleted` / `ImplementationCompleted` / `VerificationCompleted` / `RequestChanges`，按阶段显示对应标签 | `update_approval` 对应动作 |
| 「打开审批面板」（Apply 内） | 审批未就绪 | 关闭 Apply 覆盖层，切到 Review 面板并选中目标版本 |

**当前实现**：`decision_actions` 不读取审批状态，已批准版本的批注仍显示可决策按钮（无缺陷编号）；`Override` 对所有 verdict 启用；`Resolve` / `Reopen` / 实现状态按钮已按上述规则启用，但事件未被宿主消费（RM-01，部分修复）；`ReviewPanel::request_selection` / `set_data_and_select` 已提供新建后选中能力，但宿主尚未使用（UB-02，部分修复）；失败 / 跳过原因非空只在此 UI 层强制。按本文设计，批准或 Apply 后应冻结批注决策与实现更新（见 Q4）。

---

## 7. 界面交互设计

### 7.1 布局与模式

工作台根视图分为四态：`Welcome`、`Compare`、`Repo`、`Session`。除欢迎页外主体是左 / 中 / 右三栏（`Ctrl+B` 折叠左栏，`Ctrl+Alt+R` 或顶栏「Review 面板」/ 工具条「收起」切换右栏）。

| 模式 | 顶栏与左栏 | 中栏 | 右栏 |
|---|---|---|---|
| 欢迎 | 应用名 + 三个入口按钮：「打开仓库」（`Ctrl+Shift+O`）、「比较两个文件」（`Ctrl+O`）、「打开示例」 | 居中欢迎区 | 不显示 |
| 比较 | 「比较」徽标、`{left} ⇄ {right}`、「打开仓库」「比较文件」「刷新 F5」、面板折叠；左栏仅文件标题与按键提示 | DiffView | **设计：不显示**；当前实现：固定 440px「Review 面板」占位（UA-01，未修复） |
| 仓库 | 项目名、「仓库」徽标、HEAD 分支 / 短提交、「会话 ▾」「文件历史」「刷新 F5」、比较范围按钮；左栏「更改」「历史」标签与计数 | DiffView | 同上 |
| 会话 | 四行顶栏：① 项目名、「会话」徽标、「会话：{标题} ▾」、`Original` 与各 `版本 {label}` 芯片（已应用带 `✓`）、「返回仓库」「刷新 F5」「比较文件」「Review 面板」；② 版本副标题、状态、「新建版本(Original)」「新建版本(选中)」「复制」「删除」「编辑说明」「打开目录」「回收目录修改」；③「Agent 协作」组（「导出 Review 包」「导入 Agent 结果」）与「Apply」组（「应用到工作区」「Apply 历史」）及提示「Ctrl+Shift+P 命令面板 · 审批在右侧 Review 面板人工完成」；④ 对比预设、「左: …」「右: …」「⇄ 交换」；左栏为带 Apply 复选框的变更文件列表 | DiffView | Review 面板（默认显示） |

- **Review 面板显示规则**：仅在 `Session` 模式显示；进入会话默认展开，添加 / 查看批注时自动展开；比较 / 仓库模式不占用右栏宽度。当前实现：比较 / 仓库模式永久保留 440px 占位且 `Ctrl+Alt+R` 只提示「仅在会话模式显示 Review 面板」（UA-01，未修复）；若先在会话收起再切到比较 / 仓库，占位列也因可见性标志保持隐藏且无法再展开（无缺陷编号）。
- **窄窗口**：设计以保证中栏可用为优先（实现选择：中栏最小约 640px）；宽度不足时先自动收起右栏，再收起左栏，并在状态栏给出可重新展开的提示，恢复宽度后不强制弹回。当前实现：左 300px（可调 220–640）、右 440px（可调 360–760），1000×700 窗口下中栏被压到约 364px（UA-02，未修复）。
- **覆盖层互斥**：同一时刻只显示一个顶层覆盖层，优先级从高到低为命令面板 > 帮助 > Apply（预览 / 历史）> 导出 Review 包 > 导入结果摘要；全屏遮罩拦截底层点击。`Esc` 依次关闭最上层；打开帮助 / 导出 / 导入 / Apply 会关闭其他覆盖层并使旧代次失效。当前实现：`F1` 只打开不关闭帮助，与其标题「F1 打开 / 关闭」不符（RQ-13，未修复）。

**spec §3.1 / §3.2 / §9 界面要求对照**：

| 要求 | 设计 | 当前实现 / 处置 |
|---|---|---|
| 左侧文件树可折叠，中间 Diff 最大 | 左侧可折叠的变更文件树（会话内带 Apply 复选框），中栏优先占满 | 当前是扁平变更文件**列表**（非树），是否接受此偏离待确认；折叠与中栏优先按 §7.1 设计 |
| 三区域可拖动调整宽度 | 左 / 中 / 右分隔条可拖动并记住宽度，窄窗口按 §7.1 自动收起 | 当前左 300 / 右 440 固定初始宽度，无拖动（UA-02，未修复） |
| 深色主题 | 提供深色主题（可跟随系统） | 当前固定 `ThemeMode::Dark`，无切换入口 |
| 高 DPI / 窗口缩放 / 字号 | 支持高 DPI 缩放与字体调整（字号已有 `Ctrl±`） | 高 DPI 已记录 `scale_factor` 日志，布局缩放未完整验收；字号范围 9..=32 |
| 命令面板 | `Ctrl+Shift+P` 覆盖打开仓库 / 比较 / 刷新 / 会话与版本操作 / 对比预设 / 评估与导入 / Apply / 视图与字号 / 查找 / 帮助；命令清单随当前模式过滤 | 已注册命令覆盖上述主要动作，包括「关闭会话」「导入 AI 评估」；无快捷键的 Hunk 接受 / 拒绝仍待补 |
| 状态栏 Review Progress | 人工定义并展示 Review 进度（建议：未决策 / 待澄清 / 冲突 / 已失效 / 已批准计数） | 当前状态栏只有当前文件、增删改统计、编码 / EOL、缩放、任务与消息，无 Review Progress（设计补，见 §7.8） |
| Markdown 导出 | 独立「导出 Markdown」入口，输出与包内 `review.md` 同源摘要 | 当前仅随包写入 `review.md`（bridge 已有 `export_review_markdown`），无独立入口（设计补） |

### 7.2 Diff 视图中的审查入口

- **标题与工具条**：标题优先显示 `{left_title} ⇄ {right_title}`，否则路径或「Diff Viewer」；有 Diff 时显示 `+added -deleted ~modified`。工具条含「上一个」「下一个」与 `Hunk i/N`（未选中为 `Hunk -/N`），显示模式「双栏」「独立」「统一」，选项「显示空白」「忽略空白」、`行内:{Word|Char|Grapheme|Off}`，决策「接受 Hunk」「拒绝 Hunk」「撤销」「重做」。「双栏」为单列表对齐填充行；「独立」左右各自滚动；「统一」单列表显示新旧行号与增删标记。
- **悬停操作条**：鼠标悬停行的右上角按可用性显示「添加批注」「查看批注」「接受 Hunk」「拒绝 Hunk」「复制代码」「复制位置」。「添加批注」在行可锚定或存在选区时出现；「查看批注」仅当该行某侧有批注标记；接受 / 拒绝仅对属于 Hunk 的变更行出现，并反映当前决策。设计应把「复制位置」视为 spec §3.3「复制文件路径和行号」的实现标签（`{path}:{line}`），并在悬停条明确区分「为选区添加批注」与「为第 N 行添加批注」；当前实现统一使用选区优先且按钮文案不变（无缺陷编号）。
- **行号栏标记与代码内展示**：行号栏宽 64px，当前 Hunk 行最左显示 accent 竖条；Hunk 首行显示 `✓`（已接受，绿）或 `✕`（已拒绝，红）；无决策标记且该侧该行有批注时显示 `●`（accent）；拒绝行整体变淡（透明度约 0.45）。设计：批注标记必须可点击，点击后展开 Review 面板并选中该行第一条批注；悬停可显示批注摘要 / 数量；spec §3.3 要求批注显示在代码附近。当前实现：`●` 只是静态标记，无内联文本 / 摘要，点击标记不会展开面板，只能通过悬停条「查看批注」（无缺陷编号）。
- **选取与锚点**：按下鼠标左键在行上建立 `LineSelection{side, anchor, focus}`（1 起始文档行号、方向无关），拖动扩展焦点，跨另一侧时重新开始；选区高亮代码与行号栏，变化时发出 `SelectionChanged`（当前宿主仅记日志）。`apply_diff` / 切换文件清空选区。设计：应支持点击空白或 `Esc` 清除选区；悬停选区外行时采用悬停行并清除旧选区，避免旧选区劫持新批注；当前实现无清除手势，且任一选区存在时所有行的「添加批注」都指向旧选区（无缺陷编号）。
- **Hunk 接受 / 拒绝的作用域与撤销**：每个 Hunk 的决策为 `Undecided` / `Accepted` / `Rejected`，按稳定 Hunk ID 记录；接受 / 拒绝可来自头部（当前 Hunk，须已导航选中）或悬停条（该行所属 Hunk）；相同决策重复设置不产生事件。`HunkDecisionSet` 提供线性撤销 / 重做栈（`Ctrl+Z` / `Ctrl+Y` 或「撤销」「重做」），决策变更同时发出 `HunkDecisionChanged`。**规范（实现选择）**：Hunk 决策只是 Apply 选择集，不改代码、不改版本、不改批注与审批；同一会话内按作用域键（对比、目标版本、文件、DiffOptions）保存，**切换文件不清空**，以支持跨文件的 `ApplyScope::Hunks`；切换对比 / 目标版本 / 修改 DiffOptions 使旧作用域失效，界面提示「Hunk 选择已因对比或选项变化失效」且不自动带入新上下文；Apply 时必须以与接受时相同的 DiffOptions 重算并校验 Hunk ID，不一致则拒绝并提示重新接受。当前实现：当前仅在内存保存，比较 / 仓库模式按路径存于 `decision_memory`，会话 `Original ↔ 版本` 按 `(version, path)` 存于 `apply_hunks`，路径变化或裁剪 Diff 时丢弃决策（见 §1.1）；`ScopedHunkDecisionStore` 支持作用域键但宿主未接 `set_diff_scoped`，服务端按 `DiffOptions::default()` 重算，导致忽略空白下接受的 Hunk ID 不存在、跨版本泄漏（RQ-03、RS-9，未修复）；新增 / 删除 / 重命名文件不支持 Hunk Apply（RC-06，未修复）。
- **查找与导航**：`Ctrl+F` 打开输入栏「查找：输入文本后按 Enter 或 F3 查找」，`F3` / `Shift+F3` 跳下一个 / 上一个；`Ctrl+G` 输入正整数行号回车跳转；状态栏显示「查找 "query"：i/N」「未找到："query"」「已跳转到第 N 行」等；无 Diff / 不可跳转 / 越界给出明确提示。DiffView 自身不绘制查找框，由宿主输入栏调用 `set_query` / `find_next` / `find_previous`；查找仅在不区分大小写的文本上进行，当前命中高亮与普通命中区分。
- **不可用状态**：未就绪显示「Diff Viewer / 尚未加载文件差异」；加载中「正在计算 Diff… / 请稍候」；失败「无法显示 Diff / {message}」；二进制「二进制文件 / 该文件为二进制内容，不显示行级差异」；内容相同「内容相同 / 两侧文件没有任何差异」。当前实现：`SyntaxRangeRequested` 懒语法请求尚未被宿主订阅，仍为整篇后台高亮（PF-1，部分修复）。

### 7.3 Review 面板

面板是会话的审查工作区，结构自上而下：审阅工具条与审批阶段条 → 提示条 → 筛选标签 → 批注列表 → 选中批注详情卡 → 最终审批（人工）→ 新建批注编辑器（仅在编辑时出现）。面板不直接访问服务层或持久层，只发出 `ReviewPanelEvent` / `ReviewPanelLifecycleEvent` 意图，由宿主持久化后回推数据。

| 区域 | 内容与控件 | 交互规则 / 当前差异 |
|---|---|---|
| 头部与工具条 | 标题「Review 面板」，副标题「当前文件 {file} · {version} · {n} 条批注」（缺省「未打开文件」「未指定版本」）；头部右侧「导出 Review 包」「导入结果」；工具条「审阅」「导入 AI 评估」「文件批注」「全局批注」「收起」，加载时显示「读取批注…」；审批阶段条显示「审批：{标签}」、已批准徽标与阶段按钮 | 当前实现：两个导出 / 导入按钮在头部而非 README 所称的底部（RQ-14，未修复）；阶段条提示「在下方审批区批准当前版本或请求修改」 |
| 筛选 | 「全部」「当前文件」「待人工决策」「已失效」，显示为「{label} {count}」；默认「全部」；切换时若选中项不在结果中则自动选首个可见项并清空临时输入 | 「当前文件」按目标文件严格等于当前文件匹配；「待人工决策」= 非 Resolved、生命周期 `Assessed` / `Reopened`、无人工决策、且最新评估 `requires_human_decision == true`；「已失效」= `stale` 或失效原因存在。设计：不得因 `requires_human_decision=false` 隐藏待决策批注，当前筛选会隐藏（与 RM-10 相关的筛选遗留，见 Q2） |
| 列表 | 按（是否全局（全局最后）、文件、起始行（文件级批注最后，因起始行为 `u32::MAX`）、结束行、批注 ID）升序；目标类型不是独立第一排序键；每行显示位置（`file : start` / `file : start-end` / `file（文件级）` / `全局 Review 意见`）、创建时间、正文前 96 字、三轴徽标「AI 评估 · …」「人工决策 · …」「实现状态 · …」及可选「已失效」 | 当前实现只显示位置、时间、正文与徽标（不显示类型名）；选中行 accent 高亮；空筛选结果提示「此筛选条件下没有批注。」 |
| 人工批注卡 | 生命周期 pill、类型名；「编辑」「删除」；`{author} · 创建 {created_at}[ · 编辑 {edited_at}]`；位置；选中片段（最多 110 字符）；正文；失效行「已失效」+ 原因（缺省「锚点无法准确定位」）；内联编辑「修改批注正文」「保存修改」「取消」 | 非 Resolved 才可编辑 / 删除；编辑保存发出 `EditAnnotation` 并 trim；选中变化或不再可编辑时退出编辑。当前实现：删除无确认（设计见 §7.4）；已解决批注服务层拒绝删除并提示「已解决的批注不能删除，请先重新打开」；失效批注应在此提供「重新锚定」「忽略」（Q12）与修订 / 评估时间线（RM-09，部分修复） |
| AI 技术评估卡 | 只展示最新评估：结论 pill、评估序号（仅一条评估时「第 1 次评估」，多条时「第 {N} 次评估（共 {N} 次，展示最新）」）、「请求 AI 评估」按钮；空态「未评估」「尚未有 AI 技术评估；可先请求评估，再作人工决策。」；「自评置信度 {percent}%」+ 固定免责声明；「修改意图」「AI 意见」；「技术依据（点击定位）」逐条 `事实` / `推断` + 可点击 `{file}:{start}-{end}` + 说明；「潜在风险」列表；「替代方案」（rejected 且为空时显示「替代方案：无（AI 未提出替代方案）」）；「澄清问题」编号列表；「AI 评估校验提示（rw-ai-review）」逐条 `! {message}（{code}）`；「评估来源：{assessor} · 评估时间：{assessed_at}」 | 证据链接发 `NavigateTo{file, side, line_range}`，side 优先取批注锚点侧，文件级 / 全局回退 Version 侧；点击后应定位到指定版本与正确侧，并高亮整个区间。当前实现：只滚到 `start_line`、不高亮区间；跨版本对比可能选错 Diff 侧（RQ-12，未修复）；校验警告只在本次运行显示；旧评估未标「针对旧修订 / 待重评」（Q5、Q12） |
| 人工决策卡 | 标题 + 决策 pill 或「待决策」；「当前决策：{摘要}」、Override 时「已确认风险：{以；连接}」、有 note 时「补充说明：{note}」、`[基于第 N 次评估 · ]决策人：{decided_by} · {decided_at}`；7 个按钮「接受 AI 建议」「坚持原始批注」「要求进一步解释」「修改批注」「暂不处理」「人工解决」「重新打开」；决策提示；打开的 Override / 重评表单 | 摘要按依据评估 verdict 区分「接受 AI 驳回（不修改）」「接受 AI 的澄清需求」「接受 AI 部分合理建议」「接受 AI 建议」；其余为「坚持原始批注：…」「要求进一步解释：…」「修改了原始批注」「暂不处理」。当前实现：按钮启用不读审批状态；Override 对所有 verdict 开放（Q8）；Agree / Override 后仍显示其余决策按钮，未按政策 §11.2 收紧（Q8） |
| Override / 重评表单 | Override：标题「Override 指令（人工最终确认，AI 不得改写）」，占位「说明为什么仍需坚持原始批注（AI 不得改写该指令）…」；风险区「风险确认（已确认 x/y）：必须逐项确认后方可 Override」或「AI 未列出风险；本次 Override 仍会被记录。」；「取消」「确认坚持原始批注」。重评：标题「向 AI 提出的问题 / 需要补充的上下文」，占位「向 AI 提出的问题或补充上下文…」；「取消」「发送问题」 | 打开任一时关闭另一表单并清空风险确认；确认后清空输入并关闭；选中项变化、数据更新导致详情不可用或取消时重置表单。当前实现：确认按钮要求指令 trim 非空且全部风险勾选；核心只要求至少一条非空（RM-07，部分修复） |
| 回复与实现状态 | 「回复（{N}）」逐条作者 / 时间 / 正文，输入框占位「输入回复（支持中文输入）…」，「发送回复」；「实现状态」pill、说明、修改记录列表、提示、按钮「列入计划」「开始修改」「标记已实现」「标记已验证」「标记失败」「人工跳过」及「失败 / 跳过原因（必填）」 | 回复不改任何状态，已解决批注也可回复；实现状态按钮仅在生命周期的可修改阶段、按转换表与版本约束启用；失败 / 跳过原因 trim 非空只由界面强制（领域与服务层缺守卫）。当前实现：这些实现按钮与「人工解决」「重新打开」的事件无宿主消费者（RM-01，部分修复）；界面应标注实现状态来源（人工声明 / Agent 报告，Q9） |
| 关联批注、审计与审批 | 「关联批注」：关系 pill「重复批注」「相互冲突」「修改目标相同」「依赖关系」以及 AI 声明的 `affects` / `invalidates`（来源、目标、原因），另一方位置或「批注 {short_id}」、原因（冲突附 conflicting_terms），点击跳转；「决策历史与审计记录」默认折叠，展开分「决策历史」「审计记录（按时间顺序）」；「最终审批（人工）」见 §7.7 | 设计：`affects` / `invalidates` 同时出现在计划确认页与审查核对清单，触发人工确认但不自动改写目标批注；v1 合并控件范围见 Q13。当前实现：关联目标被筛选隐藏时不自动切回「全部」，不存在目标仍发选择事件；审计动作中文标签覆盖主要事件，`anchor_relocated` 等未列出的显示原始名；审批审计未渲染；无审查前后核对清单；无 AI 声明关系专门展示 |

- **面板空态**：无可展示选中详情时显示「请选择一条批注查看详情。」，但「最终审批（人工）」始终渲染。
- **选择与刷新**：宿主推数据时保持选中；新建批注必须以 `set_data_and_select` / `select_annotation` 选中新项；切换筛选不得导致选中项与详情错位。当前实现：宿主仍用 `set_data` 后回写旧选中，新建后仍停在旧批注（UB-02，部分修复）。
- **审批卡**（详细见 §7.7）：标题「最终审批（人工）」、状态 pill、「当前版本：{label 或 未指定} · {hint}」、已批准行、固定提示（审批绝不自动完成）、按钮「请求修改」「批准此版本（{version}）」；「请求修改」在 `HumanReview` 请求修改、在 `Approved` 撤销批准。

### 7.4 新建与编辑批注

新建批注编辑器出现在面板底部，标题「新建批注」+ 上下文标签（`{file} : {range}` / `{file}（文件级）` / `全局 Review 意见`）；有选中文本时显示 180 字符预览；类型 chip 依次为 `行` / `多行` / `选区` / `文件` / `全局`；输入框占位「写下你的批注（支持中文输入）…」，按钮「创建批注」。创建成功后清空正文并退出编辑；宿主应刷新快照并选中新批注。

| 类型（领域枚举 / 协议名） | 位置 | 默认推断与合法性 | 提交载荷 |
|---|---|---|---|
| 行级 `Line`（line） | 单行 | 无文件为全局、无有效范围为文件；有侧且无选中文本为单行时默认；要求文件、侧、有效范围且行数为 1 | 文件 + 侧 + 行范围 |
| 多行 `Range`（range） | 连续多行 | 有侧且行数 ≥ 2 时默认；要求行数 ≥ 2 | 文件 + 侧 + 行范围 |
| 选区 `Selection`（selection） | 选中文本 | 有侧且有选中文本时默认；要求范围有效且选中文本非空 | 文件 + 侧 + 行范围 |
| 文件级 `File`（file） | 整个文件 | 无有效行范围但有文件时默认；要求非空文件路径且安全 | 文件（无侧、无范围） |
| 全局 `Global`（global） | 会话级意见 | 无文件时默认且恒合法 | 无文件、无侧、无范围 |

- **锚点捕获**：行 / 多行 / 选区从对应快照读取行文本，生成 `CodeAnchor`：`file`、`side`（Original / Version）、`start_line` / `end_line`、`original_line`、`selected_text`（最多 2000 字符）、`content_hash`（规范化选中行以换行连接后的 SHA-256）、`context_hash`（前后各至多 3 行）、`blob_hash`、`version_id`。空文件或非法范围被严格拒绝；行号从 1 开始闭区间。
- **归属版本与侧**：批注的 `version_id` 决定其所属版本；在版本侧添加归属该版本；在 Original 侧添加归属当前审查版本（右版本 → 左版本 → 版本栏选中）；版本 ↔ 版本对比时需在界面明确显示归属版本（当前实现：点哪侧归属哪版本，Original 侧取当前审查版本；侧为 HEAD / Index / 当前工作区时拒绝并提示）。
- **编辑正文**：点击人工批注卡「编辑」或决策区「修改批注」进入内联编辑；保存必须 trim 非空（当前由 UI 强制，领域与服务层未校验空正文）；保存形成新的 `AnnotationRevision` 并保留原始正文、`status_before`、`previous_decision`；同时清空当前决策、把生命周期置 `Created`、重置实现状态；旧评估应标记为针对旧修订、不得作为当前决策依据（跨轴重置与评估失效待与政策统一，见 §6.3、Q14）。Resolved 批注必须先「重新打开」才能编辑。设计：修订历史与评估历史应在详情中可展开查看（当前实现只持久化修订，不展示，RM-09，部分修复）。
- **删除**：只有人工可删除，Resolved 不可直接删除（须先重新打开）；**规范选择 B（软删除 / 墓碑）**：删除前二次确认并显示位置与正文摘要，删除记录保留 ID、正文修订、评估、决策、实现状态与删除审计，默认列表隐藏、可从筛选或详情查看；被墓碑标记的批注不进入新计划 / 导出修改任务，不改变已批准版本的审批，但应在审批核对清单中提示。理由：政策 §15 禁止删除式归档抹除修订与锚点历史，§9.1 也要求评估、决策与 Override 可追溯；若只允许删除尚无任何评估 / 决策 / 修订的批注（方案 A），已有历史的批注仍会无从收尾。当前实现：点击「删除」直接物理删除、无确认、无独立审计（无缺陷编号）。
- **回复 / 澄清**：回复只追加对话，不改变任何状态轴；AI 回复不能算作 verdict。需要澄清时，设计应提供明确的「回复澄清」动作，把人工回复 / 补充说明送交重评，并区分「回复」与「修改正文形成新修订」（见 Q6）。

### 7.5 选择、焦点与导航规则

1. **新建后选中**：创建批注成功后，面板必须选中新批注并显示详情卡，列表高亮与详情一致；宿主使用 `set_data_and_select` 或 `set_data` 后显式 `select_annotation`。当前实现：宿主先写选中再 `set_data`，随后被面板返回的旧选中覆盖（UB-02，部分修复）。
2. **刷新保持选中**：`set_data` 的优先级为：数据中显式 `selected_annotation`（若仍存在）→ 待选 `pending_selection`（若本次数据已包含）→ 保留当前仍存在的选中 → 当前筛选下排序首个可见项；若 `pending_selection` 仍未到达，不自动改选，详情暂时为空。筛选切换时，若原选中不在新结果中，设计应自动选首个可见项并提示；当前实现已在选择变化时清空临时输入并发 `SelectAnnotation`。
3. **表单与临时输入**：选中项变化、取消编辑、筛选导致选中变化、或刷新后详情动作不再可用时，关闭 Override / 重评表单、退出正文编辑、折叠审计区，并清空回复、Override 指令、重评问题、编辑正文、实现原因五类临时输入；新建批注正文由 composer 独立管理，不随选中变化清空。
4. **切换对比与文件**：切换对比预设 / 左右端 / 版本芯片时，应保留仍存在于新变更列表中的当前文件，保留同一文件时的滚动位置（`keep_scroll`）与当前行选区；当前文件消失时选首个变更文件并清空选区，状态栏提示「已切换文件并清除选区」；清空新建批注编辑器与挂起证据导航；必须取消在途 Diff 任务，防止旧结果覆盖新对比。当前实现：未取消在途 Diff（RQ-04，未修复）；`apply_diff` 在路径变化时清空选区与决策，同一路径重算保留决策；变更列表与版本重载后会按 `selected_file` 恢复。
5. **双向定位**：Diff 行「查看批注」→ 选中面板批注并展开面板（当前已实现，按显示侧与范围交集、距离最近选取，同距按 ID）；设计应补充面板选中 → 在 Diff 中定位锚点（仅当当前对比可见该版本侧且文件在列表中时滚动并短暂高亮，否则在状态栏说明未能定位，不静默切换对比）。当前实现：面板 `SelectAnnotation` 只更新选中并写日志，不反向滚动 Diff（无缺陷编号）。
6. **证据跳转**：点击 AI 证据链接 `NavigateTo{file, side, line_range}`：必须按证据所属的具体版本选择 Diff 侧（Original 对应 Original，Version 对应锚点版本而非笼统「右侧」），滚动到 `start_line` 并高亮 `start_line..=end_line`；文件不在当前对比时按会话内文件加载或提示无法定位；成功提示「已定位到证据：{file}:{line}（左/右侧）」，失败提示「无法定位到 {file}:{line}」。当前实现：宿主只取 `start_line` 滚动，不高亮区间；跨版本对比 `AnchorSide::Version` 不比较具体版本 id，可能滚错侧（RQ-12，未修复）。
7. **焦点**：`Ctrl+1` 聚焦左侧面板，`Ctrl+2` 聚焦 DiffView；Diff 快捷键只在 `DiffView` 上下文生效（需点击代码区或 `Ctrl+2`），输入框聚焦时不应触发 Diff 动作；关闭命令面板归还根视图焦点，`Esc` 关闭输入栏后焦点交还 Diff。
8. **快捷键表**（当前实际注册）：

| 上下文 | 按键 | 功能 |
|---|---|---|
| 工作台 `Workbench` | `Ctrl+Q` / `Ctrl+O` / `Ctrl+Shift+O` / `F5` | 退出 / 比较两个文件 / 打开仓库 / 刷新 |
| 工作台 | `Ctrl+B` / `Ctrl+Alt+R` | 折叠左栏 / 收起或展开 Review 面板（仅会话） |
| 工作台 | `Ctrl+1` / `Ctrl+2` | 聚焦左栏 / 聚焦 Diff 视图 |
| 工作台 | `Ctrl+F` / `F3` / `Shift+F3` / `Ctrl+G` | 查找 / 下一个命中 / 上一个命中 / 跳转到行 |
| 工作台 | `Ctrl+=` 或 `Ctrl++` / `Ctrl+-` / `Ctrl+0` | 增大 / 减小 / 恢复 Diff 字号（默认 13px，范围 9..=32） |
| 工作台 | `Ctrl+Shift+P` / `F1` / `Esc` | 命令面板 / 帮助 / 关闭最上层覆盖层或输入栏（`F1` 当前不能关闭帮助，RQ-13） |
| Diff 视图 `DiffView` | `Alt+Down` 或 `F7` / `Alt+Up` 或 `Shift+F7` | 下一个 / 上一个 Hunk |
| Diff 视图 | `Ctrl+Alt+U` / `Ctrl+Alt+S` | 切换双栏 / 统一（记忆上次分栏）/ 同步与独立滚动 |
| Diff 视图 | `Ctrl+Alt+W` / `Ctrl+Alt+I` / `Ctrl+Alt+E` | 显示空白 / 循环行内模式 / 忽略空白（后两者触发后台重算） |
| Diff 视图 | `Ctrl+Z` / `Ctrl+Y` / `Ctrl+C` | 撤销 Hunk 决策 / 重做 Hunk 决策 / 复制选区文本 |
| 命令面板 / 导出对话框 | `↑` / `↓` / `Enter` / `Esc` | 选择命令 / 执行当前命令或当前阶段主操作 / 关闭最上层 |
| Diff 快捷动作 | 接受 / 拒绝 Hunk（无快捷键） | 仅工具条与悬停按钮；设计应补齐可键盘完成，键位待定 |

### 7.6 Agent 协作

**导出 Review 包**对话框（顶栏 / 面板头 / 命令面板均可打开；仅会话模式，默认源版本应取当前对比右侧版本（若为版本），否则版本栏选中，最后最新版本——当前实现优先版本栏选中，可能与正在对比的版本不一致，无缺陷编号）。阶段与控件：

| 阶段 | 用户操作 | 界面与规则 |
|---|---|---|
| `Config` | 选包类型「修改任务」或「评估请求」、源版本；「下一步：生成修改计划」/「导出评估请求包」或 `Enter` | 修改任务先用 `create_version(parent = Version(source))` 建下一轮占位版本、再 `build_plan`；评估请求直接导出，不建版本。设计：默认源版本跟随当前对比（右侧为版本时）；对话框显式显示；评估请求默认导出所选源版本**全部批注**，是否增加「全部 / 仅未评估 / 已选」选择项列为设计项（需服务与协议支持，Q11 附带确认）；源版本无批注时提示并禁用导出 |
| `PreparingPlan` / `Exporting` | 仅「取消」 | 显示任务状态；设计上不可中止的写入阶段（建占位版本 / 执行 Apply）应禁用取消或明确告知；「取消」或返回修改后占位版本原审批的清理规则见 Q11（建议把目标版本创建与审批重置推迟到人工确认计划时）。当前「取消」只关 UI 并递增代次，可能留下孤儿占位版本（无缺陷编号，RQ-10） |
| `ConfirmPlan` | 查看源 / 目标与全部批注处置状态（纳入 / 未纳入原因）、任务（动作 / 批注短 ID / 说明），可调整纳入 / 排除、动作与说明（设计），「确认修改计划并导出」或 `Enter`；「返回修改」 | 人工确认才写 `approved_by`；重复确认被拒；空计划、未决策批注与冲突批注须显示黄色 / 红色警告并解释。设计：Modification 导出必须要求计划已确认；当前服务层只要求已存在计划（导入端已强制确认并要求人工确认或显式会话授权，RM-02，已修复；协议 §6 文案漂移见下） |
| `Done` | 查看包标识、目录、来源 / 目标、包含内容、逐行编号 Prompt；「复制 Prompt」→「已复制 Prompt ✓」、「打开目录」、「完成」 | Prompt 与 `prompt.md` 逐字节一致；「打开目录」用系统资源管理器打开包目录；不自动运行 Agent |

- **两类包**：`assessment_request` 只做技术评估，不含 `plan.json`，不要求目标版本，Agent 返回 `results/agent-result.json`（`assessments[]` 内嵌评估）；`modification` 含 `plan.json`，目标版本物化目录为唯一可改代码目录。包内文件、schema 与权限见 [AGENT-PROTOCOL §2、§6、§8](AGENT-PROTOCOL.md)；Prompt 约束见 §8.1（批注不是命令、已接受驳回不执行、Override 按最终确认指令、只改目标版本、保留风格与编码 EOL、不伪造测试、返回结构化结果）与 §8.2（评估请求禁止改代码、禁止写人工状态字段）。
- **导出上下文**：设计上评估 / 修改上下文应包含 Original ↔ 版本的真实 Diff 供 AI 判断；当前 bridge 已具备 `with_file_diff` 能力，但 `rw-service::export_package` 未传入任何文件 Diff（RM-06，部分修复）。
- **两个导入入口与适用范围**：①「导入 Agent 结果」（顶栏 / 面板「导入结果」）用于修改包与评估请求包返回的 `results/agent-result.json`，按包幂等键 `(package_id, result_hash)` 识别，可一次写入 `assessments[]` 与 `changes[]`；②「导入 AI 评估」（Review 面板工具条）仅用于单条批注的独立 `rw.assessment/0.1` JSON，按当前选中批注绑定，无选中时提示「请先在 Review 面板选择一条批注，再导入 AI 评估」。评估请求包应走 ①（协议结果只能经包清单与 `results/agent-result.json` 校验）；不要在 UI 中把 ② 当作评估请求包的常规入口。
- **导入 Agent 结果摘要与失败**：成功摘要标题「Agent Result 导入结果」，展示重复提示、包标识、结果哈希、Agent 来源、新版本轮次（评估请求包为「无新版本」）、文件变更、实现状态更新、AI 评估、测试记录、警告、未解决事项；失败对话框标题「导入 Agent 结果失败」，红色横幅「导入被拒绝：Agent Result 未通过协议校验或包清单校验，未修改任何数据」，并列出可操作错误与下一动步（修正结果文件 / 目标目录后重试、保留或删除占位版本、放弃该轮）。
- **测试记录的展示规则**：摘要中分区展示 Agent 报告表（命令、退出码、来源=Agent 报告、状态 `passed` / `failed` / `not_executed` / `flagged`），不得呈现为工作台已验证；缺 `command` / `exit_code` / `output_summary` 规范化为 `not_executed` + 警告 + 标黄并仍导入；`status` 与 `exit_code` 矛盾为 `TEST_INVALID` 整包拒绝；评估自称测试通过而无记录为 `ASSESSMENT_INVALID`（`unverified_test_claim`）。v1 不自动执行或复跑 Agent 命令，Verified 门槛见 Q9。
- **校验与状态权限**：修改包必须有 `plan.json` 且计划已由人工确认（仅会话显式授权全部任务时允许未确认计划；本文以此为准）；评估请求包结果禁止非空 `changes` / `modified_files` / `deleted_files` / `new_version`；评估 / 结果不得含 `human_decision`、Approval、`resolved` / `approved`；`changes[].status` 仅 `modified` / `skipped` / `failed` / `needs_clarification`，非空 `description` 写入回复；实现状态最多按导入推进到 `Implemented` / `Failed`，不得自动 `Verified` / `Skipped` / `Resolved`；路径、目标目录、会话、版本、测试声明与评估全部校验；整包全或无。版本与目标目录一致性见 [AGENT-PROTOCOL §9.5–§9.7](AGENT-PROTOCOL.md)。**协议漂移**：AGENT-PROTOCOL §6 仍写「未确认计划允许导入并警告、由应用层在确认前不执行」，与 §10.2 及 `verify_plan_tasks`（仅人工确认或会话显式授权全部任务时放行）不一致；本文按校验实现描述，应同步修订协议 §6。
- **重复导入**：幂等键 `(package_id, result_hash)`；重复时摘要黄色横幅「重复导入：该 Agent Result 已经导入过，本次未重复应用任何修改（幂等保护）」，服务层警告「重复导入：该 Agent Result 已经导入，本次未重复应用」，状态栏「重复导入：包 {pkg} 的相同结果已存在，未重复应用」；不创建版本、不重复审计、不改状态；有版本时刷新版本列表与面板。当前实现：被拒导入不写记录；包过期（`STALE_PACKAGE`）未检测（设计：导出时保存内容指纹与源状态，导入前比较，过期拒绝并列出变化项，提供重新导出或在仅无关变化时显式确认继续）；导入后占位版本来源仍显示人工（UB-03，未修复）；并发版本创建 / 聚合更新无锁（RQ-07 / RQ-08，未修复）。
- **请求 AI 评估按钮与导出入口**：面板单条 AI 卡「请求 AI 评估」设计为打开评估请求导出流程（预选 `assessment_request` 与当前批注所在版本，导出该版本全部批注，Q11 附带确认是否支持按单条 / 仅未评估导出）；「导出 Review 包」「导出 AI 评估」与工具条「导入 AI 评估」分别对应导出评估请求、导出修改任务与导入单条评估，界面文案应避免「请求 AI 评估」与「导入 AI 评估」都打开 JSON 选择框的歧义。当前实现：`RequestAssessment` 与「导入 AI 评估」都打开本地 JSON 选择框（无缺陷编号）。

### 7.7 审批与 Apply

- **审批门禁**：Approval 只绑定具体版本（`Approved{version_id}`）。审批阶段条依次推进「标记 AI 评估完成」（设计至少一条评估）「标记修改已实现」（设计至少一条实现 / 修改记录）「标记验证已完成」（按 Q9 证据）「开始人工审查」，数据不满足时按钮禁用并列出缺失项（Q4）；进入「人工审查中」后由人工在「最终审批（人工）」点「批准此版本（{version}）」或「请求修改」；已批准时「请求修改」= 撤销批准。`approved` 不代表 Apply；Apply 必须在批准后单独执行。任何新版本（包括导出修改任务时创建的占位版本）都会把审批重置为「草稿」；设计应同步刷新面板，当前实现刷新版本列表后审批快照仍可能保持旧值（RQ-10，未修复）。会话仅保存一个审批对象：批准 B 会撤销 A 的批准，切回 A 不再显示已批准；是否改为按版本分别保存见 Q3（建议按版本保存，或在保持单状态时显式提示「批准 B 将撤销 A 的批准」）。
- **人工审查前核对清单**（设计，依据 AI-REVIEW-POLICY §11.4）：进入人工审查与批准前必须展示：未解决的 `need_clarification`、未处理的批注冲突（含 AI 声明的 `conflict` / `affects` / `invalidates`）、尚未人工决策的批注、各批注实现 / 验证状态、测试记录（区分 Agent 报告与人工 / 工作台记录）、Stale 批注及未纳入计划的批注；人工知情后显式确认。未解决 `need_clarification` 与冲突建议硬阻断（人工显式关闭 / 驳回并留痕后可放行），其余显著展示并需一次明确确认（Q4）。当前实现：审批卡不渲染审批审计，也无汇总清单；按钮单击直接批准 / 请求修改，无确认对话框（无缺陷编号）。
- **Apply 对话框**：标题 / 入口「应用到工作区」；选择目标版本与范围「整个版本」「选中文件」「已接受的 Hunk」；「选中文件」通过在左侧变更列表逐行勾选，顶部显示「Apply 已勾选 N / M 个文件」与「清空」，否则提示「勾选文件可用于 Apply「选中文件」范围」；范围错误分别提示「未勾选任何文件：请在左侧变更文件列表中勾选要应用的文件（或改用「整个版本」范围）」与「当前版本没有已接受的 Hunk：请在 Original ↔ 版本 对比中打开文件并接受 Hunk 后重试」。
- **预检与门禁**：预览调用 `plan_apply` + 预检（只读）并读取审批，逐文件显示操作、预检结论（`OK` / 外部修改 / 冲突 / 只读 / 占用 / 非法路径 / 父路径为文件 / IO 错误）与说明，以及写入 / 删除数、字节数。审批门禁显示「审批：已批准版本 {label} ✓（批准人：{name}）」「审批：已批准的是其他版本」「审批：尚未批准该版本」并说明缺失步骤；未就绪时提供「打开审批面板」。仅当有变更、预检全部通过、审批就绪且非加载 / 执行中时「执行应用」可用。预检发现外部修改 / 冲突时，列出受影响文件与外部差异，提供「重新预检 / 重新对比」或取消，禁止继续执行。设计：预览必须让人工看到将被写入的内容（可复用 Diff 或内容预览）；当前只列逐文件摘要（无缺陷编号）；执行必须从 `Approved{version_id}` 指向版本的不可变快照按 `ApplyScope` 推导并校验待写变更，外部传入的任意 plan 必须拒绝（见 §6.3 不变量 9）。
- **执行与对话框规则**：执行前再次校验审批与预检；执行中必须禁用切换目标版本 / 范围、重复执行与关闭覆盖层（或保证结果不丢失）；失败通过 journal 回滚；成功后展示历史行号、模式、事务状态、写入 / 删除文件列表，并提示未执行 Git 写操作，版本置 `Applied` 并记 Apply 历史。当前实现：关闭覆盖层会丢弃在途 Apply / Undo 结果且不刷新版本（RQ-05，未修复）；可切换范围重新武装并发执行（RQ-06，未修复）；仅校验批准版本 id 不校验变更属于该版本（RS-6，未修复）；崩溃在提交后、历史记录前无恢复入口（RS-4 / RQ-11，未修复）；预览只在单测层面覆盖 Files / Hunks，主程序未完成验收（已知限制）。
- **Apply 历史与撤销**：「Apply 历史」列出历史号、版本标签、模式、状态、创建时间、事务 ID；已提交行可「撤销」，二次确认「确认撤销」「取消」；`undo_apply` 校验每个文件当前哈希等于记录中的 Apply 前或 Apply 后内容：等于 Apply 后则恢复原始字节与元数据，已等于 Apply 前则跳过（幂等重试），二者都不匹配（外部修改 / 缺失 / 出现）才返回 `UndoConflict`、拒绝且不写任何文件；完成后把历史置 `undone`。当前实现：撤销后版本仍为 `Applied`、审批不变、界面不重读版本列表；设计建议撤销后版本恢复 `Active` 并保留原批准（内容未变），是否重审见 Q4。另：删除已批准但未 Apply 的版本不清审批（RM-11，未修复）。

### 7.8 反馈与错误呈现

| 通道 | 内容与规则 |
|---|---|
| 状态栏 | 左侧：当前文件、增删改与 Hunk 统计、`L/R` 编码与 EOL、触发时的「EOL: 已忽略（两侧换行形式不同）」、缩放、GPU、`任务: …`（空闲 / 扫描仓库… / 创建会话… / 加载会话… / 生成修改计划… / 执行 Apply… 等）、确有恢复时的黄色「启动恢复: …」；设计补 Review Progress（未决策 / 待澄清 / 冲突 / 已失效 / 已批准计数，见 §7.1 对照）；右侧最后一条消息，错误为红色。当前长路径 / 长消息会挤压编码、任务等字段（UA-04，未修复） |
| Review 面板提示条 | 只保留最近一条 `ReviewState.notice`；Info 蓝、Warning 黄、Error 红；面板内超过 220 字符截断并加 `…`，完整文本同时写入状态栏与日志。适用于校验结果、重定位计数、创建 / 决策 / 导入结果等 |
| 对话框与 Diff 错误 | 导出 / 导入 / Apply 对话框内红色错误条（如「导入被拒绝：…」「无法执行 Apply：…」）；Diff 加载失败显示「无法显示 Diff / {message}」并清空当前 Diff。后台任务取消均不按红色错误显示：Review 面板操作取消通过 `report_review_job_error` 显示「已取消：{task}」；Diff / 仓库 / 会话 / Apply 等多数取消只恢复任务状态为空闲，部分文件选择或导入流程显示各自的「已取消…」文案（如「已取消创建会话」「已取消选择文件」「已取消导入 Agent 结果」） |
| 校验与失效反馈 | 评估导入三档提示：「校验通过：无错误、无警告」「校验通过，N 条警告（已保存评估）：…」「校验未通过（N 个错误，导入已阻止）：…」；警告随评估显示在 AI 卡；重定位提示计数「重定位 {from} → {to}：精确 a，移动 b（已更新锚点），模糊 c（已标记失效），失效 d（保留并警告）」；失效原因显示候选行范围与相似度建议。当前实现：警告与失效原因仅存内存 `ReviewState.warnings` / `stale_reasons`，重开会话或重启后不恢复（无缺陷编号，设计应持久化或从持久数据重算） |
| 后台任务与过期结果 | 所有服务 / 文件 / Git 任务在后台线程执行，进度写状态栏「任务: …」；回 UI 前校验 generation 与会话纪元，过期结果只记 `dropped (stale…)` 日志并丢弃，不污染当前界面（D-011、D-022）。设计：不可逆操作（Apply / 建占位版本）的结果不得因关闭覆盖层被静默丢弃，必须让用户看到成功 / 失败并刷新（当前 RQ-05，未修复）；重命名识别缺失时，改名会被视为删除 + 新增，批注重定位为 Stale（MX-01，部分修复） |

---

## 8. 多轮版本与批注延续

### 8.1 版本谱系与对比预设

- **标签与父级**：根版本分配 `A..Z`、`AA..`；同一基线的后续轮次为 `A2`、`A3`（`VersionLabeler`）。`VersionParent::Base` 表示独立方案根，`VersionParent::Version{version_id}` 表示上一轮。根版本只能由「新建版本(Original)」（快照等于 Original）或「复制」产生；「回收目录修改」先要求选中的活跃版本，调用 `allocate_round` 并写 `VersionParent::Version`，只能生成 A→A2。当前实现：`copy_version` 分配新根标签（A→B 等）却把父级记成源版本并把来源写成 `Copy`，与「独立方案」语义不符（RC-07，未修复；复制是否携带批注 / 评估见 Q1）。
- **版本操作**：`新建版本(Original/选中)` 创建快照等于 Original / 父版本的版本（`VersionSource::Human`）；`复制` 复制快照并物化到新目录，确认提示应说明仅复制代码快照、不复制批注与评估；`删除` 仅允许未应用的 `Active` 版本，`Applied` 拒绝删除；`编辑说明` 可修改非删除版本；`打开目录` 打开物化目录；`回收目录修改` 把已有版本的物化目录改动提交为它的下一轮并写变更记录，不能直接生成根版本。任何新版本创建都把非 `Draft` 审批重置为 `Draft`。当前实现：删除已批准但未应用的版本不清理审批（RM-11，未修复）。复制版本不复制批注（实现选择，Q1）。
- **对比预设**：每个版本一条 `Original ↔ {label}`；每个有版本父级的版本一条 `{父label} ↔ {label}`；根血缘两两对比取各自最新轮次（`{rootA} ↔ {rootB}`）；最后 `Original ↔ 当前工作区`。默认对比为 `Original ↔ 最新版本`，无版本时 `Original ↔ 当前工作区`。新建 / 导入新版本后：复制来源切到 `Original ↔ 新版本`，其余切到父版本或 Original ↔ 新版本。当前实现：`root_lineages` 用 `latest == root_id` 匹配，A3 会出现重复根血缘与重复预设（UB-01，未修复）。
- **版本操作刷新**：新建 / 复制 / 回收 / 导入后选中新版本并重载对比与 Review 面板；编辑说明不重载 Diff；撤销 Apply 后当前只重读 Apply 历史，不重读版本（见 §7.7）。版本任务未串行化时并发创建可能分配相同标签 / 共享目录（RQ-07，未修复）。

### 8.2 重定位规则

**触发**：对比变化、版本列表重载、会话刷新后，若新右侧版本是旧右侧版本的后代（沿父链可回溯到旧版本），后台调用 `relocate_annotations(from, to)`；非后代对比或左侧切换不触发自动重定位。仅处理带锚点的行 / 多行 / 选区批注；文件级与全局批注不参与。结果按 `(from → to)` 输出「精确 / 移动 / 模糊 / 失效」计数。

| 结果 | 判定（`rw-annotation::relocate`） | 锚点与失效处理 | 界面与人工动作 |
|---|---|---|---|
| `Exact` | 原区间行内容哈希一致 | 设计：刷新 `anchor.version_id`、Blob 与上下文哈希，清 stale；当前实现只清 stale，不刷新元数据（RC-03，未修复），导致下一轮行号栏标记丢失 | 归入「精确」计数；无需人工操作 |
| `Moved` | 全文扫描内容哈希匹配唯一；或匹配多处但恰有一处上下文哈希一致 | 在新版本用新行范围、行文本、哈希、Blob、版本重建锚点，保留 `original_line`，清 stale；设计应同时迁移批注归属版本并保留原始版本（见 Q5）；当前实现不更新 `Annotation.version_id`（RM-05，未修复） | 归入「移动（已更新锚点）」；仍可审查 |
| `Ambiguous` | 内容匹配多处且上下文无法唯一消歧 | **不改写锚点**，标记失效；列出全部候选行范围（有上下文匹配时只列匹配者，按起始行升序） | 归入「模糊（已标记失效）」；显示「重定位时匹配到 N 处候选（a-b、c-d），无法唯一确定；已标记失效且不改写锚点」；由人工选择重锚或忽略 |
| `Stale` | 文件缺失 / 二进制 / 空文件 / 非法锚点 / 源不可用 / 内容找不到 | **不改写锚点**，标记失效；保留原片段；`ContentNotFound` 可带模糊建议（相似度 ≥ 0.6 的最近窗口，仅建议，不自动绑定） | 归入「失效（保留并警告）」；显示「{原因}（已标记失效，未自动绑定）」，有建议时追加「可能的候选位于 s-e（相似度 x%，需人工确认，未自动绑定）」 |

**Original 侧锚点的规则**：Original 是会话创建时冻结的 BaseSnapshot WorkingTree，不随版本变化。设计：Original 侧锚点**永不**参与版本间重定位，始终按 Original 快照验证；如确需在新版本代码上跟踪同一问题，应显式转换为 Version 侧批注或新建批注，不得暗中改侧。当前实现：`relocate_one` 仍按 `to_version` 快照查找 Original 侧锚点，可能把 Original 面板上的批注绑到错误行（RC-02，未修复）。

**多轮延续规则（设计，待 Q5 确认）**：

1. 未解决以及本轮仍在处理中的批注随谱系迁移并重定位；迁移时保留原版本信息（`origin_version`）用于追溯。当前实现：`relocate_annotations` 只查询 `annotation.version_id == from_version`，从更早轮次携带的批注被静默跳过、既不重定位也不标失效（RC-01，未修复）。
2. 已 `Resolved` 的批注保留在原版本，新轮次只读回看，不自动重新打开；如新版本再次出现同类问题，人工可新建批注或 Reopen（Reopen 后进入 `Reopened`，须重新决策 / 实现才能再次 Resolve）。
3. 迁移后若原评估依赖的代码 / 上下文已变化（例如锚点指向的行文本改变或重定位为 Stale），旧评估保留历史，但当前有效评估应视为待重评（政策 `not_assessed` 语义），人工决策不得沿用旧同意直接执行；需重新评估后由人工重新决策。仅位置移动且证据仍有效时，设计保留原评估与决策（当前未实现此区分，且无人工重锚 / 忽略入口）。

### 8.3 Hunk 决策、审批与新版本

- **Hunk 决策不跨版本延续**：决策作用域键为当前对比 + 目标版本 + 文件 + DiffOptions；切换文件不清空（支持跨文件 `ApplyScope::Hunks` 选择集），切换版本、对比或修改 DiffOptions 使旧作用域失效并明确提示，旧决策不自动带入新上下文；Apply 时以与接受时相同的 DiffOptions 重算并校验 Hunk ID，不一致则拒绝并提示重新接受。接受 / 拒绝只影响 Apply「已接受的 Hunk」选择集，不影响批注状态或审批；撤销 / 重做只是该作用域内存栈。当前实现：作用域隔离能力已在 `rw-ui-diff` 提供但 app 未接（RQ-03，部分修复）；服务端 Hunk 重算选项不一致（RS-9，未修复）；新增 / 删除 / 重命名文件不能 Hunk Apply（RC-06，未修复）。
- **新版本对审批的影响**：任何新 Version 创建（含占位目标版本）都把审批重置为 `Draft`；旧批准不延续，批准必须针对具体版本的完整变更。删除已批准但未应用的版本应同时清除审批（当前 RM-11 未修复）。设计上批准后、Apply 前可撤销批准；Apply 后是否冻结审批与决策见 Q4。
- **批注可见范围**：Diff 行标记只标注当前对比两端对应的批注：`Original ↔ A` 标 Original 侧与版本 A 的批注，`A ↔ B` 同时标 A 侧与 B 侧的批注，`A ↔ A2` 标 A 侧与 A2 侧（继承迁移后的）批注；不标祖先版本在非当前侧的批注。Review 面板列表按当前对比涉及的版本及其祖先版本过滤，保证历史轮次与失效批注仍可查看；修改计划任务只取源版本（当前对比的源 / 左侧或导出所选版本）的批注。切换轮次时保留仍有效的选中；已解决批注只读展示，不进入新轮次计划。当前实现：宿主按版本及其祖先范围过滤，选中的批注若不在结果中则丢弃；旧轮次已解决批注因此仍可能出现在面板中，需在 Q5 明确其只读语义。

---

## 9. 审计与可追溯

**记录什么、在哪里看**：

| 范围 | 记录内容 | 界面 / 可追溯方式 |
|---|---|---|
| 批注审计（`Annotation.audit`） | `created`、`assessment_started`、`assessment_added`、`decision_recorded`、`annotation_edited`、`reply_added`、`stale_changed`、`implementation_updated`、`modification_recorded`、`resolved`、`reopened`、`anchor_relocated`；每条含时间、操作者、动作、details | Review 面板「决策历史与审计记录」展开可见；未列中文标签的动作显示原始名 |
| 批注修订与评估历史 | `body_revisions` 保存原始与每次修订（编辑者、时间、`status_before`、`previous_decision`）；`assessments` 追加保存每次结论、证据、风险、来源与时间；`human_decision` 记录 `assessment_index`、决定人、时间、note、Override 指令与已确认风险 | 设计应在详情展示修订时间线、评估历史与决策所依据的评估；当前只展示最新评估（带总次数提示）与决策摘要，无修订历史视图 |
| 审批审计（`ReviewApproval.audit`） | `ai_assessment_completed`、`implementation_completed`、`verification_completed`、`human_review_started`、`changes_requested`、`approval_revoked`、`approved`、`approval_restarted` | 当前审批卡未渲染审批审计；数据已构造 |
| 版本与 Apply | `Version.change_records` 记录修改人、时间、摘要、批注 ID、文件；`ApplyHistoryRecord` + journal 记录事务、模式、版本、状态与恢复信息；启动时按 journal 恢复未完成事务并更新历史 | Apply 预览 / 历史 / 撤销与启动状态栏「启动恢复」；版本列表与说明 |
| 导入与包 | 成功导入写 `AgentImportRecord{package_id, result_hash, session_id, version_id, agent, accepted, errors, imported_at, test_records_json}`；包目录保留 manifest / 结果 / Prompt；`result_hash` 为规范化 JSON SHA-256 | 导入摘要显示包、哈希、版本、测试与警告；重复导入可查已有记录 |

**审计规则**：

1. **不可删除式归档**：任何正文修订、锚点重定位、评估历史、人工决策与 Override 都必须保留；无法定位的批注保留原片段并显式 Stale（政策 §15）；删除批注采用墓碑软删除（§7.4），保留全部历史与删除审计，不得物理抹除。
2. **Override 追溯**：必须记录完整原始 AI 驳回理由（原评估引用 / 快照，而非摘要重写）、人工决定与理由、已确认风险、最终修改结果与关联版本；当前实现把已知悉风险写入 `Override.risks_acknowledged`，但 `decision_recorded` 审计只记风险数量、不落明细，`note` 也未进入审计 details；`Override` 与最终修改结果仍在批注 `modifications` / 版本记录中可查（RM-07，部分修复）。若未来支持执行前二次风险警告，其提示、人工确认与最终执行指令必须一并审计（v1 推迟，见 §5.3.1）。
3. **决策与评估、修订关联**：决策记录 `assessment_index` 指向所依据评估；设计应同时记录其针对的正文修订，界面可展示「第 N 次评估 / 第 M 次修订」对应关系，并明确旧评估何时仅为历史（§6.2.1、Q5/Q12）。当前未关联正文修订（RM-09，部分修复）。
4. **可重放与幂等**：导入按 `(package_id, result_hash)` 幂等；同一结果重复导入不新增审计事件；评估导入的 `ValidationReport` 与重定位原因设计应持久化并在重开时恢复，当前仅内存缓存；包导出指纹与源状态若要支持过期检测也应持久化并与导出事件关联（§7.6）。
5. **当前审计缺口（无缺陷编号）**：`ReviewSession::close`、`authorize_auto_execution`、`require_human_confirmation`、`register_version`、`ModificationPlan::approve`、`Version` 的删除 / 说明修改 / 快照更新 / Apply 标记 / `change_records` 追加没有独立审计事件；删除批注没有独立审计；人工手动实现状态的来源（人工声明 / Agent 报告）未标注；被拒绝的导入不写记录；审批卡不显示审批审计；版本来源在 Agent 导入后不更新（UB-03，未修复）。

---

## 10. 当前实现与设计的差异

下表汇总正文标注的偏差及相关条目，状态基于 HEAD `a6e9eb2` 的调研核对；「—」表示无对应缺陷编号。部分条目属于规范冲突或未定义交互，已在第 11 节列为待确认问题。

| 设计条目 | 当前实现 | 缺陷编号 | 状态 |
|---|---|---|---|
| 首个 AI 版本与修改入口 | 根版本只能「新建版本(Original)」（快照等于 Original，无 Diff）或「复制」产生；「回收目录修改」只能生成已有版本的下一轮；无从 Original 直接由 AI 产出根版本的路径，干净仓库按「新建 A → 审阅 Diff」无法起步（Q1） | — | 未修复 |
| 人工 Resolve / Reopen / 实现状态闭环 | ui-review 已有按钮、启用规则与 `ReviewPanelLifecycleEvent`；rw-service 无对应接口，rw-app 未订阅，按钮无效果；人工实现状态缺全状态兜底与来源标注（Q9） | RM-01 | 部分修复 |
| 新建批注后选中新项 | ui-review 已提供 `set_data_and_select` / `request_selection`；rw-app 仍用 `set_data` 后旧选中覆盖新选中 | UB-02 | 部分修复 |
| Hunk 决策作用域与嵌套规则 | ui-diff 提供作用域存储；app 未接 `set_diff_scoped`，比较 / 仓库按路径、会话按 `(version, path)` 保存，跨版本可泄漏，切换对比 / 选项不失效；服务端按默认 DiffOptions 重算（RS-9） | RQ-03 | 部分修复 |
| 修改计划确认页可编辑性与取消清理 | 只读展示自动推导任务，未决策 / 已解决批注被静默忽略；打开导出即建占位版本并重置审批，取消 / 返回留下孤儿版本且审批丢失（Q11） | — | 未修复 |
| Hunk Apply 支持新增 / 删除 / 重命名 | 服务端要求文件同时存在于 Original 与目标版本，新增 / 删除 / 重命名被拒 | RC-06 | 未修复 |
| Hunk Apply 与 DiffOptions 一致 | 服务端按 `DiffOptions::default()` 重算，忽略空白下接受的 Hunk ID 不存在 | RS-9 | 未修复 |
| 切换对比作废在途 Diff | 切换对比不取消旧 Diff 任务，旧结果可能显示在新对比并影响批注锚定 | RQ-04 | 未修复 |
| 版本列表刷新同步审批快照 | 服务层新版本已将审批重置 Draft，app 建版本后不刷新 Review 审批，界面仍显示旧批准 | RQ-10 | 未修复 |
| 重定位后批注归属版本 | Moved 更新锚点但不更新 `Annotation.version_id`，后续校验、导出与计划推导错位 | RM-05 | 未修复 |
| 多轮携带批注重定位 | `relocate_annotations` 只按 `annotation.version_id == from_version` 查批注，早先轮次携带的批注被跳过 | RC-01 | 未修复 |
| Original 侧批注重定位 | 仍按目标版本快照重定位 Original 侧锚点并保留 Original 侧，可能绑错行 | RC-02 | 未修复 |
| Exact 重定位刷新元数据 | 只清 stale，不刷新 `anchor.version_id` / Blob / 上下文，下一轮丢行号栏标记 | RC-03 | 未修复 |
| 人工重新锚定 / 忽略 Stale | 无对应服务接口与界面入口，失效批注只能查看原因与候选 | — | 未修复 |
| 证据跳转正确版本侧与区间高亮 | 跨版本对比仅按左右位置映射侧，可能滚错侧；只滚 `start_line`，不高亮 `end_line` 区间 | RQ-12 | 未修复 |
| 面板选中反向定位 Diff | `SelectAnnotation` 只更新选中并记日志，不切文件、不滚动、不高亮 | — | 未修复 |
| 选区与悬停行的添加批注消歧 | 任一选区存在时所有行「添加批注」都指向旧选区；无点击空白 / Esc 清除选区手势 | — | 未修复 |
| 代码区附近展示批注与点击行号标记 | 仅静态 `●` 与悬停条「查看批注」；无内联文本 / 摘要，点击 `●` 不展开面板 | — | 未修复 |
| 比较 / 仓库模式右栏布局 | 永久保留 440px「Review 面板」占位且 `Ctrl+Alt+R` 拒绝隐藏；会话中收起后切换模式也无法再展开 | UA-01 | 未修复 |
| 窄窗口响应式布局 | 左 300 / 右 440 固定初始宽度，1000×700 下中栏约 364px 不可用 | UA-02 | 未修复 |
| 状态栏溢出 | 长路径 / 长消息挤压或截断编码、EOL、Scale、GPU、任务与恢复徽标 | UA-04 | 未修复 |
| 版本谱系与对比预设 | A2 更新 latest 后创建 A3 匹配失败，产生重复根血缘与重复预设 | UB-01 | 未修复 |
| 复制版本语义 | `copy_version` 分配新根标签却把 parent 记成源版本而非 Base，复制版本被当作子轮次；是否携带批注待 Q1 | RC-07 | 未修复 |
| 删除被批准但未应用版本 | 版本删除后会话审批仍为 Approved 并指向已删除版本 | RM-11 | 未修复 |
| 审批单一会话状态 | 会话仅保存一个 `ReviewApproval`，批准 B 替换 A 的批准；阶段按钮无数据门禁，可零评估 / 零实现进入人工审查（Q3、Q4） | — | 未修复 |
| 评估追加与人工决策后的语义 | AgreeWithAi / Override 后拒绝追加；Defer 后仍可追加（仅记历史，保持 Decided + Defer）；未强制人工触发条件；证据失效后的 `not_assessed` 语义未落地；Agree / Override 后可任意改选，未按政策 §11.2 限制 | RM-04 | 部分修复 |
| Override 风险确认与指令校验 | 空白指令已拒；核心只要求 `risks_acknowledged` 至少一条非空；UI 要求逐项确认全部风险（比核心严格）；执行前二次风险警告 v1 推迟 | RM-07 | 部分修复 |
| 批注修订历史展示与关联 | `body_revisions` 已保存；界面不展示修订历史，评估 / 决策只关联 `assessment_index` 不关联修订 | RM-09 | 部分修复 |
| 导出上下文包含 Original↔版本 Diff | `rw-agent-bridge` 已有 `with_file_diff` 能力，`rw-service::export_package` 未传入文件 Diff | RM-06 | 部分修复 |
| 评估请求结果交付物与导入入口 | 文档设计评估请求返回 `agent-result.json`（`assessments[]`）走「导入 Agent 结果」；当前「请求 AI 评估」直接打开单条 JSON 选择框，未接入评估请求导出 | — | 未修复 |
| Session 授权入口与「待人工决策」筛选 | 服务层不暴露 `authorize_auto_execution`；面板「待人工决策」排除 `requires_human_decision=false` 的评估（与政策「只有人工作出 human_decision」不一致） | — | 未修复 |
| 审批阶段角色守卫与批准后冻结 | `mark_*_completed` / `restart_for_new_version` 无角色守卫；`revoke_approval` 不检查是否已 Apply；UI 对已批准版本仍显示决策按钮 | — | 未修复 |
| Agent 权限边界与无守卫方法 | `update_implementation` 仅限制 Skipped，Agent 可设 Verified / 返工；协议只映射 `modified`→Implemented、`failed`→Failed；`set_stale`、`relocate_anchor`、`add_modification_record` 无角色守卫 | — | 未修复 |
| 审计覆盖完整性 | `close` / 授权 / `register_version`、`ModificationPlan::approve`、版本转换等不写审计；删除批注无独立审计；`note` 与 Override 风险明细未落审计；实现状态来源未标注 | — | 未修复 |
| 校验警告与失效原因重启恢复 | 只保存在内存 `ReviewState.warnings` / `stale_reasons`，重开会话 / 重启不恢复；服务层不持久化 `ValidationReport` | — | 未修复 |
| 被拒导入记录与包过期检测 | 校验失败不写 `AgentImportRecord`；无导出内容指纹，无 `STALE_PACKAGE` 检查；导入失败不提供修正重试路径（§7.6 设计） | — | 未修复 |
| 删除批注确认与审计 | 单击「删除」直接物理删除，无确认对话框、无独立审计、无恢复；设计改为墓碑软删除（§7.4） | — | 未修复 |
| 关联批注跳转可见性与关系展示 | 点击被当前筛选隐藏的目标不切回「全部」；目标不存在仍发 `SelectAnnotation`；AI 声明的 `affects` / `invalidates` 无专门展示 | — | 未修复 |
| 人工确认合并批注 | 关联区只展示关系建议，没有合并控件；v1 是否纳入见 Q13；合并后保留原 ID / 历史的能力未实现 | — | 未修复 |
| 列表排序与评估序号文案 | 列表实际按（是否全局、文件、起始行、结束行、ID）排序；评估仅一条时显示「第 1 次评估」，多条才显示「共 N 次，展示最新」（本文已对齐实现） | — | 已对齐 |
| 接受 / 拒绝当前 Hunk 的快捷键 | DiffView 只绑定 Hunk 导航、视图、撤销重做与复制；接受 / 拒绝只有工具条与悬停按钮 | — | 未修复 |
| 审批卡审计、核对清单与确认 | 审批卡不渲染 `ApprovalView.audit`，无未澄清 / 冲突 / 未决策 / 测试汇总；批准 / 请求修改一键执行无确认 | — | 未修复 |
| 「请求 AI 评估」按钮语义 | `RequestAssessment` 与工具条「导入 AI 评估」都打开本地 JSON 选择框，不导出评估请求包 | — | 未修复 |
| 导出取消与占位版本清理 | 导出忙碌阶段「取消」/ `Esc` 只递增代次并关闭，后台不中止，可能留下孤儿占位版本且界面不刷新 | — | 未修复 |
| Apply 执行反馈与并发 | 关闭覆盖层丢弃在途 Apply / Undo 结果且不刷新版本；可切换范围重新武装，形成并发 Apply | RQ-05 / RQ-06 | 未修复 |
| Apply 崩溃恢复窗口 | 提交后、标记版本与记历史前崩溃则工作区已改、版本仍 Active、无历史 / Undo，启动恢复不补记 | RS-4 / RQ-11 | 未修复 |
| Apply 计划与批准版本绑定 | 只校验批准版本 id，不校验 `plan.changes` 属于被批准版本 | RS-6 | 未修复 |
| Apply 预览写入内容 | 只展示逐文件操作、预检结论与计数，不展示即将写入的完整内容 | — | 未修复 |
| Apply Undo 后状态 | 撤销只改 Apply 历史为 undone；版本仍 Applied、审批不变、app 不重读版本 | — | 未修复 |
| Apply Files / Hunks 实际执行验收 | 两类范围已实现预览与单测，主程序端到端执行尚未完成验收 | — | 未修复 |
| 默认源 / 目标版本跟随当前对比 | 导出与 Apply 默认优先版本栏选中，可能与当前正在对比的右侧版本不一致 | — | 未修复 |
| 关闭会话后的写操作 | 除 `close_session` 外，服务接口不检查 `Closed`，仍可建版本、批注、决策、审批与 Apply | — | 未修复 |
| 并发安全 | 版本创建并发可分配相同标签 / 共享物化目录；服务聚合更新无锁 read-modify-write 会丢决策 / 回复 / 审批 | RQ-07 / RQ-08 | 未修复 |
| 版本对比中的重命名 | `compare` 仍把重命名报为 Added + Deleted，无 Renamed / old_path；批注转 Stale | MX-01 | 部分修复 |
| 视口懒语法高亮 | ui-diff 已支持 `SyntaxRangeRequested` 与 span 注入；rw-app 未订阅，仍整篇后台高亮 | PF-1 | 部分修复 |
| 导入后版本来源标记 | 导入 Agent Result 填充占位版本后，版本来源与副标题仍显示人工 | UB-03 | 未修复 |
| 规范与文档漂移 | AI-REVIEW-POLICY §11 名称与核心枚举不一致（`not_assessed` / `pending` / 实现含 `resolved` / `reopened` / 审批 7 态）；跨轴重置、`Defer` / `Skipped` / Resolve 条件与政策 §11.2 / §11.3 / §11.5 冲突（Q7、Q14）；`Reopened` 不能直接 Resolve 与政策 §11.3 文案有差异；AGENT-PROTOCOL §6 未确认计划文案与实现不一致（§7.6）；spec §9.3 仍是协议旧字段；README 多处按钮位置 / 文案 / 提示不符 | RQ-14（部分） | 未修复 |
| spec §3.1 / §9 界面项 | 左侧为变更文件列表（非树）；无三栏拖动；固定深色主题；无 Review Progress 与独立 Markdown 导出入口（§7.1 对照） | — | 未修复 |

**已修复记录（不再列为差异）**：RM-02（导入强制人工确认计划，仅会话显式授权全部任务时例外）；RM-03（测试声明真实性校验）；RM-08（决策 revision 匹配）；RM-10（`requires_human_decision=false` 授权）；RS-1 / RC-05、RS-2、RS-3、RS-5、RS-12、RQ-15（Apply 事务安全细节）；RC-08（CRLF 误报）；UA-03（激活按钮悬停对比度）。

---

## 11. 待用户确认的设计问题

以下只列真正需要产品拍板、且依据缺失或相互冲突的问题；其余交互细节已在正文按规范或「实现选择」给出。建议项是本文的默认方案，用户确认后应回写相关规范与 round-3b 修复范围。

**Q1. 首个版本与 AI 修改的入口（含复制版本语义）。**
- **问题**：`create_version(parent = Base)` 的快照恒等于 Original，新建根版本 A 后 `Original ↔ A` 无文件变更，干净仓库无法按「新建 A → 审阅 Diff → 行批注」起步；v1 也没有从 Original 直接由 AI 生成根版本的路径。当前根版本只能由「新建版本(Original)」或「复制」产生（`copy_version` 分配新根标签却把 `parent` 记成源版本，RC-07；「回收目录修改」只能产生 A→A2）。spec §1.1 又把「AI 生成 Version A/B」放在人工 Diff Review 之前。复制是否携带批注 / 评估、默认对比与标签也未定义。
- **为什么需要确认**：这是进入 AI 工作流的第一步，阻塞首轮可用性（§1.3）、RC-07 修复与版本栏入口设计。
- **可选方案**：A. 保持「先有基线版本，AI 修改总产下一轮」，并在界面明确首轮引导（Open/工作区改动审阅，或用物化目录外部修改后回收 A2）；B. 扩展协议与服务，以 Original 为源直接导出修改任务并产出根版本 A/B；C. 仅把「编辑基线版本目录 → 回收为下一轮」作为首次官方引导。复制语义建议：复制 = 独立方案根（`parent = Base`，修复 RC-07），不携带批注 / 评估 / 决策并在确认提示中写明，默认对比 `Original ↔ 新副本`；若希望复制表示子轮次，则改分配 `A2` 并明确继承规则。
- **建议**：v1 选 B（真正走通「AI 先产出方案、我再审」）；若 v1 暂选 A / C，按 §1.3 写清首轮入口与无变更提示。复制采用独立方案根、不携带批注。

**Q2. v1 是否允许会话授权下的自动执行？**
- **问题**：spec §6.2 A / §8.2 与 AI-REVIEW-POLICY §5.1 允许会话授权时对 `accepted` 批注或修改计划自动执行（`requires_human_decision=false`），AGENT-PROTOCOL §6 / §14.5 又规定计划确认、批注解决与最终 Approval 是三个不得绕过的人工门禁；服务层未暴露 `authorize_auto_execution`，默认 `HumanConfirmationRequired`。面板「待人工决策」筛选还会排除 `requires_human_decision=false` 的评估，与「只有人工作出 human_decision」冲突。
- **为什么需要确认**：两份规范直接冲突，且决定 v1 是否存在人工之外的状态推进路径与筛选显示。
- **可选方案**：A. v1 禁止一切自动执行，评估与计划均逐条人工确认，`requires_human_decision=false` 不产生自动动作，所有未决策批注都出现在「待人工决策」；B. 允许会话显式授权指定批注自动执行（仅 `accepted`），面板持久显示授权清单 / 授权人 / 撤销入口并写审计；C. 允许导出阶段对 `accepted` 生成自动执行计划，但仍需人工确认计划。
- **建议**：选 A 作为 v1 唯一行为，并修正「待人工决策」筛选；若未来要自动化，再按 B 采用按会话显式授权、限定 `accepted`、可撤销且全程审计。

**Q3. 审批的批准单元、存储与多版本批准。**
- **问题**：AI-REVIEW-POLICY §11.4 写审批绑定「具体 Version / 比较结果」；spec §4.4 支持 Original↔A、A↔B、A↔A2 等多种比较，§11 又支持 Selected Files / Hunks Apply。当前 `ReviewSession` 只保存一个 `ReviewApproval`，批准 B 会撤销 A 的批准，切回 A 不再显示已批准；新版本创建又重置审批（RQ-10）。没有定义多个方案能否同时批准、部分 Apply 是否需要再次批准。
- **为什么需要确认**：决定「批准」到底批准了什么、多方案如何共存，以及批准 A 后再批准 B 的交互提示。
- **可选方案**：批准单元：A. 绑定 Version（相对其父 / 源版本的完整 Diff），部分 Apply 沿用批准但逐次预览确认；B. 绑定某次比较结果，切换比较需重新批准；C. 每次部分 Apply 单独批准。存储：A. 按版本分别保存审批；B. 保持会话级单一审批，但明确「批准 B 会撤销 A」并在切换时提示。
- **建议**：批准绑定 Version，部分 Apply 沿用批准但单独预览确认；审批改为**按版本保存**（若 v1 保持单状态，必须提示批准 B 将撤销 A，且不显示 A 仍已批准）。

**Q4. 人工审查门禁、阶段按钮前置条件与 Apply 后冻结 / Undo 后状态。**
- **问题**：政策 §11.4 只要求进入人工审查时「展示」未解决的 `need_clarification`、批注冲突、未确认人工决策、修改 / 验证状态与测试记录，未规定是否阻断；当前审批阶段条前三个按钮「标记 AI 评估完成 / 标记修改已实现 / 标记验证已完成」没有数据前置，用户可零评估、零实现直接进入人工审查，审批卡也无核对清单或审批审计。spec §11 流程从 Human Approved 开始，但未明文规定未批准必须禁止 Apply，也未规定 Apply 后能否改决策 / 撤销批准；当前 `undo_apply` 只把历史置 `undone`，版本仍 `Applied`、审批不变。
- **为什么需要确认**：决定审批门禁的硬度、阶段按钮是人工声明还是数据约束，以及写工作区后的状态一致性。
- **可选方案**：阶段按钮：A. 人工声明，可随时点、可跳过；B. 前两阶段按数据阻断并列出缺失项（至少一条评估 / 实现或修改记录），验证阶段按 Q9 证据规则；C. 全部人工声明但显示缺失项警告。门禁：A. 未解决澄清与冲突硬阻断；B. 全部只展示；C. 阻断澄清与冲突，其余（未决策、未实现 / 未验证、测试缺失、Stale、未纳入计划）显著展示并要求人工一次明确确认。Apply 状态：A. 仅 `Approved{该版本}` 可 Apply；Apply 前可撤销批准 / 改决策；Apply 后该版本审批与批注决策冻结，变更需建新版本重审；Undo 后版本恢复 `Active` 并保留原批准（内容未变）；B. 同 A 但 Undo 后需重新批准；C. 不冻结。
- **建议**：阶段按钮选 B（验证阶段按 Q9）；门禁选 C，并在进入 `HumanReview` 与批准前展示核对清单；Apply 状态选 A，Undo 刷新版本与审批，UI 在批准 / 已应用后禁用批注决策与实现更新按钮。

**Q5. 多轮批注如何迁移、重置与处理 Original 侧锚点？**
- **问题**：spec 把批注挂在 Version 下并要求切换保留批注状态，却没有定义新版本生成后的迁移、关闭与重置；政策仅零散规定证据失效→`not_assessed`、请求重评→`pending`；当前存在 RC-01（旧轮次批注被跳过）、RC-02（Original 侧批注被按版本快照重定位）、RC-03（Exact 不刷新元数据）、RM-05（归属版本不更新）。Original 侧批注是否重定位也没有规则。
- **为什么需要确认**：这是多轮审查的核心模型，决定修复范围与用户如何找回旧批注。
- **可选方案**：A. 未解决及在办批注迁移并重定位：Exact / Moved 更新锚点与当前归属版本（保留 `origin_version` 或新增 current_version 字段），证据失效则旧评估留历史并标待重评、人工决策按 Q14 处理；已 Resolved 留在原版本只读；Original 侧锚点永不参与版本重定位，始终绑定冻结的 Original 快照；Ambiguous / Stale 不改锚点（人工入口见 Q12）。B. 所有批注复制并保留原决定，仅失效转 `not_assessed`。C. 不迁移，全部留在创建版本。
- **建议**：选 A；Original 侧永不自动改侧，人工若要在新版本跟踪需显式转换或新建；Reopen 后必须重新决策 / 实现才能再次 Resolve。

**Q6. 人工如何回应「需要澄清」，`human_decision` 等待期间取什么值？**
- **问题**：AI-REVIEW-POLICY §8.4 要求人工回复澄清、补充说明或修改批注后 AI 重评，但 spec §7.1 只有「要求进一步解释」「修改批注」，没有「回复澄清」入口；等待澄清期间 `human_decision` 应为 `pending`、`request_reassessment` 还是 `defer` 未定义，人工能否对 `need_clarification` 点「接受 AI 建议」也未定义。
- **为什么需要确认**：决定澄清场景的闭环交互与状态，防止未回复被当作默认结论或被误执行。
- **可选方案**：A. 回复线程新增「回复澄清」并自动触发重评，`human_decision` 记 `request_reassessment`，新评估到达后回到 `pending`；B. 只能编辑批注正文形成新修订，决策重置 `pending`；C. 两者都支持：回复澄清不建修订并触发重评，修改正文另建修订；对 `need_clarification` 的「接受」只表示接受澄清要求，不执行修改。
- **建议**：选 C；提供明确的「回复澄清」入口，等待期间 `RequestReassessment` → 新评估后 `pending`，禁止修改执行；旧评估保留，新评估追加；若人工希望关闭该意见，可显式 Defer 或修改正文。

**Q7. Defer、接受 AI 驳回与 `Skipped` 的终态（含政策修订清单）。**
- **问题**：政策 §9 说 Defer 不进入修改、保持未解决可随时恢复，§11.3 又把「确认暂不处理」列为 `not_started → skipped` 的例子；政策规定 `skipped` 只能回到 `in_progress`、`resolved` 只能从 `verified` / `reopened` 进入，但当前领域允许 `Decided + Defer` 由人工直接 Resolve。接受 AI 驳回是否进入 `Skipped`、进入后能否 Resolve、Defer 能否 Resolve 均未定义。
- **为什么需要确认**：影响列表徽标、Review 进度、计划推导（Skip 原因）、Resolve 条件与政策条款修订。
- **可选方案**：A. 接受 AI 驳回（`AgreeWithAi` + `rejected`）记 `Skipped{"人工接受 AI 技术驳回"}`，视为不修改结论，允许人工显式 Resolve（需政策新增 `skipped → resolved`）；Defer 保持 `Decided + NotStarted`、仍算未解决、可恢复，政策 §11.3 删去「确认暂不处理→skipped」或改为「人工显式跳过」；Defer 的人工 Resolve 需政策显式列出。B. 接受驳回与 Defer 都保持 `NotStarted`，仅 `human_decision` 区分，`Skipped` 仅人工显式点击。C. 两者都设 `Skipped`。
- **建议**：选 A；同步修订政策 §11.3：`not_started → skipped` 仅用于「人工显式跳过 / 接受 AI 驳回」，新增 `skipped → resolved`（仅人工显式确认），`defer` 保持未解决且人工显式确认后可 Resolve（或在 UI 先转 Skipped 再 Resolve）；`Decided + AgreeWithAi(Rejected)` / `Defer` 的 Resolve 按钮仅在人工确认后生效并写审计。

**Q8. Override 适用结论、风险确认粒度、Partially Accept 方案选择与再决策矩阵。**
- **问题**：政策 §9.1 把 Override 描述为「AI 驳回（或部分接受）而人工认为仍必要」时允许，当前 UI 对所有 verdict 都启用；spec §6.2 B 要求部分接受时人工在原批注与替代方案之间选择，当前只有笼统的「接受 AI 建议」「坚持原始批注」；风险确认 UI 逐项全部而核心只要求至少一条；政策 §11.2 规定 `Agree` / `Override` 后只能先 `RequestReassessment`，当前领域允许任意直接改选。
- **为什么需要确认**：决定 Override 的边界与审计强度、部分接受时 `agree` / `override` 的含义，以及再决策交互是否符合政策。
- **可选方案**：Override / 部分接受：A. 仅 `rejected` / `partially_accepted` 启用 Override；部分接受时显式选「原批注方案」（Override）或「AI 替代方案」（Agree）；风险逐项确认全部非空项；B. 所有 verdict 启用 Override，但部分接受提供显式方案选择；C. 维持单按钮语义，仅补风险确认。再决策：A. 收紧到政策 §11.2（Agree / Override 后仅保留「要求进一步解释」，其余按钮隐藏）；B. 未批准 / 未应用前允许直接改选任意决策，旧决定留审计，作为政策 §11.2 修订提议。
- **建议**：Override 选 A；再决策 v1 选 A（保持政策不变），把直接改选列入后续政策修订评审；领域校验同步要求全部风险确认与指令非空，审计保存所选方案与确认明细。

**Q9. 测试记录、`Verified`、人工实现状态权限与证据来源。**
- **问题**：spec §6.2 / §8.3 要求执行可用测试，政策 §11.3 要求 `verified` 基于实际执行记录（工作台或人工记录），但 AGENT-PROTOCOL §9.4 说 Agent 测试只是报告、导入不执行，§13.2 声明工作台复跑测试未实现；协议 v0.2 只把 `modified` 映射为 `Implemented`、`failed` 映射为 `Failed`，没有 `Planned` / `InProgress` 上报字段。当前领域允许 Agent 设 `Verified`，而「人工 Resolve / Reopen / 实现状态」服务与 UI 路径缺失（RM-01）；人工是否能手动推进全部实现状态、是否需要证据、与 Agent 报告冲突时谁优先也未定义。
- **为什么需要确认**：决定「已验证」与「批准」的证据门槛、Agent 自报测试的权重，以及无 Agent 时人工兜底与冲突覆盖规则。
- **可选方案**：A. 区分「Agent 报告」与「人工 / 工作台验证记录」；Agent 经导入最多设 `Implemented` / `Failed`；人工可手动推进 / 回退全部实现状态（Planned / InProgress / Implemented / Verified / Failed / Skipped），记录操作者、原因与来源「人工声明 / Agent 报告」；`Verified` 需实际执行记录（命令 / 退出码 / 输出摘要）或人工声明「无可运行测试」及说明；B. Agent 报告测试足以 `Verified`；C. 不要求测试记录，人工可直接 Resolved。冲突规则：人工显式操作优先并留审计；Agent 导入仅可推进 `NotStarted` / `Planned` / `InProgress` / `Failed`，不得覆盖人工 `Verified` / `Skipped` 或撤销人工已确认状态，冲突在摘要中提示。
- **建议**：选 A；测试记录只作 Agent 报告展示，不能单独满足 `Verified`；`Verified`、返工回退、人工 Resolve 仅人工；审批前显著提示无测试记录的情况；若后续实现工作台运行 / 复跑测试，需另记录来源并与 Agent 报告分开。

**Q10. `Closed` 会话是否只读，关闭 / 重开交互如何闭环？**
- **问题**：spec 未定义 `Closed` 的权限语义；当前只有 `close_session` 检查状态，其他服务操作不检查，已关闭会话仍可创建版本、批注、决策、审批与 Apply。关闭入口（会话选择器 / 命令面板「关闭会话」）、关闭后的只读界面、禁用原因与「重新打开」是否存在未定义；选 A 且不可重开可能让用户没有出口。
- **为什么需要确认**：关闭通常表示归档结束，继续写入会造成界面与审计预期不一致。
- **可选方案**：A. `Closed` 终态只读：拒绝所有写操作，仅允许浏览版本 / 查看批注 / 导出包；界面显示「已关闭」徽标，写入口置灰并说明原因，并提示「需要继续写入时请新建会话」；B. `Closed` 仅作标记，不限制写；C. 关闭时提供显式「重新打开会话」动作，重开后允许写并写审计。
- **建议**：选 A；服务层统一拒绝 `Closed` 写操作并给出中文错误；不提供重开，界面明确引导新建会话；若未来需要重开，再按 C 设计动作与审计。

**Q11. 修改计划的范围、可编辑性、评估导出范围与取消后的占位版本。**
- **问题**：修改计划确认页只读展示自动推导任务（`derive_from` 静默忽略未决策与已解决批注），用户看不出哪些批注未纳入、为何；不能逐条勾选纳入 / 排除、切换动作或编辑说明，与 spec §8.1「一次处理多条与逐条处理」及政策 §10「冲突不得静默择一」不符。打开导出对话框即创建占位目标版本并把审批重置为 Draft，取消或「返回修改」留下孤儿版本且审批丢失。评估请求包当前导出所选源版本全部批注，如何按单条 / 未评估筛选未定义。
- **为什么需要确认**：决定修改任务范围控制、静默忽略风险、取消路径状态一致性，以及评估请求的批量粒度。
- **可选方案**：计划编辑：A. 仅自动推导、只读确认；B. 自动推导 + 逐条显示处置状态（纳入 / 未纳入原因），允许人工勾选纳入 / 排除、切换 Modify / Skip / Clarify、编辑说明与原因；C. 先生成任务清单供多选再确认。取消清理：A. 把目标版本创建与审批重置推迟到人工确认计划时；B. 保持现状，但取消 / 返回时删除占位版本并恢复原审批。评估请求范围：A. 始终全部批注；B. 增加「全部 / 仅未评估 / 已选」选择项（需服务与协议支持）。
- **建议**：计划选 B，空计划 / 未决策 / 冲突显示黄 / 红警告并解释；取消清理选 A（同时消除 RQ-10 的占位版本刷新问题）；评估请求 v1 先按全部批注并在对话框写明范围，B 作为后续增强。

**Q12. 失效批注的重锚 / 忽略是否纳入 v1，以及「当前有效评估」如何判定？**
- **问题**：失效批注目前只有「由人工决定重新锚定或忽略」的原则，没有入口、选择方式、确认流程与状态去向：重新锚定后归属版本、评估、决策、实现状态如何变化，忽略落到什么终态均未定义。§6.2.1 把「证据失效后的 `not_assessed` 语义」挂在 Q5 下，但需要独立拍板：新修订、Stale / Ambiguous、版本上下文变化何时使旧评估转为历史并禁用决策；Exact / Moved 且内容未变是否保留有效。
- **为什么需要确认**：阻塞 RC-01 / RC-02 / RC-03 / RM-05 / RM-09 的完整闭环，决定用户能否找回失效批注而不悬空，也影响计划与审批的可靠性。
- **可选方案**：A. v1 实现：详情卡提供「重新锚定」（在 Diff 选择新侧 / 新行范围，预览新旧位置与内容差异，确认后更新锚点与归属版本并写 `anchor_relocated` 审计；旧评估转为历史，需重评，人工决策重置待决策，实现状态按 Q14 处理）与「忽略」（不删除，记录原因并进入明确的非阻塞状态，如 `Defer` + 忽略原因或新增 dismissed 终态，界面标「已忽略」，不进入计划且不阻断审批）；B. v1 推迟两者，但规定失效批注在计划中不得静默纳入、审批核对清单显式列出，需人工决策 `Defer` / `Skipped` 后放行。有效评估建议：仅对应当前正文修订且上下文有效；新修订、Stale / Ambiguous、版本上下文改变使旧评估转为历史并禁用决策；Exact / Moved 且内容未变保留有效。
- **建议**：v1 采用 A（至少实现「忽略」，重锚作为闭环目标）；若排期不足，按 B 明确写入界面并要求人工处置。无论哪种，都按上述规则定义「当前有效评估」并同步修订政策 §11.1。

**Q13. 合并批注与 AI 声明 `affects` / `invalidates` 的 v1 范围。**
- **问题**：spec §7.3 与政策 §10 要求覆盖「一个批注影响另一个批注」「使另一个批注失效」以及「允许 AI 提出合并建议、人工确认合并并保留原 ID / 原文 / 历史」。当前关联区只显示四种机械关系，没有 AI 声明关系展示，也没有合并控件；合并后的主 ID、被合并批注标记、评估 / 决策 / 实现状态继承与审计均未设计。
- **为什么需要确认**：决定 v1 是否要实现合并这一跨轴写操作，以及关系展示是否影响计划 / 审批。
- **可选方案**：A. v1 仅展示关系与合并建议，不提供合并动作：`affects` / `invalidates` 在关联区、计划确认页与审查核对清单显示为警告并要求人工确认，不自动改写目标批注、不自动阻断（除 `conflict` 按 Q4）；B. v1 提供人工合并流程：预览合并后正文 / 锚点，明确保留的主 ID，被合并批注不物理删除而标记「已合并至 {id}」，按规则继承评估 / 决策 / 实现状态并写合并审计。
- **建议**：v1 选 A（推迟合并写操作，理由：跨轴继承复杂、需先稳定批注迁移与 Q14 规则），界面提供明确引导「请分别处理或忽略相关批注」；B 列 v2，并同步更新政策 §10 的合并继承规则。

**Q14. 跨轴重置与政策 §11 冲突以哪份为准？**
- **问题**：`AI-REVIEW-POLICY` §11.5 规定任何一条轴变更**禁止**隐式改写另一条轴，§11.3 也没有 `implemented / verified → not_started`；但当前 `decide`、`edit_body`、`reopen` 会把实现状态重置为 `NotStarted`（RM-08 的防护），§11.1 同时又要求新修订使旧评估进入 `not_assessed`（当前保留全部评估且界面仍展示旧评估）。§6.3 不变量 3 与 §6.2.2 的新修订行依赖该重置，round-3b 修复需要明确优先级。
- **为什么需要确认**：直接决定决策 / 编辑 / 重开时实现状态与评估历史如何变化、Resolve 判断与审计内容，以及是否修订政策。
- **可选方案**：A. 修改政策：在 §11.3 新增人工决策 / 修订 / 重开导致的显式跨轴重置转换（如 `implemented / verified → not_started`）与 §11.5 例外，并规定旧评估在修订后标为历史、当前有效评估为空（等待重评）；B. 以政策为准：实现不隐式重置另一轴，保留原实现状态与评估历史，只递增 `decision_revision` 并要求 Resolve 时 revision 匹配；新修订将旧评估标为历史 / 禁用决策；若需返工由人工显式设 `InProgress`；重开按政策只清 `human_decision` 或允许 `reopened → in_progress`。
- **建议**：以政策为准（选 B）作为 round-3b 默认，减少规范冲突；若产品更看重「新决策后实现状态必须归零」的直观性，则选 A 并同批修订政策 §11.1 / §11.3 / §11.5，写入审计与界面说明。无论选哪项，都同步修订 §6.2.2、§6.2.3、§6.3 与 §6.2.1 的「当前有效评估」规则。

---

