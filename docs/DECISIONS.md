# 技术决策记录（DECISIONS）

> 维护规则：每条决策给出状态、背景、决策、证据与后果。与 spec 措辞不一致的地方必须在此显式记录（spec §18 第 10 条：不允许偷偷改变技术栈）。
> 状态：**Accepted**（已采纳）/ **Proposed**（建议，待用户确认）/ **Open**（待决）/ **Superseded**（被取代）。
> 证据路径均相对仓库根目录；调研报告见 `docs/research/`。

## 决策索引

| 编号 | 主题 | 状态 | 生效阶段 |
|---|---|---|---|
| D-001 | GUI 基座：GPUI 0.3.0（crates.io）经 GPUI Kit 1.0.0 使用 | Accepted | Phase 0 |
| D-002 | 双栏 Diff Viewer 自研（Lenz 风格），GPUI Kit 只用于外壳组件 | Accepted | Phase 0–1 |
| D-003 | 行级 Diff 使用 gix-imara-diff（imara-diff 的 gitoxide 维护版） | Accepted（暂定，用户可随时改回上游 imara-diff） | Phase 1 |
| D-004 | 行内 Word / Character Diff 使用 similar 3.3.0 | Accepted | Phase 1 |
| D-005 | 语法高亮：syntect 纯 Rust + 视口懒高亮，Phase 1 末评估 tree-sitter | Accepted | Phase 1 |
| D-006 | 文本编码：encoding_rs + chardetng，无损往返 | Accepted | Phase 0 |
| D-007 | Git 后端：gix 0.91，对用户仓库只读 | Accepted | Phase 2 |
| D-008 | 快照与版本隔离：独立私有对象库 + 物化目录（不在用户仓库建 worktree） | Accepted（偏离 spec §4.3 措辞） | Phase 3 |
| D-009 | 持久化：rusqlite bundled + WAL + 单写线程 | Accepted | Phase 3–4 |
| D-010 | Apply 写入事务与元数据保留 | Proposed | Phase 7 |
| D-011 | 异步与取消模型 | Accepted | Phase 0 起 |
| D-012 | Crate 命名：目录按 spec §12，包名 `rw-*` | Accepted | Phase 0 |
| D-013 | 工具链：Rust 1.100.1 固定 + MSVC + Windows SDK | Accepted | Phase 0 |
| D-014 | 代码质量门禁与 lints | Accepted | Phase 0 |
| D-015 | 上游代码复用策略（Lenz / diffie-rs）与许可证 | Accepted | Phase 0 起 |
| D-016 | UI 验证方式：GPUI-free 模型单测 + 真实 Win32 输入驱动 + 截图 | Accepted | Phase 0 |
| D-017 | 高 DPI 策略与验收方式 | Accepted | Phase 0 |
| D-018 | 日志：tracing（桥接 GPUI 的 `log`）+ 日志文件 | Accepted | Phase 0 |
| D-019 | Release 构建为 Windows GUI 子系统 | Accepted | Phase 0 |
| D-020 | 开发节奏：先完成全部框架功能，详细测试统一放到最后 | Accepted（用户 2026-12-15 指示） | 全部阶段 |
| D-021 | 新增 `crates/apply`（`rw-apply`）：唯一写用户工作区的组件 | Accepted | Phase 7（框架先行） |
| D-022 | 新增 `crates/service`（`rw-service`）：与 GPUI 无关的应用服务层 | Accepted | 框架第 2 轮 |

待用户决定的问题见文末「Open 问题」。

---

## D-001 GUI 基座：GPUI 0.3.0（crates.io）经 GPUI Kit 1.0.0 使用

- **状态**：Accepted（Phase 0）
- **背景**：spec §2.2 指定 GPUI / GPUI Kit，§2.2 第 7 条要求 GPUI 先通过 Windows 11 技术验证。可选来源：crates.io 官方 `gpui 0.3.0`、Zed git tag（Lenz 用 v1.29.2，包版本 0.2.2）、社区分支 `gpui-ce`、diffie-rs 使用的 Kit fork。
- **决策**：
  - 只依赖 `gpui-kit = "=1.0.0"`（默认 features），通过其 `pub use ::gpui::*` 使用 GPUI 0.3.0 与 `gpui_platform 0.3.0`；UI crate 根部写 `extern crate gpui_kit as gpui;`，不再直接依赖 `gpui`，避免宏路径与重复版本问题。
  - 精确版本固定 + 提交 `Cargo.lock`；升级 GPUI / Kit 必须重跑 spike 截图回归与 `tools/check.ps1`。
  - 禁止引入 `gpui-webview`、`gpui-shell`、`wry`、`webview2*`、`tao`、CEF、Electron；`tools/check.ps1` 用 `cargo tree -e normal` 校验（spec §2.2 约束 2–5）。
  - 不使用 `gpui-ce`、Zed git tag、diffie-rs 的 Kit fork。
- **证据**：
  - `docs/research/01-gpui-windows.md`：gpui 0.3.0 在本机构建运行；Windows 后端为 Direct3D 11 + DirectComposition（失败时可设 `GPUI_DISABLE_DIRECT_COMPOSITION=1` 回退到 HWND swap chain），文本为 DirectWrite + 系统字体回退；10 万行虚拟列表压力测试约 59 fps（受 vsync 限制）；release 构建 4m43s / 12.6 MB。截图 `spikes/gpui-validate/shot-default.png`。
  - `docs/research/02-gpui-kit.md`：Kit 1.0.0 在本机构建运行；三栏可拖动布局、Tree、Diff、Editor、Textarea、Button 截图 `spikes/gpuikit-validate/shots/`；正常依赖图 373 个包，无任何 WebView / CEF / Electron / tao / gpui-fast。许可证 Apache-2.0（图标 ISC / MIT）。
  - `docs/research/07-cross-check.md`：交叉复核重新构建、运行、截图确认上述结论。
  - 进程实测：窗口 DPI awareness 为 PerMonitorV2；进程加载 `d3d11.dll`、`dxgi.dll`、`dcomp.dll`、`dwrite.dll` 与 NVIDIA 用户态驱动 `nvwgf2umx.dll`（`tools/ui-driver.ps1` 的 `dpi` / `modules` 步骤）。
- **后果**：GPUI 仍是 1.0 之前的版本，API 变化快（0.3.0 已与旧示例不兼容：`gpui_platform::application()`、`TitlebarOptions` 等）。因此业务模型完全不依赖 GPUI 类型（spec §12），GPUI 只出现在 `rw-ui-*` 与 `rw-app`。构建期需要 Windows SDK 的 `fxc.exe`（见 D-013）。

## D-002 双栏 Diff Viewer 自研（Lenz 风格），GPUI Kit 只用于外壳组件

- **状态**：Accepted（Phase 0 代码面板；Phase 1 Diff Viewer）
- **背景**：GPUI Kit 1.0.0 自带成熟的只读 `component::diff::Diff`（约 1.1 万行），但与 spec 对比存在硬缺口：没有独立滚动模式（spec §3.2 第 7 项）、没有 Hunk 接受 / 拒绝 / 撤销（第 13–14 项）、没有 Diff 内搜索 UI（第 8 项）、没有空白字符差异显示 / 忽略空白模式（第 17 项）；只能通过解析 unified patch 文本输入（`DiffFile::new` 为 `pub(crate)`），无法直接使用我们 spec §13 的模型与稳定 Hunk ID，批注锚点所需的「行 ↔ 渲染行」精确映射受其内部实现约束；也没有 Lenz 式两栏之间的连接带。spec §3.1 要求「采用 Lenz 风格的双栏 Diff」。
- **决策**：
  - `rw-ui-diff` 自研 Diff 视图：GPUI 原语（`uniform_list` / 自绘）+ 与 GPUI 无关的视图模型（对齐、滚动模式、填充行、折叠、命中测试）。Phase 1 移植 Lenz 的 `crates/app/src/view.rs` 几何模型与 `crates/gpui` 单栏绘制原语（MIT，保留版权声明），适配 gpui 0.3.0。
  - GPUI Kit 用于外壳：Root、主题、Resizable 分栏、Tree、Tabs、Input / Textarea、Button、StatusBar、命令面板、Dialog / Notification / Tooltip / Kbd、图标。
  - Kit 的 Diff 组件作为实现参考（水平滚动、选择层、注释卡片等做法）。
- **Phase 0 落地**：独立代码面板基于 `uniform_list`（spike 已验证 10 万行 + 真实滚轮输入）。
- **后果**：Diff 视图工作量更大，但完全满足 spec §3.2 / §3.3 并掌控性能与锚点映射。若 Phase 1 中出现不可解决的问题，先按 spec §18 第 10 条分析原因并上报，不得私自改用 Kit Diff。

## D-003 行级 Diff 使用 gix-imara-diff（imara-diff 的 gitoxide 维护版）

- **状态**：Accepted（暂定）——2026-12-15 用户要求优先推进功能迭代，按建议方案先行实施；用户可随时要求改回上游 `imara-diff 0.2.0`，影响仅限 `rw-diff-engine` 内部一个模块。
- **背景**：spec §2.2 写的是 `imara-diff`。调研发现 gitoxide 团队维护的 `gix-imara-diff 0.3.x` 是 imara-diff 的派生版本（同作者谱系、同 Histogram / Myers 算法、几乎相同的 API、Apache-2.0），修复了 Myers + indent 后处理与 git 不一致的问题；`gix-diff 0.71`（D-007 的 gix 依赖）本身就依赖它。
- **证据**：`docs/research/05-diff-highlight-libs.md`——我们的引擎在 148/148 组 hunk header 对比中与 `git diff --no-index` 一致；在重复空行 fixture 上上游 `imara-diff 0.2.0` 输出与 git 不同（`@@ -1 +0,0 @@ / @@ -3,0 +3 @@ …`），gix 版与 git 相同。两者都已在本机编译。
- **建议**：采用 `gix-imara-diff`，它仍属于 imara-diff 技术路线，只是选用维护更活跃、与 git 行为一致的版本；同时减少依赖树中的重复。
- **备选**：严格按字面使用上游 `imara-diff 0.2.0`，接受与 git 的少量差异。
- **影响范围**：仅 `rw-diff-engine` 内部；GUI 永远看不到其类型（spec §13）。

## D-004 行内 Word / Character Diff 使用 similar 3.3.0

- **状态**：Accepted（Phase 1）
- **决策**：默认 Word 模式（`diff_unicode_words`，按 UAX #29 切分，中文可逐字高亮），可切换 Character 模式；相似度阈值 0.4（低于阈值视为整行替换，不做行内高亮）；行内计算按可视区懒执行并设预算。GPUI Kit 内部使用 similar 2.7（依赖树出现两个版本，可接受）。
- **证据**：`docs/research/05-diff-highlight-libs.md`（每个修改行约 1.2–1.6 µs；UTF-8 字节范围对 CJK / emoji 正确）。
- **后续**：如需更高的行内质量，评估 Lenz engine（IntelliJ 移植，Apache-2.0），见 D-015。注意 Lenz engine 在大块差异上不带预算会极慢（本机 different-100k 字符级 17.7 s），只能在带 Budget 的后台任务中使用。

## D-005 语法高亮：syntect 纯 Rust + 视口懒高亮，Phase 1 末评估 tree-sitter

- **状态**：Accepted（Phase 1）
- **决策**：`syntect 5.3.0`，`default-features = false` + `regex-fancy`（不依赖 onig 的 C 代码）；只高亮可视区及邻域，按行缓存 span，周期保存 `ParseState` / `HighlightState` 检查点，后台执行可取消；`two-face` 的版本与 GPUI Kit（^0.4.5）对齐，避免语法集重复打包。
- **证据**：syntect 10k 行全量高亮约 0.8–1.7 s（每行 80–165 µs），必须懒加载；默认语法集缺 TypeScript / TSX / TOML，two-face 补齐但仍缺 JSX / PowerShell（`docs/research/05-diff-highlight-libs.md`）。Lenz 文档给出 tree-sitter 在 10 万行上比 syntect（onig）快 3.6–6 倍，本机未复测（`docs/research/03-lenz.md`）。
- **tree-sitter 评估触发条件**（Phase 1 末）：视口首屏高亮延迟、10k 行滚动帧时间、语言覆盖（TS / TSX / JSX / PS1）任一不达标即启动评估；tree-sitter 在本机可编译已验证（`docs/research/06-gix-sqlite-fs.md`）。

## D-006 文本编码：encoding_rs + chardetng，无损往返

- **状态**：Accepted（Phase 0 起）
- **决策**：BOM 优先（UTF-8 / UTF-16LE / UTF-16BE），否则严格 UTF-8，再否则 chardetng 猜测（含 GB18030 / GBK）；严格解码后反编码逐字节比对，不一致则使用无损兜底表示；记录编码、BOM、EOL 风格（LF / CRLF / CR / 混合）与末尾换行；前 8 KiB 含 NUL 视为二进制（UTF-16 带 BOM 除外）。显示层标注编码徽标。
- **证据**：`spikes/diff-libs/src/text.rs` 及其单元测试（UTF-8 / BOM / UTF-16 / GB18030 / 非法字节的往返测试全部通过）。
- **后果**：满足 spec §3.2 第 18 项与 §11 第 7 项（Apply 保留编码、BOM、换行符）的基础。

## D-007 Git 后端：gix 0.91，对用户仓库只读

- **状态**：Accepted（Phase 2）
- **决策**：`gix = "=0.91.0"`，最小 features（如 `sha1`、`status`、`attributes`）；所有对用户仓库的访问只读，所有 Git 调用集中在 `rw-git-backend`（spec §12「Git 操作经过安全服务层」）。禁止在用户仓库调用会写盘的接口（如 status 的 `write_changes`、worktree mutation）；禁止自动 Commit / Push / Reset / Checkout（spec §11 第 10–13 条）。
- **证据**：`docs/research/06-gix-sqlite-fs.md`：HEAD / tree / index（stage 0–3）/ status 与 `git status --porcelain=v2` 在 13 种情形 fixture 上完全一致；`core.autocrlf` 与 `.gitattributes eol=crlf` 的转换与 git 字节一致；打开 / 读取 / status 前后用户 `.git` 的内容哈希与 mtime 完全不变。

## D-008 快照与版本隔离：独立私有对象库 + 物化目录

- **状态**：Accepted（Phase 3）——**偏离 spec §4.3 的字面措辞「优先采用 Git Worktree」，原因如下**
- **背景**：spec §4.3 要求「优先采用 Git Worktree 和独立 Snapshot Store」，同时要求「不得因创建版本而污染用户真实工作区」。
- **调研结论**（`docs/research/06-gix-sqlite-fs.md`，已用测试证明）：
  - 在用户仓库创建 linked worktree（gix `add_worktree` 或 `git worktree add`）会向用户 `.git/worktrees/<name>/` 写入 HEAD / commondir / gitdir / index / logs，并共享用户对象库——属于污染，否决。
  - 私有仓库通过 alternates 借用用户对象库：用户执行 `git gc --prune=now` 后私有快照无法读取；且 `write_blob` 会因对象已通过 alternates 可见而跳过写入——否决。
- **决策**：在 `%LOCALAPPDATA%\ReviewWorkbench\` 下维护**完全独立**的私有 bare 仓库作为 Snapshot Store（BaseSnapshot 与每个 Version 都是私有提交，强制用 `objects.write_buf` 写入私有对象）；Version 物化为普通目录供 AI Agent 编辑，编辑后再提交为新版本。若需要 worktree 语义，只在**私有仓库**上创建 worktree，永不触碰用户仓库。
- **后果**：完全满足「独立 Snapshot Store」与「不污染用户工作区」；需要自行实现私有对象库的保留 / GC 策略与 EOL / 属性元数据处理。

## D-009 持久化：rusqlite bundled + WAL + 单写线程

- **状态**：Accepted（Phase 3–4）
- **决策**：`rusqlite = "=0.44.0"`（`bundled`，SQLite 3.55.0）；数据库位于 `%LOCALAPPDATA%\ReviewWorkbench\`；WAL、`busy_timeout`、外键开启、`user_version` 显式迁移；单写线程（actor）串行化写入；UI 不直接访问 SQLite（spec §12）。
- **证据**：`docs/research/06-gix-sqlite-fs.md`：在普通 shell（无 vcvars）中 cc 自动发现 VS 2026 并编译 bundled SQLite；WAL、迁移、事务回滚、外键级联测试通过。

## D-010 Apply 写入事务与元数据保留

- **状态**：Proposed（Phase 7 前做小 spike 定稿）
- **方向**：预检（外部修改、大小写冲突、只读 / 被占用、保留设备名 / 尾随点 / ADS）→ 同目录临时文件 + flush → 备份 → journal → rename 替换 → 失败回滚；启动时按 journal + SHA 校验恢复；Undo 前检测外部变化，禁止静默覆盖。
- **已知问题**：Windows 上 rename 替换后目标继承的是临时文件的 ACL / 时间戳 / 属性，需要在替换前捕获并回写，或改用 `ReplaceFileW`——Phase 7 前用 spike 比较两种方案。
- **证据**：`spikes/git-store`（fs_tx 原型与 win_fs 测试）。

## D-011 异步与取消模型

- **状态**：Accepted（Phase 0 起逐步落地）
- **决策**：UI 线程只做状态更新与渲染；文件读取、解码、Git、Diff、语法高亮等耗时工作通过 GPUI 后台执行器（`cx.background_spawn`）或专用 worker 执行，结果通过 `WeakEntity::update` 回到 UI。每个任务带 JobId / generation：新请求使旧结果作废（到达时丢弃）；长计算内部检查取消标志与期限；丢弃 `Task` 即取消协程。
- **Phase 0 落地**：文件加载与解码在后台执行，UI 显示加载状态。

## D-012 Crate 命名

- **状态**：Accepted（Phase 0）
- **决策**：目录名严格按 spec §12（`crates/app`、`crates/ui-diff`、`crates/core` …）；包名统一加 `rw-`（Review Workbench）前缀，例如 `rw-core`、`rw-diff-engine`。原因：名为 `core` 的 crate 会与 Rust 内置 `core` 冲突，统一前缀也避免与 crates.io 上的通用名混淆。可执行文件名 `review-workbench.exe`。

## D-013 工具链

- **状态**：Accepted（Phase 0）
- **决策**：`rust-toolchain.toml` 固定 `1.100.1`（已安装 rustfmt 1.11.0、clippy 0.1.100）；edition 2024；目标 `x86_64-pc-windows-msvc`。
- **构建前置条件**：Visual Studio 2022/2026（或 Build Tools）的 MSVC x64 工具集；Windows 10/11 SDK（`gpui_renderer_d3d11` 的 build.rs 用 SDK 的 `fxc.exe` 编译 HLSL，可用 `GPUI_FXC_PATH` 指定）。本机：VS 2026 Community 18.12 + Insiders 18.13，SDK 10.0.18362.0。
- **注意**：本机装有多套 MSVC，cc 默认选到 Insiders 的 14.29；需要确定性时设置 `VCToolsVersion=14.52.37025`（`docs/research/06-gix-sqlite-fs.md`）。

## D-014 代码质量门禁与 lints

- **状态**：Accepted（Phase 0）
- **决策**（spec §17）：
  - workspace lints：`unsafe_code = deny`、`missing_docs = warn`；clippy `unwrap_used` / `expect_used` / `panic` / `todo` / `unimplemented` / `dbg_macro` = deny，`print_stdout` / `print_stderr` / `too_many_lines` = warn；测试中允许 unwrap / expect / panic（`clippy.toml`）。
  - 库 crate 用 `thiserror` 定义明确错误类型；应用边界用 `anyhow`。
  - 每阶段执行 `tools/check.ps1`：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo build --release`，并检查禁用依赖与 crate 依赖方向（见 `docs/ARCHITECTURE.md`）。
  - 若 GPUI / Kit 宏展开触发 `unsafe_code`，只允许在对应位置加带注释的局部 `#[allow(unsafe_code)]`，并在此记录。

## D-015 上游代码复用策略与许可证

- **状态**：Accepted
- **Lenz**（`docs/research/03-lenz.md`）：
  - `crates/engine`（Apache-2.0 + IntelliJ NOTICE）：在本机 Windows 上 33/33 测试通过；作为 Phase 1 之后提升行内 / 空白处理质量的候选，必须在带 Budget 的后台任务中调用；采用时随附 LICENSE 与 NOTICE。
  - `crates/app/src/view.rs`（GPUI 无关的视图几何）与 `crates/gpui` 单栏绘制原语（MIT）：Phase 1 移植并适配 gpui 0.3.0，保留 MIT 声明。
  - Lenz GUI 上游从未在 Windows 上打开过；能否移植以我们自己的编译和运行结果为准。
- **diffie-rs**（`docs/research/04-diffie-rs.md`）：只作为设计参考——锚点采用「来源提交 + 行 + 代码片段」并补充内容 / 上下文 / Blob 哈希与显式 Stale；「回复只是对话，只有人工能 Resolve」；编译器风格的 Prompt 头部格式。不依赖其 crate 或 Kit fork，不采用 TOML 作为真实存储。
- **不得复制**：Zed 的 editor / diff 等 GPL-3.0 代码。
- **第三方声明**：维护 `THIRD-PARTY-NOTICES.md`（GPUI / GPUI Kit Apache-2.0、Lucide ISC 等；复制或移植代码时追加对应声明）。

## D-016 UI 验证方式

- **状态**：Accepted（Phase 0）
- **背景**：GPUI 在 Windows 上没有 headless 渲染器，视觉验证必须使用真实窗口。
- **决策**：
  - 交互逻辑（滚动、光标、查找、跳转、字号等）放在与 GPUI 无关的视图模型中做单元测试。
  - `tools/ui-driver.ps1` 用真实 Win32 输入（PostMessage 与 SendInput 两条路径：滚轮、点击、拖动、按键组合、Unicode 文本）驱动 release EXE，并用 PrintWindow 截图；`dpi` / `modules` / `gpu` 步骤采集 DPI awareness 与 GPU 证据。已在 GPUI spike 上验证两条滚轮路径都能驱动 GPUI 滚动。
  - 输入法（IME）组合输入无法完全自动化：用 Kit 的 TestInput 做处理器级测试，再加人工验收。

## D-017 高 DPI

- **状态**：Accepted（Phase 0）
- **决策**：依赖 GPUI 内置 manifest（`dpiAwareness = PerMonitorV2`，见 `gpui-0.3.0/resources/windows/gpui.manifest.xml`），布局全部使用逻辑像素；状态栏显示当前 `scale_factor`，跨屏移动时随之更新。
- **验收方式**：本机两台显示器均为 100% 缩放（96 DPI），GPUI 也没有软件模拟缩放的开关。Phase 0 自动验证 PerMonitorV2 awareness 与 scale factor 读取；125% / 150% / 200% 下的视觉验证需要真实修改显示缩放，列为人工验收项（`tools/phase0-dpi-check.ps1`）。

## D-018 日志

- **状态**：Accepted（Phase 0）
- **决策**：`tracing` + `tracing-subscriber`（含 `log` 桥接，可捕获 GPUI 通过 `log` 输出的 `Using GPU: …`、`Created device with Direct3D 11.x feature level` 等信息）；同时输出到 stderr 与 `%LOCALAPPDATA%\ReviewWorkbench\logs\`；日志级别由 `RUST_LOG` 控制。

## D-019 Release 构建为 Windows GUI 子系统

- **状态**：Accepted（Phase 0）
- **决策**：release 构建使用 `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`，启动时不弹控制台窗口；debug 构建保留控制台以便查看日志。

## D-020 开发节奏：框架先行，详细测试统一放到最后

- **状态**：Accepted（用户 2026-12-15 指示：「先推进功能迭代，保留必要测试，后续完成后统一做详细测试，先把框架搞完」）
- **决策**：
  - 各阶段（Phase 1–7）先把框架功能做完整，形成可运行的端到端产品骨架，再统一做详细测试。
  - 开发期间保留的「必要测试」：每个 crate 的关键算法单元测试（spec §17「关键算法有测试」）、`cargo fmt` / `clippy -D warnings` / `cargo test` / 构建通过；UI 改动做一次启动冒烟截图，确认界面没有坏掉。
  - 推迟到统一测试阶段：真实输入驱动的逐场景验收、独立对抗式复核、spec §16 的 23 项真实仓库测试矩阵、性能基准、高 DPI 人工验收、Windows 11 技术验证报告定稿。
  - 每完成一批功能就提交一次本地 git 提交（spec §18「每阶段提交可运行版本」）。
- **与 spec 的关系**：spec §18 第 6 条「阶段验收后继续」调整为「框架完成后统一验收」，由用户决定；spec §17 的代码质量要求不变。

## D-021 新增 `crates/apply`（`rw-apply`）

- **状态**：Accepted（框架阶段实现，Phase 7 完善）
- **背景**：spec §12 的建议结构中没有 Apply 组件；Apply 不是 Git 操作，而是对用户工作区的文件写入（spec §11）。
- **决策**：独立 crate `rw-apply` 承担预检、事务写入、回滚、Undo 与 Apply 记录，是全系统唯一写用户工作区的组件，便于安全审计；允许依赖 `rw-core`、`rw-diff-engine`；UI crate 禁止依赖它（由 `tools/check.ps1` 检查）。

## D-022 新增 `crates/service`（`rw-service`）

- **状态**：Accepted（框架第 2 轮）
- **背景**：spec §12 要求「UI 不直接操作 Git / SQLite」「Git 操作经过安全服务层」。第 1 轮的 `rw-app` 为浏览仓库直接调用了 `rw-git-backend`；会话、快照、批注、评估、Agent 协议、审批与 Apply 需要跨多个 crate 编排，放在 GPUI 应用里既难测试，也违背上述要求。
- **决策**：新增与 GPUI 无关的 `rw-service`，负责全部业务流程编排（同步 API，供应用在后台线程调用），可依赖所有领域 crate；`rw-ui-diff`、`rw-ui-review` 禁止依赖它（UI 组件只做展示与发出意图）。集成轮完成后，`rw-app` 只通过 `rw-service` 访问 Git、SQLite 与用户工作区，`tools/check.ps1` 随之收紧规则。
- **好处**：完整闭环（会话 → 版本 → 批注 → 评估 → 决策 → 导出 / 导入 → 审批 → Apply → Undo）可以在不启动 GPUI 的情况下用真实 Git 仓库做端到端测试。

---

## Open 问题（需要用户决定）

| 编号 | 问题 | 建议 | 何时需要 |
|---|---|---|---|
| O-1 | D-003：使用 gix-imara-diff 还是严格按字面使用上游 imara-diff 0.2.0？ | gix-imara-diff（已按此暂定实施，可改） | 任意时间 |
| O-2 | 高 DPI 人工验收：由用户手动把显示器缩放调到 125% / 150% / 200% 后运行检查脚本，还是授权 Agent 临时修改副屏缩放并在测试后恢复？ | 用户手动 | Phase 0 验收时 |
| O-3 | diffie-rs 在 Windows 上的实际构建：Claude Code 的 auto mode 阻止了构建上游未受信代码；是否授权在隔离目录中构建一次以确认其 Windows 构建状态？（不影响我们的复用决策：diffie-rs 仅作设计参考） | 可选 | 任意时间 |
| O-4 | 本项目自身的许可证（影响分发与第三方声明的写法） | 已确定：MIT License（[LICENSE](../LICENSE)） | 首次对外分发前 |
| O-5 | spec §3.2 第 17 项「空白字符差异显示」的确切含义：显示空白符号（·→）、忽略空白模式，还是两者都要？ | 两者都要（设置项切换） | Phase 1 |
