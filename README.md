# AI Code Review Workbench

Windows 11 原生 AI 代码审查工作台。

**产品定位（spec §1）**：AI Code Review Workbench 是一个用 Rust 编写的原生 Windows 11 桌面应用，定位为**面向 AI 编程工作流的交互式代码 Diff、版本对比、人工批注、AI 技术评估和协同 Review 工作台**。人工负责提出问题、表达意图、审查结果和最终决策；AI 负责理解代码、分析批注合理性、提出技术意见、修改代码和验证结果。人工批注不是强制执行的命令，而是需要经过 AI 技术评估的 Review 意见：AI 可以接受、部分接受、质疑或驳回，但必须给出充分的技术依据；最终代码是否通过仍由人工决定，所有最终落地操作都必须经过人工批准。产品不是简单的批注执行器，而是一个 AI 与人工共同参与的代码审查系统。

当前阶段：**框架迭代第 2 轮（集成完成：会话 / 版本 / Review 面板 / Agent 协作 / Apply / 命令面板）**。开发节奏见 DECISIONS D-020（先完成框架功能、保留必要测试，详细测试统一放到最后），阶段计划见 [docs/ROADMAP.md](docs/ROADMAP.md)，决策见 [docs/DECISIONS.md](docs/DECISIONS.md)。

---

## 当前状态：框架迭代第 2 轮（集成完成）

已在真实的 Windows 11 + GPUI 0.3.0 / GPUI Kit 1.0.0 应用中集成以下基础能力（**不使用 WebView、CEF 或 Electron**）：

- 原生 GPUI 窗口、深色主题、高 DPI（PerMonitorV2）；中文注释与界面文本可读；
- 双栏 Diff Viewer（`rw-ui-diff`）：同步 / 独立 / Unified、Word / Char 行内高亮、语法高亮、查找、跳转行、字号调整（`Ctrl+=` / `Ctrl+-` / `Ctrl+0`）、变更块导航与接受 / 拒绝 / 撤销、行级批注入口与行号栏批注标记；
- 比较模式（两个文件 / 内置示例 / 虚拟化演示）与仓库浏览模式（更改分组、提交历史、提交比较、文件历史）；
- 应用服务层（`rw-service`，D-022）：`ReviewService` 管理 SQLite、私有快照库、版本物化目录与 Apply journal 恢复；`rw-app` 的 Git / SQLite / 用户工作区访问**全部经由 `rw-service`**（`tools/check.ps1` 的 `arch` 规则强制）；
- 会话 / 版本栏：会话选择器（列出 / 新建 / 关闭会话）、版本芯片（Original、版本 A、A2…）、新建 / 复制 / 删除（未应用 + 确认）/ 编辑说明 / 打开物化目录 / 回收目录修改为新一轮；
- 版本对比：左右对比端可选 Original / HEAD / 暂存区 / 任意版本 / 当前工作区，预设 Original↔各版本、上一轮↔当前轮、A↔B、Original↔当前工作区；左侧列出对比变更文件，选中文件后在后台通过 `load_pair` 计算 Diff，并在服务层给出换行符形式提示时自动启用 Ignore EOL；
- 三栏布局（左侧文件列表 | 中间 Diff Viewer | 右侧 Review 面板，可拖动调整宽度并跨工作区保留；右侧面板可用顶栏「Review 面板」按钮或 `Ctrl+Alt+R` 收起 / 展开）；非会话模式下右侧显示占位提示；
- Review 面板（`rw-ui-review`，全部数据与操作经 `rw-service` 后台执行）：批注列表与「全部 / 当前文件 / 待人工决策 / 已失效」筛选、四条独立状态轴、AI 技术评估（证据、风险、替代方案、校验警告）、人工决策（接受 AI 建议 / Override / 要求重新评估 / 修改批注 / 暂不处理）、回复、实现状态、关联批注、最终审批；新建批注（行 / 多行 / 选区 / 文件 / 全局，中文输入）、编辑 / 删除 / 回复、AI 评估 JSON 导入（展示 `ValidationReport`，错误阻止导入、警告随评估显示）、审批阶段推进与「请求修改 / 撤销批准 / 批准版本」、版本轮次切换时批注重定位（Moved / Stale，失效批注保留并显示警告）；
- Agent 文件协议（全部经 `rw-service` 在后台执行）：**导出 Review 包**（修改任务 / 评估请求）对话框——修改任务自动以 `create_version(parent = Version(source))` 创建下一轮占位目标版本，展示修改计划任务并等待人工确认（`build_plan` + `confirm_plan`），确认后导出并展示包目录、完整 Agent Prompt 与 `复制 Prompt`（GPUI 剪贴板）/ `打开目录`；**导入 Agent 结果**——文件选择后调用 `import_agent_result`，弹出摘要（新版本轮次、实现状态更新、AI 评估、测试记录及被标记的未执行测试、警告、未解决事项、重复导入提示），并刷新版本栏与 Review 面板；
- **Apply（应用到工作区）**：范围支持整个版本 / 左侧列表勾选的选中文件 / Diff 中已接受的变更块；生成计划与逐文件预检展示（OK / 外部修改 / 冲突 / 只读 / 占用 / 非法路径 / 父路径为文件 / IO 错误）及写入摘要；审批门禁必须人工批准**恰好该版本**（未通过时说明缺失步骤并提供「打开审批面板」跳转）；执行后展示历史行号与写入文件，绝不执行 Commit / Push / Reset / Checkout；**Apply 历史**视图列出事务并支持二次确认撤销（`undo_apply` 校验当前文件哈希，冲突时拒绝）与撤销结果提示；
- **命令面板（`Ctrl+Shift+P`）**：模糊过滤全部应用动作（打开仓库 / 比较文件 / 会话与版本 / 对比预设 / 面板与 Diff 视图 / 字号 / 查找与跳转 / 导出导入 / Apply / 审批相关批注入口等），显示真实键位提示，支持 ↑↓ + Enter + Esc 与点击执行；`F1` 打开帮助覆盖层（完整工作流程与真实键位表）；
- 启动数据目录可配置（`--data-dir`，默认 `%LOCALAPPDATA%\ReviewWorkbench`），启动时恢复未完成的 Apply 事务并在状态栏 / 日志中报告；`--demo-review <dir>` 生成演示仓库、会话、版本、批注与一份演示 AI 评估（含 1 条校验警告）并打开。

**已知未完成 / 限制**（详见文末与 `docs/`）：AI 评估的校验警告在应用重启后重新载入已持久化评估时不会恢复显示（`rw-service` 未持久化 `ValidationReport`）；导入 Agent 结果的系统文件选择框未在自动化冒烟中逐次驱动（服务层导入路径由 rw-service 集成测试覆盖，摘要与格式化有单元测试）；真实输入逐场景验收、性能基准与高 DPI 人工验收推迟到统一测试阶段（D-020）。

实现进度、测试记录与验收证据见 [docs/PROGRESS.md](docs/PROGRESS.md)、[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 与 [docs/DECISIONS.md](docs/DECISIONS.md)。

---

## 仓库结构

```text
ai-diff-rs/
├── Cargo.toml                  Cargo Workspace、workspace lints、公共依赖
├── Cargo.lock                  完整依赖锁定
├── rust-toolchain.toml         固定 Rust 1.100.1（rustfmt + clippy，目标 x86_64-pc-windows-msvc）
├── clippy.toml / rustfmt.toml  代码质量与格式配置
├── README.md                   本文件：产品定位、编译说明、使用说明
├── THIRD-PARTY-NOTICES.md      第三方依赖许可证声明（由真实依赖图生成）
├── crates/
│   ├── app/                    rw-app：可执行文件 review-workbench（窗口、快捷键、界面与服务编排）
│   ├── ui-diff/                rw-ui-diff：代码面板（Phase 0）、双栏 Diff Viewer（Phase 1）
│   ├── ui-review/              rw-ui-review：Review Panel（Phase 4–5）
│   ├── core/                   rw-core：领域模型与四条状态轴（Phase 3–5）
│   ├── diff-engine/            rw-diff-engine：文本解码（Phase 0）、Diff 引擎（Phase 1）
│   ├── git-backend/            rw-git-backend：基于 gix 的只读 Git 服务层（Phase 2）
│   ├── annotation/             rw-annotation：锚点、重定位、Stale（Phase 4）
│   ├── ai-review/              rw-ai-review：评估模型、证据、冲突检测（Phase 5）
│   ├── agent-bridge/           rw-agent-bridge：Review Package 导出 / Agent Result 导入（Phase 6）
│   ├── persistence/            rw-persistence：SQLite 与私有快照库（Phase 3–4）
│   ├── apply/                  rw-apply：唯一写用户工作区的组件（预检 / 事务 / Undo，D-021）
│   └── service/                rw-service：与 GPUI 无关的应用服务层（D-022）
├── docs/
│   ├── spec/                   需求规格（只读）
│   ├── research/               上游与技术调研报告（只读）
│   ├── DECISIONS.md            技术决策记录
│   ├── ARCHITECTURE.md         技术架构与依赖规则
│   ├── ROADMAP.md              分阶段路线图与退出标准
│   ├── AI-REVIEW-POLICY.md     AI 技术评估与人工协商规则（草案 v0.1，Phase 5 定稿）
│   ├── AGENT-PROTOCOL.md       Agent 无关文件协议（草案 v0.1，Phase 6 定稿）
│   ├── PROGRESS.md             阶段进度、测试与性能记录（验收流程写入）
│   └── reports/                Phase 验证报告
├── tools/
│   ├── check.ps1               质量门禁脚本
│   ├── phase0-acceptance.ps1   Phase 0 验收证据脚本
│   ├── ui-driver.ps1           真实 Win32 输入驱动 + PrintWindow 截图
│   └── capture-window.ps1      单次窗口截图
└── spikes/                     调研 spike 与验证证据（独立项目，不在 workspace 内）
```

各 crate 的职责、依赖方向与禁止依赖见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)；目录名遵循 spec §12，包名加 `rw-` 前缀（见 [docs/DECISIONS.md](docs/DECISIONS.md) D-012）。

---

## 编译说明

### 前置条件

1. **Windows 11 x64**（唯一目标平台；暂不支持 Windows 10、Linux、macOS）。
2. **Rust（通过 rustup 安装）**。`rust-toolchain.toml` 固定 `1.100.1` 并声明 `rustfmt`、`clippy` 与目标 `x86_64-pc-windows-msvc`；在仓库目录执行 cargo 命令时 rustup 会自动安装该工具链，无需手动 `rustup toolchain install`。确认 rustup 在 `PATH` 中即可。
3. **Visual Studio 2022 / 2026（或 Build Tools for Visual Studio）**，安装 **“使用 C++ 的桌面开发”（Desktop development with C++）** 工作负载，包含 MSVC x64 工具集与 Windows 10/11 SDK。
4. **Windows SDK 中的 `fxc.exe`**：GPUI 的 Direct3D 11 渲染器（`gpui_renderer_d3d11 0.3.0`）在**构建期**调用 Windows SDK 的 `fxc.exe` 把 8 个 HLSL 模块（16 个入口点）编译为 `.cso` 嵌入可执行文件。查找顺序：
   - 若环境变量 `GPUI_FXC_PATH` 指向一个存在的文件，直接使用它；
   - 否则通过 `find_msvc_tools::find_windows_sdk("x64")` 在检测到的 Windows SDK 中查找 `fxc.exe`。
   - 本机验证使用 SDK `10.0.18362.0` 自带的 `C:\Program Files (x86)\Windows Kits\10\bin\10.0.18362.0\x64\fxc.exe`，未设置 `GPUI_FXC_PATH` 时自动解析成功。
   - 交叉编译（非 Windows 主机）可设置 `GPUI_SHADERS_DIR` 指向预编译 `.cso` 目录，本项目主目标为原生 Windows 构建。
5. **可选的 MSVC 工具集版本固定**：当机器上安装了多套 MSVC 工具集时，`cc` / 构建脚本可能选到非预期版本。需要确定性时设置环境变量 `VCToolsVersion`（本机验证过的版本为 `14.52.37025`，见 [docs/DECISIONS.md](docs/DECISIONS.md) D-013）：

   ```powershell
   $env:VCToolsVersion = "14.52.37025"
   ```

   若机器上只有一套工具集，无需设置。

**首次构建耗时**：需要编译约 400 个 crate（正常依赖图 373 个第三方包，另含构建依赖）；在 i7-10700 上 debug 首次约 7 分钟；release 当前为体积优化配置（`lto = "fat"`、`codegen-units = 1`、`panic = "abort"`、`strip = "symbols"`、`debug = false`），release exe 约 **28 MiB**（29.3 MB，旧 thin LTO + line-tables 配置为 49.4 MB），首次 clean release 构建约 12–14 分钟；日常开发可用 debug 构建，或按 `Cargo.toml` 注释临时切回 thin LTO。依赖 crate 在 debug 下以 `opt-level = 2` 预编译并关闭调试信息（见 `[profile.dev.package."*"]`）。构建期间看到 `Blocking waiting for file lock` 属于 cargo 等锁，属正常现象。依赖从配置的 crates 镜像（rsproxy）下载，版本由 `Cargo.lock` 锁定。

### 构建与运行

在仓库根目录执行（PowerShell）：

```powershell
# Release 构建（Windows GUI 子系统，启动时不弹控制台窗口）
cargo build --release

# 运行 release 可执行文件
.\target\release\review-workbench.exe

# 可选：构建并运行，例如打开 10 万行虚拟化演示
cargo run --release -- --demo-lines 100000

# 命令行帮助
.\target\release\review-workbench.exe --help
```

Debug 构建保留控制台，便于直接观察日志（本地日常测试推荐，编译最快）：

```powershell
cargo build
.\target\debug\review-workbench.exe
```

本地需要优化后的性能但不想等 fat LTO 时使用快速 release：

```powershell
cargo build --profile release-fast
.\target\release-fast\review-workbench.exe
```

`cargo build --release`（fat LTO，12–15 分钟）由 GitHub Actions runner 在推送触发 Release 工作流时执行，本地一般不需要跑。

质量门禁（spec §17）与验收脚本：

```powershell
# 质量门禁：cargo fmt --check、clippy -D warnings、test、release build、禁用依赖、架构依赖规则
powershell -NoProfile -ExecutionPolicy Bypass -File tools\check.ps1

# 跳过耗时较长的 release 构建（仅做其余门禁）
powershell -NoProfile -ExecutionPolicy Bypass -File tools\check.ps1 -SkipRelease

# 只运行指定阶段（逗号分隔：fmt、clippy、test、release、forbidden-deps、arch）
powershell -NoProfile -ExecutionPolicy Bypass -File tools\check.ps1 -Only fmt,clippy

# Phase 0 验收证据脚本：启动 release EXE，用真实 Win32 输入驱动验收项并采集截图 / 日志 / GPU 与 DPI 证据
powershell -NoProfile -ExecutionPolicy Bypass -File tools\phase0-acceptance.ps1
```

`tools/check.ps1` 是 spec §17 的门禁运行器，按顺序执行：`fmt`（`cargo fmt --all -- --check`）、`clippy`（`cargo clippy --workspace --all-targets -- -D warnings`）、`test`（`cargo test --workspace`）、`release`（`cargo build --workspace --release`）、`forbidden-deps`（`cargo tree` 中不得出现 `wry`、`webview2*`、`gpui-webview`、`gpui-shell`、`tao`、`cef*`、`electron*`、`gpui-fast*`，见 spec §2.2 与 `docs/DECISIONS.md` D-001）以及 `arch`（按 `docs/ARCHITECTURE.md` 第 3 节检查 crate 依赖方向）。`-SkipRelease` 跳过 release 构建，`-Only` 接受逗号分隔的阶段名子集；输出同时追加到 `target\check\check-<时间戳>.log`，任一步失败则退出码为 1。

`tools/phase0-acceptance.ps1` 是 Phase 0 验收证据脚本：以 release EXE 运行验收流程并采集截图与日志（证据归档在 `docs/screenshots/phase0/`，具体参数见脚本头部注释）。`tools/ui-driver.ps1`（真实 Win32 输入驱动 + PrintWindow 截图）与 `tools/capture-window.ps1`（单窗口截图）是它们使用的基础工具；`ui-driver.ps1` 的头部注释给出了步骤语法（`wait`、`shot`、`wheel`、`key`、`type`、`dpi`、`modules`、`gpu` 等）。

### 发布与自动更新

- **GitHub Release 工作流**：`.github/workflows/release.yml` 在推送 `v*` 标签（或手动 `workflow_dispatch`）时于 `windows-latest` 上执行 `cargo build --workspace --release --locked`，并把 `target/release/review-workbench.exe` 作为 Release 资产发布（自动生成 release notes）。发布步骤：更新 `Cargo.toml` / `crates/app/review-workbench.rc` 版本号并提交 → `git tag v0.1.0` → `git push origin main v0.1.0`。
- **应用内自动更新**：查询 `https://api.github.com/repos/ty969975553/ai-diff-workbench/releases/latest`，比较 `tag_name` 与当前版本；有新版本时下载最新 Release 的 `review-workbench.exe` 到 `<data-dir>\update\`，校验 PE 魔数与大小后在设置页点击「重启并更新」，由 PowerShell 脚本等待进程退出、覆盖当前 EXE 并重启。
- **设置 → 更新**：`自动更新` 开关（默认开，开启时每日首次启动检查一次，检查日期记录在 `<data-dir>\update-state.json`）、`检查更新` 主动按钮、状态显示与 `重启并更新` 按钮。

---

## 使用说明（框架迭代第 2 轮：应用服务、会话、版本与 Review 面板）

> 本轮在 Round 1（仓库浏览 + 文件比较）基础上接入 `rw-service`：`rw-app` 只通过 `ReviewService` / `RepoHandle` 访问 Git、SQLite 与用户工作区；新增会话 / 版本栏、版本对比、三栏布局中的 Review Panel（批注、AI 评估导入、人工决策、审批与批注重定位）与 `--demo-review` 演示。
>
> **应用数据目录与人工身份**：
> - 数据目录默认 `%LOCALAPPDATA%\ReviewWorkbench`（SQLite、私有快照库 `store\snapshots.git`、版本物化目录 `versions\`、Apply journal 与日志 `logs\workbench.log`），可用 `--data-dir <path>` 覆盖；`--demo-review <dir>` 未显式给 `--data-dir` 时使用 `<dir>\data`，不会触碰真实应用数据。
> - 人工身份（`HumanIdentity`，用于批注作者 / 决策 / 审批审计）在启动时确定：若命令行给出仓库目录则读取该仓库的 `git config user.name`；否则读取当前目录 / 全局 `git config user.name`；仍不可用时回退 Windows 环境变量 `USERNAME`（都缺失时用 `user`）。服务在启动时固定该身份，运行中切换仓库不会改变它。
> - 启动时扫描数据目录下 `apply/` 的未完成 Apply journal 并恢复（回滚或补记完成），结果显示在欢迎页状态栏、需要时以黄色「启动恢复」徽标常驻状态栏，并写入日志。

### 命令行

```text
review-workbench.exe                                             # 欢迎页
review-workbench.exe <directory>                                 # 仓库模式（向上发现 Git 仓库）
review-workbench.exe <left> <right>                              # 比较两个文件
review-workbench.exe <left>                                      # 与空文档比较
review-workbench.exe --samples                                   # 比较内置示例对
review-workbench.exe [--demo-lines <N>]                          # 两侧各生成 N 行演示文档并比较
review-workbench.exe [--data-dir <path>] <任意模式>               # 指定应用数据目录
review-workbench.exe [--data-dir <path>] --demo-review <dir>     # 生成演示仓库/会话/版本/批注/AI 评估并打开会话
review-workbench.exe [--data-dir <path>] --read <file>           # 打开文件所在仓库并在阅读视图打开该文件
review-workbench.exe [--data-dir <path>] --blame <file>          # 打开文件所在仓库并在 Blame 视图打开该文件
review-workbench.exe --help
```

| 调用方式 | 行为 |
|---|---|
| 无参数 | 欢迎页：提供「打开仓库」「比较两个文件」「打开示例」三个按钮 |
| 一个目录 `<directory>` | 仓库模式：后台调用 `GitRepo::discover`（支持仓库内任意子目录），成功后自动打开第一个变更文件 |
| 两个路径 `<left> <right>` | 比较模式：后台读取、解码、计算 Diff 与语法高亮后显示在 Diff Viewer |
| 单个文件 | 比较模式：左侧加载该文件，右侧为空文档 |
| `--samples` | 比较模式：内置示例对 `original.rs` / `modified.rs`（经与真实文件相同的解码流水线） |
| `--demo-lines <N>` | 比较模式：两侧各生成 N 行（`1..=1000000`）演示文档（含中文、emoji 与超长行）并比较 |
| `--data-dir <path>` | 应用数据目录（SQLite、私有快照库、版本物化目录、日志）；可与任意模式组合 |
| `--demo-review <dir>` | 在后台（经 `rw-service`）生成 `<dir>\repo` 演示仓库（3 个源文件、中文注释、CRLF、2 次提交）、演示会话、版本 A/A2 与 B/B2（写入物化目录后回收）、2 条批注与 1 份演示 AI 评估（内含 1 条 `inference_in_evidence` 校验警告），完成后自动打开该会话、`Original ↔ 版本 A2` 对比并定位 `src/pricing.rs` 与已评估批注；默认数据目录为 `<dir>\data` |
| `--read <file>` | 从资源管理器 / 外部文件管理器打开：向上发现并打开文件所在 Git 仓库，随后以阅读视图打开该文件（相对路径由工作区计算）；文件不在任何 Git 仓库时回退为单文件比较（与空文档） |
| `--blame <file>` | 同上，但打开后进入 Blame 视图；文件不在 Git 仓库时在状态栏提示需要 Git 仓库 |

### Windows 资源管理器 / 文件管理器集成

设置覆盖层（`Ctrl+,` / 标题栏「设置」）的「系统集成」小节提供**注册右键菜单**与**移除**：

- 文件右键：**用 AI Code Review Workbench 阅读**（调用 `review-workbench.exe --read "%1"`）、**查看 Blame（AI Code Review Workbench）**（`--blame "%1"`）；
- 目录右键 / 目录空白处右键：**在 AI Code Review Workbench 中打开仓库**（`"%1"` / `"%V"`）；
- 「打开方式」应用项：`HKCU\Software\Classes\Applications\review-workbench.exe`（`--read "%1"`）。
- 只写入当前用户 `HKCU`（`HKCU\Software\Classes\*\shell\ReviewWorkbench*`、`Directory\shell\ReviewWorkbenchOpenRepo`、`Directory\Background\shell\ReviewWorkbenchOpenRepo`），不需要管理员权限；Windows 11 中位于「显示更多选项」/ `Shift+F10` 经典菜单，Windows 10 直接显示。
- 菜单项保存的是注册时的 exe 绝对路径：移动 exe 后在设置里点「重新注册」即可。
- **RustyFiles 等文件管理器**：若读取系统 Shell 右键菜单，上述动词直接可用；若使用自定义外部工具，添加命令 `review-workbench.exe --read "%1"`（阅读）或 `--blame "%1"`（Blame），目录参数用 `review-workbench.exe "%1"` 打开仓库。
| `--help, -h` | 打印用法后退出 |

### 窗口与布局

- **无框窗口与标题栏**：窗口 1400x900、居中显示，使用 GPUI Kit 的 `TitleBar` 自绘标题栏（隐藏系统标题栏）：左侧应用图标圆点与 `AI Code Review Workbench`，右侧 `设置` 按钮与最小化 / 最大化（还原）/ 关闭按钮；拖动标题栏空白处移动窗口，双击最大化。关闭窗口即退出应用。
- **顶栏**：项目名（仓库 / 会话模式为仓库目录名）与模式徽标（欢迎 / 比较 / 仓库 / 会话）；仓库模式显示当前分支 / HEAD 标签、比较选择器（`HEAD ↔ 工作区` / `HEAD ↔ 暂存区` / `暂存区 ↔ 工作区`，挑选两个提交后出现 `提交 A ↔ 提交 B`）与 `会话 ▾` 按钮；比较模式显示 `左侧标题 ⇄ 右侧标题`；右侧为 `打开仓库`、`比较文件`、`刷新 F5`、`收起/展开面板`、`文件历史`（仓库模式）按钮。会话模式顶栏包含会话 / 版本芯片、版本动作、**Agent 协作与 Apply 操作条**（`导出 Review 包` / `导入 Agent 结果` / `应用到工作区` / `Apply 历史`）以及对比预设栏。
- **左侧面板**（可拖动调整宽度，`Ctrl+B` 折叠 / 展开）：
  - 仓库模式有三个标签页：**更改**（按 `已暂存` / `未暂存` / `未跟踪` / `冲突` 分组，每项带状态徽标 `A` / `M` / `D` / `R` / `U`，重命名显示 `← 旧路径`）、**文件**（仓库文件树，全部文件带变更标记，见下）与 **历史**（当前分支提交日志 + 提交详情 + 提交后本地审核；每行 `A` / `B` 按钮把提交放入比较槽；`文件历史` 列出当前文件的提交历史；`提交 A ↔ 提交 B` 时列出两个提交之间的文件变更；详见下文）。
  - 比较模式显示左右文件名与操作提示。
- **中间 Diff Viewer**（`rw-ui-diff::DiffView`）：默认双栏同步模式；标题行显示两侧标题、`+added -deleted ~modified` 统计、变更块导航（`变更块 i/N`）、显示模式（双栏 / 独立 / 统一）、选项（换行、显示空白、忽略空白、行内 Word/Char/Off）、接受 / 拒绝 / 撤销 / 重做变更块决策；有选区时标题栏显示「已选 N 行 · 左侧/右侧 Lstart-end」与「复制 N 行 / 复制位置」按钮。行悬停操作条提供添加批注 / 查看批注（仅有标记时）/ 接受此块 / 拒绝此块 / 复制左侧·右侧（或复制选区 N 行）/ 复制位置。**变更块（Hunk）**即 git diff 中 `@@ -a,b +c,d @@` 开头的一段连续修改及其上下文；「接受 / 拒绝」仅做内存标记（决定 Apply 时是否纳入「已接受的变更块」），不会直接修改文件。会话模式下，当前文件上被批注覆盖的行在行号栏显示批注标记。
- **块选区与复制**：点击行选中；`Shift+点击` 或按住拖动扩展连续行选区；`Shift+↑/↓` 键盘扩展；`Ctrl+A` 选中当前侧全部行，`Esc` 清除选区。`Ctrl+C` 复制完整选区（多行以 `\n` 连接），状态栏提示「已复制 N 行代码（path:start-end）」；悬停行在选区内时「复制代码」自动变为「复制选区 N 行」。双栏模式按悬停的左 / 右半行决定复制侧（修改行不再静默取右侧）。Unified 模式复制只包含当前选区侧**可见**的变更块行，不会把两个变更块之间未显示的行带进剪贴板。
- **行右键菜单与位置跳转**：行上右键（落在选区外时先选中该行，选区内保留整块选区）提供：复制选区 / 此行代码、复制位置（`path:line`，VS Code 终端可点击跳转的标记格式）、复制 Markdown 链接（`[文件名:行](path#L行)` / `[文件名:start-end](path#Lstart-Lend)`，在 VS Code Markdown 预览 / GitHub / AI 对话中可点击跳转）、在 VS Code 中打开（`vscode://file/<绝对路径>:<行>`，工作区文件不存在时明确提示）、选中整个变更块、接受 / 拒绝此变更块、添加批注。Review 面板的批注列表 / 详情位置同样使用 `path:line` 格式且可点击，在 Diff 中打开文件并选中对应行范围；`Ctrl+G` 除行号外也接受 `path:line`、`path:line:col`、`path:start-end`、`path#Lline`、`path#Lstart-Lend`（按当前 Diff 定位到行）。
- **右侧 Review 面板**（仅会话模式，可收起）：顶部为审阅工具条（`导入 AI 评估` / `文件批注` / `全局批注` / `收起`）与审批阶段条（当前审批状态、已批准版本、按状态机可用的阶段推进按钮），其下为校验报告 / 重定位结果提示条，主体为 `rw-ui-review::ReviewPanel`。比较 / 仓库模式不占用右栏，Diff / 阅读区占满宽度；面板宽度在应用会话内保留。
- **输入栏**：默认隐藏，仅在 `Ctrl+F`（查找）或 `Ctrl+G`（跳转到行）时显示。
- **状态栏**：当前文件（过长路径从头部截断为 `…末尾路径` 以保留文件名）、`+added -deleted ~modified · N 个变更块`、左侧与右侧编码及 EOL（含 BOM 标记，二进制显示 `二进制`）、缩放比例、GPU 适配器名称（GPUI 暴露时）、后台任务状态、最后一条消息（错误为红色；选区摘要、复制结果、批注 / 评估 / 审批 / 重定位结果也会显示在此）。
- 左 / 中 / 右（会话模式）分栏宽度在应用会话内保留；`Ctrl+B` 折叠 / 展开左侧面板，`Ctrl+Alt+R` 或顶栏「Review 面板」按钮收起 / 展开右侧面板（仅会话模式）。

### 设置（外观与代码字体）

- 打开方式：标题栏右侧 `设置` 按钮、快捷键 `Ctrl+,` 或命令面板「打开设置（主题 / 字体 / 颜色）」；`Esc`、「关闭」按钮或再次按 `Ctrl+,` 关闭。
- 可调项：**主题**（深色 / 浅色，浅色同时切换语法高亮配色）、**强调色**（蓝色 / 绿色 / 紫色 / 橙色）、**代码字体**（Cascadia Mono / Consolas / JetBrains Mono / Fira Code，回退 Consolas 与微软雅黑 UI）、**字号**（9..=32 px，`−` / `+`，与 `Ctrl+=` / `Ctrl+-` / `Ctrl+0` 同步）。
- 更改立即生效并保存到 `<data-dir>/settings.json`（`theme` / `accent` / `editor_font_family` / `editor_font_size_px`）；启动时读取并应用，文件缺失用默认值，非法取值回退默认并在状态栏提示。「恢复默认」恢复深色主题、蓝色强调色、Cascadia Mono 与 13 px。
- 所有按钮在 hover 时保持可读前景色与可见底色：激活态（选中）按钮悬停时保留强调色底，不会因悬停而「看不见控件」。

### 反馈（GitHub Issue）

- 标题栏右侧「设置」之后、「关于」之前新增 **反馈** 按钮；点击后先自动截取当前应用窗口（`<data-dir>/feedback/feedback-<毫秒>.png`，不含反馈对话框本身），再打开反馈对话框。
- 对话框内容：反馈类型（**缺陷 / 体验 / 建议**）、问题描述（多行输入，支持中文与粘贴）、截图预览（默认附带，可关闭或「重新截图」）。环境信息自动附带应用版本、构建 commit、平台 / 架构、当前模式与 GPU，不包含仓库路径、用户名等隐私信息；提交前请确认截图不包含敏感内容。
- 提交方式：**无需内置任何 GitHub Token**。点击「在 GitHub 创建 Issue」会把标题与 Markdown 正文预填到 `https://github.com/ty969975553/ai-diff-workbench/issues/new` 并在默认浏览器打开，同时把截图以 Windows 位图格式（`CF_BITMAP` / `CF_DIB`，Chrome / Edge 可识别）写入剪贴板；在浏览器 Issue 正文中 `Ctrl+V` 粘贴截图后提交即可。对话框中的「复制截图」可单独重试。浏览器无法打开时自动把反馈正文复制到剪贴板；也可用「复制反馈内容（标题 + 正文）」手动粘贴。
- 如需真正一键直接创建 Issue 并自动上传截图，应部署一个服务端代理保存 GitHub App / Fine-grained PAT（权限仅 `issues: write`），客户端只向代理发送文字与 PNG；**不要**把 Token 写进客户端可执行文件（可被提取并滥用）。

### 关于 / 点赞支持作者

- 「关于」覆盖层新增「支持作者」区域：**👍 点赞（Star + Follow）**、`打开仓库`、`作者主页`。
- 点击「👍 点赞」会在浏览器打开仓库页面（`https://github.com/ty969975553/ai-diff-workbench`）；没有配置 Token 时提示在页面点击 Star 并打开「作者主页」关注。
- 如果设置了 `GH_TOKEN` / `GITHUB_TOKEN` 环境变量（Classic PAT，勾选 `public_repo` 与 `user:follow`），点击点赞会在打开仓库页面的同时通过 GitHub API 自动完成 **Star 仓库 + 关注作者**（当前登录账号就是作者本人时自动跳过 Follow）；Token 不内置、不写磁盘，也不在界面中要求输入。

### 比较模式

- 所有文件读取、解码、Diff、行内 Diff 与语法高亮都在后台执行；旧请求通过 generation 编号丢弃，界面不阻塞。
- 二进制文件显示「二进制文件」提示（不显示行级差异）；超过 256 MiB 的文件、IO 错误等显示 Diff 错误视图并在状态栏与日志中提示。
- 打开文件只做读取 / 解码 / 行级 Diff（完成后立即显示），不等待整篇文档语法高亮；语法高亮按扩展名选择（Rust / C / C++ / C# / Go / Python / JavaScript / TypeScript / TSX / JSON / TOML / YAML / Markdown / Dockerfile 等），按可视区在后台懒加载（`IncrementalHighlighter`，检查点 + 行缓存）并经 `DiffView::set_syntax_spans` 注入，滚动时按需补齐。
- `Ctrl+O` 打开 GPUI 内置文件选择对话框（可多选；只选一个文件时右侧按空文档比较）；`F5` 重新读取当前来源。DiffView 中切换行内模式或忽略空白会发出重算请求，由后台按新选项重新计算 Diff 并保留滚动位置、语法高亮与同路径变更块决策。

### 仓库模式

- Git 访问全部经由 `rw-git-backend`（只读，不修改用户仓库、不执行 Commit / Push / Reset / Checkout）；状态、日志、提交变更、文件历史与文件内容读取都在后台执行。
- 点击**更改**标签页中的文件按分组打开 Diff：已暂存 = `HEAD ↔ 暂存区`；未暂存 = `暂存区 ↔ 工作区`（工作区侧使用 git clean filter 后的内容，遵循 `core.autocrlf` / `.gitattributes`）；未跟踪 = 空文档 ↔ 工作区文件；冲突文件显示暂不支持冲突解决的明确提示（请先在外部解决冲突）；选择后顶栏比较器同步为对应范围。
- 顶栏比较器可把当前选中的更改文件切换为 `HEAD ↔ 工作区` / `HEAD ↔ 暂存区` / `暂存区 ↔ 工作区`（未跟踪文件始终为空文档 ↔ 工作区文件）。
- **提交日志（历史标签页）**：日志列表头部显示「提交日志 · 当前分支 `<branch>`（N）」，可在 **当前分支**（从 HEAD 沿第一父提交链，`git log --first-parent`，合并提交显示为单个节点并带「合并」徽标）与 **全部**（按钮「全部」；HEAD 可达的全部提交，含合并进来的分支）之间切换；当前 HEAD 行带 `HEAD` 徽标，每行显示短 ID、摘要、作者 · 日期（UTC）与本地 `✓ 已审阅` 标记。点击提交进入 **提交详情**：显示提交说明、作者 / 邮箱、日期、父提交（根提交 / 合并提交的父提交列表）、变更文件数量与已打开进度；可点 `← 提交日志` 返回。提交变更文件列表自动打开首个文件开始审阅，点击文件加载父提交 → 该提交的 Diff（重命名同时使用旧路径与 `Renamed` 状态）。把两个提交分别放入 `A` / `B` 槽后，顶栏出现 `提交 A ↔ 提交 B`，选择后列出 `compare_commits(A, B)` 的文件变更，点击文件查看 A → B 的 Diff。
- **提交后本地审核**：打开提交中的某个文件即进入审阅态，Diff 上方出现审阅条：`审阅提交 <short>`、摘要、`上一文件 / 下一文件`、`文件 i/N`、`已打开 x/N`、`标记已审阅 / ✓ 已审阅` 与 `提交详情`。已打开文件在详情列表文件名后显示 `✓`；已审阅标记与已打开文件集合按「仓库工作区路径 → 提交 ID」持久化到 `<data-dir>/commit_reviews.json`（不写入 Git 仓库，也不执行任何 Git 写操作）。命令面板提供「查看当前分支提交日志」。
- **文件**标签页：见下一节。
- `文件历史`（顶栏 / 历史标签页按钮）：列出当前文件（或当前选中更改文件）的提交历史；点击历史中的提交会选中该提交并自动打开该文件在该提交中的 Diff。
- `F5` 重新扫描 HEAD、状态与日志，并刷新当前打开的 Diff 与可见的历史列表；检测到 HEAD 前进时状态栏提示「检测到新提交 `<short>`（可在「历史」查看提交日志并审阅）」。
- 二进制文件与超限文件显示明确提示而不是 Diff。
- DiffView 事件：重算请求在后台重算；变更块接受 / 拒绝 / 撤销 / 重做只保存在内存中，状态栏显示「已接受 / 已拒绝变更块 i/N（path:start-end）· 仅内存标记，不修改文件」；`添加批注` / `查看批注` 仅在会话模式接入 Review 面板，其他模式在状态栏提示「批注仅在会话模式的 Review 面板中可用」。

### 文件标签页、阅读视图与 Blame（仓库模式）

- **文件树（`文件` 标签页）**：仓库顶栏的 `查看文件` 按钮可把当前 Diff 对应的文件直接以阅读视图打开。列出 HEAD 树中的全部跟踪文件与工作区未跟踪文件（21285 文件的大仓库也只显示顶层目录，目录**默认折叠**、点击展开），同级目录在前、文件在后，按名称不区分大小写排序。每个文件/目录右侧显示变更徽标：`A` 新增（绿）、`M` 修改（黄）、`D` 删除（红）、`R` 重命名（蓝）、`U` 冲突（红）、`?` 未跟踪（蓝）；未变更文件没有徽标。目录徽标为子树聚合（冲突 > 未跟踪 > 删除 > 新增 > 重命名 > 修改）。重命名的旧路径在工作区已不存在，标为 `D`。
- **键盘导航**：`Ctrl+1` 聚焦左侧面板（或点击树中任意行）后，`↑` / `↓` 移动游标并自动滚动到可见位置，`Home` / `End` 跳到首尾，`PageUp` / `PageDown` 翻 10 行，`→` 展开目录，`←` 折叠目录，`Enter` 展开 / 折叠目录或打开选中的文件。
- **筛选（快速打开 / 自动补齐）**：标签页顶部输入框非空时切换为按匹配度排序的**扁平结果列表**（每行显示文件名与所在目录提示）：文件名完全匹配 > 文件名前缀 > 文件名包含 > 路径包含 > 路径子序列模糊匹配（如 `srcmain` 命中 `crates/app/src/main.rs`），同级按路径长度与字典序。按 `Enter` 打开结果中的第一个文件（输入为空时只提示、不擅自打开），随后清空筛选恢复目录树并把游标定位到该文件；`Esc` 清空筛选并恢复目录树；打开文件时自动展开其祖先目录，清空筛选后树中能直接定位到该文件。输入框右侧的 `仅改动 N` 开关只显示有变更标记的文件（筛选时仅保留有变更的匹配结果）；开启时自动展开包含变更文件的目录，目录仍可手动折叠。`Ctrl+P` 或在命令面板选择「快速打开文件」会切到「文件」标签页、清空筛选与「仅改动」并聚焦筛选框；命令面板另有「文件树（文件标签页）」「以阅读视图查看当前文件」「切换 Blame 显示（阅读视图）」等入口。
- **阅读视图**：点击文件树中的任意文件（无论是否变更）在中间区域打开只读阅读视图：行号栏 + 语法高亮（与 Diff 相同的视口懒加载：打开即显示代码，语法颜色在后台按可视区补齐）+ 横向滚动（`Shift+滚轮`）。每个文件独立记住上次离开时的视口顶部行，切换文件或关闭后重新打开会恢复阅读位置；静默重载（`F5` / 主题切换）后同样保持当前阅读位置。内容优先取工作区文件（原始编码解码，GBK / UTF-16 / CRLF 等无损失显示）；工作区文件已删除时回退显示 HEAD 版本并在标题栏注明「工作区已删除，显示 HEAD 版本」；二进制 / 超限 / 读取失败显示明确提示。标题栏显示路径、变更徽标、编码 / EOL / 行数。
- **模式按钮**：`阅读`（默认）与 `Blame` 切换（`Esc` 或 `关闭` 退出阅读视图）；`查看差异`（仅已变更文件且存在状态条目）切到「更改」标签页并打开该文件的 Diff；`历史` 切到「历史」标签页并加载该文件的提交历史；`复制路径` 把仓库相对路径写入剪贴板（命令面板也有「复制当前阅读文件路径」）；`关闭` 关闭阅读视图（回到 Diff）。切换标签页不会丢失已打开的阅读文件（回到「文件」标签页时恢复，并把文件树游标定位到该文件）。阅读区右侧显示细滚动指示条，长文件滚动时提示当前位置与可见比例。
- **Blame**：`Blame` 模式下左侧显示逐行归属——提交短 ID（7 位）、作者、日期（UTC `YYYY-MM-DD`），连续同一提交只在首行标注并以交替底色分组；未提交的本地改动显示红色「未提交」；左键点击某行会在状态栏显示该行的提交短 ID · 作者 · 提交摘要（未提交行显示「未提交的本地改动」）。**右键点击 Blame 列**打开提交操作菜单：「查看提交记录与变更（历史）」加载该提交的真实元数据并在「历史」标签页选中（左侧显示提交详情与变更文件列表，可继续点击文件看 Diff）；「查看本文件在该提交中的 Diff」直接打开当前文件在该提交相对其父提交的差异；「复制完整提交 ID」把 40 位哈希写入剪贴板（`Esc` 或点击空白处关闭菜单）。Blame 结果按文件缓存在内存中（**最多保留最近查看的 20 个文件**，超出按 LRU 淘汰最久未用的文件；`F5` / 打开新仓库时清空），切回文件或再次切换 Blame 即时显示；短 ID 直接取提交 SHA 前 7 位，不再逐提交调用 gix 解析对象（大仓库实测约 3.4 s → 0.3 s）。数据由 `rw-git-backend` 执行只读 `git blame -M --porcelain -- <path>`（工作区内容；工作区文件缺失回退 `HEAD` 版本）并经 `rw-service::RepoHandle::blame_file` 提供，右键菜单真实元数据经 `RepoHandle::commit_info` 读取；未跟踪 / 非文本文件给出明确失败提示。
- **行选择与复制**：点击行选中高亮；`Shift+点击` 或按住拖动扩展连续行选区；`Ctrl+C` 复制选中行（以换行连接），状态栏提示「已复制 N 行代码」。
- **查找 / 跳转行**：阅读视图同样响应 `Ctrl+F`（输入时即时重新扫描并高亮全部命中、跳到首个命中；再次打开查找栏会预填上次查询并全选；`Enter` / `F3` 下一个，`Shift+F3` 上一个，状态栏显示 `当前/总数`）与 `Ctrl+G` 跳转行；`Ctrl+2` 聚焦当前中间视图（Diff 或阅读视图）。阅读模式下状态栏显示当前文件名、行数、编码 / EOL 与「阅读 / Blame」模式。
- **文件树对应的只读 Git 接口**：`RepoHandle::head_tree_paths`（轻量遍历 HEAD 树，不读 blob；unborn 返回空）与 `RepoHandle::blame_file`；仓库 `F5` 刷新会重建文件树并保留展开状态、筛选文本与当前打开的文件：阅读视图静默重读该文件并恢复视口顶部行与语法主题（无论当前停留在哪个标签页），不切换标签页也不覆盖「已刷新仓库」提示；Blame 模式下同时重新加载 Blame；当前 Diff 在离开「文件」标签页或关闭阅读视图时再重载为最新内容。

### Review 面板与批注（会话模式）

- **数据流**：进入会话或每次批注 / 评估 / 决策 / 审批 / 重定位变更后，在后台通过 `rw-service` 读取会话批注、`relations()` 与审批状态，按当前对比涉及的版本谱系（对比版本侧及其祖先轮次，保证历史轮次与失效批注仍可见）过滤后组装为 `ReviewPanelData` 推送到面板；批注作者 / 决策 / 审批身份为启动时解析的人工身份。
- **添加批注**：
  - 在 Diff 中悬停代码行点击 `添加批注`（或拖选一段行范围后点击）：右侧 Review 面板自动展开并滚动到新建批注编辑器，带入文件、当前对比侧对应的代码侧（Original / Version）与行范围/选中文本；点击 `创建批注` 后经 `rw-service` 在对应快照上计算锚点并保存。HEAD / 暂存区 / 当前工作区对比侧不支持行锚点（状态栏明确提示）。
  - 审阅工具条 `文件批注`：为当前文件创建文件级批注；`全局批注`：创建全局 Review 意见。批注需归属当前对比中的版本。
- **查看批注**：被批注覆盖的行在 Diff 行号栏显示标记；悬停这些行点击 `查看批注` 会在 Review 面板中选中对应批注（并自动展开面板）。
- **编辑 / 删除 / 回复**：在批注详情中直接操作（编辑保留在批注内；删除经服务层执行，已解决批注需先重新打开；回复只追加对话）。
- **AI 技术评估导入**：点击编辑器的 `请求 AI 评估` 或审阅工具条 `导入 AI 评估`，通过 GPUI 文件对话框选择 `rw.assessment/0.1` JSON 文件；服务层严格解析并校验（证据文件/行号、结论必备字段、伪造测试声明等）。校验报告显示在面板提示条与状态栏：硬错误阻止导入；仅有警告时评估保存并在 AI 评估详情下显示校验警告（例如 `inference_in_evidence`）。本轮不内置模型，评估只来自外部 Agent 文件协议或演示数据中明确标注的演示来源。
- **人工决策**：面板按批注状态机启用 `接受 AI 建议` / `坚持原始批注（Override，需填写指令并逐条确认风险）` / `要求进一步解释` / `修改批注` / `暂不处理`，经 `rw-service::record_decision` 持久化；AI 评估、人工决策、实现状态与最终审批四条状态轴分开显示。
- **最终审批**：审批阶段条补齐人工推进步骤（`标记 AI 评估完成` → `标记修改已实现` → `标记验证已完成` → `开始人工审查`）；进入人工审查后，可在 Review 面板底部「最终审批（人工）」点击 `批准此版本` 或 `请求修改`（已批准时同一意图映射为撤销批准）。审批绝不会自动完成，所有转换以当前人工身份经 `rw-service::update_approval` 持久化。
- **证据导航**：点击 AI 评估中的证据链接会在当前对比中打开目标文件并把 Diff 滚动到目标行（当前文件未打开时加载完成后再定位）。
- **版本轮次切换重定位**：当对比右侧切换为同一版本谱系的更新轮次（例如 `A → A2`，包括回收物化目录新建下一轮后自动切换）时，后台调用 `relocate_annotations`：`Moved` 更新锚点，`Ambiguous` / `Stale` 标记失效且不改写锚点；结果计数显示在面板提示条与状态栏，失效批注保留可见并在列表与详情显示警告（不自动重新绑定）。
- 面板底部 `导出 Review 包` / `导入结果` 按钮与顶栏「Agent 协作」操作条共用同一导出对话框 / 导入流程。

### 完整使用流程（端到端 Review 循环）

1. **打开仓库 → 新建会话**：`Ctrl+Shift+O` 选择仓库（或 `review-workbench.exe <目录>`）；顶栏 `会话 ▾` → `新建会话` 输入标题创建 Session（后台捕获 HEAD / 暂存区 / 工作区为 Original 基准快照）。
2. **版本与批注**：在版本栏创建 `版本 A`（可多轮 `A2/A3`，或创建方案 `B`）。在 `Original ↔ 版本 A` 对比中浏览 Diff、接受 / 拒绝变更块，点击行悬停操作条或审阅工具条添加批注；可在 Review 面板导入外部 Agent 的 `rw.assessment/0.1` 评估 JSON 并作出人工决策（接受 AI / Override / 要求重新评估 / 暂不处理）。
3. **导出 Review 包（交给外部 Agent）**：通过顶栏 `导出 Review 包`、Review 面板按钮或命令面板（`Ctrl+Shift+P` → `导出 Review 包`）打开对话框：
   - 选择包类型（`修改任务` / `评估请求`）与源版本；
   - 修改任务确认下一步后自动创建下一轮占位目标版本（例如 `版本 A2 → 版本 A3`），并生成修改计划；对话框列出计划任务，人工点击 `确认修改计划并导出`（或按 `Enter`）；
   - 完成后显示包目录（`<data-dir>\packages\pkg-…`）、完整 Agent Prompt，并提供 `复制 Prompt`（复制到剪贴板）与 `打开目录`。外部 Agent 只可修改占位目标版本的物化目录（`<data-dir>\versions\<session>\<label>\`），并把结果写到包目录的 `results/agent-result.json`。
4. **导入 Agent 结果**：点击 `导入 Agent 结果`，选择 `agent-result.json`；工作台经 `rw-service::import_agent_result` 校验包 / 结果 / 测试记录 / 评估并更新占位目标版本与批注实现状态，随后显示导入摘要（新版本轮次、修改 / 删除文件、实现状态更新、AI 评估、测试记录——其中未执行或无命令 / 退出码的测试以「未执行（已标记）」突出显示——警告、未解决事项；重复导入给出幂等提示且不重复应用），并自动刷新版本栏与 Review 面板。导入后诊断到新轮次时批注会按重定位规则更新或标记失效。
5. **人工审查与批准**：继续在 Review 面板处理批注；在审批阶段条依次推进到「人工审查中」，在最终审批区点击 `批准此版本`（批准必须由人工执行，且只对当前版本的明确版本号生效）。
6. **应用到工作区**：打开 `应用到工作区`（顶栏按钮或命令面板）。选择目标版本与范围：
   - `整个版本`：该版本相对 Original 的全部文件变更；
   - `选中文件`：左侧变更文件列表中勾选的文件（每行左侧复选框，已选数量显示在列表上方与范围按钮中）；
   - `已接受的变更块`：在 `Original ↔ 版本` 对比中标记为「接受」的变更块（切换文件后仍按版本保留）。
   对话框在后台调用 `plan_apply` 生成执行预览：逐文件列出操作、预检结论（`OK` / `外部修改` / `冲突` / `只读` / `占用` / `非法路径` / `父路径为文件` / `IO 错误`）与说明，并显示写入 / 删除文件数、写入字节数与预检汇总。审批未通过时说明当前状态与缺少的步骤，并提供 `打开审批面板` 直接切到该版本的 Review 审批区。只有**已人工批准该版本**且**预检全部通过**时 `执行应用` 才可用。
7. **执行结果与 Apply 历史**：执行成功后展示历史行号、事务状态与写入 / 删除文件列表（版本芯片显示 `✓`）。在 `Apply 历史` 中可查看全部历史事务；点击 `撤销` 需二次确认，`undo_apply` 会校验每个文件当前哈希仍等于 Apply 后的内容（存在外部修改时拒绝撤销且不写任何文件），成功后恢复原文件并显示恢复文件列表。整个流程绝不执行 git commit / push / reset / checkout。
8. **命令面板与帮助**：任意时刻按 `Ctrl+Shift+P` 打开命令面板，输入中文或英文关键词模糊过滤全部动作（如 `导出`、`apply`、`字号`、`查找`、`帮助`），↑↓ 选择、Enter 执行、Esc 关闭；按 `F1` 打开帮助覆盖层查看完整流程与真实键位表。

### Agent 协作与 Apply（会话模式）

- **导出对话框阶段**：配置（包类型 / 源版本，修改任务说明会明确提示自动创建下一轮占位目标版本并先确认修改计划）→ 生成占位版本与计划（后台 `create_version` + `build_plan`）→ 修改计划确认（任务列表：动作 / 批注短 ID / 说明；空计划会明确警告源版本尚无人工决策推导出的任务）→ 导出（`confirm_plan` + `export_package`）→ 完成（包 ID / 目录 / 来源与目标 / Prompt 全文可滚动查看 / `复制 Prompt` / `打开目录`）。`Esc` 关闭，`Enter` 触发当前阶段主操作。
- **导入摘要**：服务层错误（协议 / 清单 / 目标目录 / 评估校验失败）弹出明确红色错误对话框且不修改数据；成功摘要包含新版本轮次与文件变更、实现状态更新、AI 评估、测试记录（未执行测试标黄并注明「未实际执行，已标记（不计为通过）」）、警告与未解决事项；重复导入显示黄色幂等提示与已存储的测试记录。
- **Apply 预览与门禁**：预览在后台执行（`plan_apply` + `get_approval`），不写用户工作区；切换版本 / 范围会重新生成预览；「选中文件」未勾选或「已接受的变更块」为空时直接给出中文说明而不调用服务层。预检存在阻塞、无变更、审批未批准该版本或正在执行时 `执行应用` 禁用；界面明确说明缺少的是审批阶段（草稿 / AI 评估已完成 / …）还是批准了其他版本。
- **执行与撤销**：执行经 `execute_apply_preview` 在后台事务写入（服务层再次校验批准版本与批准人；`rw-apply` 负责 journal / 备份 / 失败回滚 / 元数据保留），结果仅在 generation 与会话纪元匹配时落到界面；成功后版本标记为已应用。历史撤销二次确认后调用 `undo_apply`，错误（如 `UndoConflict`）以红色提示显示并保留历史视图。
- **日志**：导出 / 导入 / Apply 预览、执行、历史加载、撤销与所有过期结果丢弃均以 `target=workbench` 写入日志。

### 快捷键

工作台（上下文 `Workbench`）：

| 按键 | 功能 |
|---|---|
| `Ctrl+Q` | 退出应用 |
| `Ctrl+O` | 选择两个文件进行比较（GPUI 内置文件选择对话框） |
| `Ctrl+Shift+O` | 选择 Git 仓库目录并打开仓库模式 |
| `F5` | 刷新（仓库重新扫描并刷新当前 Diff；比较模式重新加载来源） |
| `Ctrl+B` | 折叠 / 展开左侧面板 |
| `Ctrl+Alt+R` | 收起 / 展开右侧 Review 面板（会话模式） |
| `Ctrl+Shift+P` | 打开 / 关闭命令面板（模糊过滤全部动作） |
| `Ctrl+P` | 快速打开文件（仓库模式：切到「文件」标签页、清空筛选并聚焦输入框，文件名优先 + 路径模糊匹配，回车打开首个） |
| `Ctrl+,` | 打开 / 关闭设置（主题 / 强调色 / 代码字体 / 字号） |
| `F1` | 打开帮助覆盖层（键位表与完整工作流程） |
| `Ctrl+1` / `Ctrl+2` | 聚焦左侧面板 / Diff 视图 |
| `Ctrl+F` | 打开查找输入栏（输入即实时高亮全部命中并跳到首个命中；查询转发到当前 Diff 或阅读视图；`Enter` 跳到下一个匹配） |
| `F3` / `Shift+F3` | 跳到下一个 / 上一个查找命中 |
| `Ctrl+G` | 打开“跳转到行”输入栏，`Enter` 调用 `DiffView::scroll_to_line` 按当前显示模式把 Diff 滚动到该行 |
| `Esc` | 关闭最上层覆盖层（命令面板 / 帮助 / 导出 / 导入摘要 / Apply 预览或历史）；否则关闭输入栏并把焦点还给 Diff 视图 |
| `Ctrl+=` / `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Diff 字号增大 / 减小 / 恢复默认（13 px；范围 9..=32 px，模型跨 clear 保留字号） |

Diff 视图（上下文 `DiffView`，需先点击 Diff 区域或按 `Ctrl+2` 聚焦）：

| 按键 | 功能 |
|---|---|
| `Alt+Down` / `F7` | 下一个变更块（到最后一个后再按循环回到第一个，并在底部弹出 Toast 提示） |
| `Alt+Up` / `Shift+F7` | 上一个变更块（到第一个后再按循环回到最后一个，并在底部弹出 Toast 提示） |
| `Ctrl+Alt+U` | 在双栏 / 独立 / Unified 之间切换（Unified 与上次分栏模式互切） |
| `Ctrl+Alt+S` | 在同步滚动（双栏）与独立滚动之间切换 |
| `Ctrl+Alt+W` | 切换空白字符显示（空格 `·`、制表符 `→`） |
| `Ctrl+Alt+I` | 循环行内高亮模式 Word → Char → Off（触发后台重算） |
| `Ctrl+Alt+E` | 切换忽略空白（触发后台重算） |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做变更块决策（仅内存） |
| `Ctrl+C` | 复制选区（单行或多行块） |
| `Ctrl+Shift+C` | 复制选区或悬停行的位置标记 `path:line` |
| `Ctrl+A` / `Esc` | 选中当前侧全部行 / 清除选区 |

鼠标：点击 / 拖动 / `Shift+点击` 选择单行或多行代码块；悬停行显示操作条（按悬停的左右半行与选区动态变化）；**行右键**打开上下文菜单（复制选区 / 此行、复制位置、复制 Markdown 链接、在 VS Code 中打开、选中整个变更块、接受 / 拒绝此变更块、添加批注）；DiffView 标题栏按钮可切换模式、选项与变更块决策；滚轮垂直滚动，`Shift+滚轮` / 水平滚轮横向滚动（行号栏固定）。

阅读视图（上下文 `FileView`，需先打开文件或点击阅读区聚焦）：

| 按键 | 功能 |
|---|---|
| `↑` / `↓` | 向上 / 向下滚动一行 |
| `PageUp` / `PageDown`、`Shift+Space` / `Space` | 向上 / 向下翻一页（保留一行重叠） |
| `Home` / `End` | 跳到文件顶部 / 底部 |
| `Ctrl+C` | 复制选中的行到剪贴板 |
| `Esc` | 关闭阅读视图（回到 Diff） |
| `Ctrl+F` / `F3` / `Shift+F3` / `Ctrl+G` | 查找 / 下一个命中 / 上一个命中 / 跳转行（由宿主输入栏转发） |

命令面板与对话框：

| 按键 | 功能 |
|---|---|
| `↑` / `↓` | 在命令面板的过滤结果中循环选择上一条 / 下一条命令 |
| `Enter` | 命令面板中执行选中命令；导出 Review 包对话框中执行当前阶段主操作（配置 → 生成计划，确认计划 → 确认并导出） |
| `Esc` | 关闭命令面板 / 帮助覆盖层 / 导出对话框 / 导入摘要 / Apply 预览或历史（按最上层优先） |
| 鼠标 | 覆盖层中点击按钮 / 命令面板行；点击左侧变更文件行左侧复选框切换 Apply「选中文件」勾选（点击行本身仍打开 Diff） |

### 状态栏

从左到右：当前文件、增删改统计与变更块数量、`L: 编码 EOL`、`R: 编码 EOL`、`EOL: 已忽略（两侧换行形式不同）`（仅触发时）、缩放比例 `Scale 0.00`（每帧读取，因此跨显示器移动后立即更新）、`GPU: ...`（GPUI 暴露时）、`任务: ...`（空闲 / 建会话 / 计算 Diff 与语法高亮… / 扫描仓库… 等后台任务状态）、`启动恢复: ...`（确有恢复动作时）；右侧为最后一条消息（选区摘要、复制结果、查找结果、批注提示、会话 / 版本操作结果、错误等）。

### 日志

- 同时输出到 **stderr** 与 **`<data-dir>\logs\workbench.log`**（默认 `<data-dir>` = `%LOCALAPPDATA%\ReviewWorkbench`，可用 `--data-dir` 覆盖）。
- 日志级别由环境变量 `RUST_LOG` 控制，默认 `info`（例如 `$env:RUST_LOG = "debug"`）。
- 日志桥接 GPUI 使用的 `log`，因此会捕获 `Using GPU: ...`、`Created device with Direct3D 11.x feature level` 等 GPUI 日志行。
- 关键事件（启动模式、数据目录与人工身份、启动恢复报告、服务就绪、会话 / 版本操作、对比切换、Diff 开始 / 完成 / 失败 / 过期结果丢弃、文件选择、提交选择、批注创建 / 编辑 / 删除 / 回复 / 决策 / 选中 / 查看、评估导入与校验报告、审批转换、证据定位、批注重定位结果、过期结果丢弃、Hunk 决策、字号、查找与跳转行、命令面板与帮助、导出 Review 包（包类型 / 占位目标版本 / 计划任务数 / 包目录 / Prompt 行数）、导入 Agent 结果（重复与否 / 版本 / 警告数）、Apply 预览（文件数 / 阻塞数 / 审批是否就绪）、执行、历史与撤销）均带 `target=workbench` 写入日志。
- **可选的帧时间统计**：设置 `$env:RW_FRAME_STATS = "1"` 后，应用用 `on_next_frame` 连续采样相邻帧间隔，并按窗口（120 帧或约 2 秒）写入 `frame stats: window=... frames=... avg_ms=... p50_ms=... p95_ms=... p99_ms=... max_ms=... over33ms=... over100ms=...`；超过 100 ms 的单帧立即记 `slow frame`；首个 Diff 进入渲染时记 `first diff rendered: render_elapsed_ms=...`。未设置时零行为变化（不注册帧回调、不写额外日志），仅用于性能基准（见 `docs/reports/performance.md`、`tools/perf/`）；启用后即使空闲也会按刷新率持续出帧。
- Release 构建是 Windows GUI 子系统，没有控制台窗口；查看日志请阅读日志文件，或使用 debug 构建。

---

## 故障排查

**窗口无法创建或显示异常（DirectComposition 问题）**

GPUI 在 Windows 上默认使用 Direct3D 11 + DirectComposition 上屏。遇到驱动 / 合成器兼容问题时，可关闭 DirectComposition，回退到 HWND swap chain：

```powershell
$env:GPUI_DISABLE_DIRECT_COMPOSITION = "1"
.\target\release\review-workbench.exe
```

**构建失败：找不到 `fxc.exe` / shader 编译失败**

`gpui_renderer_d3d11` 的构建脚本需要 Windows SDK 中的 `fxc.exe`。解决方法：

1. 安装 Visual Studio Installer 中的 Windows 10/11 SDK（或单独安装 Windows SDK）；
2. 或显式指定路径（先找到本机的 `fxc.exe`）：

   ```powershell
   Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Recurse -Filter fxc.exe | Select-Object -ExpandProperty FullName
   $env:GPUI_FXC_PATH = "C:\Program Files (x86)\Windows Kits\10\bin\10.0.18362.0\x64\fxc.exe"
   cargo build --release
   ```

**编译器 / 链接器找不到或选错 MSVC 工具集**

确认已安装“使用 C++ 的桌面开发”工作负载。机器上有多套 MSVC 工具集时，按上文设置 `VCToolsVersion` 固定版本。

**应用无输出 / 想查看更多日志**

Release 构建不弹控制台是预期行为（Windows GUI 子系统）。设置 `$env:RUST_LOG = "debug"` 后运行，查看 `%LOCALAPPDATA%\ReviewWorkbench\logs\workbench.log`；或使用 debug 构建在控制台观察 stderr。

**构建时出现 `Blocking waiting for file lock`**

另一个 cargo 进程（或其他并行构建）正在使用同一 target 目录，等待其完成即可；不要删除锁文件。

**中文显示或输入**

文本显示依赖 DirectWrite 系统字体回退（如 Microsoft YaHei UI）；查找输入框支持中文字符与 emoji（跳转行输入只接受数字）。中文 IME 组合输入属于人工验收项（自动化的 `SendInput` Unicode 文本输入见验收脚本与 `docs/PROGRESS.md`）。

---

## 文档索引

| 文档 | 内容 |
|---|---|
| [docs/spec/ai-code-review-workbench-v2.0.md](docs/spec/ai-code-review-workbench-v2.0.md) | 需求规格 V2.0（产品的最高依据） |
| [docs/ROADMAP.md](docs/ROADMAP.md) | 分阶段路线图、Phase 0 清单与各阶段退出标准 |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Crate 职责、依赖规则、线程模型、Phase 0 落地结构与测试策略 |
| [docs/TECH-STACK.md](docs/TECH-STACK.md) | 写给 C++ 客户端程序员的技术栈说明：Cargo/Rust 心智映射、当前技术链路、三方库（star/地址/简介/C++ 类比）、官方与系统组件、我们原创的部分与最大价值、优缺点与替代选型、下一步判断参考 |
| [docs/DECISIONS.md](docs/DECISIONS.md) | 技术决策记录（D-001–D-019）与待用户决定的问题 |
| [docs/PROGRESS.md](docs/PROGRESS.md) | 阶段进度、测试记录、截图与性能数据（验收流程写入） |
| [docs/AI-REVIEW-POLICY.md](docs/AI-REVIEW-POLICY.md) | AI 技术评估与人工协商规范（草案 v0.1，Phase 5 定稿） |
| [docs/AGENT-PROTOCOL.md](docs/AGENT-PROTOCOL.md) | Agent 无关的文件协议：Review Package / Assessment / ModificationPlan / AgentResult（草案 v0.1，Phase 6 定稿） |
| [docs/AI-WORKFLOW.md](docs/AI-WORKFLOW.md) | AI 工作流与审查交互设计（草案 v0.2）：阶段一 / 阶段二分工、设计思路、角色与状态模型、端到端交互流程、界面交互、多轮延续、当前实现差异与待确认问题 |
| [docs/reports/phase0-windows11-validation.md](docs/reports/phase0-windows11-validation.md) | Phase 0 Windows 11 技术验证报告（验收流程写入） |
| [docs/reports/performance.md](docs/reports/performance.md) | 性能基准报告（引擎 / 服务 / UI 帧时间，统一测试阶段） |
| [docs/research/01-gpui-windows.md](docs/research/01-gpui-windows.md) | GPUI 0.3.0 在 Windows 11 上的技术验证 |
| [docs/research/02-gpui-kit.md](docs/research/02-gpui-kit.md) | GPUI Kit 1.0.0 在 Windows 11 上的技术验证 |
| [docs/research/03-lenz.md](docs/research/03-lenz.md) | Lenz（双栏 Diff UI / 代码渲染 / 行级交互）调研 |
| [docs/research/04-diffie-rs.md](docs/research/04-diffie-rs.md) | diffie-rs（批注锚点 / Agent 协作）调研 |
| [docs/research/05-diff-highlight-libs.md](docs/research/05-diff-highlight-libs.md) | Diff 与语法高亮库调研（imara-diff / similar / syntect） |
| [docs/research/06-gix-sqlite-fs.md](docs/research/06-gix-sqlite-fs.md) | gix 0.91、Snapshot Store、SQLite、C 工具链与 Windows 文件语义 |
| [docs/research/07-cross-check.md](docs/research/07-cross-check.md) | Phase 0 技术验证的对抗性交叉复核 |
| [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) | 第三方依赖许可证声明与合规义务 |

## 许可证

第三方依赖的许可证与合规义务见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。本项目使用 [MIT License](LICENSE) 开源（见 [docs/DECISIONS.md](docs/DECISIONS.md) O-4：已确定）。
