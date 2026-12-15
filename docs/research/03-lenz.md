# 主题 C：Lenz（aantoniadis/lenz @ 49b4143, v0.0.32）调研报告

- 调研对象：`e:\codex_ws\_upstream\lenz`（只读克隆），`git rev-parse HEAD = 49b41436084afc996e8cee8f79f627079e701023`，提交日期 2026-12-09，`release: finalize 0.0.32 publication and distribution metadata`。
- 本机：Windows 11 Enterprise x64，i7-10700（16 线程），32 GB RAM，`rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1 (3acc79c0b 2026-11-05)`，MSVC 工具链。
- 证据约定：本文中「实测」= 本机运行过命令并看到输出；「源码」= 直接读取上游文件并给出行号；「上游文档」= 引用 Lenz 自己文档中的测量/声明（未在本机复现）；「未验证」= 明确假设或未做。

---

## 0. 结论摘要（给项目的直接建议）

1. **`lenz-engine` 是本次调研中最值得直接复用的一块代码（Apache-2.0）**：它是 IntelliJ Community `com.intellij.diff.comparison` 的 Rust 移植，覆盖行级比较 + 词/字符级 Inline 细化 + 4 种空白策略 + Ignore Case + 3 种 Highlight Level + 三方合并/简单冲突解析。我们在 Windows 上把它独立拷出、去掉 workspace 继承后实测：`33 passed, 0 failed`（6 个测试二进制），无任何 Windows 特有失败。它内部封装了 `gix-imara-diff`，没有把差异库内部结构暴露给 UI，符合 spec 第 13 节要求。
2. **Lenz 的双栏 Diff UI 是「gpui-free View 模型 + 单个 GPUI `canvas` 手工绘制」架构**，不是 `uniform_list`、也不是 GPUI Kit 控件。`crates/app/src/view.rs`（MIT，约 2170 行含测试）完全不依赖 GPUI，负责对齐/滚动/折叠/连接带几何，可直接移植或 vendor+改；`crates/gpui`（`lenz-gpui`，MIT）只提供单栏文本绘制原语（`colored_text`、`paint_row`、`column_at`、`clip` 等）。两者合起来几乎完整覆盖 spec 3.2 的 18 项能力中的大部分（缺「行级批注入口」与「按下划线显示空白字符」等少量项）。
3. **Lenz 的 GPUI 是 Zed git tag `v1.29.2`（lock 中包版本号 0.2.2），不是 crates.io 0.3.0**。我们逐一核对 Lenz 用到的全部低层绘制/文本/输入 API，**在 crates.io `gpui 0.3.0` 源码中均存在且签名兼容**（`TextRun` 字段、`shape_line`、`ShapedLine::{paint, paint_background, x_for_index, closest_index_for_x}`、`PathBuilder::{fill, stroke, move_to, line_to, cubic_bezier_to, close, build}`、`canvas`、`Window::{paint_quad, paint_path, with_content_mask, viewport_size, ...}`、`ElementInputHandler::new`、`WindowOptions` 等）。API 漂移风险主要是中低（需要做适配/回归测试，但不需要重写绘制模型）。**注意：`gpui 0.3.0` 的 Windows 后端已拆为独立 crate**：`gpui_platform 0.3.0` → `gpui_platform_windows 0.3.0` → `gpui_renderer_d3d11 0.3.0`（registry 中已存在）。
4. **Lenz 自身在 Windows 上「能编译、能打包、自动测试通过，但从未有人在 Windows 上真正打开过 GUI 应用」**（`docs/windows.md:3-10`）；Wine 下桌面程序因 Direct Manipulation `E_NOTIMPL` 无法启动（`docs/windows.md` 中 Wine 段）。其 Windows CI job 在 `windows-2022` 上跑 clippy + 全 workspace 测试 + GUI adapter tests（`.github/workflows/ci.yml:64-83`），但默认本地门禁不包含 Windows（需 `LENZ_CHECK_WINDOWS=1`）。因此它不能替代我们自己做的 GPUI Windows 11 实机验证，只能作为**编译层与引擎层可信度**的旁证。
5. **Lenz 的语法高亮用 tree-sitter（不是 syntect）**，并给出了实测对比（`docs/research/syntax-highlighting.md`）：100k 行 Rust，tree-sitter parse+highlight 322–342 ms，syntect 5.3 onig 1225–1250 ms（fancy-regex 4318 ms）；JS 100k 行 614–629 ms vs 3601–3728 ms（fancy 13035 ms）。如果 spec 2.2 仍坚持 syntect，需要知道 Lenz 的结论是 tree-sitter 快 3.6–6× 且可增量/按可视区域查询；但 30 种语法约 +48.5 MB 二进制（字符串表静态数据）。这正是 spec「必要时评估 tree-sitter」的证据来源。
6. **性能**：上游 Linux 测量 100k 行生成 diff 34–40 ms、100k 行 merge 61–72 ms，GUI 首帧 158–182 ms；本机 i7-10700 用独立探针（未套用 Lenz 根 release profile）测到 generated-100k word diff 95.9 ms、merge 303.6 ms、`split_lines` 50 MB 45.0 ms，且 `different-100k Default/Char` 单次 **17686.6 ms**（bench 自己注释 "Char refinement of the one 100k-line block takes seconds"）。这提醒我们：**必须像 Lenz app 一样用 `compare_lines` + 带 `Budget` 的懒细化 `refine`，绝不能对整份大文件直接调 `compare()`（无预算、永不放弃）**；并需在外层做后台线程 + 超时/丢弃（引擎未移植 IntelliJ 的取消机制，`crates/engine/src/by_line.rs:5` 注释 "cancellation is not ported"）。
7. **spec 3.3 的「悬停行操作条」Lenz 没有**：Lenz 提供的是右键菜单、合并视图 gutter 上的 `≫/≪` 箭头、blame 列、PR thread 圆点；行选择/拖选/字符命中/自动滚动/键盘导航的基础设施很完整，可复用，但「hover 显示添加批注/查看批注/接受/拒绝/复制代码/复制路径行号」以及批注锚点渲染需要我们新写。Lenz 的 **draft apply + undo/redo + 每条 applied change 可单独撤销 + Save** 模型（`crates/app/src/edit_session.rs`）很接近「Hunk 接受/拒绝/撤销，但不立即改真实工作区」的需求，值得借鉴。

---

## 1. 许可证地图与复用义务

### 1.1 地图（源码证据）

| 范围 | 许可证 | 证据 |
|---|---|---|
| 仓库根 | MIT（Lenz contributors, 2026） | `LICENSE-MIT:1-3`；`README.md:743` 明确 "The app (`crates/app`) and its shared content crate (`crates/content`) are MIT; the diff engine (`crates/engine`) is Apache-2.0 and contains ported IntelliJ Community code (see its NOTICE)." |
| `crates/engine` (`lenz-engine`) | **Apache-2.0** | `crates/engine/Cargo.toml:4` `license = "Apache-2.0"`；`crates/engine/LICENSE` 为 Apache 2.0 全文；`crates/engine/NOTICE:1-13` 声明源自 IntelliJ IDEA Community Edition `com.intellij.diff.comparison`、`ComparisonMergeUtil`、`MergeResolveUtil`、`MergeRangeUtil`/`MergeRange`、`DiffUtil.compareThreesideInner`，JetBrains s.r.o.，Apache-2.0，Copyright 2000-2026，并写明 "Ported files are marked as modified from the original." |
| `crates/app` (`lenz` Diff GUI + merge + repo/PR) | MIT | `crates/app/Cargo.toml:4` |
| `crates/content`（解码、行索引、tree-sitter 高亮、主题） | MIT | `crates/content/Cargo.toml:4` |
| `crates/gpui`（`lenz-gpui`，单栏 GPUI 文本展示） | MIT | `crates/gpui/Cargo.toml:4` |
| `crates/archive`、`crates/tui`、`crates/code-core/-gui/-tui`、`crates/sql-core/-gui/-tui`、`crates/launcher`、`crates/terminal-ui` | MIT | 各自 `Cargo.toml:4` `license = "MIT"`（`grep -rn "license" crates/*/Cargo.toml`） |
| 主题资源（Lenz 适配的 Omarchy / Dracula / One Dark / Rosé Pine / Solarized / GitHub Primer 基色） | MIT（各项上游版权声明） | `LICENSE-THEMES:1-21` |
| 内嵌字体 / 图标 | IBM Plex Sans、Literata：SIL OFL 1.1；Lenz Icons：CC BY 4.0 | `LICENSE-FONTS:1-10` |
| `crates/engine/tests/corpus` 真实文件对（regex-automata / regex-syntax / syn / tokio） | 各自 MIT/Apache-2.0，许可证原文随附 | `crates/engine/tests/corpus/licenses/*`（`tokio-LICENSE` 为 MIT；其他为 `LICENSE-APACHE` + `LICENSE-MIT`） |
| 依赖 crate：`gix-imara-diff 0.3` | 上游 gitoxide 系列（Apache-2.0 OR MIT；具体以 crate 元数据为准） | 由 `lenz-engine` 依赖；本报告不单独审计其全部传递依赖 |
| `tree-sitter` 0.27 + 25 个语法 crate | 运行时 MIT，各语法 crate 注释标明 MIT；Lenz 使用若干维护中的 fork 包（`tree-sitter-kotlin-sg`、`tree-sitter-sequel`、`tree-sitter-containerfile`、`tree-sitter-toml-ng`、`tree-sitter-yaml`） | `crates/content/src/highlight.rs:17-40` 表格；`crates/content/Cargo.toml:32-56` |

> 注意：**没有**引入 Zed 的 `editor` / `diff` crate（它们是 GPL-3.0-or-later；`docs/research/gui-toolkit.md` 明确提醒 "must not copy Zed's editor or diff code unless the viewer is GPL"）。Lenz 只用了 Zed 的 `gpui` / `gpui_platform`（Apache-2.0）。`vendor/gpui_linux` 是 Linux 平台适配补丁（仅 Linux 使用，见第 2 节），不是 Zed 编辑器代码。

### 1.2 三种复用方式的具体义务

| 方式 | 对 MIT 代码（app/content/gpui 等） | 对 Apache-2.0 代码（engine） | 对主题/字体（如复制） |
|---|---|---|---|
| (a) 直接依赖（cargo dependency / git path） | 保留版权声明与许可声明；在发行物中包含 MIT 许可证文本（例如 About/第三方声明）。MIT 无专利条款。 | 包含 Apache-2.0 许可证副本；保留 `NOTICE`（`crates/engine/NOTICE` 的 IntelliJ 归属声明）并在分发物中携带；保留所有版权/专利/商标/归属声明；若修改过则需声明。允许闭源/商业分发（不要求开源衍生作品）。 | 主题：保留 `LICENSE-THEMES` 的 MIT 声明。字体：OFL 1.1 要求随附许可与版权声明、不得单独销售字体、不得用保留字体名（如 "Plex"）；图标：CC BY 4.0 需署名。 |
| (b) Vendor / 修改源码 | 保留原版权与 MIT 文本；可闭源修改，无额外声明义务（建议在文件头注明来源与修改）。 | 保留版权与许可、包含 Apache-2.0 副本与 NOTICE；**在修改的文件中带显著修改说明**（Apache-2.0 §4(b)）；保留原有 IntelliJ/JetBrains 归属与 "Modified" 标记；我们新增文件可沿用 Apache-2.0 或注明。 | 同 (a)，字体修改后仍须 OFL 且不得用保留名。 |
| (c) 纯移植/改写代码片段（port code） | 属于衍生作品：保留 MIT 版权许可声明（可在 `NOTICE`/第三方声明中列出 Lenz contributors MIT）。 | 属于衍生作品：保留 JetBrains/Lenz 版权与 Apache-2.0 文本、NOTICE、说明修改；建议将我们移植后的 `diff-engine` crate 整体保持 Apache-2.0（或至少其中受 Apache-2.0 约束的文件带原始头注释 + 修改标记）。专利授权条款随 Apache-2.0 生效。 | 主题/字体的「改写调色板/嵌入字体」同样适用。 |
| 仅参考思路（reference only） | 无直接许可义务（但仍建议在文档致谢；避免逐字复制注释/代码）。 | 无直接许可义务；不要复制 IntelliJ 版权文件头对应的代码文本。 | 无。 |

> 合规最小集：发行包携带 `THIRD-PARTY-NOTICES`（含 MIT 文本、Apache-2.0 文本、`lenz-engine/NOTICE` 原文、所用主题/字体声明）；`lenz-engine` 无论依赖还是 vendor 都按其 Apache-2.0 处理。**不要把 `lenz-engine` 的描述/代码头去掉版权信息后当成自有 MIT 代码。**

---

## 2. Windows 状态

### 2.1 上游声明与 CI

- `docs/windows.md:3-10`：**"Status: builds, packages and passes its automated checks on Windows; no app has been opened there."** 7 个可执行文件（`lenz`, `lenz-code`, `lenz-code-tui`, `lenz-diff`, `lenz-diff-tui`, `lenz-sql`, `lenz-sql-tui`）构建为 Windows x64；release workflow 打 portable `.zip`（无安装器）；所有自动检查不开窗口/终端。
- 已验证范围（`docs/windows.md:12-28`，GitHub Actions run 46279349429 @ `afb81c4`，windows-2022，MSVC，2026-11-29）：11 个 portable write-path 测试通过（`ReplaceFileW` 原子保存/精确保存/raw 保存、拒绝被外部改动或硬链接替换、只读文件拒绝、无覆盖重命名、创建/删除/恢复、私有文件、Git link target）；`package.sh` 生成 zip 且可执行文件不含用户 profile 路径；`check-package.py` 校验每个 exe 的 `--version`、启动器 help 与路由。
- CI：
  - `.github/workflows/ci.yml:64-83` 有独立 `windows` job，`runs-on: windows-2022`，先 `git config --global core.autocrlf false`，然后 `cargo clippy --workspace --all-targets --locked --features lenz/gui-test,code-tui/gui-test,sql-tui/gui-test -- -D warnings`，`cargo test --workspace --locked --no-fail-fast`，再跑 `gui_` adapter tests、`code-gui --features test-support`、`code-tui --features gui-test`、`sql-gui`、`sql-tui --features gui-test`。但 workflow 只 `workflow_dispatch` 手动触发；默认测试矩阵仅 ubuntu/macos（`ci.yml:18-24`）。
  - `.github/workflows/release.yml:33-42` 将 `windows-2022` 纳入发布矩阵，且 `continue-on-error: ${{ matrix.os == 'windows-2022' }}`（Windows 失败不阻塞 Linux/macOS 发布）；`:106-107` 只跑 write-path tests；`:126-132` 打包并校验 zip。支持手动 "Test build only / Windows only"。
  - 本地门禁 `scripts/ci-local.sh` 默认不检查 Windows；需 `LENZ_CHECK_WINDOWS=1` 才额外跑 `x86_64-pc-windows-gnu` clippy（`docs/windows.md:60-66`）。
- 平台相关代码：
  - 绝大多数 OS 差异用 `#[cfg(unix)]` 排除 Unix 文件语义测试（约 70 个测试/helper，`docs/windows.md:86-88`）。
  - `#[cfg(windows)]` 路径：`crates/content/src/console.rs:10-14`（控制台附着）、`crates/content/src/dirs.rs:9-47`（`%APPDATA%`/`%LOCALAPPDATA%`）、`crates/content/src/syntax_arena.rs:106`（`VirtualAlloc` 预留）、`crates/content/src/write/platform.rs:23-253`（`ReplaceFileW`、文件身份等）、`crates/content/src/write/raw.rs:152-164`、`crates/app/src/open.rs:43`（用系统默认程序打开）、`crates/gpui/src/lib.rs:91-93`（Windows 字体回退 `Cascadia Mono`/`Consolas`）。
  - `vendor/gpui_linux` 被根 `Cargo.toml` `exclude`，并仅通过 `[patch."https://github.com/zed-industries/zed"] gpui_linux = { path = "vendor/gpui_linux" }` 在 Linux 生效（根 `Cargo.toml`）。`docs/windows.md:69-70`："GPUI is Zed's own Windows backend at the pinned tag."
  - `crates/engine` 内**没有任何 `cfg` 或 OS 相关代码**（`grep -rn "cfg(target_os\|cfg(windows\|cfg(unix" crates/engine` 无命中），纯文本/UTF-8 字节处理。
- `docs/windows.md` 的 "What differs on Windows" 表列出保存/文件身份/权限/symlink/archive 路径/launcher/字体/终端键盘等差异；"Not available yet"：集成终端、PostgreSQL 语法检查（libpg_query 依赖 Unix Makefile）、回收站、图标/安装器集成；"Unverified"：**GPUI rendering and input**、运行时 `ReplaceFileW` 并发、`\\?\` 路径、全部性能数字。
- Wine 证据（`docs/windows.md`）：交叉编译的 `lenz-diff-tui`/`lenz-code-tui` 可开可退；`lenz-code`/`lenz-diff` 在窗口创建时因 **"GPUI initializes Direct Manipulation, which Wine leaves unimplemented (`E_NOTIMPL`)"** 停止。也就是说上游没有任何 Windows 实机 GUI 运行截图/验证。

### 2.2 我们的独立 `lenz-engine` Windows 探针（实测）

位置：`e:\codex_ws\ai-diff-rs\spikes\lenz-engine-probe\`

做法：
1. 复制 `crates/engine`（含 `LICENSE`, `NOTICE`, `tests/corpus` 及其 licenses、`tests/snapshots`、`benches/engine.rs`、`examples`）。
2. 复制 `LICENSE-MIT`；为保持 bench 可编译，复制根 `benches/support.rs` 到 `spikes/lenz-engine-probe/benches/support.rs`，并把 `benches/engine.rs:9` 的 `#[path = "../../../benches/support.rs"]` 改为 `#[path = "../benches/support.rs"]`。
3. 写独立 `Cargo.toml`（含空 `[workspace]` 防止加入父 workspace），把 `edition.workspace/version.workspace/publish.workspace` 与 `[lints] workspace = true` 替换为根 manifest 的具体值：
   - `edition = "2024"`, `version = "0.0.32"`, `publish = false`
   - `gix-imara-diff = "0.3"`（与根 `Cargo.toml` 一致；本次解析为 **0.3.4**；上游 `Cargo.lock:2404-2405` 锁的是 0.3.3）
   - `insta = "1.48.0"`（解析为 **1.49.0**；上游 `Cargo.lock:3373-3374` 为 1.49.0）
   - `[lints.clippy] dbg_macro/todo/unimplemented/undocumented_unsafe_blocks = "deny"`
4. 不需要其它 GPUI-free crate：`lenz-engine` 唯一依赖是 `gix-imara-diff`，dev-dependency 是 `insta`。

第一次运行 `cargo test --locked` 因新拷贝没有 `Cargo.lock` 报错：
`error: cannot create the lock file ... because --locked was passed to prevent this`（这是独立拷贝的构建流程现象，不是测试失败）；随后 `cargo test` 生成 lock 并运行成功；再次 `cargo test --locked` 复跑仍全绿。

**结果（实测）：**

```
Running unittests src\lib.rs            test result: ok. 18 passed; 0 failed; 0 ignored; 0 measured
Running tests\corpus.rs                 test result: ok.  4 passed; 0 failed; 0 ignored; ...
Running tests\intellij_inner.rs         test result: ok.  1 passed; 0 failed; ...
Running tests\intellij_lines.rs         test result: ok.  1 passed; 0 failed; ...
Running tests\intellij_merge.rs         test result: ok.  2 passed; 0 failed; ...
Running tests\merge.rs                  test result: ok.  7 passed; 0 failed; ...
Doc-tests lenz_engine                   test result: ok.  0 passed; 0 failed
合计 33 passed, 0 failed（编译耗时 15.70s，含依赖）
```

**Windows 特有失败：无。** 覆盖内容包括 CRLF/LF 等价与 `line_ending` 报告（`lib.rs:462-469`）、Unicode/控制字符随机文本保持 char 边界与无损重建（corpus 测试）、IntelliJ golden 用例（`intellij_inner/lines/merge`）、真实源码语料快照（23 组 / 50 文件 / 337 KB）、三方 merge 不变量与 resolvable 冲突。snapshot 路径在 Windows 反斜杠下正常。

另外编译并运行了 `examples/probe_api.rs`（实测输出见第 6 节），验证我们调用引擎的最小 API 用法。

**未做**：未构建整个 Lenz workspace（会 clone 巨大 zed git 仓库），未在 Windows 编译/运行 `crates/app`、`crates/gpui`、`crates/content`。`crates/app` 的 Windows 编译可信度仅来自上游 CI 声明与源码 `cfg` 审阅，不是我们实测。

---

## 3. 架构深挖（file:line）

### 3.1 总体分层

- `crates/engine`（`lenz-engine`）：纯算法，零 GUI、零 OS 代码、`#![forbid(unsafe_code)]`（`crates/engine/src/lib.rs:1`），只依赖 `gix-imara-diff`。
- `crates/content`（`lenz-content`）：单文档解码（BOM/`encoding_rs`/`chardetng`）、行偏移、显示安全处理（长行截断/制表符/双方向控制字符/组合音标上限）、tree-sitter 语法高亮（后台线程池，只保留紧凑 span）、主题、find。被 Diff 与 Code 两个前端共享。
- `crates/app`：
  - `view.rs`：**gpui-free 的 Diff 视图模型**（"gpui-free view model: input actions in, frames out." `view.rs:1`），输入 `ChangeBlock`，输出 `Frame { left, right, connectors }`。有大量纯单元测试（`view.rs:1235` 起）。
  - `comparison_session.rs` / `document.rs`：GPUI-free 的文档加载、diff/refine 调度状态、缓存、折叠记忆、apply/undo 与保存。
  - `ui/mod.rs` 等（`ui/` 约 4600 行 + merge_view 1000 行）：薄 GPUI adapter，`impl Render for Viewer`，用一个全窗口 `canvas(...)` 在 `paint` 回调里手工绘制所有内容（`ui/mod.rs:3610`, `3956-4200` 附近）。输入事件由最外层 `div` 的 `on_mouse_down/move/up/scroll/key_down` 转发给 View（`ui/mod.rs:3948-3954`）。
  - `crates/gpui`（`lenz-gpui`）：单栏文本展示原语（形状化、字体回退、行绘制、命中检测、滚动、find/popup 小控件），被 Diff 和 Code 共用。
- `crates/tui`：共享同一套 `view.rs`/会话模型 + 终端绘制；证明「业务与几何模型不依赖 GUI」（符合 spec 12）。

### 3.2 Diff 引擎（a）

#### 数据模型与公开 API（`crates/engine/src/lib.rs`）

编译验证过的类型（`lib.rs:16-85`）：

```rust
pub enum WhitespaceMode { Default, Trim, Ignore, IgnoreTrimChunks }
pub enum HighlightLevel { Word, Char, Line } // Default = Word
pub struct Options { pub whitespace: WhitespaceMode, pub ignore_case: bool, pub highlight: HighlightLevel }

pub struct ChangeBlock {
    pub left: Range<u32>,      // 左/旧 Side 行范围（0-based，半开）
    pub right: Range<u32>,     // 右/新 Side 行范围
    pub ignored: bool,         // 仅空白/大小写差异（UI 淡显）；Some(inline) 时 == inline.is_empty()
    pub inline: Option<Vec<InlineChange>>, // None=未细化; Some([])=细化后相等(ignored); Some(list)=行内变化
}
pub struct InlineChange { pub left: Range<usize>, pub right: Range<usize> } // 字节范围，落在 char 边界；相对“块文本”(行以 \n 连、无尾换行)
pub enum LineEnding { None, Lf, CrLf, Mixed }

pub fn line_ending(text: &str) -> LineEnding;          // :76
pub fn split_lines(text: &str) -> Vec<&str>;           // :89 仅按 \n 拆；行尾 \r 去掉（CRLF 与 LF 内容等价）；"a\nb\n" => 3 行
pub fn compare(left: &[&str], right: &[&str], options: &Options) -> Vec<ChangeBlock>; // :102 一次性全细化，无预算永不放弃
pub fn diff_lines(left: &[&str], right: &[&str]) -> Vec<ChangeBlock>;                 // :109 纯 Myers，无 IntelliJ 配对
pub fn compare_lines(left: &[&str], right: &[&str], options: &Options) -> Vec<ChangeBlock>; // :130 只出行级块，inline=None，供懒细化
pub fn refine(left: &[&str], right: &[&str], block: &ChangeBlock, options: &Options, budget: &mut Budget) -> Refinement; // :193
pub enum Refinement { Refined(ChangeBlock), Dropped, TooBig } // :180
pub fn word_changes(text1: &str, text2: &str) -> Vec<[Range<usize>; 2]>; // :167

pub const MAX_BAD_LINES: u32 = 3;            // :158 IntelliJ DiffConfig.MAX_BAD_LINES
pub const MAX_REFINE_TOKENS: usize = 100_000; // :163 两 Side token 总数上限
```

三方合并 API（`lib.rs:14`, `merge.rs`）：

```rust
pub enum MergeKind { Inserted, Deleted, Modified, Conflict }
pub struct MergeOptions { pub whitespace: WhitespaceMode } // IgnoreTrimChunks 按 Ignore 处理；无 ignore-case
pub struct MergeBlock { pub left: Range<u32>, pub base: Range<u32>, pub right: Range<u32>,
    pub kind: MergeKind, pub left_changed: bool, pub right_changed: bool, pub resolvable: bool, /* ws_only 私有 */ }
pub fn merge_lines(left: &[&str], base: &[&str], right: &[&str], options: &MergeOptions) -> Vec<MergeBlock>; // merge.rs:79
pub fn resolve_simple(left: &str, base: &str, right: &str) -> Option<String>; // merge.rs:300
pub fn merge_inline(left: Option<&str>, base: Option<&str>, right: Option<&str>, options: &MergeOptions) -> Option<MergeInline>; // merge.rs:371
```

#### 算法流程（ported from IntelliJ Community commit bc34875）

文件头注释明确移植范围与改动（`by_line.rs:1-8`, `by_word.rs:1-7`, `by_char.rs:1-7`, `lcs.rs:1-7`, `merge.rs:1-8`, `chars.rs`）：

- **行级**（`by_line.rs`）：
  1. `prepare` 对每行按策略 intern 成 `u32` 键：先总是生成「去所有空白」键 `iw_*`，并按策略（Default/Trim/Ignore）生成 `policy_*` 键，同时统计非空白字符数（`by_line.rs:56-96`）。
  2. `compare_smart`（`:248`）：第一遍只用「非空白字符数 > 3」的行（`UNIMPORTANT_LINE_CHAR_COUNT = 3`, `:13`）跑 LCS，避免 `}`、空行等锚错；然后对被大行包围的间隙用全部行再 diff。
  3. `optimize_line_chunks`（`:287`）：把纯插入/删除块向空行/不重要行滑动（单侧改动才移动；双侧不改）。
  4. `correct_changes_second_step`（`:395`）：在「忽略空白相等」的连续段内，按用户真实 policy 重新配对行（≤10 候选穷举最大化精确相等，否则按位置），得到最终 ChangeBlock。三路合并也复用这条管线（`:113-114` 注释）。
  5. **gix-imara-diff 只用在 LCS 核**：`by_line.rs:10` `use gix_imara_diff::{Algorithm, Diff, Token};`，`:128-147` 中 `d.compute_with(Algorithm::Myers, &a, &b, tokens)`，并用 `local` 稠密重编号把间隙 diff 的 occurrence 表限制在 `O(gap)` 而不是整文件 `O(tokens)`。没有用它的 `Algorithm::Histogram` / `MyersMinimal`（后者在 research 中被指出并非真 minimal，见 `docs/research/large-binary-encoding.md`）。
  - 行级不做 patience fallback（`by_line.rs` 头注释说改用 gix-imara-diff Myers 替代 IntelliJ 的 MyersLCS/PatienceIntLCS）；`lib.rs:160-163` 注释说明 `MAX_REFINE_TOKENS` 是 `DiffTooBigException` 的替代，LCS 退化为启发式但不会失败。
- **词/字符级细化**（`by_word.rs`, `by_char.rs`, `lcs.rs`）：
  - `lcs.rs` 完整移植 IntelliJ `Diff.buildChanges` + `Reindexer` + `MyersLCS`：前缀/后缀裁剪、丢弃单侧独有 token、D 上限 `max(20000 + 10*sqrt(N+M), 20000)`（`lcs.rs:42`）；超过阈值时回退到 `crate::by_line::diff` 即 gix-imara-diff Myers（`lcs.rs:44-46`）。词/字符级保留 IntelliJ 的 tie-breaking（`lcs.rs:8` 注释）。
  - 词级 token：word、单个连续文字脚本（CJK/Thai 等）字符、`\n`（`NEWLINE=0`）；ASCII 标点与空白不单独成词，之后由 `match_adjustment_delimiters`（`by_word.rs:320`）用字符 diff 在间隙补标点匹配（`by_word.rs:29-33`, `by_char.rs:134`）。`optimize_word_chunks` 把改动滑到空白边界（`by_word.rs:158`），然后 `match_adjustment_whitespaces` 按策略修正。
  - 字符级 `by_char.rs`: `compare_two_step`（先非空白码点再间隙，`:57`）、`compare_trim_whitespaces`（`:86`）、`compare_ignore_whitespaces`（`:91`）；偏移全部转成 UTF-8 字节且保证 char 边界。
  - 块细化入口 `refine_block`（`lib.rs:242`）把一个 modified block 的文本（含行间 `\n`）送进词/字符细化，按行切分子块（`refine_parts`，`:306`），再 `ComparisonManagerImpl.doSquash` 把相邻 InlineChanges 合并、裁掉块尾多算的换行、映射回原始字节（`:276-300`）。`IgnoreTrimChunks` 会裁掉块边缘纯空白部分甚至整个块（`:256-264`，返回 `Dropped`）。
  - 预算：`refine` 对双侧修改块计算 token 数（Word 模式为词数+标点数，Char 模式为字符数，两 Side 合计 > `MAX_REFINE_TOKENS` 则 `TooBig` 且 `budget.too_big += 1`；累计 `MAX_BAD_LINES=3` 后其余块直接 `TooBig`；纯插入/删除永不细化（`:193-219`）。
- **Moved blocks**：没有独立的 moved-block 检测。文件移动/重命名由 app 层 `crates/app/src/moves.rs`（以及 changeset/rename 相似度计算）处理，不在引擎里。
- **三方 merge**（`merge.rs`）：两路 2-way 行 diff（base→left, base→right）在 base 上 zip 出 `MergeBlock`，计算 kind/`left_changed`/`right_changed`/`resolvable`；`Conflict` 仅当 base、left、right 都非空且 `resolve_simple`（3 路词级 merge 先 Default 后 Ignore）能解时 `resolvable=true`（`merge.rs:1-8` 注释与 `docs/research/intellij-merge-engine.md`）。`merge_inline` 给冲突做两路词 diff 高亮。未移植：greedy resolver、PSI/语义策略、import 处理、取消。
- **性能特征**：见 3.6/3.7 与第 6 节本机实测。行级 mostly-similar 100k 行在 100 ms 内（本机）；细化大块是主要成本（`different-100k Default/Char` 17.7 s 无预算；Lenz app 用 `Budget` 规避）。无取消/deadline 钩子；`gix-imara-diff` 自身无取消（`docs/research/large-binary-encoding.md` 实测：100k shuffled 144 ms、300k 0.9–1.4 s、1M 6–9 s；随机池 100k 240 ms）。

### 3.3 双栏渲染与几何（b）

核心思想：**View（几何/滚动/折叠）→ 每帧生成仅含可视行的 `Frame` → 冷门 `canvas` 手工绘制**。

#### `View` 模型（`crates/app/src/view.rs`，gpui-free）

- `Side { Left, Right }`（`:26-30`），`Kind { Inserted, Deleted, Modified, Conflict }`（`:33-40`），`ScrollMode { Shared, Aligned, Padded, Independent }`（`:43-69`，默认 Shared）。
- `Content { Line(u32), Filler, Fold { hidden, id }, Folded { block, left, right } }`（`:72-82`）：**Filler 行只在 Padded 模式显式插入**（`:1192-1232`），用于对齐长短不一的块；其他模式下两侧独立行流 + 曲线连接带。
- `Row { y: f32 (相对 viewport 顶部的行位置，可小数), content, tint: Option<(Kind,bool)>, inline: Vec<Range<usize>> }`（`:104-113`）。
- `Connector { left:(f32,f32), right:(f32,f32), kind, ignored, block, folded, foldable }`（`:115-128`）——即 IntelliJ 风格的 **Connector 带**，由左右块在各自视口中的行区间定义，空侧 `top==bottom`。
- `Frame { left_top, right_top, left: Vec<Row>, right: Vec<Row>, connectors: Vec<Connector> }`（`:130-138`）。
- `View` 内部（`:194-232`）：`segs: Vec<Seg>`（equal run / Change Block 在左右及“combined 空间”的映射；`Seg` 含 `l0,ln,r0,rn,c0,cn,u0,un`）、`rows_left/right: Vec<DRow>`（原始行/折叠区/折叠块）、`folded: HashSet<u32>`、`expanded: HashSet<u32>`、`collapse: bool`、`inline_left/right: Vec<Vec<Range<usize>>>`（按行拆好的行内高亮）、`layout: u64`（变更时自增的 stamp，用于 cache 失效）、`unified: bool`。
- **对齐/同步滚动四模式**（`:42-69`, `:1080-1232`）：
  - `Shared`（默认）：两栏共享一个 combined-space 顶部位置；`side_top` 用 `combined_to_side` 做分段线性映射，一侧经过另一侧缺少的行时该侧“暂停”（单元测试 `shared_scroll_pauses_left_side_over_inserted_lines`, `view.rs:1430-1436`）；`line_frame` 给两侧各自生成视口行；连接带按块画在中间 gutter。**没有 Filler 行**。
  - `Aligned`：两侧各自有 `left_top`/`right_top`，但滚动一侧时另一方跟随跳到对应行（`aligned_follower_jumps_over_lines_the_leader_lacks`, `:1439-1445`）；无 Filler 行；跳跃不是平滑 padding。
  - `Padded`：一个 combined 滚动位置，短侧用 `Content::Filler` 填齐；`padded_frame`（`:1193-1232`）按段生成可视行与 Filler。
  - `Independent`：两侧完全独立滚动（`:1457-1464`），但跳转到 change 时仍把两侧对齐（`:1467-1479`）。
  - 横向滚动：除 Independent 外两栏共享一个 `hscroll`（`horizontal.rs:18-47`）。
- **虚拟化**：不是 GPUI 的 `uniform_list`。`View::frame()`（`:1111`）只构造 `[top.floor(), top + viewport_rows]` 范围内的 `Vec<Row>`（`line_frame:1168-1169`, `padded_frame:1195-1224`, `unified_frame:1132-1154`），通过 `segs` 二分 (`partition_point`) 跳过屏幕外段；`connectors` 也只保留与视口相交的块（`:1171-1182`）。语法 span 只查询可视行对应的原始行区间（`ui/mod.rs:3510-3542` `visible_runs`）。行高固定（`line_h() = 20 * font_size/13`，`ui/mod.rs:126-127`），所以不需要 GPUI 布局。`rows_left/right` 元数据为全部行各一条 `DRow`，`rebuild()` 时重建；100k 行成本低（约百 KB 级 + 一次遍历）；每帧只分配视口行数（约 40–80 行）。
- **折叠**：
  - Collapsed Region（未改动区折叠）：每块 Change Block 前后保留 `CONTEXT = 4` 行，中间隐藏区变成一条 `DRow::Fold { hidden, id, start }`（`:85`, `rebuild:401-424`）；`toggle_collapsed` 默认在 GUI 里是开的（`set_collapsed`, `:495`；`ComparisonSession::new` 中 `collapse: true`，`comparison_session.rs:58`）。
  - Folded Change Block：整块可折叠为一条 `DRow::Folded { block, start }`（`toggle_fold :699`, `can_fold :715` 要求至少一侧 > 1 行；`fold_blocks` 按文本记忆折叠状态，`comparison_session.rs` 的 `folds`）。
  - 所有折叠/展开都保持 anchor 行不跳（`anchor_line` / `place_left_at`）。
- **Change 导航**：`step_change(forward)`（`:814`）在 `change_segs()` 上走；`go_to_change`（`:851`）把块放到锚点行；`current_change`（`:803`）按锚点位置算；`reveal`（`:670`）按需展开折叠区并滚动；`go_to_line`/`step_line`（`:629`, `:651`）跳过 Collapsed Region。支持 `n/p`、`F7/Shift+F7`。
- **懒细化（Inline Changes）**：`blocks_to_refine()`（`:285-299`）扫描视口上下半个屏内尚未细化的块，交给后台 `refine`，`apply_refinements()`（`:311-348`）写回；若块行范围因 `IgnoreTrimChunks` 变化或 drop，则重建布局。`attach_line_lengths()`（`:518-552`）把块级字节 offset 拆到每行，供绘制；`inline_on(side,line)` 查询。
- **Unified 模式**：`set_unified(true)`（`:1108`）；`unified_frame`（`:1131-1162`）把删除行（左）与未变/新增行（右）按 `Seg.u0/un` 交错到一列，无连接带，折叠块一行。
- 其它：`RecomparePosition`/`retain_recompare_position`（`:480-492`）在切换空白/高亮选项重新比较时保留滚动位置、展开状态、折叠状态与导航位置；`Presentation` 用于 markdown 等场景。

#### 绘制（`crates/app/src/ui/mod.rs` + `crates/gpui/src/lib.rs`）

- 唯一的 Render 主体是 `Viewer`：`div()...child(canvas(|_,_,_|{}, move |bounds,_,window,cx| { ...手工绘制全部... }))`（`ui/mod.rs:3956-4200`；`impl Render for Viewer` 在 `:3610`）。`paint` 回调内：
  - 画侧栏、顶部 header（状态/路径/编码/位置）、底部状态条、toast、find bar 等。
  - 空白判断 Split / Unified / Merge / Image / Markdown：
    - Split：`paint_side(left)`、`paint_side(right)`、`paint_sticky(...)`（sticky 声明行覆盖顶部）、中间 `GUTTER_W = 72.0` 用 `palette.gutter_bg` 填充、`paint_connectors(...)`（`ui/mod.rs:4040-4047`）。
  - `paint_side`（`:4239-4301`）：用 `window.with_content_mask(Some(clip(bounds, x, w)))` 裁剪；先画 blame 列（可选，宽 `ann_w`），再遍历视口 `rows`：
    - 行背景：`shade(palette, kind, ignored, tint)`；Filler 行用更浅的 0x60 透明 tint（`:4269-4275`）。
    - 行文本：`lenz_gpui::paint_row(window, cx, metrics, palette, bounds, x, w, hscroll, &TextRow)`（`:4278`；实现 `crates/gpui/src/lib.rs:169-188`）。
    - PR review thread 小圆点（`:4279-4287`），Folded Block 单行文字（`:4290-4293`），Collapsed Region 安静色带 + "⋯ N unchanged lines"（`:4294-4298`）。
  - `paint_row`（`crates/gpui/src/lib.rs:169-188`）：先画 6 字符右对齐行号（`palette.num_fg`），再 `with_content_mask` 裁剪文本区，`colored_text`（`:115-167`）把 `fg`（语法色）与 `bg`（Inline Change / 查找命中 / 选区）按所有边界切分成 `TextRun{ len, font, color, background_color }`，`shape_line(...)` 后先 `paint_background` 再 `paint`；最后按 `ShapedLine::x_for_index` 计算列 x 画 2px 宽 caret（`:181-186`）。
  - 行内差异高亮（`ui/mod.rs:3538-3601` `resolve`）：
    - 先把可视行的 syntax spans 拿到；
    - `display_line(full)` 对超长行截断（`LONG_LINE = 10_000`，`crates/content/src/display.rs:7`）并返回显示字节到源字节的映射 `map`；
    - inline ranges 映射为显示范围并取 `theme::change_color(palette, kind, ignored, &palette.inline)` 作为背景；
    - **可读性修正**（`:3563-3570`）：在 changed word 的背景上，优先保留语法前景色并用 `palette.readable_on(*c, *fill)` 计算可读前景色，最后再叠 `palette.fg`；不满足对比度的语法色回退为默认前景（注释举例 strings 在暗色主题 modified-word 背景上只有 1.1:1）。
    - 选区、caret、查找命中（`found_bg`）叠加到 `TextRow`。
  - **连接带（Connector）绘制**（`paint_connectors`, `ui/mod.rs:4315-4390`）：这是 IntelliJ 式的关键视觉：
    - 对每个 `Connector`，在中间 gutter（`GUTTER_W=72`）用 `PathBuilder::fill()`：`move_to(gx, lt)` → `cubic_bezier_to(gx1, rt; mid0, lt; mid1, rt)` → `line_to(gx1, rb)` → 反向 cubic 回 `lb` → `close()` → `window.paint_path(path, Hsla::from(rgb(shade(...tint))))`（`:4327-4335`）。空侧保持至少 1px 边（`max(lt+1.0)`，`:4325-4326`）。
    - 上下边缘各画一条 1px 描边贝塞尔（`PathBuilder::stroke(px(1.))`，`:4370-4376`）。
    - 可折叠块在 gutter 画小三角（`PathBuilder::fill()`，`:4336-4353`）；可写侧在 gutter 边缘画 `≫`/`≪` 双箭头（`PathBuilder::stroke(px(1.5))`，`:4354-4369`，`ARROW_W=22`，`arrow_rows` `:4308-4311`）。
    - 空侧（纯插入/删除）在对应 pane 顶部画 2px 横线 marker（`:4380-4389`）。
  - Sticky scroll（`:4229-4236`）把当前作用域声明行钉在 pane 顶部，用过 `paint_side` + 底边框。
  - 滚动条/分栏拖动：`ui/scrollbars.rs`, `ui/panes.rs`, `ui/horizontal.rs`；文件树/侧栏 `paint_sidebar`（`:3415`）。
  - 绘制完全在单个 canvas 回调中按固定行高定位，因此每一帧只对可视行做文本 shaping（GPUI 内部有 line layout cache）。没有使用 GPUI 的 flex 布局来承载 Diff 行（只在窗口外层 div 上）。

#### 命中测试 / 交互与行级操作

- 鼠标坐标→ (side, display row, byte/char column)：
  - `pane_at(window, x)`（`ui/mod.rs:2062-2074`）：按分栏宽度 + gutter 判断落在左/右 pane，并给出相对文本起点的 x（扣行号、annotation 宽、加 hscroll）。
  - `content_at(side, y)` 用 `(y - top) / line_h` 查当前 `frame` 里的 Row（在点击处理里多次使用）；`pos_at(window, side, line, tx)` + `column_at`（`crates/gpui/src/lib.rs:196-204`）用 GPUI 文本系统 `shape_line(...).closest_index_for_x` 做像素→字符列命中，并处理 tab 展开与显示截断映射。
  - `side_at`（`:2080`）在 Unified 下选择实际显示的那一侧；`pane_side`（`:2087`）。
- 选择（`crates/app/src/selection.rs`）：光标查询 `Selection::caret/word/all`；单击定位、Shift+单击扩展、双击选词、三击在后台任务里选“语法组”（`ui/mod.rs:2467-2493` 注释与代码）；拖选超出 pane 边缘自动滚动（`drag_tick` + `lenz_gpui::scroll::drag_rows`，`:2700-2725`）；方向键/Page/Home/End 移动 caret（`caret_key`, `:2719-2730`）；选区跨行/跨折叠区语义在 `selection.rs:1-5`。复制：`Copy` / `CopyReference`（后者带路径+行号语境，见 `commands::CopyContext` 与 `commands.rs`）。
- 右键菜单（`on_right_down`, `ui/mod.rs:2572-2668`）：不在选区上时先把光标放到该行；菜单项按上下文：`Copy`/`Copy Reference`（有选区时）、`Fold`（块可折时）、`Move change to right/left`（可写时，即把整块从另一侧复制到该侧草稿）、`Open with editor`、`Annotate with blame`/`Hide annotations`、PR 相关项。菜单是手工绘制的 `Menu { x, y, items, hover }`（键盘 ↑↓/Enter/Esc 也可操作）。
- Gutter 点击（`mouse_down`，`:2414-2437`）：点 `≫`/`≪` 箭头触发 `move_change(block, onto)`；点连接带/箭头折叠或展开块。
- 行/折叠区点击（`:2440-2472`）：Folded Block 点击展开；Collapsed Region 点击展开；行点击设置选区；大文件占位提示点击/Enter 触发“Compare anyway”；PR thread 点击数字 gutter 打开 thread。
- 折叠/展开：`x` 折叠/展开当前块，`Shift+X` 全部展开，`z` 开关折叠未改动区（快捷键表 `ui/mod.rs:590-630`，按键处理 `:3198-3225`）。
- 移动/接受/拒绝式操作：
  - Diff view 的 `Move Change Block`（`alt-shift-→/←` 或 gutter `≫/≪` 或右键）：`move_change` → `edit_session::EditCommand::Apply { block, onto }`（`ui/mod.rs:1356-1358`，`edit_session.rs:6`），把另一侧整块复制到本侧**草稿**；不直接写盘，需 `Ctrl+S` 保存（保存写回时保留原编码/EOL；Windows 使用 `ReplaceFileW`）。支持 `Undo`/`Redo`、`UndoApplied(id)` 选择性撤销单条 applied change、`History` 列表（`edit_session.rs:1-66`, `:138-180`），`Revert` 菜单项。
  - Merge view（`ui/merge_view.rs`）：三栏 Ours/Base/Theirs/Result，gutter 带 Ours/Theirs/Both/Base 控制（`merge_view.rs:649-760` 附近），`alt-shift-→/←/↓/backspace` 对应 Take Ours/Theirs/both/keep Base；`resolve_simple` 魔法棒；`ctrl-s` 保存，`ctrl-enter` Done。它给 spec 3.2 #13/#14 的交互与撤销模型提供了现成参考。
- 键盘导航：`n`/`Alt+Down` 下一个 change，`p`/`Alt+Up` 上一个，`F7/Shift+F7`（`:3212-3214`）；`→/←/↑/↓` 移动 caret / 滚动；`PageUp/PageDown/Space`；`Home/End`；`g` 或 `Ctrl+G` 跳转行（`:2147` 等）；命令面板 `:` 或 `Ctrl+Shift+P`/`F10`（`:3090` 附近）；`?` 帮助；`Tab` 切换 pane；`[`/`]` 切文件；`w` 循环 Whitespace Mode，`i` Ignore Case，`h` 循环 Highlight Level，`s` 循环 Scroll Mode；`Alt+←/→` 前进/后退导航；`Ctrl+F` 文件内查找，`Ctrl+Shift+F` Change Set 搜索。`on_key` 总入口 `ui/mod.rs:3018`。
- 滚轮（`on_wheel`, `:3255`）：垂直滚动按当前焦点侧 lead；Shift/横向滚动支持；`lenz-gpui::scroll` 做平台归一化（Windows 滚轮 delta 已在 0.0.32 统一）。
- 行内搜索：`crates/app/src/find.rs` + `lenz_gpui::find` 绘制查找框/计数/错误；只对可视行取命中（`visible_find_hits`, `ui/mod.rs:3525-3535`），命中在 `TextRow.bg` 用 `palette.found_bg`，滚动条上打 mark。
- **缺失（相对 spec 3.3）**：没有 hover 行提示条/悬浮按钮（`on_mouse_move` 只处理拖动、滚轮、滚动条、侧栏 hover 与右键/菜单 hover，`ui/mod.rs:2672-2738` 无代码行 hover 状态）；没有批注锚点/批注气泡/批注 gutter；没有「复制代码」「复制路径和行号」的 hover 按钮（已有右键菜单 `Copy`/`Copy Reference` 与快捷键，复制路径行号的核心逻辑可沿用 `commands.rs::CopyReference`）；没有逐行“添加批注/查看批注”入口。这些需要我们的 Review 面板与注释层新增。

### 3.4 语法高亮（c）

- **引擎选择：tree-sitter（`tree-sitter 0.27`）**，非 syntect。`crates/content/src/highlight.rs` 是自研的轻量查询器（不用 `tree-sitter-highlight` 整文档高亮），因为要按可视字节范围查询并支持取消。
- 支持语言（`highlight.rs:17-40` 表）：Rust、C、C++、Go、Zig、Java、Kotlin（`tree-sitter-kotlin-sg`）、C#、Python、Ruby（上游 scanner fix，根 manifest 用 git patch rev `ad907a69`）、PHP、Lua、Bash、JavaScript/JSX、TypeScript/TSX、HTML、CSS、JSON、YAML、TOML、SQL（`tree-sitter-sequel`）、Markdown、Dockerfile（`tree-sitter-containerfile`）、Makefile、XML（`xml-rs` 校验 + 自写 lexer）、Env（自写 lexer）。未做 injections 与 locals queries。
- 流程：
  - `detect(path, first_line)`（`:214` 附近）按文件名/扩展名/shebang 检测语言。
  - 后台语法线程池 `on_worker`（`:553-583`）：`SYNTAX_WORKERS` 上限（small pool，最多一次解析两侧/三侧），每个 job 结束调用 `release_freed_memory()`（Linux `malloc_trim` / Windows `HeapCompact`? 见 `syntax_arena.rs:106` `VirtualAlloc`），避免保留峰值内存。
  - `parse_with(lang, text: Arc<str>, want, current)`（`:550`）：parse 出 tree 后，用 `QueryCursor::set_byte_range(window)` 分块 `HIGHLIGHT_CHUNK=256` 行查询 spans（`:721-760` 附近），`set_match_limit(1024)`，通过 `QueryCursorOptions::progress_callback` 查询取消回调 `current`；`PARSE_LIMIT=10s`（`:117` 附近）超时则 `Parsed::limited_plain(text)` 并显示提示 `LIMIT_NOTE`；还可在同一次 parse 中产生 folds、declarations、tests、syntax errors（`Want`）。
  - **缓存形态**：不保留 syntax tree 与源文本副本（"No syntax tree or duplicate source text survives the background job." `highlight.rs:197-198`）；`Parsed { offsets: Vec<usize> per line, spans: Vec<Span{start:u32,end:u32,capture}> }`（`:198-209`），紧凑；`spans(Range<usize>)`（`:708`）只取请求行范围（按行区间查），`capture_at(line, byte)` 用于语义命中。`parse` 结果保存在 `Loaded { parsed: [Option<Arc<Parsed>>; 2], ... }`（`ui/mod.rs:236` 起 `struct Loaded`），并配合 `LOADED_CACHE_BYTES` 驱逐（`trim_loaded`，`parse_in_background` `ui/mod.rs:1721-1752`）；调用 `parse_with` 时传 `current` 闭包（持有 `Weak`/`Arc` 引用检查 obsolete），文档切换则旧任务自动退出。
  - 颜色映射在 UI 层：`Capture` 由 `lenz_gpui::color`/主题映射为 `u32` RGB（`syntax_color(palette, capture)`，`ui/mod.rs`）；syntax 只提供前景，diff 背景由 `TextRow.bg` 提供，两者用 `TextRun{color, background_color}` 合成。
- 文本 shaping / layout 缓存：GPUI 的 `WindowTextSystem::shape_line` 自带 line layout cache（`gpui-0.3.0/src/text_system/line_layout.rs` 中有 `shape_line_shares_its_text_with_the_layout_cache` 测试）；Lenz 自己还缓存：
  - `Loaded.columns[side]`：每侧最宽列数（`horizontal.rs:14-16`，`get_or_insert_with(|| columns(lines))`），首次水平滚动时按需计算一次。
  - `char_w`：首帧用 `shape_line("0000000000")` 测一次宽度（`ui/mod.rs:3669-3673`）。
  - syntax `Parsed` 缓存、per-window doc cache (`loaded`) 与 diff cache (`DiffCache` keyed by `(Options, View, Budget)`，`comparison_session.rs:15-24`)。
  - find 命中按 `(find id, layout stamp)` 缓存（`scrollbar::Cached`）；`LayoutStamp`/`next_stamp`（`view.rs:18`）避免误用旧缓存。
- 显示安全与长行（`crates/content/src/display.rs`）：`LONG_LINE = 10_000` 截断显示并在尾部显示 "… N more characters"；`cap_marks` 限制同字符组合音标数 `MAX_MARKS=30`；`hides_text`/`show_bidi` 把 C0/C1 控制字符和 Unicode 双向嵌入/覆盖/隔离控制符（Trojan Source, CVE-2021-42574）替换为 U+FFFD；`expand_tabs` 处理制表符列宽；`display_line` 返回显示文本+源字节映射。非常值得直接借用（MIT）。

### 3.5 大文件 / 二进制 / 编码 / 换行符

- 常量：`crates/app/src/document.rs:97` `pub const LARGE: u64 = 20 << 20;`（20 MiB/侧，超过则先显示 `Placeholder::Large { bytes }` 和 "Large file (…) — press Enter or click here to Compare anyway"（`ui/mod.rs:3772-3781`），用户确认后 `force=true` 才读并 diff）。`read_sides`（`document.rs:102-108`）只 stat 大小，不读内容。
- 二进制：`crates/content/src/encoding.rs:71-73` 沿用 git 的 `buffer_is_binary`（前 8000 字节有 NUL 即 binary），但 UTF-16 BOM 例外按文本解码（UTF-32 BOM 仍当 binary）。二进制/图像在 `PreparedDocument::load`（`document.rs:45-95`）分流到图像查看或 `Placeholder::Binary { sizes, differ }`，只做字节比较显示 "Binary file — sizes — bytes differ/identical"（`ui/mod.rs:3772-3778`）。
- 编码：`crates/content/src/encoding.rs:1-67` 管线：BOM（UTF-8/UTF-16LE/BE）优先 → 声明编码（git `working-tree-encoding` 等标签）→ 有效 UTF-8（零拷贝借用）→ 对前 64 KB 用 `chardetng` 猜测 → `encoding_rs` 解码替换非法字节为 U+FFFD（标记 lossy）。返回 `Decoded { text, encoding, had_bom, lossy, hides_ascii }`；头部显示非 plain UTF-8 编码，双方编码不同/有损有 notice；`encoding` 使用 `encoding_rs 0.8.42`、`chardetng 1.0.0`（`crates/content/Cargo.toml:29-30`）。
- 换行符：`split_lines` 只在 `\n` 切并把行尾 `\r` 去掉（`engine/lib.rs:87-96`），因此 CRLF vs LF 按内容比较相等；`line_ending(text)` 报告每侧 `None/Lf/CrLf/Mixed`（`engine/lib.rs:76-85`），`TextDocument::new` 若双方不同则 `line_endings=Some((l,r))`（`document.rs:115-117`），状态栏显示（`ui/mod.rs:3764`）。保存时按原始 side 字节快照写回（保留原 EOL/BOM/编码），见 `write.rs` / `Snapshot`。
- 长行：`display_line` 截断显示；水平滚动范围用 `horizontal::columns` 按显示列宽（含 tab 4 列、截断提示列数）计算（`horizontal.rs:4-16`），每侧/共享按 ScrollMode （`horizontal.rs:18-47`）；复制/选区始终使用原始完整行文本（`resolve` 注释 `ui/mod.rs:3546-3548`）。
- 大文件降级：`document.rs` 的 2 秒 diff 耐心值 `DIFF_PATIENCE = Duration::from_secs(2)`（`ui/mod.rs` 顶部约 `:76`）；`Viewer::diff` 在后台计算行级 diff，超时未完成则先显示两侧纯文本并加 banner（超时任务里 `expire`，`ui/mod.rs:1660-1673`）；`lenz_engine::compare_lines` 很快，细化按视口懒加载。没有强制文件硬上限；`force` 后允许 diff >20 MiB。

### 3.6 性能文档与实测数字（d）

#### 上游文档（Linux，release，Xvfb + llvmpipe 软件渲染，见 `docs/performance.md:147-194`）

| 负载 | GUI 首帧 | TUI 首内容 | GUI RSS | TUI RSS |
|---|---:|---:|---:|---:|
| 小文本对 | 95 ms | 6.7 ms | 185 MiB | 9.1 MiB |
| 生成 100k 行对 | 158 ms | 27 ms | 237 MiB | 53 MiB |
| 完全不同 100k 行对 | 232 ms | 27 ms | 247 MiB | 54 MiB |
| 两张 4096×4096 PNG | 177 ms | 64 ms | 704 MiB | 138 MiB |
| 100k 行三方 merge | 266 ms | 169 ms | 288 MiB | 96 MiB |
| 仓库 log 500 commits | 114 ms | 14 ms | 186 MiB | 9.9 MiB |
| 1000 小改动文件 | 102 ms | 11 ms | 186 MiB | 10 MiB |

交互（同表 `docs/performance.md:165-172`）：100k 行 diff Page Down GUI 15.7 ms / TUI 0.58 ms；100k merge Page Down GUI 15.9 / TUI 0.89 ms；仓库 log 移动 GUI 16.0 / TUI 0.25 ms。

共享核心组件（`docs/performance.md:182-194`）：生成 100k 行 word diff 40 ms；完全不同 100k 行 word diff 182 ms；100k 三方 merge 72 ms；100k 行 find 4–8 ms；4K image blend 32 ms；100 万 commits 布局 315 ms。

2026-10-18 依赖刷新的一轮全量测试（`docs/performance.md:69-82`）：生成 100k word diff 34.24 ms（before 34.64）；100k merge 62.56 ms（before 61.23）；syntax parse 282.45 ms（before 337.78）；小 GUI 首帧 118 ms；生成 100k GUI 首帧 182 ms、settled RSS 256.4 MiB；TUI 首内容 21.72 ms、RSS 53.55 MiB。

macOS（M2，`docs/performance.md:195-215`）：小文本 GUI 231 ms/90 MiB，生成 100k 294 ms/143 MiB，完全不同 100k 348 ms/152 MiB，100k merge 401 ms/194 MiB；100k diff 帧渲染 0.25 ms；共享核心生成 100k word diff 38.6 ms，完全不同 153 ms，merge 70.7 ms。注意文中明确指出 "Native macOS/Windows ... remain unverified"。

`syntax-highlighting.md` 100k 行实测表（Linux）：syntect 5.3 onig parse+style Rust 1225–1250 ms / JS 3601–3728 ms；two-face onig 1366–1381 / 4888–4911 ms；syntect fancy Rust 4318 / JS 13035 ms；tree-sitter 0.27 parse only 154–171 / 210–212 ms，parse+highlight（tree-sitter-highlight）322–342 / 614–629 ms；单行编辑后增量 re-parse 3–10 ms。stripped 二进制大小：syntect defaults 1.57 MB；tree-sitter runtime+Rust 3.52 MB；30 语言（arborium）48.5 MB（5 MB gzip）；112 语言 167 MB。

其它性能文档：`docs/code/performance.md`（1547 行，主要是 Lenz Code 编辑器/LSP/索引实验 2026-10-18 至 21）、`docs/code/release-0.0.7-performance.md`、`release-0.0.8-performance.md`（0.0.7→0.0.8 与 gpui v1.24.2→v1.26.2 对比：Code GUI 打开 2000 行 Rust 约 159–165 ms，Diff TUI 100k 首内容 34.8 ms，Diff GUI 首帧 250–253 ms / RSS 217–219 MiB，无回归 ≥1 ms）、`docs/commit-panel-performance.md`（提交面板布局前后：GUI 首帧 138→141 ms，Page Down 11.93 ms，Find next 11.54 ms）、`docs/shared-features-performance.md`。`docs/optimization-notebook.md` 记录实验过程。

#### 本机实测（Windows 11, i7-10700, 独立 `lenz-engine-probe`, `cargo bench --bench engine`）

说明：探针没有套用 Lenz 根 `[profile.release]`（上游根 manifest 有 `overflow-checks = true`, `debug = "line-tables-only"`；默认 release opt-level=3 无 LTO）；硬件也不同于上游机器，不能直接横向对比。`cargo bench` 编译耗时 10.96 s。

```
generated-100k Default/Word      median  95.9 ms  min  84.5 ms (11 runs)
generated-100k Default/Char      median 137.2 ms  min 125.4 ms (11 runs)
generated-100k Default/Line      median 112.3 ms  min  97.4 ms (11 runs)
generated-100k Trim/Word         median  93.1 ms  min  87.8 ms (11 runs)
generated-100k Trim/Char         median 128.8 ms  min 125.4 ms (11 runs)
generated-100k Trim/Line         median  84.5 ms  min  80.5 ms (11 runs)
generated-100k Ignore/Word       median 119.8 ms  min 111.6 ms (11 runs)
generated-100k Ignore/Char       median 157.5 ms  min 134.0 ms (11 runs)
generated-100k Ignore/Line       median 134.6 ms  min 101.0 ms (11 runs)
generated-100k IgnoreTrimChunks/Word median 119.8 ms min 103.1 ms (11 runs)
generated-100k IgnoreTrimChunks/Char median 153.5 ms min 140.8 ms (11 runs)
generated-100k IgnoreTrimChunks/Line median 125.8 ms min  98.9 ms (11 runs)
different-100k Default/Word      median 464.0 ms  min 425.9 ms (3 runs)
different-100k Default/Char      median 17686.6 ms min 17686.6 ms (1 run)   <-- 注意！
different-100k Default/Line      median 387.8 ms  min 329.2 ms (3 runs)
merge-100k Default               median 303.6 ms  min 273.6 ms (11 runs)
merge-100k Ignore                median 382.4 ms  min 286.3 ms (11 runs)
split_lines 50 MB                median  45.0 ms  min  38.4 ms (11 runs)
```

- `tokio 1.52.1 -> 1.53.1` 的 change-set 子项因本地 registry 没有两个版本被 bench 自动跳过（不影响结论）。
- bench 源码注释自己写明 `different-100k Default/Char`："Char refinement of the one 100k-line block takes seconds"（`benches/engine.rs:73`）；这说明 `compare()` 无预算。**Lenz GUI 自身不走 `compare()`**：它用 `compare_lines`（`document.rs:236-242`）+ 视口懒细化 `refine`（`document.rs:251-260`，带 `Budget`），大块超过 100k token 会变 `TooBig` 行级显示（`engine/lib.rs:193-216`），3 次超限后剩余块不再尝试。
- 本机 generated-100k word diff 约 95.9 ms，为上游文档 34–40 ms 的约 2.4–2.8 倍；merge 303.6 ms vs 61–72 ms。可能是 CPU 年代差异 + profile 差异（上游 release 开 overflow-checks；本机默认 release 无）与测量环境不同；不管原因，本机基线说明 「100k 行 diff 在 UI 线程同步跑」不可接受，必须后台执行 + 缓存/增量，这也符合 spec 14 要求。

### 3.7 `docs/research/gui-toolkit.md`：评估与选择 GPUI 的理由（e）

该文档日期 2026-10-01，针对 5 个标准评估 gpui、egui、iced、Tauri、Slint、Floem、Xilem/Masonry、Makepad：(1) 自定义绘制 Connector；(2) 大文本；(3) 平台（当时需求是 Hyprland Wayland + macOS）；(4) 是否有独立 crate；(5) 维护/稳定性。

- 选择：**gpui（Zed git tag 精确 pin，同 tag 的 `gpui_platform`）**；runner-up egui。明确写 "Do not use the crates.io `gpui` crate"，因为当时 crates.io 最新 0.2.2（2025-10-22）已一年未更新，README 要求的 `gpui_platform` 在 crates.io 404；Zed 团队称无资源把 GPUI 抽出独立维护（discussion #30515）。今天环境里已有 crates.io `gpui 0.3.0`、`gpui_platform 0.3.0`（以及 Windows/D3D11 后端），形势已变化，但其评估维度仍适用。
- 选 gpui 理由：
  - 为代码编辑器而生（Zed 自 v0.224 起默认 side-by-side split diff）。
  - 所需原语齐全：`TextRun { color, background_color }` 一趟同时搞定语法色与行内背景；`uniform_list` 固定行高虚拟化；`PathBuilder::cubic_bezier_to` + `window.paint_path` 在 `canvas` 里画 Connector 带；`gpui-component` 证明有 Apache-2.0 编辑器组件（但 Lenz 最终未依赖它，而是自绘）。
  - 已有外部应用：GitComet、JayJay、gpui-component（Longbridge Pro）。
  - 风险：无 semver、API 经常 breaking、文档薄、需读 Zed 源码、Wayland fractional scaling 问题；许可证陷阱：Zed `editor` 是 GPL-3.0-or-later，可以依赖 gpui（Apache-2.0）但不要复制 Zed editor/diff 代码（**Lenz 遵守了这一点**）。
- 明确写「没有 toolkit 免费给 Connectors」：Zed split diff 用 spacer + 同步滚动，不画 IntelliJ 式曲线；Connector 必须自己画在 gutter element 中（非凸形状，egui 的 convex-only fill 是硬伤，需要手拼 Mesh）。这也解释了 Lenz 最终选择全 canvas 自绘 + `PathBuilder` 贝塞尔，而不是 GPUI Kit 组件。
- egui 被淘汰原因：方案 (1) 需手写 Mesh；(2) 立即模式每帧重跑需自己缓存 galley；(3) Hyprland 键盘/退出问题；以及当时单机 spike 尚未测 100k 行性能（文档承认所有候选都缺测量，计划一天 spike 验证 100k 行 + 两侧独立滚动 + 一条贝塞尔）。本节是我们做 GPUI/Windows 验证与 Connector 设计时的直接依据。

---

## 4. GPUI 版本与 API 漂移风险评估

### 4.1 版本事实

- Lenz 根 `Cargo.toml`：
  ```toml
  gpui = { git = "https://github.com/zed-industries/zed", tag = "v1.29.2" }
  gpui_platform = { git = "https://github.com/zed-industries/zed", tag = "v1.29.2" }
  [patch."https://github.com/zed-industries/zed"]
  gpui_linux = { path = "vendor/gpui_linux" }
  ```
  另 patch `async-task`、`calloop`、`khronos-egl`、`tree-sitter-ruby` 的 git rev。
- `Cargo.lock:2479-2481`：`name = "gpui"`, `version = "0.2.2"`, `source = "git+https://github.com/zed-industries/zed?tag=v1.29.2#2de9e435a5d98657f35c260b5f4dd0979df659e6"`。即 **zed v1.29.2 的 Cargo 包版本号是 0.2.2**（不是 crates.io 那个 2025-10 的 0.2.2；是同版本号不同来源）。Lenz 用 `Cargo.lock` 钉死 commit。`gpui_platform` 在同一 zed tag。
- 当前 crates.io：`gpui 0.3.0`（本机 registry 已 fetch：`~/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/gpui-0.3.0/`，`license = "Apache-2.0"`，edition 2024），`gpui_platform 0.3.0` + 各平台后端 `gpui_platform_windows 0.3.0`、`gpui_platform_macos`、`gpui_platform_linux`、`gpui_platform_web`、`gpui_platform_ios`、渲染器 `gpui_renderer_d3d11 0.3.0`、`gpui_renderer_wgpu 0.3.0`、`gpui_scheduler`、`gpui_util`、`gpui_shared_string`、`gpui_macros` 等（均在本地 registry 目录）。
- gpui 0.3.0 的 `gpui` 默认 features：`font-kit`, `wayland`, `x11`, `windows-manifest`；`gpui_platform 0.3.0` 默认 `multithreaded`，Windows 分支使用 `gpui_platform_windows::WindowsPlatform::new(headless)`（`gpui_platform-0.3.0/src/gpui_platform.rs:13` `application()`, `:68-75` `current_platform` cfg_select）；`gpui_platform_windows 0.3.0` 默认 features 含 `gpui/default`, `d3d11`，依赖 `gpui = "=0.3.0"`（本地 registry `Cargo.toml`）。Windows 端已有 Direct3D 11 渲染器（`gpui_renderer_d3d11`）。gpui-kit 1.0.0 固定 `gpui =0.3.0`、`gpui_platform =0.3.0`（features font-kit,wayland,runtime_shaders），所以用 crates.io 0.3.0 与 GPUI Kit 生态版本一致。

### 4.2 Lenz 用到的 GPUI API vs `gpui 0.3.0` 源码核对（读源码核对，未编译）

| Lenz 用法 | Lenz 位置 | `gpui 0.3.0` 对应（源码 file:line） | 兼容性判断 |
|---|---|---|---|
| `TextRun { len, font, color, background_color: None, underline: None, strikethrough: None }` | `crates/gpui/src/lib.rs:139-140, 153-160, 202` | `src/text_system.rs:1186-1200` 字段同名同序；`underline: Option<UnderlineStyle>`、`strikethrough: Option<StrikethroughStyle>`，`None` 仍可用 | 兼容（`None` 即可；若设置样式需换类型） |
| `window.text_system().shape_line(SharedString, px(font_size), &[TextRun], None)` | `crates/gpui/src/lib.rs:143, 164, 201` | `src/text_system.rs:784-790` 签名 `(&self, SharedString, Pixels, &[TextRun], Option<Pixels>) -> ShapedLine` | 兼容 |
| `ShapedLine::paint(point(px,px), px(line_h), TextAlign::Left, None, window, cx)` | `crates/gpui/src/lib.rs:144, 165` | `src/text_system/line.rs:107-115` 同签名，返回 `anyhow::Result<()>` | 兼容（`let _ =`） |
| `ShapedLine::paint_background(...)` | `crates/gpui/src/lib.rs:164` | `src/text_system/line.rs:158-167` 同签名 | 兼容 |
| `ShapedLine::x_for_index(at)` / `closest_index_for_x(px(x))` | `crates/gpui/src/lib.rs:182, 202` | `ShapedLine` 用 `#[deref]` 解引用到 `Arc<LineLayout>`（`line.rs:43-49`），`LineLayout::{closest_index_for_x :267, x_for_index :297}`（`line_layout.rs`） | 兼容（通过 Deref） |
| `window.paint_quad(quad(bounds, px(0.), color, px(0.), transparent_black(), Default::default()))` | `crates/gpui/src/lib.rs:109-118` | `src/window.rs:8848-8862` `quad(...)` 同参数；`window.rs:5493 paint_quad`；`color.rs:950/960 From<Hsla>/From<Rgba> for Background` | 兼容 |
| `Hsla::from(rgb(c))` / `rgba((..)|0x60).into()` | `crates/gpui/src/lib.rs:32, 107`; `ui/mod.rs:4273` | `color.rs:14/20 rgb/rgba`；`color.rs:677 From<Rgba> for Hsla`；`color.rs:950 From<Hsla> for Background` | 兼容 |
| `PathBuilder::fill()` / `::stroke(px(1.5))`; `.move_to`, `.line_to`, `.cubic_bezier_to(to, ctrl_a, ctrl_b)`, `.close()`, `.build()` | `ui/mod.rs:4327-4377` | `src/path_builder.rs:137 fill`, `:126 stroke`, `:166 move_to`, `:172 line_to`, `:185 cubic_bezier_to`（参数顺序 `to, control_a, control_b` 一致）, `:240 close`, `:284 build -> Result<Path, Error>` | 兼容 |
| `window.paint_path(path, Hsla::from(rgb(...)))` | `ui/mod.rs:4334, 4351, 4366, 4375` | `src/window.rs:5605-5608` `paint_path(&mut self, path: Path, color: impl Into<Background>)` | 兼容（Hsla: Into<Background>） |
| `window.with_content_mask(Some(ContentMask { bounds }), |window| ...)` | `crates/gpui/src/lib.rs:121-123`; `ui/mod.rs:4251` | `src/window.rs:4972-4976` 同签名；`ContentMask { bounds: Bounds<P> }` `window.rs:2839-2842` | 兼容 |
| `canvas(|_,_,_| {}, move |bounds,_,window,cx| {...})` | `ui/mod.rs:3956` | `src/elements/canvas.rs:10-14` 同签名（prepaint `FnOnce(Bounds, &mut Window, &mut App) -> T`，paint `FnOnce(Bounds, T, &mut Window, &mut App)`） | 兼容 |
| `px`, `point`, `size`, `Bounds`, `Pixels`, `Hsla`, `SharedString`, `TextAlign` | 全局 | `geometry.rs:3849 px`, `:112 point`, `:426 size`; 其余 `gpui.rs` re-export | 兼容 |
| `window.viewport_size()`, `is_window_active()`, `request_animation_frame()`, `set_window_title(&str)`, `on_window_should_close()`, `appearance()`, `window.focus(&focus, cx)`, `ElementInputHandler::new(bounds, entity)`, `window.handle_input(focus, handler, cx)` | `ui/mod.rs:3625, 3617, 3653, gui.rs:270, 252, 254, 3933-3935` 等 | `window.rs:3618 viewport_size`, `:3663 is_window_active`, `:3389 request_animation_frame`, `:3737 set_window_title(&str)`, `:7905 on_window_should_close`, `platform.rs:3101 WindowAppearance` + platform `appearance()`, `window.rs:3061 focus`, `input.rs:157-161 ElementInputHandler::new`, `window.rs:6380 handle_input` | 兼容（均为公开 API） |
| `App::open_window(WindowOptions { app_id, focus, titlebar: Some(TitlebarOptions { title, .. }), .. }, |window, cx| ...)`, `gpui_platform::application().run(|cx: &mut App| ...)`, `cx.activate(true)`, `cx.on_window_closed`, `cx.on_app_quit`, `cx.observe_window_appearance/activation` | `gui.rs:205, 214, 323, 331, 278, 286, 247-262` | `app.rs:1768 open_window`; `gpui_platform.rs:13 application`; `app.rs:1830 activate(&self, ignoring_other_apps: bool)`; `app.rs:3132 on_window_closed`; `context.rs:195 on_app_quit`, `:410 observe_window_activation`, `:441 observe_window_appearance`; `platform.rs:2829 WindowOptions`（`:2897 app_id`）, `:3053 TitlebarOptions` | 兼容（`TitlebarOptions` 字段：`title: Option<SharedString>`, `appears_transparent`, `traffic_light_position`；Lenz 用 `..Default::default()`） |
| `cx.listener(...)`, `div().on_mouse_down/on_mouse_up/on_mouse_move/on_scroll/on_key_down(...)`, traits `AppContext`, `BorrowAppContext`, `EntityInputHandler`, `Global`, `EventEmitter`, `InteractiveElement`, `ParentElement`, `Styled`, `Render` | `ui/mod.rs:3888-3954` 等 | `context.rs:241 listener`; `elements/div.rs:791 InteractiveElement` 与 `:125/209/302/389/519` 事件注册（`on_scroll_wheel` 已 deprecated 重命名为 `on_scroll`，但 `on_scroll` 存在）；`gpui.rs:171/301/297`, `input.rs:26`, `global.rs:22`, `element.rs:173/198`, `styled.rs:22` | 兼容（Lenz 已用 `on_scroll`，无 deprecated 调用） |
| `cx.text_system().all_font_names()`, `add_fonts(vec![Cow::Borrowed(bytes)])`, `cx.write_to_clipboard(ClipboardItem::new_string(...))`, `cx.write_to_primary(...)`, `cx.spawn`, `cx.background_executor().spawn/timer` | `crates/gpui/src/lib.rs:104, 51`; `ui/mod.rs:1300, 2564, 1730` 等 | `app.rs:2755 text_system`; `text_system.rs:293 all_font_names`, `:304 add_fonts`; `app.rs:2122 write_to_clipboard`, `:2136 write_to_primary`; `cx.spawn`/executor 在 `app.rs`/`context.rs`/`executor.rs`（本表未逐行列出） | 已确认字体/剪贴板 API；`cx.spawn`/executor 细节列为低风险适配点 |
| `FontFallbacks::from_fonts(Vec<String>)`, `Font`, `FontWeight`, `FontStyle`, `font(...)`, `LineLayout` | `ui/mod.rs`/`markdown.rs` | `text_system/font_fallbacks.rs:9, 18`; `text_system/line_layout.rs:21` | 兼容 |
| `ScrollEvent`, `ScrollDelta`, `MouseDownEvent`, `MouseMoveEvent`, `MouseUpEvent`, `KeyDownEvent`, `Keystroke`, `Modifiers`, `MouseButton`, `NavigationDirection` | 广泛 | 均在 `gpui.rs` re-export 的 `input.rs`/`platform.rs`/`interactive.rs` 中；`MouseButton::Left` 等枚举稳定 | 未逐个比对字段，视为中低风险 |
| gpui test-support (`TestAppContext`, `VisualTestContext`, GUI adapter tests) | `ui/parity_tests.rs` 等 | gpui 0.3.0 仍有 `test-support` feature（`Cargo.toml` features） | 兼容但仅上游测试需要，我们移植 UI 时不必带 |

Lenz 自己的 `crates/gpui`（`lenz-gpui`）只用了上表中有数的低层 API；`crates/app/ui` 的额外 GPUI 使用集中在事件、菜单/弹窗自绘、剪贴板、字体测量。**没有使用 GPUI Kit / gpui-component**（根 workspace 无此依赖），所以不存在「GPUI Kit 组件 API 跨版本迁移」问题。

### 4.3 漂移风险结论

- **高置信兼容**：Diff 视图所需的全部核心绘制与文本 API（TextRun/ShapedLine/PathBuilder/canvas/content mask/paint_quad/paint_path）在 0.3.0 中签名一致，且 Lenz 代码中的具体调用参数形状可直接对应。把 `lenz-gpui` 与 `paint_*` 代码移植到 gpui 0.3.0 预计是**机械替换依赖 + 少量类型调整**（主要是 `TextRun.underline/strikethrough` 若使用非 None 值；Lenz 均传 None）。
- **中等风险**：App 级 API（窗口生命周期、appearance、executor、测试支持、`cx.write_to_clipboard` 等生产签名）未逐一编译验证；Lenz 是针对 zed v1.29.2 的 0.2.2 写的，0.3.0 间距数月，边角处可能有参数/feature 变化；`gpui_platform` 0.3.0 的 feature 模型与 Lenz 在非 macOS target 上写的 `features = ["wayland","x11"]` 不同（0.3.0 中 `wayland`/`x11` 只转发给 Linux 后端，对 Windows 无意义；gpui-kit 固定 `gpui_platform =0.3.0` features `font-kit,wayland,runtime_shaders`）。**我们项目只面向 Windows 11**，建议直接用 `gpui = "=0.3.0"` + `gpui_platform = "=0.3.0"`（默认 features，Windows 会选 `gpui_platform_windows` + d3d11）；不需要 Lenz 的 `gpui_linux` vendor 补丁与 Linux 依赖。
- **供应商/构建注意**：gpui 0.3.0 README 的 optional patches 中 Windows 只涉及 `windows-capture`（仅 `screen-capture` feature）；我们不用 screen-capture 则无需 patch。Lenz 的 `async-task` patch 是 zed git 依赖所需；crates.io 0.3.0 的传递依赖以其 Cargo.toml/lock 为准，建议第一次构建后用 `cargo tree` 固定并验证。gpui 0.3.0 无 MSRV 保证、跟踪最新 stable；本机 rustc 1.100.1（2026-11-25）满足 edition 2024。
- **策略建议**：按 `docs/research/gui-toolkit.md` 自己的建议，把 GPUI 依赖隔离在一层薄的 `ui-diff` paint adapter 后面；业务/布局/选择/注释/会话模型全部放在 gpui-free crate，并用 `cargo test` 纯测（Lenz 的 `view.rs` 测试与 `comparison_session.rs` 测试即范例）。这样即使 GPUI 0.3.x 升级或换后端，改动局限在绘制层。

---

## 5. 按 crate / 模块的复用建议（附许可证）

### 5.1 总表

| Lenz 组件 | 建议 | 许可证/义务 | 对 spec 3.2/3.3 的价值 |
|---|---|---|---|
| `crates/engine` (`lenz-engine`) | **直接依赖**（首选）或 vendor 拷贝；固定版本/commit 审阅后再用。适配到我们的 `DiffFile/DiffHunk/DiffLine` 数据模型（spec 13）。 | Apache-2.0；分发带 license + `NOTICE`（IntelliJ/JetBrains 归属）；修改需标记。 | 直接解决 spec 3.2 #3/#4/#5/#17，spec 13 行号映射/Inline Diff/Hunk 计算，以及 spec 12 `diff-engine` 核心；提供三方 merge 供未来多版本对比。**不把 `ChangeBlock` 暴露给 GUI**（符合 spec 13）。注意用 `compare_lines`+`refine`+`Budget` 并后台运行。 |
| `crates/app/src/view.rs`（及其 `scrollbar.rs` Mark 依赖） | **Vendor + 修改**（MIT，约 1100 行生产代码 + 约 1000 行测试），改 crate 路径与类型名，按需删掉 merge/markdown 耦合；或作为独立 `ui-diff` 核心对照重写。 | MIT：保留版权与许可声明。 | 直接覆盖 spec 3.2 #1/#2/#6/#7/#12/#15/#16 与折叠、Connector 几何、Filler、Unified、Unified 映射、布局缓存；全部 gpui-free、可单元测试。**最高性价比。** |
| `crates/gpui`（`lenz-gpui`）中的 `Metrics`/`color`/`clip`/`fill`/`text`/`colored_text`/`paint_row`/`text_x`/`column_at`/`mono_family`/`MONO_CANDIDATES`（`src/lib.rs:1-204`） | **Vendor + 修改**（MIT；改成依赖 crates.io gpui 0.3.0）；`scroll.rs`/`find.rs`/`popup.rs` 参考或按需移植 | MIT 保留声明。 | 直接覆盖 spec 3.2 #2/#3/#4/#5/#9 的逐行绘制：行号、语法前景 + Inline 背景 + 选区/caret 合成，基于 `ShapedLine` 与 `TextRow`；同时给出像素→字符列命中实现。 |
| `crates/content/src/encoding.rs`、`lines.rs`、`display.rs`、`syntax_arena.rs`（部分） | **参考/移植**（MIT）；若仍采用 tree-sitter 路线可直接 vendor `highlight.rs` + 精简语法集（注意 25 个 grammar 依赖与体积）。 | MIT 保留声明；每个 grammar 自带 MIT 许可（需在第三方声明列出）。 | 覆盖 spec 3.2 #18（BOM/UTF-16/chardetng/encoding_rs、declared encoding、有损标记）、#16（长行截断与显示映射、tab 展开）、安全显示（bidi/control 字符、组合音标）、大文件/二进制判定；`highlight.rs` 给出可视行 span 缓存/取消/时间上限的完整设计。 |
| `crates/app/src/comparison_session.rs`、`document.rs` | **参考/移植核心逻辑**（MIT）；去掉 PR/git/markdown 相关状态，保留 generation、work_id 取消、DiffCache、refine_targets、load/placeholder、line_ending、encoding、超时耐心值。 | MIT 保留声明。 | 覆盖 spec 14 后台计算、可取消、缓存、大文件按需读取；spec 3.2 #17/#18/#15。 |
| `crates/app/src/edit_session.rs`、`moves.rs` | **参考/移植**（MIT）「草稿 Apply / Undo / Redo / 单条 applied undo / Revert / Save」模式与块搬运算法。 | MIT 保留声明。 | 覆盖 spec 3.2 #13/#14 的交互与撤销模型；spec 11 Apply 落地机制可借鉴其「先改草稿再保存、保留 applied 历史」的思路（但我们必须不污染真实工作区，落到我们的 Version/Snapshot）。 |
| `crates/app/src/selection.rs`、`ui/mod.rs` 中 `pane_at/content_at/pos_at/drag_tick/on_key` 等 | **参考**（MIT）；可抽取选择状态逻辑。 | MIT 保留声明（如复制片段）。 | 覆盖 spec 3.2 #11 选区与候选/批注多行范围、光标导航、滚轮/拖选/自动滚动。 |
| `crates/app/src/ui/mod.rs::paint_connectors`（`:4315-4390`）、`paint_side`（`:4239-4301`）、`resolve`（`:3538-3601`）、`merge_view.rs::paint_bands`（`:710-760` 附近） | **Port / 参考**（MIT），配合 `view.rs` 使用；美术主题/颜色取自 Lenz palette 结构参考即可。 | MIT 保留声明；`LICENSE-THEMES` 若沿用其调色板基色需保留主题声明。 | Connector 贝塞尔带、空侧 marker、折叠/移动箭头、行内高亮可读性修正（`readable_on`）都是 spec 3.2 的关键视觉与 3.3 操作入口。 |
| `crates/content/src/theme.rs`、`crates/app/src/theme.rs`、`LICENSE-THEMES` | **Reference only**（自建主题系统）；若复用基色调色板则附带 MIT 主题声明。 | `LICENSE-THEMES` MIT。 | 深色主题与语法配色（spec 3.1）。 |
| `crates/app` 其它（git/repo/PR/blame/archive/markdown/merge_session/sql-*、`crates/code-*`、`crates/tui-*`） | **Reference only**（架构、测试思路、UI 命令面板/菜单/搜索交互参考）；不直接依赖。 | MIT；参考不触发源码分发义务（仍建议致谢）。 | 与我们 spec 的 Git/Annotation/AI 模块重叠有限；其 `crates/tui` 证明共享 view model 的分层方法。 |
| `LICENSE-FONTS` 资源（IBM Plex Sans/Literata、Lenz Icons） | 默认**不要复制**；如设计需要图标字体，自己选 CC BY/OFL 资源。 | 若复制：OFL 1.1（保留声明、不单独售卖、保留字体名）与 CC BY 4.0 署名。 | 非必需。 |

### 5.2 对应 spec 3.2 的 18 项逐项映射（Lenz 状态）

| spec 3.2 项 | Lenz 覆盖情况 | 复用路径 |
|---|---|---|
| 1 左右独立代码区域 | 有（双 pane + gutter `GUTTER_W=72`） | `view.rs` + `ui/mod.rs::paint_side` |
| 2 行号 | 有（`paint_row` 画右对齐 6 位行号） | `lenz-gpui` `paint_row` |
| 3 增/删/改行背景 | 有（`shade`；Filler 淡色） | `paint_side` + 主题 |
| 4 行内字符级差异 | 有（`HighlightLevel::Char`） | engine + `TextRow.bg` |
| 5 Word 级差异 | 有（默认 Word） | engine |
| 6 双栏同步滚动 | 有（Shared/Aligned/Padded 三种同步；默认 Shared + Connector） | `view.rs` |
| 7 独立滚动模式 | 有（Independent） | `view.rs` |
| 8 文件内搜索 | 有（`find.rs` + `lenz_gpui::find` 查找框，只搜可视行，滚动条 mark） | 参考/移植 find |
| 9 代码语法高亮 | 有（tree-sitter，后台线程池，可视行 span） | `content/highlight.rs` 参考或移植 |
| 10 行级批注入口 | **无**（只有右键菜单/PR thread 圆点） | 需新写；可复用 `content_at`/`pos_at`/右键菜单机制 |
| 11 选中连续代码范围添加批注 | **有选区基础设施**（caret/word/三击语法组/拖选/Shift）；批注入口无 | 选区可复用，批注需新写 |
| 12 Hunk 导航 | 有（`step_change`、`n/p`/`F7`、`current_change`、滚动条 marks） | `view.rs` + commands |
| 13 Hunk 接受和拒绝 | **部分**：Diff 中为「Move change block」（复制对侧到草稿，不写盘）持续到 Save；Merge View 中有 Ours/Theirs/Both/Base 接受；无「Reject/还原」独立语义（有 Revert 菜单可能等价于反向 Apply，见 `edit_session.rs:12`，语义需我们确认后按 review 流程重新定义） | 参考 `edit_session::Apply` 与 merge_view 动作；我们应按 ReviewSession Version 语义实现 accept/reject |
| 14 Hunk 撤销 | 有（Undo/Redo + 每条 applied 可单独 Undo + History） | 参考/移植 `edit_session.rs` + `moves.rs` |
| 15 大文件虚拟化 | 有（视口行窗口，单 canvas 只画可见行；不是 `uniform_list` 但效果等价；语法只查可视行 span） | `view.rs` + `resolve` 的 `visible_runs` |
| 16 长行横向滚动 | 有（`LONG_LINE=10_000` 截断显示 + 滚动到 "… N more characters"；按需计算列宽；每侧/共享 hscroll） | `horizontal.rs` + `display.rs` |
| 17 空白字符差异显示 | **有策略/显示但无空白字形可视化**：4 种 WhitespaceMode + ignored 淡显 + InlineChange；未发现把空格/tab 画成可见符号的代码 | engine 策略 + 需自选是否加空白 glyph 显示 |
| 18 编码与换行符正确处理 | 有（BOM/UTF-16/声明/charset 猜测 lossy 标记；CRLF/LF 内容等价 + 状态栏差异提示；保存保留原始字节） | `encoding.rs` + engine `split_lines/line_ending` |

### 5.3 建议的复用实施顺序

1. 先把 `lenz-engine` 以路径/固定 commit 依赖接入我们的 `diff-engine` crate（Apache-2.0 合规文件就位），写 `ChangeBlock -> DiffFile/DiffHunk/DiffLine` 转换（注意把块文本偏移映射到 `DiffLine` 内的 `InlineChange` 字节范围，参考 `view.rs::attach_line_lengths` 的映射方法）。
2. 用 `cargo test` 先做 gpui-free 的 `ui-diff` 几何：移植 `view.rs` 的 `View`/`ScrollMode`/`Connector`/`Frame`/折叠/懒细化接口，补充我们需要的「批注高亮行/锚点」行装饰；在这层加 hover 命中查询（行/列/块）。
3. 再写 GPUI 0.3.0 绘制层：移植 `lenz-gpui` 的 `colored_text`/`paint_row`/`column_at` 与 `paint_side`/`paint_connectors`，用 `TextRun` 合成 syntax + inline + selection；在 3.2 的 18 项之外新增 hover action bar、批注 gutter/气泡（可参考 `paint_row`/`annot` 列与 `scrollbars` 的自绘模式）。
4. 解码/显示安全/大文件分支：移植或重写 `content/encoding.rs` + `display.rs` 的最小集合。
5. 语法高亮：单独决策（syntect vs tree-sitter）；若选 tree-sitter，`content/highlight.rs` 是最接近需求的参考实现（只保留可视行 span、取消、10s 上限、不保留 Tree）。

---

## 6. 复现命令、编译验证片段与产物

### 6.1 探针目录与命令（均已执行）

- 目录：`e:\codex_ws\ai-diff-rs\spikes\lenz-engine-probe\`
  - `Cargo.toml`（独立 `[workspace]` + 具体版本；`gix-imara-diff = "0.3"` 解析 0.3.4；`insta = "1.48.0"` 解析 1.49.0）
  - `src/`（从上游原样复制）、`tests/`、`benches/engine.rs`（仅改 support 路径为 `../benches/support.rs`）、`benches/support.rs`（从根 `benches/support.rs` 复制）
  - `LICENSE`（Apache-2.0 上游原文）、`NOTICE`、`LICENSE-MIT`（上游根）
  - `examples/probe_api.rs`（新增的最小用法，编译并运行通过）
  - `test-run.log`、`bench-run.log`、`Cargo.lock`、`target/`（探针本地）
- 命令：
  ```powershell
  cd E:\codex_ws\ai-diff-rs\spikes\lenz-engine-probe
  cargo test --locked          # 33 passed, 0 failed
  cargo bench --bench engine   # 结果见 3.6
  cargo run --example probe_api
  ```

### 6.2 编译/运行验证过的引擎用法（`examples/probe_api.rs` 实际输出）

```rust
use lenz_engine::{
    Budget, HighlightLevel, LineEnding, MergeOptions, Options, Refinement, WhitespaceMode, compare_lines,
    diff_lines, line_ending, merge_lines, refine, split_lines, word_changes,
};
let l = split_lines(left);
let r = split_lines(right);
let options = Options { whitespace: WhitespaceMode::Default, ignore_case: false, highlight: HighlightLevel::Word };
let blocks = compare_lines(&l, &r, &options);            // 行级块
let mut budget = Budget::default();
for block in &blocks {
    match refine(&l, &r, block, &options, &mut budget) { // 懒细化 + 预算
        Refinement::Refined(b) => { /* b.inline: Option<Vec<InlineChange>> */ }
        Refinement::TooBig => { /* 行级显示 */ }
        Refinement::Dropped => { /* whitespace-only 块被裁掉 */ }
    }
}
```

实际输出（节选）：

```
block 0: left 1..3 right 1..3 len_before=35
  inline left 8..9 right 8..9
  inline left 29..32 right 29..32
word_changes: [[4..16, 4..15]]
merge blocks: 1
  Conflict left=1..3 base=1..3 right=1..3 resolvable=true
resolve_simple: Some("a\nB\nC\n")
```

`split_lines` 对 CRLF/LF 等价、`line_ending` 分别返回 `Lf`/`CrLf`；`compare_lines` 之后 `refine` 得到与 `compare` 语义一致的块（`lib.rs:101` 文档声明并有测试 `lines_first_then_refining_each_block_gives_what_compare_gives` 通过）。

### 6.3 编译验证的探针 `Cargo.toml`（可直接作为我们 `diff-engine` manifest 的起点）

```toml
[workspace]

[package]
name = "lenz-engine"
description = "IntelliJ-grade text comparison for Lenz (standalone Windows probe copy of crates/engine @49b4143)"
license = "Apache-2.0"
edition = "2024"
version = "0.0.32"
publish = false

[dependencies]
gix-imara-diff = "0.3"

[dev-dependencies]
insta = "1.48.0"

[[bench]]
name = "engine"
harness = false

[lints.clippy]
dbg_macro = "deny"
todo = "deny"
unimplemented = "deny"
undocumented_unsafe_blocks = "deny"
```

### 6.4 gpui 0.3.0 兼容性核对片段（源码读验证，非编译验证）

- `~/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/gpui-0.3.0/src/text_system.rs:1186`：`TextRun` 字段与 Lenz 构造一致（`len`, `font`, `color`, `background_color`, `underline`, `strikethrough`）；`shape_line` 在 `:784`。
- `~/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/gpui-0.3.0/src/text_system/line.rs:107`（`ShapedLine::paint`）、`:158`（`paint_background`）；`src/text_system/line_layout.rs:267/297`（`closest_index_for_x`/`x_for_index`，经 `#[deref] layout: Arc<LineLayout>` 暴露）。
- `~/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/gpui-0.3.0/src/path_builder.rs:185`（`cubic_bezier_to(to, control_a, control_b)`）、`:137 fill`、`:126 stroke`、`:166/172/240/284 move_to/line_to/close/build`。
- `~/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/gpui-0.3.0/src/window.rs:5605`（`paint_path(&mut self, path: Path, color: impl Into<Background>)`）、`:5493 paint_quad`、`:4972 with_content_mask`、`:8838-8862 quad(...)`。
- `~/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/gpui_platform-0.3.0/src/gpui_platform.rs:13/68-75`：`application()` 与 `target_os = "windows"` 选择 `gpui_platform_windows::WindowsPlatform`；`gpui_platform_windows-0.3.0/Cargo.toml` 默认 features 含 `d3d11`，依赖 `gpui = "=0.3.0"`；`gpui_renderer_d3d11-0.3.0` 存在。

> 再次强调：以上 gpui 0.3.0 结论来自读 registry 源码与 Cargo.toml，**未在本主题内编译 GPUI 应用**；实际移植时需要在我们的 GPUI 验证 spike/工程中编译确认。

### 6.5 本报告涉及的重要上游文档

- `docs/windows.md`（Windows 状态/差异/未验证）
- `docs/research/gui-toolkit.md`（GUI 工具链评估，GPUI 选择理由与 Connector 缺口）
- `docs/research/intellij-diff-refinement.md`、`docs/research/intellij-merge-engine.md`（算法来源、与 imara/similar 的对比与移植建议）
- `docs/research/syntax-highlighting.md`（tree-sitter vs syntect 实测）
- `docs/research/large-binary-encoding.md`（阈值、imara 实测与陷阱）
- `docs/performance.md`、`docs/code/performance.md`、`docs/code/release-0.0.7/0.0.8-performance.md`、`docs/commit-panel-performance.md`
- `CONTEXT.md`（术语：Side / Comparison / Change Block / Inline Change / Connector / Scroll Mode / Filler Row 等，与 spec 13 的映射可直接借用）
- `README.md`（功能清单、许可证段、CLI 行为）

---

## 7. 已验证 / 未验证与假设清单

### 已验证（本机运行、看到输出、源码行号）
- 引擎独立拷贝在 Windows 11 x64 MSVC + Rust 1.100.1 下 `cargo test --locked`：6 个测试二进制共 **33 passed / 0 failed**，无 Windows 特有失败；`examples/probe_api.rs` 编译运行通过。
- 引擎 bench 在本机产出 3.6 节全部数字；`different-100k Default/Char` 17.7 s 为单次运行且与 bench 注释一致。
- Lenz 版本/文件/许可证/crate 布局/Windows CI 与文档声明、UI 架构细节、算法实现、性能文档数字均按 file:line 读取。
- `gpui 0.3.0`、`gpui_platform 0.3.0`、`gpui_platform_windows 0.3.0`、`gpui_renderer_d3d11 0.3.0` 已在本机 cargo registry 中，源码与 Cargo.toml 已核对。

### 未验证 / 假设
- 未编译/运行 Lenz 整个 workspace（会 clone 巨大 zed git 仓库）；`crates/app`、`crates/gpui`、`crates/content` 在 Windows 上是否全部测试通过仅依据上游 CI/文档声明，未在本机复跑。
- 未在 Windows 上打开 Lenz GUI；上游自己也明确未做过（GPUI rendering/input 未验证，Wine 不支持）。
- 未把 `lenz-gpui`/`view.rs` 真正移植到 `gpui 0.3.0` 编译；API 兼容性为源码级核对，非编译验证（`cx.spawn` 等少数 App/Executor API 未逐行确认）。
- 上游 Linux 性能数字（含 macOS 数字）为上游文档引用，本机未复现；本机数字与上游不可直接横向比较（硬件与 release profile 不同：本机探针未设置 Lenz 根 `overflow-checks = true`、`debug = line-tables-only`、`[profile.dev] opt-level` 等）。
- `edit_session::EditMenuCommand::Revert` 的具体语义只看了映射代码，未运行 GUI/测试确认它与「Reject hunk」的对应关系；「空白字符差异显示」未发现 Lenz 有可见空白字形渲染，可能只是 policy + ignored 淡显 + inline 背景。
- 未核查 `gix-imara-diff` 传递依赖的完整许可证（需在正式引入前 `cargo deny`/`cargo license` 扫描）。
- 未验证 `lenz-gpui`/`paint_connectors` 在 gpui 0.3.0 + Windows D3D11 下的实际渲染效果与性能（属于 GPUI Windows 验证 spike 的范围）。
