# 开发路线图（ROADMAP）

> **开发节奏（2026-12-15 用户指示，DECISIONS D-020）**：先推进功能迭代，把 Phase 1–7 的框架功能全部做完、形成可运行的端到端产品骨架；开发期间只保留必要测试（关键算法单元测试、fmt / clippy / test / 构建门禁、UI 启动冒烟截图）；逐场景验收、对抗式复核、spec §16 测试矩阵、性能基准与高 DPI 人工验收统一放到最后的「统一测试阶段」。下文各阶段的「补充退出标准」在统一测试阶段逐项核验。
>
> 阶段划分来自 spec §15；每个阶段必须可编译运行（spec §17 四项门禁）。

| 阶段 | 内容 | 状态 |
|---|---|---|
| Phase 0 | Windows 技术验证 | 框架完成（提交 `11c9349`）；详细验收并入统一测试 |
| Phase 1 | Diff Viewer | 进行中（框架） |
| Phase 2 | Git 集成 | 进行中（框架） |
| Phase 3 | Review Session（快照与多版本） | 进行中（领域模型与存储） |
| Phase 4 | 批注系统 | 进行中（锚点与重定位） |
| Phase 5 | AI 技术评估 | 进行中（评估模型与校验） |
| Phase 6 | AI 修改闭环 | 进行中（文件协议） |
| Phase 7 | Apply | 进行中（事务写入） |
| 统一测试 | 逐场景验收、对抗复核、§16 矩阵、性能、高 DPI、验证报告 | 未开始 |

---

## Phase 0：Windows 技术验证

**spec 范围**：GPUI Windows 11 支持验证、最小原生窗口、GPU 渲染、高 DPI、键盘输入、鼠标滚动、Release 构建；§19：研究 Lenz / diffie-rs、检查上游 Windows 构建、设计 Cargo Workspace、左右两个独立代码面板。

**退出标准**

- [x] 上游调研与 GPUI / GPUI Kit Windows 验证（`docs/research/01`–`07`）
- [x] Cargo Workspace 按 spec §12 建立（`Cargo.toml`、`crates/*`），技术架构与决策落盘（`docs/ARCHITECTURE.md`、`docs/DECISIONS.md`）
- [ ] `review-workbench.exe`：原生窗口、深色主题、左右两个独立虚拟化代码面板（10 万行可用）
- [ ] 鼠标滚动：真实滚轮输入驱动两个面板**各自独立**滚动（截图证据）
- [ ] 键盘输入：快捷键（焦点切换、光标 / 翻页、跳转行、查找、字号）+ 文本输入框可输入英文与中文（SendInput Unicode 自动化；IME 组合输入人工验收）
- [ ] GPU 渲染证据：GPUI 日志中的 GPU 名称与 Direct3D 特性级别、进程加载的图形 DLL
- [ ] 高 DPI：PerMonitorV2 awareness 与 scale factor 自动验证；125% / 150% / 200% 人工验收（DECISIONS O-2）
- [ ] Release 构建并以 release EXE 完成上述验证
- [ ] `tools/check.ps1` 全部通过（fmt / clippy `-D warnings` / test / release build / 禁用依赖 / 依赖方向）
- [ ] 交付物：可运行 EXE、完整源码、`Cargo.toml` / `Cargo.lock`、编译说明（`README.md`）、运行截图（`docs/screenshots/phase0/`）、Windows 11 技术验证报告（`docs/reports/phase0-windows11-validation.md`）、本路线图

## Phase 1：Diff Viewer

**spec 范围**：双栏文件比较、行级高亮、Word Diff、Character Diff、同步滚动、语法高亮、虚拟化渲染；验收：能够打开两个源代码文件并流畅比较。同时覆盖 §3.2 的 Diff Viewer 功能清单。

**补充退出标准**

- `rw-diff-engine` 实现 spec §13 模型（DiffFile / DiffHunk / DiffLine / InlineChange + 双栏行对齐 + Unified 行），稳定 Hunk ID，GUI 不接触 imara-diff / similar 类型；单元测试覆盖模型、对齐、行内 Diff、忽略空白、编码往返。
- 双栏对齐（填充行）、同步 / 独立滚动切换、Unified 视图、Word / Character 切换、Ignore Whitespace、行号、增删改背景、行内高亮、长行横向滚动（行号栏固定）。
- 语法高亮只算可视区并缓存，后台可取消（D-005）；Phase 1 末按触发条件决定是否评估 tree-sitter。
- 文件内搜索（含中文 / emoji）、Hunk 导航；空白差异显示按 O-5 的决定实现。
- 测试夹具：≥1 万行、中文注释、emoji、CRLF / LF、UTF-8 BOM、GBK、二进制、超长行；记录 1 万行滚动帧时间与 10 万行内存。
- 行内 Diff 设预算，超大块降级为整行高亮；大文件降级策略（阈值文档化）。
- Hunk 接受 / 拒绝 / 撤销：确定命令与状态模型（与 Version 语义的绑定在 Phase 3–4 完成）。
- 开始前需用户确认 D-003（O-1）。

## Phase 2：Git 集成

**spec 范围**：仓库打开、文件状态、Staged / Unstaged Diff、Commit Diff、文件历史、Commit 比较；验收：能够浏览真实 Git 仓库。

**补充退出标准**

- `rw-git-backend` 基于 gix 只读访问；文件状态与 `git status --porcelain=v2 -z -uall` 全量一致；浏览前后用户 `.git` 与工作区的内容哈希 + mtime 完全不变（测试）。
- Staged / Unstaged / Commit Diff、文件历史、Commit 比较与 git CLI 输出差分测试通过；重命名、二进制、编码、EOL 正确映射到 Diff 模型。
- 大仓库扫描在后台执行、可取消，UI 不卡顿并记录耗时。
- 建立 spec §16 的真实 Git 测试仓库生成脚本（后续阶段持续扩充）。

## Phase 3：Review Session

**spec 范围**：BaseSnapshot、Version A/B、多版本管理、独立快照、多版本比较；验收：多个 AI 修改版本互相隔离。

**补充退出标准**

- BaseSnapshot 区分 HEAD / Index / Working Tree / Untracked，存入独立私有快照库（D-008）；创建过程不改变用户 `.git` 与工作区（指纹测试）。
- Version 创建 / 复制 / 删除未应用版本 / 说明 / 来源追踪；版本物化目录互相隔离，外部修改后可导入为新版本；Original 只读由服务层强制。
- 多版本比较（Original vs A/B、A vs B、A1 vs A2、Original vs Current）；切换版本保留当前文件、滚动位置、批注状态与选择。
- 用户执行 `git gc --prune=now` 后已存快照仍可读取；私有库保留 / 回收策略；EOL / 属性 / 编码元数据在物化与导入时正确处理。
- SQLite schema 与迁移（D-009）；异常退出后恢复 Session 的雏形测试。

## Phase 4：批注系统

**spec 范围**：行级 / 选区 / 多行批注、Anchor、批注状态、SQLite 持久化；验收：重启后批注存在，代码移动后能正确定位或标记失效。

**补充退出标准**

- 完整锚点字段（spec §5.4 / §5.5）；基于哈希 + 上下文的重定位矩阵测试（插入、删除、移动、改写、重命名、重复代码行、多轮版本），无法确定时显式 Stale，绝不误绑。
- 文件级与全局批注；行级入口（悬停操作条、行号、选区）；批注在代码旁显示，点击展开 Review Panel；中文 IME 输入。
- 批注生命周期与四条状态轴分离建模（AI Assessment / Human Decision / Implementation Status / Review Approval），只有人工能 Resolve / Approve。

## Phase 5：AI 技术评估

**spec 范围**：意图理解、合理性评估、四种结论、代码证据、风险、人工 Override、批注冲突检测；验收：AI 能针对一条批注给出有代码依据的结构化意见（不能只是模型分类）。

**补充退出标准**

- `docs/AI-REVIEW-POLICY.md` 定稿 + 评估 JSON Schema + 校验器（证据文件与行必须真实存在、四态规则、Need Clarification 不臆测、Reject 必含理由 / 证据 / 风险 / 替代方案）。
- 评估上下文包（代码、上下文、调用关系、类型、Diff、意图、其他批注）。
- spec §16 规定的固定评估案例集（正确 / 错误 / 个人偏好 / 缺上下文 / 架构冲突 / 潜在性能 / 潜在并发）校验结构化输出、证据准确性与决策状态。
- Override 审计（原 AI 驳回理由、人工决定、风险提示、最终结果）；批注冲突检测；UI 完成评估查看与人工决策并持久化。
- 第一版不内置模型（spec §9）：评估来源为外部 Agent 文件协议或明确标注的固定案例提供者，绝不伪造模型输出或测试结果。

## Phase 6：AI 修改闭环

**spec 范围**：Prompt 导出、JSON 导出、Agent Result Import、修改计划、多轮修改、新版本生成、批注状态同步、修改结果验证；验收：完成批注 → AI 评估 → 人工决策 → AI 修改 → 重新 Review 的完整循环。

**补充退出标准**

- `docs/AGENT-PROTOCOL.md` 定稿 + JSON Schema；Review Package（JSON + Markdown + Copy Prompt）导出。
- 导入健壮性：非法 schema、未知 / 重复 comment_id、部分失败、路径越界 / 保留名被拒绝；重复导入幂等；审计记录。
- 修改计划需人工确认（或按 Session 授权策略）；只写目标 Version；多轮版本谱系；测试结果只记录实际执行结果。
- 批注只有在人工确认修改结果后才能进入 Resolved。

## Phase 7：Apply

**spec 范围**：整体 / 文件级 / Hunk 级 Apply、冲突检测、Apply Undo、Apply History；验收：通过人工批准后可以安全落地选定代码。

**补充退出标准**

- 人工 Approval 门禁；预览与实际写入字节一致；保留编码 / BOM / 换行符与目标文件元数据（D-010）。
- 外部修改检测与重新对比、大小写冲突、只读 / 被占用、非法文件名、长路径的预检；冲突时禁止静默覆盖；不影响用户其他未提交修改。
- 事务：中途失败回滚；进程被杀后按 journal + SHA 恢复；Undo 精确恢复；Apply History。
- 测试证明不发生自动 Commit / Push / Reset / Checkout（refs / index / reflog / config 不变）。
- spec §16 全部 23 项真实仓库测试在 Windows 11 上通过。

---

## 跨阶段事项

- 每阶段结束更新 `docs/PROGRESS.md`（测试记录、截图、性能数据）与 `docs/DECISIONS.md`。
- 性能基准：建立可重复的 release 基准（核心算法 / 完整管线 / UI 帧时间分开记录），在空闲机器上测量。
- 许可证：维护 `THIRD-PARTY-NOTICES.md`；新增依赖时检查许可证与禁用依赖清单。
