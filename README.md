# AI Code Review Workbench

Windows 11 原生 AI 代码审查工作台。

**产品定位（spec §1）**：AI Code Review Workbench 是一个用 Rust 编写的原生 Windows 11 桌面应用，定位为**面向 AI 编程工作流的交互式代码 Diff、版本对比、人工批注、AI 技术评估和协同 Review 工作台**。人工负责提出问题、表达意图、审查结果和最终决策；AI 负责理解代码、分析批注合理性、提出技术意见、修改代码和验证结果。人工批注不是强制执行的命令，而是需要经过 AI 技术评估的 Review 意见：AI 可以接受、部分接受、质疑或驳回，但必须给出充分的技术依据；最终代码是否通过仍由人工决定，所有最终落地操作都必须经过人工批准。产品不是简单的批注执行器，而是一个 AI 与人工共同参与的代码审查系统。

当前阶段：**Phase 0（Windows 技术验证）**。Phase 1–7（Diff Viewer、Git 集成、Review Session、批注系统、AI 技术评估、AI 修改闭环、Apply）尚未开始，详见 [docs/ROADMAP.md](docs/ROADMAP.md)。

---

## 当前状态：Phase 0

Phase 0 的目标是在 Windows 11 上验证技术路线（Rust + GPUI / GPUI Kit + Direct3D 11）并交付一个可运行的原生双栏代码查看窗口，**不使用 WebView、CEF 或 Electron**。本阶段交付 `review-workbench.exe`：

- 原生 GPUI 窗口（GPUI 0.3.0，经 GPUI Kit 1.0.0 使用），深色主题，高 DPI（PerMonitorV2）；
- 左右两个**独立**的虚拟化代码面板（各自独立滚动、光标、焦点），支持 10 万行演示文档；
- 文本解码流水线（BOM 优先、严格 UTF-8、chardetng 猜测、二进制识别、编码 / BOM / EOL 标注）；
- 键盘与鼠标交互：焦点切换、光标移动、翻页、跳转行、查找（含中文与 emoji）、字号调整、打开文件、独立滚动与长行横向滚动；
- 日志（stderr + 日志文件，捕获 GPUI 的 GPU 日志）与状态栏（焦点面板、行列、编码、EOL、字号、缩放比例、GPU 适配器、最后一条消息）；
- 质量门禁脚本与真实 Win32 输入驱动的验收证据采集脚本。

**尚未包含**（后续阶段）：双栏 Diff 与行内差异、同步滚动、语法高亮、Git 集成、多版本与快照、批注、AI 评估、Agent 文件协议、Apply。Phase 0 的两个面板**不联动滚动**，同步滚动属于 Phase 1。

实现进度、测试记录与验收证据见 [docs/PROGRESS.md](docs/PROGRESS.md) 和 [docs/reports/phase0-windows11-validation.md](docs/reports/phase0-windows11-validation.md)（由 Phase 0 验收流程写入）。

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
│   ├── app/                    rw-app：可执行文件 review-workbench（窗口、快捷键、应用服务层）
│   ├── ui-diff/                rw-ui-diff：代码面板（Phase 0）、双栏 Diff Viewer（Phase 1）
│   ├── ui-review/              rw-ui-review：Review Panel（Phase 4–5）
│   ├── core/                   rw-core：领域模型与四条状态轴（Phase 3–5）
│   ├── diff-engine/            rw-diff-engine：文本解码（Phase 0）、Diff 引擎（Phase 1）
│   ├── git-backend/            rw-git-backend：基于 gix 的只读 Git 服务层（Phase 2）
│   ├── annotation/             rw-annotation：锚点、重定位、Stale（Phase 4）
│   ├── ai-review/              rw-ai-review：评估模型、证据、冲突检测（Phase 5）
│   ├── agent-bridge/           rw-agent-bridge：Review Package 导出 / Agent Result 导入（Phase 6）
│   └── persistence/            rw-persistence：SQLite 与私有快照库（Phase 3–4）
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

**首次构建耗时**：需要编译约 400 个 crate（正常依赖图 373 个第三方包，另含构建依赖）；在 i7-10700 上约 **7 分钟（debug）/ 5 分钟（release）**。之后的增量构建很快（workspace 将依赖 crate 以 `opt-level = 2` 预编译并关闭调试信息，见 `Cargo.toml` 的 `[profile.dev.package."*"]`）。构建期间看到 `Blocking waiting for file lock` 属于 cargo 等锁，属正常现象。依赖从配置的 crates 镜像（rsproxy）下载，版本由 `Cargo.lock` 锁定。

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

Debug 构建保留控制台，便于直接观察日志：

```powershell
cargo build
.\target\debug\review-workbench.exe
```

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

---

## 使用说明（Phase 0 功能契约）

### 命令行

```text
review-workbench.exe [--demo-lines <N>] [LEFT_FILE] [RIGHT_FILE]
review-workbench.exe --help
```

| 调用方式 | 行为 |
|---|---|
| 不带文件参数 | 打开内置示例对（Original / Version A 的一对 Rust 示例文件，含中文注释），通过与真实文件**相同的文本解码流水线**读取 |
| 只给一个文件 `LEFT_FILE` | 左侧面板加载该文件；右侧面板显示空状态提示 `Ctrl+O 打开文件` |
| 两个文件 `LEFT_FILE RIGHT_FILE` | 左右面板分别加载两个文件（各自独立解码、独立滚动） |
| `--demo-lines <N>` | 两个面板各获得 N 行生成文档（`N` 取值 `1..=1000000`）。两份文档略有差异，含中文与 emoji 行，且每 1000 行有一条约 3000 字符的超长行；生成与解码在 UI 线程之外执行，用于验证虚拟化（例如 `--demo-lines 100000`） |
| `--help` | 打印命令行用法后退出 |

### 窗口与布局

- 窗口 1400x900、居中显示，标题 `AI Code Review Workbench`，使用 GPUI Kit 深色主题；关闭窗口即退出应用。
- **顶栏**：应用名、`Phase 0 技术验证` 标记、左侧与右侧文件名。
- **中间区域**：可拖动分隔条（resizable split）的左右两个代码面板（LEFT / RIGHT）。
- **输入栏**：默认隐藏，仅在 `Ctrl+G`（跳转行）或 `Ctrl+F`（查找）时显示。
- **状态栏**：位于底部，见下文。

每个代码面板包含：

- 头部：文件名、编码标签与 BOM 标记、EOL 风格（LF / CRLF / CR / 混合）、行数；当编码由 chardetng 猜测得到时显示 **“猜测编码”** 徽标。
- 虚拟化行列表：右侧对齐的行号栏（gutter）与等宽字体代码文本（首选 `Cascadia Mono`，回退 `Consolas`，中文由 DirectWrite 系统字体回退显示）；只渲染可见行，支持大量行数。
- 光标行高亮、鼠标悬停行高亮、当前焦点面板的焦点框、查找匹配高亮（当前匹配更醒目）。
- 状态视图：空状态（右侧未加载文件时显示 `Ctrl+O 打开文件`）、加载状态、错误状态（二进制文件、IO 错误、文件过大）。
- **滚动**：Phase 0 中两个面板**独立滚动**（同步滚动在 Phase 1 实现）。鼠标滚轮滚动鼠标所在的面板；`Shift+滚轮` 与水平滚轮（以及触摸板水平滚动）横向滚动画面的长行，行号栏保持固定；点击某一行会聚焦该面板并把光标移到该行。

### 快捷键

| 按键 | 功能 |
|---|---|
| `Ctrl+Q` | 退出应用 |
| `Ctrl+1` / `Ctrl+2` | 聚焦左侧 / 右侧代码面板 |
| `F6` | 在左右面板间切换焦点 |
| `Up` / `Down` | 光标上移 / 下移一行 |
| `PageUp` / `PageDown` | 向上 / 向下翻页 |
| `Ctrl+Home` / `Ctrl+End` | 跳到第一行 / 最后一行 |
| `Ctrl+G` | 打开输入栏进行“跳转行”：只接受数字，`Enter` 在当前焦点面板跳转；无效输入在状态栏显示提示 |
| `Ctrl+F` | 打开输入栏进行“查找”：可输入任意文本（含中文与 emoji）；`Enter` 或 `F3` 跳到下一个匹配，`Shift+F3` 跳到上一个匹配；状态栏显示当前匹配位置 `i/N` |
| `Esc` | 关闭输入栏并把焦点还给代码面板 |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 字号增大 / 减小 / 重置（范围 9–32 px，默认 13 px） |
| `Ctrl+O` | 打开系统原生文件选择对话框，把选中的文件加载到当前焦点面板 |

### 状态栏

从左到右显示：当前焦点面板（LEFT / RIGHT）、光标行号 / 总行数、编码、EOL 风格、字号、缩放比例 `scale factor`（每次渲染都更新，因此把窗口拖到另一块显示器后会显示新值）、GPU 适配器名称（GPUI 暴露时显示）、最后一条消息（查找结果、错误等）。

### 日志

- 同时输出到 **stderr** 与 **`%LOCALAPPDATA%\ReviewWorkbench\logs\workbench.log`**。
- 日志级别由环境变量 `RUST_LOG` 控制，默认 `info`（例如 `$env:RUST_LOG = "debug"`）。
- 日志桥接 GPUI 使用的 `log`，因此会捕获 `Using GPU: ...`、`Created device with Direct3D 11.x feature level` 等 GPUI 日志行。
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
| [docs/DECISIONS.md](docs/DECISIONS.md) | 技术决策记录（D-001–D-019）与待用户决定的问题 |
| [docs/PROGRESS.md](docs/PROGRESS.md) | 阶段进度、测试记录、截图与性能数据（验收流程写入） |
| [docs/AI-REVIEW-POLICY.md](docs/AI-REVIEW-POLICY.md) | AI 技术评估与人工协商规范（草案 v0.1，Phase 5 定稿） |
| [docs/AGENT-PROTOCOL.md](docs/AGENT-PROTOCOL.md) | Agent 无关的文件协议：Review Package / Assessment / ModificationPlan / AgentResult（草案 v0.1，Phase 6 定稿） |
| [docs/reports/phase0-windows11-validation.md](docs/reports/phase0-windows11-validation.md) | Phase 0 Windows 11 技术验证报告（验收流程写入） |
| [docs/research/01-gpui-windows.md](docs/research/01-gpui-windows.md) | GPUI 0.3.0 在 Windows 11 上的技术验证 |
| [docs/research/02-gpui-kit.md](docs/research/02-gpui-kit.md) | GPUI Kit 1.0.0 在 Windows 11 上的技术验证 |
| [docs/research/03-lenz.md](docs/research/03-lenz.md) | Lenz（双栏 Diff UI / 代码渲染 / 行级交互）调研 |
| [docs/research/04-diffie-rs.md](docs/research/04-diffie-rs.md) | diffie-rs（批注锚点 / Agent 协作）调研 |
| [docs/research/05-diff-highlight-libs.md](docs/research/05-diff-highlight-libs.md) | Diff 与语法高亮库调研（imara-diff / similar / syntect） |
| [docs/research/06-gix-sqlite-fs.md](docs/research/06-gix-sqlite-fs.md) | gix 0.91、Snapshot Store、SQLite、C 工具链与 Windows 文件语义 |
| [docs/research/07-cross-check.md](docs/research/07-cross-check.md) | Phase 0 技术验证的对抗性交叉复核 |
| [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) | 第三方依赖许可证声明与合规义务 |

## 许可证

第三方依赖的许可证与合规义务见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。本项目自身的许可证尚未确定（见 [docs/DECISIONS.md](docs/DECISIONS.md) O-4）。
