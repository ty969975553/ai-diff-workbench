# 技术架构（ARCHITECTURE）

> 本文描述目标架构与当前落地状态。决策依据见 `docs/DECISIONS.md`，阶段计划见 `docs/ROADMAP.md`，原始需求见 `docs/spec/ai-code-review-workbench-v2.0.md`。

## 1. 总览

Windows 11 x64 原生桌面应用，Rust + GPUI（经 GPUI Kit）渲染，Direct3D 11 + DirectComposition 上屏，DirectWrite 排版。没有 WebView / CEF / Electron / HTML 渲染。

```text
┌──────────────────────────────── rw-app (review-workbench.exe) ───────────────────────────────┐
│  启动 / 窗口 / 全局动作与快捷键 / 应用服务层（编排后台任务，连接 UI 与领域服务）              │
│        │                         │                                                          │
│  ┌─────▼─────────┐        ┌──────▼────────┐          GPUI 0.3.0 + GPUI Kit 1.0.0             │
│  │  rw-ui-diff   │        │  rw-ui-review │   ← 仅这三个 crate 依赖 GPUI                     │
│  │ 代码 / Diff 面板│        │ Review Panel  │                                                  │
│  └─────┬─────────┘        └──────┬────────┘                                                  │
└────────┼─────────────────────────┼───────────────────────────────────────────────────────────┘
         │  只读视图模型 / 领域类型  │
┌────────▼─────────────┐  ┌────────▼──────────┐  ┌───────────────┐  ┌──────────────────┐
│ rw-diff-engine       │  │ rw-annotation     │  │ rw-ai-review  │  │ rw-agent-bridge  │
│ 文本解码 / Diff / 对齐 │  │ 锚点 / 重定位      │  │ 评估 / 冲突检测 │  │ 文件协议导入导出  │
└────────┬─────────────┘  └────────┬──────────┘  └──────┬────────┘  └────────┬─────────┘
         │                         └──────────┬────────┴────────────────────┘
┌────────▼──────────┐   ┌──────────────┐  ┌────▼─────┐
│ rw-git-backend    │   │rw-persistence│  │ rw-core  │  领域模型与四条独立状态轴
│ gix，用户仓库只读   │   │SQLite + 快照库│  │          │  （不依赖 GPUI / IO）
└───────────────────┘   └──────────────┘  └──────────┘
```

## 2. Crate 职责与实现阶段

| 目录 | 包名 | 职责 | 依赖 GPUI | 实现阶段 |
|---|---|---|---|---|
| `crates/app` | `rw-app`（bin：`review-workbench`） | 启动、窗口、全局动作 / 快捷键、应用服务层（组合根） | 是 | Phase 0 起 |
| `crates/ui-diff` | `rw-ui-diff` | 代码面板（Phase 0）、双栏 Diff Viewer（Phase 1） | 是 | Phase 0 起 |
| `crates/ui-review` | `rw-ui-review` | 批注列表、AI 评估、人工决策面板 | 是 | Phase 4–5 |
| `crates/core` | `rw-core` | ReviewSession / BaseSnapshot / Version / Annotation 与四条状态轴 | 否 | Phase 3–5 |
| `crates/diff-engine` | `rw-diff-engine` | 文本解码（Phase 0）、行 / Word / Char Diff、Hunk、对齐（Phase 1） | 否 | Phase 0 起 |
| `crates/git-backend` | `rw-git-backend` | Git 安全服务层（gix），用户仓库只读 | 否 | Phase 2 |
| `crates/annotation` | `rw-annotation` | 锚点、重定位、Stale 判定 | 否 | Phase 4 |
| `crates/ai-review` | `rw-ai-review` | 评估模型、证据、冲突检测、Prompt 生成（不绑定厂商） | 否 | Phase 5 |
| `crates/agent-bridge` | `rw-agent-bridge` | Review Package 导出、Agent Result 导入 | 否 | Phase 6 |
| `crates/persistence` | `rw-persistence` | SQLite、迁移、独立私有快照对象库 | 否 | Phase 3–4 |
| `crates/apply` | `rw-apply` | 把人工批准的版本安全写入用户工作区：预检、事务写入、回滚、Undo、记录（D-021） | 否 | Phase 7 |
| `crates/service` | `rw-service` | 应用服务层：编排会话 / 快照 / 版本 / 对比 / 批注 / 评估 / Agent 协议 / 审批 / Apply（D-022） | 否 | 框架第 2 轮 |

尚未实现的 crate 目前只有职责说明，不含任何功能代码。

## 3. 依赖规则（由 `tools/check.ps1` 自动检查）

允许的内部依赖方向：

| crate | 允许依赖 |
|---|---|
| `rw-core` | 无内部依赖 |
| `rw-diff-engine` | 无内部依赖 |
| `rw-git-backend` | `rw-core`、`rw-diff-engine` |
| `rw-annotation` | `rw-core`、`rw-diff-engine` |
| `rw-ai-review` | `rw-core`、`rw-annotation` |
| `rw-agent-bridge` | `rw-core`、`rw-annotation`、`rw-ai-review` |
| `rw-persistence` | `rw-core` |
| `rw-apply` | `rw-core`、`rw-diff-engine` |
| `rw-service` | `rw-core`、`rw-diff-engine`、`rw-git-backend`、`rw-annotation`、`rw-ai-review`、`rw-agent-bridge`、`rw-persistence`、`rw-apply` |
| `rw-ui-diff` | `rw-core`、`rw-diff-engine`、`rw-annotation` |
| `rw-ui-review` | `rw-core`、`rw-annotation`、`rw-ai-review` |
| `rw-app` | `rw-core`、`rw-diff-engine`、`rw-service`、`rw-ui-diff`、`rw-ui-review`（Git / SQLite / 用户工作区只经 `rw-service`） |

强制禁止（spec §2.2、§12）：

1. 除 `rw-app`、`rw-ui-diff`、`rw-ui-review` 外，任何 crate 不得依赖 `gpui-kit` / `gpui`（业务模型不依赖 GPUI）。
2. `rw-ui-diff`、`rw-ui-review` 不得依赖 `rw-git-backend`、`rw-persistence`、`rw-apply`、`rw-service`、`gix`、`rusqlite`（UI 不直接操作 Git / SQLite / 用户工作区）。
3. 整个依赖图不得出现 `wry`、`webview2*`、`gpui-webview`、`gpui-shell`、`tao`、`cef*`、`electron*`、`gpui-fast*`。
4. 写用户工作区只能经由 `rw-apply`；`rw-git-backend` 对用户仓库只读；`rw-persistence` 只写应用自己的数据目录。
5. `rw-app` 不得依赖 `rw-git-backend`、`rw-persistence`、`rw-apply`、`gix`、`rusqlite`：所有 Git、SQLite 与用户工作区访问都经 `rw-service`（DECISIONS D-022，`tools/check.ps1` 的 `rule4`）。

## 4. 线程与异步模型

- **UI 线程**（GPUI 前台执行器）：只做输入处理、状态更新与渲染，禁止阻塞 IO、Git 操作与大计算（spec §2.2 第 8 条、§14）。
- **后台执行**：文件读取 / 解码（Phase 0）、Git 扫描、Diff、行内 Diff、语法高亮（后续阶段）通过 `cx.background_spawn` 或专用 worker 执行；结果经 `WeakEntity::update` 回到 UI 实体。
- **取消与过期**：每个请求带 generation；新请求使旧结果作废，旧结果到达时直接丢弃；长计算内部检查取消标志 / 期限；丢弃 `Task` 即取消。
- **SQLite**（Phase 3 起）：单写线程串行化写入，读连接独立。

## 5. UI 结构

### 5.1 目标布局（spec §3.1）

`gpui_kit::open_window` 创建 Root（承载对话框 / 通知），内部是工作台视图：顶部会话 / 版本栏；`h_resizable` 三栏——左侧文件树（可折叠）、中间 Diff Viewer（最大空间）、右侧 Review Panel（可隐藏）；底部状态栏；命令面板浮层。

### 5.2 Phase 0 落地

```text
WorkbenchView（rw-app，key_context "Workbench"）
├── 标题栏：应用名 / Phase 0 / 左右文件名
├── h_resizable
│   ├── CodePane（rw-ui-diff，左）
│   └── CodePane（rw-ui-diff，右）     ← 两个面板各自独立的滚动、光标与焦点
├── 输入栏（Ctrl+G 跳转行号 / Ctrl+F 查找，Kit Input，支持中文输入）
└── 状态栏：焦点面板、行列、编码、换行符、行数、缩放比例、GPU 信息
```

- `CodePane` = GPUI 视图（`uniform_list` 虚拟化行渲染、行号栏、等宽字体、悬停高亮、焦点框）+ 与 GPUI 无关的 `PaneModel`（光标行、滚动目标、查找结果、字号等纯逻辑，可单元测试）。
- 字体：Cascadia Mono → Consolas 等宽回退，中文通过 DirectWrite 系统回退（Microsoft YaHei UI）。

## 6. 数据流

### 6.1 Phase 0

```text
命令行参数 / Ctrl+O 选择的路径
   → [后台] std::fs::read → rw_diff_engine::text 解码（编码 / BOM / EOL / 二进制判定）
   → [UI] PaneModel 设置文档 → CodePane 只渲染可见行
```

### 6.2 目标（Phase 1–7）

```text
用户仓库 ──(rw-git-backend，只读)──► BaseSnapshot（HEAD / Index / WorkTree / Untracked）
   └──► rw-persistence 私有快照库：Base 与 Version A/B/A2… 均为私有提交
          └──► 物化目录供外部 AI Agent 修改 → 导入为新 Version
任意两份快照 ──► rw-diff-engine：DiffFile / DiffHunk / DiffLine / InlineChange / SideBySideRow
   └──► rw-ui-diff 渲染；rw-annotation 锚定批注；rw-ai-review 评估；rw-agent-bridge 导出 / 导入
人工 Approval ──► Apply 事务（预检 / 备份 / journal / 原子替换 / Undo）写入用户工作区
```

## 7. 本地数据布局（Phase 3 起）

```text
%LOCALAPPDATA%\ReviewWorkbench\
├── workbench.db            SQLite（WAL）：会话、版本、批注、评估、决策、Apply 历史
├── store\snapshots.git     独立私有 bare 仓库（不使用 alternates，不触碰用户 .git）
├── versions\<session>\<version>\   物化的版本目录（供外部 Agent 编辑）
└── logs\                   运行日志（Phase 0 起）
```

## 8. 错误处理与日志

- 库 crate：`thiserror` 定义明确错误类型；不使用 `unwrap` / `expect` / `panic`（clippy 强制，测试除外）。
- 应用边界：`anyhow` 汇总错误并在 UI 中提示（状态栏 / 通知），同时写日志。
- 日志：`tracing`，桥接 GPUI 的 `log` 输出；stderr + `%LOCALAPPDATA%\ReviewWorkbench\logs\`。

## 9. 测试策略

| 层 | 方式 |
|---|---|
| 纯逻辑（解码、Diff、对齐、锚点、状态机、视图模型） | `cargo test` 单元测试，覆盖 spec §16 相关场景 |
| Git / 快照 / 持久化 | 测试内用 git CLI 构造**真实 Git 仓库**（spec §16），与 `git` 输出做差分比对 |
| UI | GPUI 在 Windows 上没有 headless 渲染：逻辑放 GPUI 无关模型测试；端到端用 `tools/ui-driver.ps1` 真实输入驱动 release EXE 并截图存档 |
| 门禁 | `tools/check.ps1`：fmt / clippy（`-D warnings`）/ test / release build / 依赖规则 |

## 10. 性能策略（spec §14）

- 行级虚拟化：只构建可见行元素（`uniform_list`），10 万行实测流畅。
- 大计算后台化 + 可取消；视口优先：行内 Diff 与语法高亮只算可视区及邻域并缓存。
- 缓存：Diff 结果按（左快照、右快照、路径、选项）缓存，A/B 切换复用；批注切换不触发 Diff 重算。
- 大文件降级：超过阈值时提示确认、跳过行内 Diff / 高亮、超长行截断显示。

## 11. 安全约束（spec §4、§11、§20）

- 用户仓库只读；创建 Session / Version 不写入用户 `.git` 与工作区。
- Original（BaseSnapshot）不可被 AI 修改；AI 修改只写目标 Version。
- 不自动 Commit / Push / Reset / Checkout；所有落地操作必须人工批准。
