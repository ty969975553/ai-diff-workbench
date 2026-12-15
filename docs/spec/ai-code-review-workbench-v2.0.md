# AI Code Review Workbench
## Windows 11 原生 AI 代码审查工作台

版本：V2.0

目标平台：Windows 11 x64

技术路线：Rust + GPUI + Git + Native Diff

---

# 1. 产品定位

开发一个 Rust 原生桌面应用，定位为：

**面向 AI 编程工作流的交互式代码 Diff、版本对比、人工批注、AI 技术评估和协同 Review 工作台。**

核心思想：

人工负责提出问题、表达意图、审查结果和最终决策。

AI 负责理解代码、分析批注合理性、提出技术意见、修改代码和验证结果。

人工批注不是强制执行的命令，而是需要经过 AI 技术评估的 Review 意见。

AI 可以接受、部分接受、质疑或驳回人工批注，但必须给出充分的技术依据。

最终代码是否通过，仍由人工决定。

## 1.1 核心工作流程

```text
原始代码 Original
       |
       v
创建 Review Session
       |
       v
AI 生成修改版本
       |
       +------ Version A
       |
       +------ Version B
       |
       v
人工 Diff Review
       |
       v
人工添加批注
       |
       v
AI 分析批注合理性
       |
       +------ Accept
       |          |
       |          v
       |       执行修改
       |
       +------ Partial Accept
       |          |
       |          v
       |       提出修正方案
       |
       +------ Reject
       |          |
       |          v
       |       说明技术依据
       |
       +------ Need Clarification
       |          |
       |          v
       |       请求人工澄清
       |
       v
人工确认 AI 判断
       |
       v
生成新版本
       |
       v
重新 Diff Review
       |
       v
最终人工 Approval
       |
       v
选择性 Apply 到真实工作区
```

产品不是简单的批注执行器，而是一个 AI 与人工共同参与的代码审查系统。

---

# 2. 技术约束

## 2.1 目标平台

唯一目标平台：

- Windows 11 x64
- 暂不支持 Windows 10
- 暂不支持 Linux
- 暂不支持 macOS

## 2.2 技术栈

| 模块 | 技术 |
|---|---|
| 主语言 | Rust |
| GUI | GPUI / GPUI Kit |
| Git 后端 | gitoxide (gix) |
| Diff 算法 | imara-diff |
| Word / Character Diff | similar |
| 语法高亮 | syntect，必要时评估 tree-sitter |
| 数据存储 | SQLite |
| 序列化 | serde + JSON |
| 日志 | tracing |
| 测试 | cargo test |

约束：

1. 真正的 Windows 原生桌面程序。
2. 禁止 Electron。
3. 禁止 WebView。
4. 禁止 CEF。
5. 禁止 HTML 页面实现 Diff。
6. 禁止终端界面代替桌面 GUI。
7. GPUI 必须先通过 Windows 11 技术验证。
8. 耗时操作必须异步执行。

## 2.3 参考项目

重点参考：

- Lenz：https://github.com/aantoniadis/lenz
- diffie-rs：https://github.com/sassman/diffie-rs
- imara-diff：https://github.com/pascalkuthe/imara-diff
- similar：https://github.com/mitsuhiko/similar

参考原则：

- Lenz：双栏 Diff UI、代码渲染、行级交互。
- diffie-rs：Review 批注、代码锚点、Agent 协作。
- imara-diff：高性能代码 Diff。
- similar：Word、Character Diff 和文本差异处理。

先检查上游当前代码、许可证、Windows 构建状态和实际 API，再决定复用方式。

---

# 3. 产品界面设计

## 3.1 整体布局

采用 Lenz 风格的双栏 Diff。

```text
+----------------------------------------------------------+
| Project | Session | Original | Version A | Version B     |
+-------------+---------------------------+----------------+
|             |                           |                |
| 文件列表     |       Diff Viewer          | Review Panel   |
|             |                           |                |
| 文件状态     |  Original   | Version A    | 批注列表        |
|             |             |              |                |
| 文件树       |  左侧代码    |  右侧代码     | AI 技术评估     |
|             |             |              |                |
|             |  双栏同步滚动               | AI 回复         |
|             |                           |                |
|             |                           | 人工决策        |
+-------------+---------------------------+----------------+
| Status | Added | Deleted | Modified | Review Progress  |
+----------------------------------------------------------+
```

要求：

- 左侧文件树支持折叠。
- 中间 Diff 区域占据最大空间。
- 右侧 Review Panel 可隐藏。
- 三个区域支持拖动调整宽度。
- 支持窗口缩放和高 DPI。
- 支持深色主题。
- 支持字体大小调整。
- 支持快捷键。
- 支持命令面板。

## 3.2 双栏 Diff Viewer

整个产品最重要的 UI 组件。

必须优先实现。

功能：

1. 左右独立代码区域。
2. 行号。
3. 新增、删除、修改行背景高亮。
4. 行内字符级差异。
5. Word 级差异。
6. 双栏同步滚动。
7. 独立滚动模式。
8. 文件内搜索。
9. 代码语法高亮。
10. 行级批注入口。
11. 选中连续代码范围添加批注。
12. Hunk 导航。
13. Hunk 接受和拒绝。
14. Hunk 撤销。
15. 大文件虚拟化。
16. 长行横向滚动。
17. 空白字符差异显示。
18. 编码和换行符正确处理。

默认 Side-by-side。

支持 Unified、Word Diff、Character Diff 和 Ignore Whitespace。

## 3.3 行级交互

鼠标移动到代码行时显示：

- 添加批注。
- 查看批注。
- 接受 Hunk。
- 拒绝 Hunk。
- 复制代码。
- 复制文件路径和行号。

批注显示在对应代码区域附近，点击后展开右侧 Review Panel。

---

# 4. Review Session 和版本管理

## 4.1 核心数据模型

```text
ReviewSession
    |
    +-- BaseSnapshot
    |
    +-- Version A
    |      +-- Snapshot
    |      +-- AI Metadata
    |      +-- Annotations
    |      +-- AI Assessments
    |
    +-- Version B
    |      +-- Snapshot
    |      +-- AI Metadata
    |      +-- Annotations
    |      +-- AI Assessments
    |
    +-- Review Records
    |
    +-- Approval State
```

## 4.2 BaseSnapshot

创建 Session 时保存原始代码基准。

必须区分：

- Git HEAD
- Index
- Working Tree
- Untracked Files

不能简单将 HEAD 当作原始版本。

保存文件内容、状态、路径和必要的 Git 元数据。

Original 不允许 AI 修改。

## 4.3 Version

每个 Version 是一个独立的代码修改结果。

要求：

- 支持 A、B、C、D 等多个版本。
- 不同版本隔离。
- 每个版本支持多轮修改。
- 支持复制版本。
- 支持删除未应用版本。
- 支持版本说明。
- 支持版本来源追踪。
- 支持查看 AI 修改记录。

优先采用 Git Worktree 和独立 Snapshot Store。

不得因创建版本而污染用户真实工作区。

## 4.4 版本对比

| 对比 | 说明 |
|---|---|
| Original vs A | 查看 A 的全部修改 |
| Original vs B | 查看 B 的全部修改 |
| A vs B | 比较两个方案 |
| Original vs Current | 查看当前工作区变化 |
| A1 vs A2 | 查看同一版本的多轮修改 |

切换版本时尽量保留：

- 当前文件。
- 滚动位置。
- 批注状态。
- 当前选择区域。

---

# 5. 人工批注系统 Annotation

## 5.1 产品原则

人工批注是 Review 意见，不是绝对正确的技术指令。

AI 必须先理解上下文，再判断批注是否合理。

例如：

人工批注：

"这里不要使用异步，改成同步调用。"

AI 分析发现：

当前函数位于 UI 主线程，网络请求可能阻塞界面。

AI 应该允许驳回该批注，并说明：

"不建议改为同步调用。该调用位于 UI 主线程，网络请求可能导致窗口卡顿。建议保留异步机制，调整回调处理方式解决原问题。"

不能为了满足人工批注而引入明显的技术问题。

## 5.2 批注类型

支持：

- 行级批注。
- 多行批注。
- 代码选区批注。
- 文件级批注。
- 全局 Review 意见。

每条批注包含：

- 唯一 ID。
- Session ID。
- Version ID。
- 文件路径。
- 代码锚点。
- 批注内容。
- 创建时间。
- 当前状态。
- AI 技术评估。
- 人工决策。
- AI 回复。
- 修改记录。

## 5.3 批注状态

批注状态和 AI 评估结果必须分开存储。

批注生命周期：

```text
Created
   |
   v
AI Assessment
   |
   +---- Accepted
   |
   +---- Partially Accepted
   |
   +---- Rejected
   |
   +---- Need Clarification
   |
   v
Human Decision
   |
   +---- Agree
   |
   +---- Override
   |
   +---- Request Reassessment
   |
   v
Modification
   |
   v
Verification
   |
   v
Resolved / Reopened
```

注意：

AI 的 Rejected 不等于人工批注被删除。

人工可以：

- 接受 AI 驳回。
- 要求 AI 进一步解释。
- 修改原始批注。
- 强制要求执行。
- 保留意见但暂不执行。

人工 Override 时，AI 必须记录潜在风险，但不得偷偷改变用户要求。

## 5.4 批注数据结构

建议：

```json
{
  "id": "comment-001",
  "session_id": "session-001",
  "version_id": "version-a",
  "file": "src/network.cpp",
  "anchor": {
    "start_line": 120,
    "end_line": 125,
    "side": "right",
    "selected_text": "example code",
    "content_hash": "...",
    "context_hash": "...",
    "blob_hash": "..."
  },
  "comment": "这里应该使用异步处理",
  "status": "assessing",
  "ai_assessment": null,
  "human_decision": null,
  "created_at": "...",
  "replies": []
}
```

## 5.5 代码锚点

不能只依赖行号。

保存：

- 原始行号。
- 代码内容哈希。
- 前后文。
- 文件 Blob Hash。
- 所属版本。
- Diff Side。

代码发生变化后重新定位。

无法准确定位时标记 Stale。

禁止自动将批注绑定到错误代码。

---

# 6. AI 批注合理性评估系统

这是 V2.0 的核心功能。

AI 不再是单纯执行批注的工具，而是具有独立技术判断能力的 Review 参与者。

## 6.1 AI 必须评估什么

每条人工批注在执行前，AI 必须结合以下信息判断：

1. 批注针对的代码。
2. 代码上下文。
3. 当前函数和调用关系。
4. 项目现有架构。
5. 相关接口和类型定义。
6. 原始版本与修改版本的差异。
7. 用户提出的修改意图。
8. 潜在副作用。
9. 项目现有代码规范。
10. 是否与其他批注冲突。

不能只根据批注文字本身做判断。

## 6.2 AI 评估结果

必须支持四种主要结果。

### A. Accept

<状态>合理接受</状态>

判断：

- 批注技术上合理。
- 不违反现有架构。
- 不会引入明显副作用。
- 修改目标明确。

AI 行为：

- 说明理解的修改意图。
- 给出计划修改内容。
- 等待人工确认执行，或者根据用户设置自动执行已授权批注。
- 修改后提供 Diff 和测试结果。

### B. Partially Accept

<状态>部分合理</状态>

判断：

- 批注指出的问题存在。
- 但建议的解决方式不够合理。
- 存在更安全或更符合架构的方案。

AI 行为：

- 指出合理部分。
- 指出不合理部分。
- 给出替代方案。
- 明确说明与原始批注的区别。
- 等待人工选择方案。

示例：

批注：

"把所有网络请求改成同步调用。"

AI：

"请求响应处理确实存在不必要的复杂度，但不建议全部改成同步调用，因为会阻塞 UI 线程。建议保留异步接口，只简化结果处理逻辑。"

### C. Reject

<状态>技术驳回</状态>

判断：

- 批注基于错误的技术假设。
- 建议会导致明显 Bug。
- 与项目既有架构冲突。
- 会破坏现有功能。
- 会引入更严重的问题。
- 没有实际修改必要。

AI 行为：

必须提供：

1. 驳回原因。
2. 对应代码证据。
3. 潜在风险。
4. 可验证的技术依据。
5. 是否存在替代方案。

示例：

批注：

"删除这个锁，避免性能开销。"

AI：

"不建议删除。当前共享状态由多个线程访问，该锁用于保护状态一致性。删除后可能产生数据竞争。建议先使用性能分析确认是否存在锁竞争。"

重要规则：

- 不允许无理由驳回。
- 不允许仅以个人风格偏好驳回。
- 不允许将 AI 猜测当作事实。
- 证据不足时应标记 Need Clarification，而不是强行 Reject。
- 驳回不等于删除批注。
- 最终决定权仍属于人工。

### D. Need Clarification

<状态>需要澄清</状态>

判断：

- 批注含义不清晰。
- 修改目标存在多个解释。
- 缺少必要上下文。
- 用户的实际意图无法确定。

AI 行为：

提出具体问题，不擅自猜测。

## 6.3 置信度和证据

AI 每次评估应返回：

```json
{
  "comment_id": "comment-001",
  "assessment": "partially_accepted",
  "confidence": 0.92,
  "intent": "简化网络请求结果处理",
  "reasoning_summary": "当前函数运行在 UI 主线程，不适合改为同步请求",
  "evidence": [
    {
      "file": "src/network.cpp",
      "start_line": 120,
      "end_line": 125,
      "description": "调用链涉及 UI 线程"
    }
  ],
  "risks": [
    "同步请求可能阻塞界面"
  ],
  "alternative": "保留异步请求，调整结果处理方式",
  "requires_human_decision": true
}
```

注意：

confidence 只是模型的自我评估，不代表经过客观验证的概率。

证据必须能定位到实际文件和代码。

## 6.4 AI 评估规则

必须遵循：

- 不要无条件服从人工批注。
- 不要为了展示智能而故意反驳。
- 不要仅仅因为不同意代码风格而驳回。
- 区分技术错误、架构冲突和个人偏好。
- 尽量先理解人工真正想解决的问题。
- 能修正原建议时，优先提出更合理方案。
- 不确定时请求澄清。
- 不允许伪造测试结果。
- 不允许声称已经验证实际未执行的测试。
- 所有修改必须可以通过 Diff 审查。

---

# 7. 人工与 AI 协商机制

## 7.1 Review Panel

右侧面板分成两个区域：

```text
Review Panel
================================================

人工批注

src/network.cpp : 120-125

"这里应该使用同步调用。"

------------------------------------------------

AI 技术评估

[PARTIALLY ACCEPTED]

AI 意见：

当前请求在 UI 主线程执行。
改为同步调用可能造成界面卡顿。

建议保留异步接口，简化回调逻辑。

技术依据：
src/network.cpp:120-125

潜在风险：
UI 阻塞。

------------------------------------------------

人工决策

[接受 AI 建议]
[坚持原始批注]
[要求进一步解释]
[修改批注]
[暂不处理]

================================================
```

## 7.2 人工 Override

如果 AI 驳回，但人工认为批注仍然必要：

允许人工 Override。

要求：

- 记录 Override。
- 记录原始 AI 驳回理由。
- 记录人工决定。
- 记录最终修改结果。
- AI 不得擅自重新驳回已经明确确认的指令。
- 但可以在执行前再次提示明确的安全风险。

人工 Override 不代表最终代码自动通过。

## 7.3 多条批注协同

AI 需要分析批注之间的关系：

- 重复批注。
- 相互冲突。
- 修改目标相同。
- 一个批注影响另一个批注。
- 一个批注使另一个批注失效。

允许 AI 提出批注合并建议。

不能擅自删除或合并人工批注。

---

# 8. AI 修改和多版本管理

## 8.1 修改原则

AI 修改时不能直接覆盖 Original。

所有修改都在独立 Version 中执行。

支持：

- 根据已接受批注修改。
- 根据部分接受后的替代方案修改。
- 根据人工 Override 修改。
- 一次处理多条批注。
- 逐条处理批注。
- 创建新版本。
- 保留旧版本。

## 8.2 修改前计划

AI 修改之前生成：

```json
{
  "source_version": "version-a",
  "target_version": "version-a-2",
  "tasks": [
    {
      "comment_id": "comment-001",
      "action": "modify",
      "description": "保留异步请求并简化回调处理"
    },
    {
      "comment_id": "comment-002",
      "action": "skip",
      "reason": "人工接受了 AI 的技术驳回"
    }
  ]
}
```

修改计划需要人工确认，或根据 Session 的授权策略自动执行。

## 8.3 修改完成后的验证

每次修改必须：

- 生成新版本。
- 记录修改文件。
- 记录对应批注。
- 展示 Diff。
- 执行可用测试。
- 记录测试结果。
- 对比修改前后的差异。

批注只有在修改结果经过人工确认后才能进入 Resolved。

AI 不允许仅凭自己修改成功就将批注标记为最终解决。

---

# 9. AI 协作接口

第一版不要求内置 AI 模型。

采用文件协议实现 Agent 无关的协作机制。

支持：

- JSON 导出。
- Markdown 导出。
- Copy Prompt。
- Review Package。
- Agent Result Import。

## 9.1 导出内容

包含：

1. Session ID。
2. Base Snapshot。
3. Source Version。
4. Target Version。
5. 代码上下文。
6. 人工批注。
7. AI 评估结果。
8. 人工决策。
9. 修改任务。
10. 修改约束。

## 9.2 Agent Prompt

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

## 9.3 Agent 返回协议

```json
{
  "session_id": "session-001",
  "source_version": "version-a",
  "new_version": "version-a-2",
  "changes": [
    {
      "comment_id": "comment-001",
      "status": "modified",
      "description": "保留异步机制并优化回调"
    }
  ],
  "modified_files": [
    "src/network.cpp"
  ],
  "tests": [],
  "unresolved_comments": []
}
```

第一阶段不需要直接控制 Claude Code、Codex 等 CLI。

先把文件协议做稳定。

后续增加 CLI、MCP 和本地 IPC。

---

# 10. 最终 Review 和 Approval

必须将以下状态分开：

- AI Assessment：AI 对批注的技术判断。
- Human Decision：人工是否接受 AI 的判断。
- Implementation Status：修改是否完成。
- Review Approval：最终代码是否通过。

不能将四者混为一谈。

最终 Approval 必须由人工执行。

建议：

```text
Draft
  |
  v
AI Assessment Completed
  |
  v
Implementation Completed
  |
  v
Verification Completed
  |
  v
Human Review
  |
  +---- Request Changes
  |
  +---- Approved
```

即使所有批注都被 AI 接受，也不代表代码自动通过。

即使 AI 驳回所有批注，也不代表代码自动通过。

---

# 11. Apply 最终落地机制

支持：

- Apply Entire Version。
- Apply Selected Files。
- Apply Selected Hunks。

Apply 流程：

```text
Human Approved
      |
      v
选择目标版本
      |
      v
生成 Patch
      |
      v
检查目标工作区
      |
      v
检查外部修改和冲突
      |
      v
预览写入内容
      |
      v
人工确认
      |
      v
执行 Apply
      |
      v
记录 Apply History
```

安全要求：

1. 不覆盖用户其他未提交修改。
2. Apply 前检查目标文件内容。
3. 文件发生外部变化时重新对比。
4. 冲突时禁止静默覆盖。
5. Apply 失败不能留下不一致状态。
6. 文件写入采用安全事务策略。
7. 保留编码、BOM、换行符。
8. 支持 Apply Undo。
9. 记录来源版本。
10. 不允许自动 Commit。
11. 不允许自动 Push。
12. 不允许自动 Reset。
13. 不允许自动 Checkout 覆盖工作区。

---

# 12. 工程架构

建议 Cargo Workspace：

```text
review-workbench/
|
+-- Cargo.toml
|
+-- crates/
|   |
|   +-- app/
|   |    +-- 主程序
|   |    +-- 窗口
|   |
|   +-- ui-diff/
|   |    +-- 双栏 Diff
|   |    +-- 行号
|   |    +-- 高亮
|   |    +-- 滚动同步
|   |
|   +-- ui-review/
|   |    +-- 批注列表
|   |    +-- AI 评估面板
|   |    +-- 人工决策面板
|   |
|   +-- core/
|   |    +-- ReviewSession
|   |    +-- Version
|   |    +-- Snapshot
|   |    +-- Annotation
|   |    +-- Assessment
|   |    +-- HumanDecision
|   |    +-- Approval
|   |
|   +-- git-backend/
|   |    +-- Repository
|   |    +-- Worktree
|   |    +-- GitStatus
|   |    +-- Patch
|   |
|   +-- diff-engine/
|   |    +-- LineDiff
|   |    +-- WordDiff
|   |    +-- CharacterDiff
|   |    +-- Hunk
|   |
|   +-- annotation/
|   |    +-- Anchor
|   |    +-- Relocation
|   |    +-- CommentStore
|   |
|   +-- ai-review/
|   |    +-- Assessment
|   |    +-- Evidence
|   |    +-- ConflictDetection
|   |    +-- PromptGenerator
|   |
|   +-- agent-bridge/
|   |    +-- Export
|   |    +-- Import
|   |    +-- AgentProtocol
|   |
|   +-- persistence/
|        +-- SQLite
|        +-- SnapshotStore
|        +-- Migration
```

架构要求：

- UI 不直接操作 Git。
- UI 不直接操作 SQLite。
- Diff Engine 不依赖 GUI。
- AI Review 不依赖特定厂商。
- Annotation 不依赖 GUI。
- Git 操作经过安全服务层。
- 所有耗时操作异步执行。
- 业务数据模型不依赖 GPUI。

---

# 13. Diff 数据模型

独立 Diff Model：

```rust
struct DiffFile {
    path: String,
    old_path: Option<String>,
    status: FileStatus,
    hunks: Vec<DiffHunk>,
}

struct DiffHunk {
    id: String,
    old_start: u32,
    old_count: u32,
    new_start: u32,
    new_count: u32,
    lines: Vec<DiffLine>,
}

struct DiffLine {
    kind: DiffLineKind,
    old_line: Option<u32>,
    new_line: Option<u32>,
    content: String,
    highlights: Vec<InlineChange>,
}
```

要求：

- Hunk 稳定标识。
- 行号映射。
- Inline Diff。
- 双栏行对齐。
- 文件重命名识别。
- 二进制文件识别。
- 大文件降级处理。

不能将 imara-diff 的内部结构直接暴露给 GUI。

---

# 14. 性能要求

重点保证交互体验。

| 场景 | 目标 |
|---|---|
| 普通文件 | 首屏快速显示 |
| 10,000 行 Diff | 流畅滚动 |
| 100,000 行 Diff | 虚拟化渲染 |
| 大型仓库 | 后台扫描 |
| 多文件 Diff | 增量加载 |
| A/B 切换 | 复用缓存 |
| 批注切换 | 不重新计算整个 Diff |
| 大型 Patch | 后台计算 |

要求：

- 行级虚拟化。
- Diff 缓存。
- 语法高亮缓存。
- 后台计算。
- 可取消任务。
- 大文件按需读取。
- UI 主线程禁止执行耗时 Git 操作。

---

# 15. 开发阶段

必须按阶段实现，每个阶段均可编译运行。

## Phase 0：Windows 技术验证

完成：

- GPUI Windows 11 支持验证。
- 最小原生窗口。
- GPU 渲染。
- 高 DPI。
- 键盘输入。
- 鼠标滚动。
- Release 构建。

验收：

Windows 11 上能够运行真正的原生窗口。

## Phase 1：Diff Viewer

完成：

- 双栏文件比较。
- 行级高亮。
- Word Diff。
- Character Diff。
- 同步滚动。
- 语法高亮。
- 虚拟化渲染。

验收：

能够打开两个源代码文件并流畅比较。

## Phase 2：Git 集成

完成：

- 仓库打开。
- 文件状态。
- Staged / Unstaged Diff。
- Commit Diff。
- 文件历史。
- Commit 比较。

验收：

能够浏览真实 Git 仓库。

## Phase 3：Review Session

完成：

- BaseSnapshot。
- Version A/B。
- 多版本管理。
- 独立快照。
- 多版本比较。

验收：

多个 AI 修改版本互相隔离。

## Phase 4：批注系统

完成：

- 行级批注。
- 选区批注。
- 多行批注。
- Anchor。
- 批注状态。
- SQLite 持久化。

验收：

重启后批注存在，代码移动后能正确定位或标记失效。

## Phase 5：AI 技术评估

这是 V2.0 的重要新增阶段。

完成：

- 批注意图理解。
- 合理性评估。
- Accept。
- Partially Accept。
- Reject。
- Need Clarification。
- 代码证据关联。
- 风险分析。
- 人工 Override。
- 批注冲突检测。

验收：

AI 可以针对一条人工批注给出有代码依据的接受、部分接受、驳回或澄清意见。

不能只是简单调用模型分类，必须提供上下文和结构化结果。

## Phase 6：AI 修改闭环

完成：

- Prompt 导出。
- JSON 导出。
- Agent Result Import。
- 修改计划。
- 多轮修改。
- 新版本生成。
- 批注状态同步。
- 修改结果验证。

验收：

完成批注、AI 评估、人工决策、AI 修改、重新 Review 的完整循环。

## Phase 7：Apply

完成：

- 整体 Apply。
- 文件级 Apply。
- Hunk 级 Apply。
- 冲突检测。
- Apply Undo。
- Apply History。

验收：

通过人工批准后，可以安全落地选定代码。

---

# 16. 测试要求

必须使用真实 Git 测试仓库。

覆盖：

1. 新增行。
2. 删除行。
3. 修改行。
4. 空行。
5. CRLF / LF。
6. UTF-8 BOM。
7. 中文注释。
8. 大文件。
9. 文件重命名。
10. 二进制文件。
11. A/B 版本切换。
12. 相同文件并发修改。
13. 批注定位。
14. 批注失效。
15. AI 合理接受批注。
16. AI 部分接受批注。
17. AI 技术驳回批注。
18. AI 请求澄清。
19. 人工 Override。
20. 多批注冲突。
21. Apply 外部文件变化。
22. Apply 中途失败。
23. 异常退出恢复 Session。

AI 评估测试应建立固定案例集，覆盖：

- 正确批注。
- 错误批注。
- 个人偏好。
- 缺少上下文。
- 与架构冲突的建议。
- 潜在性能问题。
- 潜在并发问题。

评估必须验证结构化输出、证据准确性和决策状态，不能只检查 AI 回复文本。

---

# 17. 代码质量要求

- 小函数。
- 单一职责。
- 明确模块边界。
- 避免超大函数。
- 避免过度泛型。
- 避免全局可变状态。
- 明确错误类型。
- 禁止随意 unwrap。
- IO 与业务逻辑分离。
- 公开 API 提供必要文档。
- 关键算法有测试。
- 不允许 Mock 代替核心实现。
- 不允许伪造功能完成状态。

每个阶段执行：

```bash
cargo fmt --check
cargo clippy
cargo test
cargo build --release
```

Windows 平台测试必须在 Windows 11 上实际执行。

---

# 18. Agent 工作方式

你是项目主程开发 Agent。

必须：

1. 先研究 Lenz 和 diffie-rs。
2. 检查上游 Windows 构建能力。
3. 输出技术架构。
4. 输出 Cargo Workspace。
5. 先完成 Phase 0。
6. 阶段验收后继续。
7. 每阶段提交可运行版本。
8. 提供运行截图和测试记录。
9. 不允许一次性生成大量未经验证的代码。
10. 遇到技术障碍先分析原因，不允许偷偷改变技术栈。

持续维护：

- docs/ROADMAP.md
- docs/ARCHITECTURE.md
- docs/DECISIONS.md
- docs/PROGRESS.md
- docs/AI-REVIEW-POLICY.md
- docs/AGENT-PROTOCOL.md

---

# 19. 第一阶段立即执行

现在不要直接开始完整产品。

先完成 Phase 0。

具体任务：

1. 检查 GPUI 当前 Windows 11 支持情况。
2. 检查 GPUI Kit 当前构建方式。
3. 研究 Lenz Diff Viewer 架构。
4. 研究 diffie-rs 批注模型。
5. 设计 Cargo Workspace。
6. 建立最小 GPUI 原生窗口。
7. 实现左右两个独立代码面板。
8. 实现鼠标滚动。
9. 实现键盘输入。
10. 验证 Release 构建。

最终交付：

- 可运行 EXE。
- 完整 Rust 源码。
- Cargo.toml。
- 编译说明。
- 运行截图。
- Windows 11 技术验证报告。
- 后续开发计划。

成功标准：

Windows 11 上运行真正的原生双栏代码查看窗口，不使用 WebView、CEF 或 Electron。

先证明技术路线可行，再开始开发 Diff 和 Review 系统。

---

# 20. 最终产品原则

整个产品必须遵循以下原则：

1. 人工批注不一定正确。
2. AI 必须具备独立技术判断能力。
3. AI 可以有理有据地驳回人工建议。
4. AI 不能无依据反驳人工。
5. AI 驳回不能删除批注。
6. 人工拥有最终决策权。
7. AI 修改不能覆盖 Original。
8. A/B 版本必须隔离。
9. 所有修改都能追溯。
10. 所有最终落地操作必须经过人工批准。

**最终目标：不是让 AI 无条件执行人的每一句话，而是让 AI 和人共同完成一次高质量的代码修改与审查。**