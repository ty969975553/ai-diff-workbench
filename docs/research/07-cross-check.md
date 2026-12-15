# 07 交叉核查报告：Phase 0 技术验证（对抗性复核）

- 核查人：adversarial cross-checker（Phase 0）
- 核查日期：2026-12-15（核查约 19:05–19:25，环境为 Windows 11 x64 / rustc 1.100.1 MSVC / VS 2026 / rsproxy）
- 核查对象：`docs/research/01-06` 六份报告、`spikes/` 下全部 spike、以及 spec `docs/spec/ai-code-review-workbench-v2.0.md` §2–20
- 复核方式：不信任报告结论，逐项重跑增量 `cargo build` / `cargo test`、打开全部 PNG 截图逐张比对、用 `tools/capture-window.ps1` 重跑两个 GPUI spike、重新核对 `cargo tree`、Cargo.lock、上游源码与许可证、并复核 spec 覆盖度。
- 重要时序说明：核查过程中（19:16–19:18）发现 lead 已在仓库根目录创建产品 workspace 脚手架（`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`clippy.toml`、`rustfmt.toml`、`crates/rw-*`）。截至 19:20 这些 crate 的 `src/*.rs` 全部是 3–7 行占位/stub（合计 60 行），`docs/DECISIONS.md` 尚未落盘，也无任何可运行的产品 EXE。本报告把该脚手架视为“Phase 0 产品工作已开始但未完成”，不影响对 6 个 research spike 的核查结论。
- 核查期间未尝试构建 diffie-rs 或任何上游 clone；未修改任何 spike 源码；仅在 `docs/research/crosscheck/` 留下两次重跑截图与 stdout/stderr，以及本报告。

---

## 1. 总体结论

**技术路线（Rust + GPUI 0.3.0 / GPUI Kit 1.0.0 + gix + diff 引擎 + SQLite）在 Windows 11 本机上是被证据支持的，可以继续 Phase 0；但六个 spike 只证明了“原语级可行性”，尚未证明 Phase 0 验收的全部条目（高 DPI、真实键盘/文本/IME 输入、真实硬件滚轮、GPUI Kit 产品 Release 构建），更未证明 spec §17 质量门禁与 §19 产品交付物。**

具体判断：

1. **GPUI Windows 底座成立**：`gpui =0.3.0` + `gpui_platform =0.3.0` 与 `gpui-kit =1.0.0`（含 `syntect`）都在本机从 crates.io/rsproxy 构建、启动真实原生窗口并渲染；Direct3D 11 + DirectComposition 默认路径、DirectWrite 字体回退、CJK/emoji/语法高亮/深色主题均被截图与日志复核确认。
2. **两个 GPUI spike 均可在核查时复现**：`gpui-validate` release 窗口 0.67 s 出现，`gpuikit-validate` debug 窗口 1.09 s 出现（均由 `capture-window.ps1` 捕获并仅停止自己启动的 PID）；重跑截图与报告截图一致，`tasklist` 无残留进程；`gpui-validate --selftest` 复跑 exit=0，所有断言 PASS。
3. **非 GUI spike 全部复现**：`diff-libs` 52 单测 + git parity（148/148）通过；`git-store` 19 集成测试通过；`lenz-engine-probe` 33 测试通过且 `examples/probe_api` 输出一致；toolchain probe 运行输出 SQLite 3.55.0 + tree-sitter 解析成功。
4. **WebView 排除被复核**：`gpuikit-validate` 的 `cargo tree -e normal` 去重后 373 个包，`wry|webview|webview2|tao|cef|electron|gpui-fast|gpui-shell` 命中 0，`tree-sitter` 命中 0；`gpui-fast 0.1.23` 仅作为可选包出现在 Cargo.lock，未进入 normal 图。
5. **主要缺口不在“能不能跑”，而在覆盖度**：
   - **高 DPI 完全未测**（所有运行 `scale_factor=1.00`、`dpi=96`，单显示器）。
   - **键盘输入只测了 action 按键注入**（alt-down/alt-up/ctrl-alt-s/ctrl-q），**没有文本键盘输入，也没有中文 IME 组合输入**；gpuikit spike 的 Textarea 是预填文本。
   - **鼠标滚动只做了程序化 `ScrollEvent` 注入**，未验证真实硬件滚轮/触控板/Shift+wheel（Kit 的 Win32 拖拽/点击则是真实鼠标事件）。
   - **Release 构建只覆盖 raw `gpui-validate`**（12,642,304 B，4m42.8s），**GPUI Kit 1.0.0 spike 只构建了 debug**。
   - **§17 门禁未在任何 spike 证明**：spike 均未 `cargo fmt --check`/`cargo clippy` 通过；核查时 `diff-libs` clippy 19 条 warning、`git-store` 3 条 warning、`lenz-engine-probe --all-targets` 在 `benches/support.rs` 直接编译失败（plain `cargo clippy` 可过）；`cargo fmt --check` 三个非 GUI spike 均 exit=1。产品根目录新加的 `rust-toolchain.toml` 固定 1.100.1 且该 toolchain 安装了 rustfmt 1.11.0 / clippy 0.1.100，所以门禁在**产品 workspace 可执行**，只是还没执行。
   - **产品交付物未完成**：根脚手架只有空 stub（60 行），无运行窗口、无 build instructions、无运行截图、无 Windows 11 验证报告定稿、无 ROADMAP/ARCHITECTURE/DECISIONS/PROGRESS/AI-REVIEW-POLICY/AGENT-PROTOCOL，也无 git 仓库。
6. **研究建议与 spec 存在 5 处需要 lead 显式落入 `docs/DECISIONS.md` 的冲突/张力**（详见 §3）：Git Worktree vs 独立 Snapshot Store、imara-diff vs gix-imara-diff、syntect vs tree-sitter、GPUI Kit Diff 能力缺口 vs spec §3.2/§3.3、similar/two-face 版本分叉。
7. **跨报告无致命数值矛盾**，但有一批“source-read only / 小样本 / 环境依赖”声明被部分报告写得偏确定，需要降级为“未在本机运行验证”（详见 §3.2）。另外 `docs/research/01` 的“260 crates”实为 260 个不同 crate 名（265 个 `Compiling` 行 / 265 个 name+version），`docs/research/03` 的 `cargo test --locked` 日志实际记录了一次失败的 `--locked` 后改跑非 locked（现 Cargo.lock 已存在，重跑 `--locked` 通过）。

---

## 2. 实际复现的核查证据（Spot Checks）

### 2.1 命令级复现

| 项目 | 复跑命令（cwd） | 结果 | 与报告比对 |
|---|---|---|---|
| diff-libs 单测 | `cargo test`（`spikes/diff-libs`） | `52 passed; 0 failed`，0.41s；另 `git_parity` 1 passed 14.86–16.03s，`--nocapture` 输出 `git parity: 148/148 comparisons matched (0 mismatches; random mismatches: 0)` | 一致 |
| diff-libs lock 版本 | 读 `Cargo.lock` / `cargo tree` | gix-imara-diff 0.3.4、imara-diff 0.2.0、similar 3.3.0、syntect 5.3.0、two-face 0.5.3+bat-0.27.0、encoding_rs 0.8.44、chardetng 1.0.0、fancy-regex 0.16.2 | 一致 |
| git-store 集成测试 | `cargo test -- --test-threads=1`（`spikes/git-store`） | `fs_tx 3 + gix_basics 6 + snapshot_store 4 + sqlite 1 + win_fs 5 = 19 passed; 0 failed`；`sqlite_version=3.55.0`；README 与报告一致 | 一致 |
| toolchain-probe | `cargo build` + `cargo run --quiet --bin toolchain-probe`（`spikes/git-store/toolchain-probe`） | 构建成功；`sqlite_version=3.55.0 value=hi`、`rust root=source_file children=1`、`c root=translation_unit children=1` | 一致（注意该包有 `find_cc` 与 `toolchain-probe` 两个 bin，需 `--bin`） |
| lenz-engine-probe 测试 | `cargo test --locked`（`spikes/lenz-engine-probe`） | 6 个二进制共 33 passed（18+4+1+1+2+7），0 failed | 一致；但原 `test-run.log` 开头有过一次 `--locked` 失败记录，见 §3 |
| lenz-engine-probe API 示例 | `cargo run --locked --example probe_api` | 输出 `block 0... inline left 8..9... merge blocks: 1 ... resolvable=true ... resolve_simple: Some("a\nB\nC\n")` | 一致（额外输出 word_changes 行） |
| gpui-validate 构建 | `cargo build` / `cargo build --release`（`spikes/gpui-validate`） | 增量 1.24s / 1.14s；exe 16,655,360 B / 12,642,304 B；shader 输出共 32 个 `.cso`（debug+release，共 2,361,108 B；debug 约 2.26 MB + release 约 101 KB） | 一致 |
| gpui-validate 启动 | `capture-window.ps1 -Exe target\release\gpui-validate.exe -WaitSeconds 60` | `window_found=true`，0.67s，title `gpui-validate`，rect 1416x939，dpi=96，`capture_method=printwindow`，`stopped_by_script=true`；stdout `scale_factor=1`、first-frame 454.7ms、bg sum=10015811496901696 in 27ms、5 ticks | 一致（启动比报告样本更快，无并发编译负载） |
| gpui-validate selftest | `target\release\gpui-validate.exe --selftest` | exit=0；alt-down/up、ctrl-alt-s、hover、drag selection rows 14..=16、hscroll 150→270、sync/vertical/hscroll/selection 全 PASS、stage2 gutter + click、 ctrl-q handled=true | 一致 |
| gpui-validate 截图（3 张） | Read 工具逐张查看 `shot-default.png` / `shot-longline.png` / `shot-release.png` | 见 §2.2 | 全部一致 |
| gpui-validate stress 日志 | 读 `stress-debug.log` / `stress-release.log` | debug 296 frames/5.004s/59.2fps/p50 16.63ms/p95 17.88/p99 33.82；release 295 frames/5.013s/58.9fps/p50 16.67/p95 18.16/p99 36.77 | 一致 |
| gpuikit-validate 构建 | `cargo build`（`spikes/gpuikit-validate`） | 增量 1.75s；exe 40,335,872 B；PDB 386,789,376 B；target 3.2G | 一致 |
| gpuikit-validate 依赖图 | `cargo tree -e normal --prefix none --format '{p}'` 去重 | 373 包（含根）；webview 等禁用项 0；tree-sitter 0；`gpui-kit/component/base/assets` 1.0.0；`gpui 0.3.0`；`similar 2.7.0`；`syntect 5.3.0`；`two-face 0.4.5`；`gpui-fast` 不在 normal 图（仅在 Cargo.lock 1 条） | 一致 |
| gpuikit-validate 启动 | `capture-window.ps1 -Exe target\debug\gpuikit-validate.exe -WaitSeconds 60 -SettleMilliseconds 3500` | `window_found=true`，1.09s，title 正确，rect 1456x939，dpi=96，printwindow，`stopped_by_script=true`；stdout/stderr 均 0 字节 | 一致 |
| gpuikit-validate 截图（9 张） | Read 工具逐张查看 | 见 §2.2 | 全部一致（含两张故障复现图） |
| 残留进程 | `tasklist | grep -iE "gpui-validate|gpuikit-validate"` | 无 | 一致 |

### 2.2 截图逐张比对

`e:\codex_ws\ai-diff-rs\spikes\gpui-validate\`：

- `shot-default.png`：深色双栏、原生标题栏；header `SYNC:ON scale=1.00 h_offset=0 top_row=0 hunk=-9 timers=5/5 bg 50M sum=... in 29 ms`；Original / Version A 各 `100,000 rows · Cascadia Mono 13px`；固定 gutter 行号；左 2/5 行中文 `这里应该使用异步处理` / `// 中文注释：读取配置文件并校验` + ✅/🚀 彩色 emoji、右 2/5 行同样渲染；第 6–7 行右侧绿色 added + `fetch_remote` 高亮；第 10 行左侧红色 deleted + `legacy_call` 高亮；第 3/11/26 行两侧琥珀色 modified + `compute`/`compute_async` 高亮；第 11 行超长行被裁剪并带横向滚动条；底部 blue scrollbar thumb 在顶部。报告的每个视觉断言均可确认。
- `shot-longline.png`：header `h_offset=9000 top_row=4990`；两栏 gutter 均为 4991..5027；第 5001 行均为 `ijabcdef...TOKEN_NEAR_OFFSET_1200abcdefghij...`，黄色高亮 token 在左右两栏相对内容起点的同一 x 位置；底部滚动条 thumb 约 37.5%。确认。
- `shot-release.png`：与 default 版式一致，header 显示 `in 24 ms`（release），其余渲染一致。确认。

`e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate\shots\`：

- `diff-split-v2.png`：深色主题 3-pane；左 `Changed Files 33 files` 树带折叠箭头和 A/M/D/R 彩色 badge；中 `src/review/engine.rs +181 -75`，`@@ -1,4995 +1,5101 @@`，Rust 语法着色，第 2 行中文注释可见，新增绿底/删除红底/行内强调；右 Review Panel 含 `AI 批注 中等置信度 src/review/engine.rs:42`、预填 textarea `这里应该使用异步处理`、三个中文按钮、决策框；底部 StatusBar `main · working tree Added 13 Deleted 2 Modified 15 Renamed 3`、`Review Progress 0 / 33 UTF-8 · LF · Rust`。确认。
- `diff-unified.png`：顶部切换为 `Unified · Word inline diff · Syntect Rust` / `Switch to Split`；双列行号、`+`/`-` 行、绿/红背景。确认。
- `editor-readonly-v2.png`：Editor 占满中心高度，显示 1..39 行、行号、缩进引导、Syntect 配色、第 2 行中文注释；右上 `src/review/engine.rs · 5,102 lines · read-only`。确认。
- `diff-dragged.before.png` / `diff-dragged.png`：对比可见左栏变宽（divider 约 300→370）、右栏变宽且文本重排、中栏变窄，验证真实鼠标拖拽 resize。确认。
- `interactive.png`：Editor tab 被选中（下划线）、右栏决策框变绿 `当前决策：已接受 AI 建议：改为异步处理`、树 `crates/core` 折叠且子项隐藏、行选中态。确认。
- `diff-split.png` / `crop-left.png`：确实存在 tree 行内容纵向重叠的旧 bug 截图；`editor-readonly.png` 确实只显示约 2 行（高度 bug）。与报告“修复前现象”描述一致。
- 重跑产物 `docs/research/crosscheck/gpui-validate-rerun.png` 与 `gpuikit-validate-rerun.png` 分别与各自正式截图一致，证明可重复启动与渲染。

### 2.3 源码/上游/许可证抽查

- `e:\codex_ws\_upstream\gpui-kit\Cargo.toml:62-63`：`gpui = "=0.3.0"`；`gpui_platform = "=0.3.0", default-features=false, features=["font-kit","wayland","runtime_shaders"]`。确认。
- `gpui_platform-0.3.0/Cargo.toml:40-42`：`runtime_shaders` 仅映射到 `gpui_platform_macos/ios`。确认；`fxc.exe` 存在于 `C:\Program Files (x86)\Windows Kits\10\bin\10.0.18362.0\x64\fxc.exe`。确认。
- `gpui-kit/crates/component/src/diff/*.rs` 合计 11,159 行；`DiffFile::new` 为 `pub(crate)`（`document.rs:450`），公开入口是 `parse` / `parse_with`（`:437/:444`）；`horizontal_scroll`/`split_offset` 为单一共享滚动（`mod.rs:661-682`）；无 `accept_hunk`/`reject_hunk`/`apply_hunk`/`undo_hunk` 等 API；只有 `resolve_conflict`/`resolved_text`。确认报告 02 的能力边界描述。
- `gpui-component-1.0.0/Cargo.toml`：`similar = "2.7"`、`syntect = "5.3.0"`（features 含 `parsing`, `default-syntaxes`, `regex-fancy`）、`two-face = "0.4.5"`（`syntect-fancy`），确认报告中的版本与双份依赖风险；gpuikit 实际 lock 为 `similar 2.7.0 / syntect 5.3.0 / two-face 0.4.5`。
- 许可证：gpui-kit 根 `LICENSE-APACHE`（Longbridge 2024-2026）+ `LICENSE-DOCS.md` + `crates/assets/LICENSE-LUCIDE`（存在）；`gix-imara-diff` `license = "Apache-2.0"`；`imara-diff 0.2.0` `license = "Apache-2.0"`；diffie-rs `LICENSE` MIT（Copyright 2026 Sven Kanoldt），HEAD `94ca39711efa3d430c56f53056c79df85953663a`（shallow=true，工作区干净），`Cargo.toml` 确实 `gpui-kit = "=0.9.1"` + `[patch.crates-io]` 指向 `sassman/gpui-kit` 分支 `diff-conflict-resolv2`；Lenz `crates/engine/Cargo.toml` Apache-2.0 + `NOTICE`（JetBrains/IntelliJ 2000-2026），根 `Cargo.toml` 用 zed git `tag = v1.29.2`，`Cargo.lock` 中 gpui 版本 `0.2.2`。确认。
- `gpui-kit/crates/component/src/diff/document.rs`、state.rs 等确认 Kit Diff 具备 Split/Unified、行号、行内 Word/Char、语法高亮、annotation/fold/gutter 扩展点（源码存在），但高级交互均未被 spike 运行验证。
- diffie-rs 报告的关键模型与实现描述抽查：`Comment` 结构确实只有 id/commit/path/side/line/lines/selection/snippet/body/suggestion/created/edited/published，无 hash/session/version；`git_cli.rs` 顶部注释自述“meant to be replaced by a gix + imara-diff backend”；`.github/workflows/build.yml` 配了 windows-latest 与 `cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --workspace --locked`；`docs/HANDOFF.md:107,110` 明确 “Not built, not run”“CI and release workflows Never run on GitHub”。与报告 04 一致（该报告本身也明确没有本机编译证据）。
- `spikes/04-diffie-rs/attempt.log` 存在，记录 classifier 拒绝与两次只读 `git ls-remote` 结果；无 target/EXE/截图。与报告 04 “本机未构建”一致。

---

## 3. 矛盾、缺口与需要警惕的声明

### 3.1 报告之间 / 报告与 spec 的冲突与张力（必须由 lead 记录决策）

| # | 冲突/张力 | 细节 | 建议处理 |
|---|---|---|---|
| C1 | **spec §4.3 “优先采用 Git Worktree 和独立 Snapshot Store” vs 报告 06 结论“不使用 linked worktree”** | 实测 gix 0.91 `add_worktree` 会在用户 `.git/worktrees/<name>/` 写入 `HEAD/commondir/gitdir/index/logs/HEAD` 并共享用户 ODB；alternates 私有库会在 `git gc --prune=now` 后丢对象，且 `repo.write_blob` 遇到 alternate 已存在对象会静默跳过。报告 06 推荐纯独立私有对象库（无 alternates）+ 物化普通目录，或至多在**私有快照库**上建 worktree。 | 在 `docs/DECISIONS.md` 明确记录偏离 §4.3 字面措辞的理由与边界（用户 `.git` 零写入、独立 store），并在 Phase 3 测试中固化“用户仓库零修改 + 用户 gc 后版本仍可读”。 |
| C2 | **spec §2.2 “Diff 算法 imara-diff” vs 报告 05 推荐 `gix-imara-diff 0.3.4`** | `gix-imara-diff` 是 gitoxide 维护的 imara-diff 修改副本（README 注明基于 upstream commit `32d1e45`）；Myers+indent 在重复空行 fixture 上 git 与 gix 一致、上游 `imara-diff 0.2.0` 分歧；2000 次随机小输入 histogram 0 差异、myers 5 差异；同时 `gix-diff 0.71` 本身依赖 `gix-imara-diff ^0.3.4`。 | 记录选择 `gix-imara-diff = "=0.3.4"`（仍是 imara-diff 算法族，且与 gix 依赖统一），或坚持上游 0.2.0 并接受已知 git 差异；不能两头都写。 |
| C3 | **spec §2.2 “语法高亮 syntect，必要时评估 tree-sitter” vs 报告 03（Lenz 选 tree-sitter）与报告 05（syntect 先上、后续评估）** | 本机只实测 syntect pure-Rust fancy：10k 行 Rust 0.81–1.7 s（80–165 µs/line），100k 行会到 10 s 级，必须可视区懒高亮；tree-sitter 本机只编译了 core + rust/c parser，未测吞吐；Lenz 文档的 tree-sitter 100k 322–342 ms 是 Linux 外部数据，且 30 grammar 约 48.5 MB。 | 记录“Phase 1 采用 syntect lazy/cache + 可取消”，并设一个可量化的 Phase 1 性能门禁触发 tree-sitter 重评；不要暗中换成 tree-sitter。 |
| C4 | **spec §3.2/§3.3 功能 vs GPUI Kit Diff 1.0.0 能力** | Kit Diff 是只读 patch 展示面：缺左右独立滚动（垂直共用行模型、水平共用 offset）、缺 hunk 接受/拒绝/撤销、缺 Diff 内搜索 UI、缺空白字符可见化/忽略空白模式、缺公开 `DiffFile` 构造（只能 parse patch 文本）、缺编码转码（`parse(&str)` 仅 UTF-8）；§3.3 要求的完整 hover action bar 也没有。 | 必须决定：自研 `ui-diff` diff viewer（raw GPUI + 移植 Lenz MIT `view.rs` 几何）或使用 Kit Diff 并接受/外挂补齐这些功能。若采用 Kit Diff 作为主视图，需明确为 spec 功能做补丁或额外实现，并写进 `DECISIONS.md`。 |
| C5 | **报告 01 的 gpui-kit 评估 vs 报告 02 的实测** | 报告 01 声明 gpui-kit 1.0.0 未编译（其任务当时只读源码）；报告 02 随后确实从 crates.io 编译并运行了 gpui-kit 1.0.0（debug）。但报告 01 风险项仍要求“先做 gpui-kit 1.0.0 最小构建验证”，该项对 debug 已被报告 02 满足，对 **release** 仍未满足。 | 交叉引用更新：debug 已验证；Phase 0 产品必须补 gpui-kit 的 release 构建与启动测量。 |
| C6 | **two-face / similar 版本不一致** | gpuikit lock 解析 `two-face 0.4.5`、`similar 2.7.0`；diff-libs spike 使用 `two-face 0.5.3`、`similar 3.3.0`。报告 05 一边实测 0.5.3，一边建议与 gpui-kit 的 `^0.4.5` 对齐。若 core 与 UI 同时引入 two-face，会出现两份大语法集；similar 如果两处都用则 2.7 + 3.3 两份。 | 统一版本策略（见 §5.2）；至少在 `Cargo.toml`/`Cargo.lock`/`cargo tree -d` 记录可接受的双份或消除它。 |
| C7 | **报告 03 的 `cargo test --locked` 日志与声明不一致** | `spikes/lenz-engine-probe/test-run.log` 开头有 `error: cannot create the lock file ... Cargo.lock because --locked was passed`，之后是“Locking 23 packages”并成功运行（非 locked）。核查时 Cargo.lock 已存在，重跑 `cargo test --locked` 通过。 | 清理证据表述：保留可复现命令（现在 `--locked` 可过），不要引用含失败头部的日志作为 `--locked` 证据。 |
| C8 | **报告 03 与报告 05 对 Lenz engine 许可证口径** | 报告 03 已核实 `crates/engine` Apache-2.0 + IntelliJ NOTICE，其余 Lenz crate MIT；报告 05 的未验证项却说“未验证 Lenz engine 整包移植的许可证/兼容性细节”。 | 以报告 03 为准（Apache-2.0 + NOTICE 义务明确）；报告 05 该条已被解决。 |
| C9 | **报告 01 “260 crates”表述** | `build-dev.log`/`build-release.log` 均有 **265** 个 `Compiling` 行；`cargo tree -e normal,build` 去重 name+version 为 265，**不同 crate 名**为 260（例如 windows-sys 等多版本）。报告写的“260 unique crates”按“不同 crate 名”成立，但按编译包数不准确。 | 报告中改为“265 个包 / 260 个不同 crate 名（lock 622 条）”，避免误读。 |
| C10 | **产品脚手架引用不存在的 `docs/DECISIONS.md`** | 根 `Cargo.toml` / `rust-toolchain.toml` 注释引用 `docs/DECISIONS.md` 的 D-001/D-006/D-012/D-013，但核查时 `docs/` 下尚无该文件（只有 spec/research）。 | Phase 0 必须尽快落盘 `docs/DECISIONS.md` 等 §18 要求文档，且编号与内容一致。 |
| C11 | **上游 diffie-rs README 宣传 Windows 二进制 vs HANDOFF 声明 Windows 从未构建、CI 从未运行** | 报告 04 已发现此矛盾并因 GitHub API 限流未能查证；我们本地也未能验证（且禁止构建该 clone）。 | 维持“Windows 支持未证实”，绝不依赖 diffie-rs 作为 Windows 证据。 |
| C12 | **报告 03 的 Lenz GPUI API 兼容性 vs 实测 GPUI 0.3.0** | 报告 03 只做了源码级 API 对照（gpui 0.3.0 存在 TextRun/PathBuilder/shape_line 等），未编译任何 Lenz UI 代码；报告 01/02 的实测只证明 gpui / gpui-kit 自身可编译运行。 | 不要把“gpui 0.3.0 可运行”外推成“Lenz 渲染代码可直接移植”；Phase 1 必须先做最小 canvas/TextRun/PathBuilder 移植编译验证。 |

### 3.2 证据不足、仅源码阅读或无法从 artifact 复现的声明

1. **报告 02 的“干净构建 808 s / RC=101”**：`build.log` 只有编译输出与错误（392 个 Compiling 行已复核），没有耗时/退出码记录；该数字来自调查者外部观测，artifact 中没有对应日志。结论（能编译、错误仅在本 bin）成立，但耗时不可从材料复核。
2. **启动延迟样本**：报告 01 的“0.9–7.3 s to window”、报告 02 的“1.14–7.21 s”、以及 first-frame 445–632 ms 都是并发编译负载下的小样本（1–4 次）；本次重跑无并发负载为 0.67 s / 1.09 s。不能当作性能基线。
3. **共享机器 benchmark**：报告 05 的 bench 数据（10k/100k diff、inline、syntect、decode）是在其他 investigator 并行编译时测得，报告自己标注波动约 2–3×（100k 完整管线 65→190 ms）；本次只复核日志文件存在与内容，未重跑 release bench。须在独占 runner 上重测作为验收基线。
4. **报告 05 的 crates.io 发布时间/上游 HEAD 日期**：如 similar 3.3.0 2026-12-12、imara-diff 仓库 HEAD 等来自网络探测，未在本次复核重新联网验证（不影响版本锁定结论，本地 lock 与 registry 已确认版本）。
5. **报告 03 引用的 Lenz 上游 Linux/macOS 性能数字**（100k parse 322–342 ms vs syntect onig 1225–1250 ms、GUI first paint 158–182 ms 等）是文档转引，本机未复现；报告已标明，但不应作为本机选型硬指标。
6. **报告 02 将 Kit Diff 的许多能力标为 ✅ 的依据是源码/文档**：如 `on_add_annotation`、选区/点击事件、`next_change`、`DiffSpanHighlight`、`source_lines`、`Editor Ctrl-F SearchPanel`、`with_inline_unit(Character)`、冲突解决等均未在 spike UI 中实际触发或逐 API 编译；spike 只实际编译/运行了 `Diff::new` 基础属性、`DiffFile::parse`、Split/Unified 切换、`Editor::new(...).readonly(true)`、`Textarea` 预填、树折叠、按钮点击、一次鼠标拖拽。报告在 unverified 列表中坦白了这点，但 §4.4/§4.5 的 ✅ 表容易被误读为“已验证”，核查时须按“源码确认”降级。
7. **报告 02 的“read-only Editor 拒绝真实按键”**：源码设置了 `.readonly(true)`，但截图与真实鼠标测试未输入任何字符；Ctrl-F/剪贴板/折叠/运行时 set_value 等同样未实测（报告 unverified 列表已列）。
8. **报告 04 的全部 UI/交互/数据模型声明**：仅源码阅读；没有编译、测试、运行或截图，fork 源码也未审查，fork 许可证未知。这是诚实的限制，但意味着 diffie 的“可借鉴设计”不是“已验证实现”。
9. **报告 06 的若干边界**：`std::fs::rename` 内部是否走 `MoveFileExW` 未有 rust-src 证实（仅经验行为）；目标 ACL/时间戳/ADS 在 Apply 中的保留未实现/未测；真实进程 kill/断电恢复未测；`LongPathsEnabled=0` 未测；Version 物化/Apply 的 smudge/clean（EOL/编码/filter）未端到端测试；保留设备名/尾点/ADS 预检未覆盖；`VCToolsVersion=14.52.37025` 只验证了编译器选择，未完整重编。报告 unverified 列表基本覆盖这些，均不得在 Phase 0 当作已解决。
10. **报告 01/02 的 GPU/环境适用范围**：只在本机默认 DirectComposition 路径、96 DPI、单显示器验证；未测其他 GPU/驱动/RDP/VM/HDR/多显示器/D3D11 feature level 边界。`capture_method=printwindow` 证明窗口内容被 GPU 路径渲染并可抓取，但未单独采集 D3D adapter 信息或帧呈现时间。
11. **报告 01 的“gpui-kit 1.0.0 中 diff 组件无 feature 门槛 / default 包含 x11/web-threads”**：仅源码阅读且来自 upstream clone（与 1.0.0 发布包目录布局可能不同；报告 02 已说明 clone 与发布包基本一致但 gpui-base 有 post-1.0 差异）；不作为产品依赖配置依据，依赖应按 crates.io 1.0.0 的 Cargo.toml 编译验证。
12. **报告 04 上游 `HANDOFF` 与 `app.rs` 的 doc/code drift**（hover `+` / sentinel 行为）：报告自己标注未解决；无法用运行验证（未构建），继续视为未定。

### 3.3 环境与工具链核查结果

- rustc/cargo **1.100.1**；默认 `stable` toolchain 缺 rustfmt；根新 `rust-toolchain.toml` 固定 `1.100.1`，该 toolchain 有 `rustfmt 1.11.0-stable` + `clippy 0.1.100`（在根目录执行 `cargo fmt --version` / `cargo clippy --version` 成功）。
- 但 3 个非 GUI spike 的 `cargo fmt --check` 均 exit=1（存在未格式化 diff）；`diff-libs` clippy 19 warnings；`git-store` clippy 3 warnings；`lenz-engine-probe` plain `cargo clippy` 通过，但 `--all-targets` 因 `benches/support.rs` 使用 `super::memory_probe`（standalone 复制后该文件被当作独立 bench target）报 E0433。这些说明“研究代码可运行”≠“通过 §17 质量门禁”，产品代码必须从第一天保持 fmt/clippy 干净。
- 产品 workspace 脚手架（19:16–19:18）已包含 `Cargo.toml`（workspace members crates/*，exclude spikes；`[lints]` 禁止 `unwrap_used`/`expect_used`/`panic`/`todo`/`unimplemented`/`dbg_macro`，`unsafe_code=deny`，`missing_docs=warn`，`too_many_lines=warn`；workspace dep `gpui-kit = "=1.0.0"` 无 syntect feature；`profile.release` thin LTO + line-tables-only）、`rust-toolchain.toml`、`clippy.toml`、`rustfmt.toml`、`.gitignore`/`.gitattributes`、10 个 `rw-*` crate manifest + 占位 src。根 `Cargo.lock` 已解析到 gpui 0.3.0 / gpui-kit 1.0.0 / similar 2.7.0。
  - 缺口：`docs/DECISIONS.md` 等文档未创建；crate 间依赖几乎为空（git-backend/persistence/core/annotation/ai-review/agent-bridge/ui-review 无依赖；app 依赖 gpui-kit + ui-diff + diff-engine + anyhow/tracing）；`app/src/main.rs` 是 `fn main() {}`；无任何构建/运行/截图/测试证据。另：app 若用 `rw_diff_engine` 做中文解码/显示，需先确认依赖关系与 Phase 0 范围；目前 manifest 与 stub 文件是半成品，不属于可运行 Phase 0 成果。

---

## 4. Spec 覆盖度分析

### 4.1 Phase 0 验收（§15、§19）与 §17 门禁

图例：**✅ spike 已在本机证明**（附证据）；**◐ 部分/原语级证明**；**❌ 未证明**（必须在产品 workspace 补）。

| 条目 | 状态 | 现有证据（仅 spike） | 产品 workspace 仍需展示 |
|---|---|---|---|
| 原生 Windows 11 窗口 | ✅ | gpui-validate、gpuikit-validate 均出现真实顶层窗口，`capture-window.ps1` `window_found=true`，rect 1416x939 / 1456x939，原生 title bar，title 正确，脚本仅停自身 PID；无残留进程 | 产品 `review-workbench.exe` 窗口、标题、图标、最小尺寸/关闭行为 |
| GPU 渲染 | ✅（本机单路径） | gpui_renderer_d3d11 默认 Direct3D11 + DirectComposition，fxc 编译 32 个 cso（debug+release）；gpui-validate 双栏与 Kit 3-pane 截图内容真实；PrintWindow 捕获成功 | 记录 adapter/feature level/渲染后端日志；若目标机有 RDP/VM/多 GPU，按需验证；确保 `GPUI_DISABLE_DIRECT_COMPOSITION` 回退可用 |
| 高 DPI | ❌ | 所有运行与截图 `scale_factor=1.00`、`dpi=96`、单显示器；未测 125/150/200%、per-monitor DPI、跨屏移动 | **必须**：在 125%/150%/200% 缩放下运行产品窗口，检查 scale_factor、字体清晰度、布局不裁剪；跨显示器移动窗口或改变缩放后重绘；截图+日志；必要时用 Win32 修改显示缩放或真实多屏 |
| 键盘输入 | ◐ | raw spike 通过 `window.dispatch_event` 注入 action 按键（alt-down/alt-up/ctrl-alt-s/ctrl-q）全部 `handled=true` 并触发动作；无真实文本输入、无中文 IME 组合、无焦点/tab 顺序验证；Kit spike 只有预填 Textarea | 产品窗口：真实 SendInput/人工键盘输入到文本字段（中文+英文），快捷键（含焦点上下文）、中文 IME 组合/候选窗/提交/取消；截图与日志；输入法可在 Phase 0 最小文本框先验，Phase 4 批注框再复验 |
| 鼠标滚动 | ◐ | raw spike 程序化注入 ScrollEvent：垂直滚动 -264、sync 双栏一致、水平 wheel h_offset 150→270、Shift+wheel 补偿、hover/click/drag 选区、gutter + 点击全部 PASS；Kit spike 用真实 Win32 鼠标完成拖拽/点击/树折叠，但未测滚轮 | 真实硬件滚轮/触控板（vertical & horizontal/Shift+wheel）、滚动条拖动、独立/同步模式切换、长行横滚；不能只靠注入事件；建议用 Win32 `SendInput`/`WM_MOUSEWHEEL` 或人工验证并记录 |
| Release 构建 | ◐ | gpui-validate release 从零 4m42.8s、EXE 12,642,304 B、截图与 selftest 正常；gpuikit-validate 仅 debug；产品 stub 无 release | 产品 workspace `cargo build --release` 成功（含 gpui-kit、全部产品 crate）；记录构建时长、EXE 大小、启动到窗口时间、release 截图；确认 release profile（当前 thin LTO + line-tables-only）可用 |
| 两个独立代码面板 | ◐ | raw spike 两个 100k 行 `uniform_list` 独立 pane（各自 `UniformListScrollHandle`），selftest 证明双栏同步与独立 render、共享 h_off；gpuikit Kit Diff 的 Split 有左右两栏但垂直/水平都共享行模型，无独立滚动 | 产品级双面板（独立状态/独立滚动句柄，可选 sync toggle；每栏支持选择/行号/后续批注）；真实鼠标分别滚动两栏并截图；独立滚动模式需实现与验证（spec §3.2 #7） |
| §19 任务 1–4（研究/架构调研） | ✅ | 6 份 research + 本次核查；Lenz/diffie/gpui-kit 源码、许可证、Windows 状态均已查 | 无需重做，但需把结论固化到 docs/ARCHITECTURE.md、docs/DECISIONS.md |
| §19 任务 5（设计 Cargo Workspace） | ◐ | lead 已建根 workspace 脚手架与 10 个 rw-* crate（manifest 基本为空/占位） | 补全各 crate 的依赖、边界规则与 lint；证明 UI 不直接操作 Git/SQLite、业务模型不依赖 GPUI；写入 ARCHITECTURE.md |
| §19 任务 6–9（最小窗口/双面板/滚动/键盘） | ◐/❌ | 原语级 spike 已有；产品 main.rs `fn main() {}`，尚未实现 | 在 `rw-app` + `rw-ui-diff` 实现最小原生双栏查看窗口、真实鼠标滚动、键盘输入（文本+快捷键）、深色主题、CJK 支持 |
| §19 任务 10（验证 Release） | ❌（产品） |只有 gpui-validate 的 release 证据 | 产品 release EXE 构建并运行并留存证据 |
| §19 交付：可运行 EXE | ❌（产品） | 只有 spikes 的 debug/release EXE | `target/release/review-workbench.exe` + 运行截图/日志 |
| §19 交付：完整 Rust 源码 | ❌（产品） | 产品 crate 仅 60 行 stub；spike 源码 1455 行等不能替代产品 | 完整产品源码进入 crates/，可编译运行 |
| §19 交付：Cargo.toml | ◐ | 根 Cargo.toml + crate manifests 已建，但大多为空；workspace 依赖/features 需补齐（如 syntect、gix、diff 库决策） | 完整、可复现的 workspace Cargo.toml + 提交 Cargo.lock |
| §19 交付：编译说明 | ❌ | 无 `docs/BUILD.md`（research 报告有零散复现命令） | 编译/运行/测试说明（含 VS 2026/SDK、rsproxy、toolchain 1.100.1、fxc、rustfmt/clippy、capture 工具） |
| §19 交付：运行截图 | ❌（产品） | spikes 12 张截图已复核；产品无 | 产品窗口在默认/高 DPI/中文/滚动状态等截图，归档 docs/ |
| §19 交付：Windows 11 技术验证报告 | ◐ | 6 份 research + 本报告可作输入，但无 Phase 0 产品验证报告定稿 | 合并成 `docs/` 下 Phase 0 验证报告（含本机环境、验证矩阵、截图、日志、限制） |
| §19 交付：后续开发计划 | ❌/◐ | 本报告 §6 给出建议；spec §15 有 0–7 阶段；`docs/ROADMAP.md` 未创建 | 落盘 `docs/ROADMAP.md` + Phase 1 细化任务 |

**§17 质量门禁（每阶段必须执行，且 Windows 上实际运行）**：

| 门禁 | 是否被 spike 证明 | 核查事实 | 产品 workspace 必须做什么 |
|---|---|---|---|
| `cargo fmt --check` | ❌ | spike 均未跑且 3 个非 GUI spike 实际 exit=1；默认 stable 无 rustfmt；根固定 1.100.1 toolchain 有 rustfmt 1.11.0 | 产品代码 `cargo fmt --check` 零 diff；在 Phase 0 exit 及每阶段记录命令输出 |
| `cargo clippy` | ❌ | spike 未跑；复跑 diff-libs 19 warnings、git-store 3 warnings、lenz-engine-probe `--all-targets` E0433（plain 可过）；根 workspace lints 较严（deny unwrap/expect/panic） | 产品 `cargo clippy --workspace --all-targets -- -D warnings` 通过；处理 GPUI 宏/生成代码可能带来的 lint 例外 |
| `cargo test` | ◐ | 核心库 spike 有真实测试（52+1、19、33）；两个 GUI spike 没有 `#[test]`，只有手工 selftest harness；产品 stub 无测试 | 产品各 crate 单元/集成测试 + §16 真实 Git fixture 矩阵；UI 逻辑（GPUI-free view model）单元测试；Windows 上实际执行 |
| `cargo build --release` | ◐ | 仅 gpui-validate release；gpuikit release 未测；git-store 无 release；产品 stub | 产品 `cargo build --release` 成功并运行，纳入每阶段门禁 |
| 其它 §17 要求 | ❌/未评估 | 小函数/单一职责/模块边界/明确错误类型/禁止随意 unwrap/IO 与业务分离/公开 API 文档/关键算法测试/不 mock 核心/不伪造完成状态 | 代码审查清单 + workspace lints（已配置）+ 文档 + 评审；spike 的单文件 main.rs 风格不得照搬 |

### 4.2 spec §2–§14、§16 中尚未被任何 spike 验证、且影响架构或 Phase 1–2 的需求

以下每项在核查时均没有运行级验证（部分有源码参考或单元级证据，已注明）：

1. **高 DPI 与多显示器/跨屏缩放**（§3.1、§15 Phase 0、§19）：仅 96 DPI；影响所有文本/行高/边框/虚拟化布局和 `scale_factor` 处理。→ Phase 0 必须用真实显示缩放 125/150/200%、跨屏移动窗口验证并截图。
2. **真实硬件鼠标滚轮/触控板与 Shift+wheel/滚动条拖动**（§15 Phase 0、§3.2 #6/#7/#16）：仅程序化 `ScrollEvent`；GPUI 0.3.0 的 wheel 事件映射、`overflow.x=Scroll` workaround 对听众顺序的依赖需真实输入确认。→ Phase 0 用 Win32 `SendInput`/`WM_MOUSEWHEEL` 或人工测试两栏滚动、同步/独立切换、水平滚动。
3. **中文 IME 组合输入与文本键盘输入**（§3.1、§5/§7 批注文本、§19 任务 9）：Kit Textarea 只是预填；raw spike 只注入 action 键；影响中文批注、搜索、命令面板输入。→ Phase 0 最小文本框 + Phase 4 批注框；真实微软拼音候选窗/commit/cancel/长文本 + `TestInput` 组合单测；截图。
4. **产品级双栏独立/同步滚动模式**（§3.2 #1/#7）：raw spike 有 sync toggle 但 selftest 仅验同步态，独立模式未验；Kit Diff 无独立垂直滚动。→ Phase 1 完整实现并真实输入测试 `Shared/Aligned/Padded/Independent`（可参考 Lenz `view.rs`，MIT）；记录决策。
5. **窗口缩放/最大化/恢复/最小尺寸与布局重排**（§3.1）：spike 固定尺寸；Kit 拖拽只验证三栏宽度。→ Phase 0/1 真实 Win32 resize/maximize + 截图，检查滚动位置/选中/批注保持。
6. **右侧 Review Panel 可隐藏、树折叠/三栏拖拽在产品内**（§3.1）：Kit spike 验证了拖拽 resize、树折叠、按钮点击，但无隐藏面板；raw spike 无三栏。→ 产品 shell 实现后真实鼠标验证并截图（Phase 0/1 shell）。
7. **字体大小调整、深浅主题切换/自定义主题、i18n 文案**（§3.1）：Kit 仅固定 dark 主题、固定字体；`ThemeRegistry::watch_dir`/字体缩放未测。→ Phase 0/1 实现缩放快捷键/设置与主题切换并截图；记录默认字体回退（Cascadia Mono + Microsoft YaHei UI/Segoe UI Emoji）。
8. **命令面板、全局快捷键、焦点上下文**（§3.1、§3.3、§4.4）：Kit 命令面板仅源码；raw spike 仅 4 个 action 注入；焦点/tab 导航/快捷键冲突未测。→ Phase 1 shell 内验证（打开面板、过滤、执行动作、Esc/键盘导航）。
9. **文件内搜索（Ctrl-F/匹配高亮/下一个/大小写/CJK/大文件）**（§3.2 #8）：任何 spike 未实现；Kit 文档给思路（`source_lines` + `DiffSpanHighlight` + `scroll_to_line`），Lenz 有 MIT `find.rs` 参考。→ Phase 1 在 diff viewer 内实现；单测 + 大文件性能 + 中文/emoji 匹配。
10. **行级 hover action bar 与完整行级交互**（§3.3、§3.2 #10/#11）：raw spike 只有 hover 行高亮 + `+` 按钮注入点击；Kit 只有源码级 `on_add_annotation`/gutter/line hover；复制代码/复制路径+行号/查看批注/接受拒绝 hunk 均未实现；剪贴板 API 未测。→ Phase 1/4 实现完整悬浮工具条 + 真实鼠标/键盘/剪贴板验证；选区需支持拖拽到视口外自动滚动、文本级选择/复制（当前 spike 只跟踪已渲染行）。
11. **Hunk 接受/拒绝/撤销的语义与状态机**（§3.2 #13/#14、§3.3、§8）：Kit Diff 无 hunk 操作；Lenz 有 Move change block/Apply/Undo/Redo 草稿参考但非 Review 语义；diffie 只有 merge conflict 解决。→ 先在 diff-engine/core 设计 hunk decision/undo 命令模型（单测），Phase 1 UI 展示与操作，Phase 4/7 与 Version/Apply 状态联动；写入 DECISIONS.md。
12. **空白字符差异显示 / 忽略空白 UI 模式**（§3.2 #17）：diff-libs 只测了 ignore-whitespace 比较语义（exact vs ignore hunk 数、CRLF/LF），Lenz 有 4 种 WhitespaceMode + ignored 淡显但无空白 glyph；Kit 无 ignore-whitespace 模式。→ 决定 UX（空格/制表符 glyph、行尾/空白 diff 着色、忽略空白切换）；Phase 1 单测 + 截图；避免与 Lenz/Kit 语义混淆。
13. **Unified / Word Diff / Character Diff / Ignore Whitespace 模式切换**（§3.2）：raw spike 只有 Split；Kit 只实测 Split/Unified + Word inline；Character 仅源码与 diff-libs 单测。→ Phase 1 在统一 diff model 上实现各视图/模式切换并截图+单测。
14. **10k 行流畅滚动 + 100k 行虚拟化 + 语法高亮叠加 + 长行**（§3.2 #15/#16、§14）：raw spike 100k 行仅纯文本（无语法、无 inline、无批注），59fps 是 vsync 下 100 rows/frame 的 scroll stress；Kit 只测 5k 行单 hunk；syntect 10k 行全量 0.8–1.7 s。→ Phase 1 用最坏情况（100k 行、长行、语法高亮、行内 diff、折叠/批注卡片可变行高）做 frame/p99/memory/首屏基准；必须 lazy highlighting + 缓存 + 后台计算；给出明确验收预算（如 10k 行滚动 p95、100k 首屏、视口高亮延迟）。
15. **语法高亮与 diff/UI 的集成性能、语言覆盖与主题**（§3.2 #9、§14）：diff-libs 测了 syntect 吞吐/状态续算/语言矩阵（默认缺 TS/TSX/TOML/Dockerfile；two-face 补 TS/TSX/TOML/Dockerfile 但无 JSX/PS1，`.h` 映射 Objective-C）；Kit 用 `two-face 0.4.5`；尚无 `diff-engine` 与 `ui-diff`/Kit 的实际集成、主题切换、可视区懒高亮、取消与检查点验证。→ Phase 1 实现 viewport/邻域高亮 + 缓存 + 取消 + checkpoint；补自定义 `.sublime-syntax` 或语法映射（JSX/PS1/`.h`）；测量 10k/100k；决定是否未来 tree-sitter。
16. **编码/EOL/二进制端到端（读文件→显示→Diff→Apply 字节往返）**（§3.2 #18、§11、§13）：diff-libs 单测覆盖 UTF-8/BOM、UTF-16 BOM、GB18030/GBK、非法字节、CRLF/LF、binary 检测、内存编辑往返；git-store 验证 gix filters/core.autocrlf/.gitattributes 与 fs_tx 重命名保留 BOM+CRLF 字节；但无产品端到端、无 working-tree-encoding/声明编码覆盖、无 CR-only 行为决策、无大文件 GB18030 性能路径验证。→ Phase 1/2 建真实仓库 fixture 端到端测试；UI 显示编码/换行/二进制徽标与覆盖选项；Apply 前字节级校验。
17. **文件重命名识别在 diff/UI 的集成**（§3.2、§13）：gix worktree rename 需 opt-in（已验证 `index_worktree_rewrites`），diff-engine 只用 `old_path`/`Status::Renamed` 字段，无识别算法；需把 gix 重命名/复制状态映射到 DiffFile 并沿用到锚点。→ Phase 2 集成与测试（rename + 内容修改、rename + 批注 relocation）。
18. **二进制文件与大文件降级 UI/策略**（§3.2 #18、§13、§14）：只有 diff-libs binary 检测单测与 Lenz 20MiB 常量参考；无 UI placeholder、无按需读取、无降级阈值定义与验证。→ Phase 1/2 定义阈值（如 20MiB 确认、100k 行策略、超长行截断）并测真实大文件、二进制、UTF-16。
19. **Git 集成未测部分：文件历史、Commit Diff、Commit 比较、超大仓库扫描、index 冲突、Stage/Unstaged 与工作区层级呈现**（§15 Phase 2、§4.2）：git-store 只验证 HEAD/tree/index/status/filters 与受限 feature 编译；未测 revwalk/commit diff/commit compare/file history、large repo 性能、packed objects、并发、取消。→ Phase 2 用 gix 实现并逐项与 `git` CLI 差分测试；大仓库后台扫描 + 取消 + UI 不阻塞；状态顺序显式排序。
20. **BaseSnapshot 四层（HEAD/Index/Worktree/Untracked）完整模型、Version 隔离与切换状态保持**（§4.2–4.4、§15 Phase 3）：git-store 证明私有 store 不碰用户 `.git`、可物化/编辑/commit；但无完整 BaseSnapshot 元数据模型、SQLite schema、多版本复制/删除/描述/来源、Original 不可变强制、切换版本保留文件/滚动/批注/选择、A/B/A1 比较、GC/retention。→ Phase 3 实现并测试；建立“用户仓库零写入 + 用户 gc 后仍可读 + A/B 严格隔离 + 切换保持状态”的验收用例。
21. **Version 物化/编辑的 EOL/attributes/encoding 与 submodule/symlink 保真**（§4.3、§11）：git-store 物化用恒等 clean、只写普通文件/最小 symlink 回退/空 submodule 占位；未应用 Version tree 的 `.gitattributes`/eol/encoding；未测真实 symlink 权限与 submodule 仓库。→ Phase 3 决定支持范围（至少显式检测并提示不支持的 symlink/submodule），实现并测试 smudge/clean 与 BOM/CRLF 元数据。
22. **Annotation 完整模型、锚点定位/Stale、SQLite 持久化、重启恢复**（§5、§15 Phase 4）：diffie 只有源码参考（commit+line+snapshot fallback，但无 hash/session/version，fallback 会错绑）；git-store SQLite 只做 schema 演示+事务/WAL，未建 annotation 业务表；无任何 relocation 算法实现/测试。→ Phase 4 设计 anchor（start/end line、side、selected_text、content_hash、context_hash、blob_hash、session/version/path），实现基于内容哈希+上下文+diff map 的 relocation 与显式 Stale，绝不猜绑；SQLite schema + 迁移 + 事务；测试 §16 的批注定位/失效、重启后存在、中文内容、文件重命名/删除/移动/相同行歧义。
23. **Annotation 生命周期与四轴状态分离 + 人工 Override 审计**（§5.3、§6、§7、§10）：无代码；需把 AI Assessment / Human Decision / Implementation Status / Review Approval 分开建模，保留 Replies/修改记录/Override 理由与风险；人工决定才可 Resolved/Approved。→ Phase 3/4 数据模型 + Phase 5/6 状态机测试；禁止自动解决/自动通过。
24. **AI 评估的结构化输出、上下文包、证据校验与固定案例集**（§6、§15 Phase 5、§16）：无任何 spike；v1 不内置模型意味着需要文件协议/外部 Agent 或可替换 provider；证据必须定位到真实文件/行；confidence 只是自评；Need Clarification 优于臆测；AI 驳回不能删批注。→ Phase 5 先定 JSON Schema 与 `docs/AI-REVIEW-POLICY.md`，建固定案例集（正确/错误/偏好/缺上下文/架构冲突/性能/并发 7 类），写 validator 自动校验结构化字段、证据行确实存在、决策状态未被 AI 篡改；提供可重复的 fixture provider/导入流程（不伪造“模型已完成”）。
25. **多批注冲突/依赖检测与人工协商 UI（接受/坚持/要求解释/修改/暂缓）**（§6.2、§7.1–7.3）：gpuikit spike 仅视觉 mock（3 个按钮 + 绿色决策框），未接数据/AI/持久化；无冲突检测。→ Phase 5 实现检测与 UI 交互、人工决策落库；测试重复/冲突/依赖/失效批注；Override 记录审计；点击后重启仍保留。
26. **Agent 文件协议（Review Package JSON/Markdown、Copy Prompt、Agent Result Import、多轮版本）**（§9、§15 Phase 6、§16 15–20）：无实现；diffie 的 `--prompt`/`--reply` 是自由文本回复+直接改工作区，不满足结构化 JSON/Markdown、版本隔离、测试记录；需定义导出内容 1–10、导入 schema 校验、未知/重复/恶意 id 处理、幂等、部分失败、路径安全、测试结果未伪造、批注状态同步、新版本生成与旧版本保留。→ Phase 6 先写 `docs/AGENT-PROTOCOL.md` + JSON Schema + 导入 validator，再实现导出/导入与 E2E（真实 agent fixture 完成 批注→评估→决策→修改→新版本→Review 全循环）；测试重放/幂等/越权路径/伪造测试结果拒绝。
27. **Apply（整版本/文件/Hunk）与外部修改冲突、预览确认、历史、Undo、不自动 git 操作**（§11、§15 Phase 7、§16 21–23）：git-store `fs_tx` 已验证多文件 mod/add/delete 事务、preflight 冲突/大小写/只读、mid-commit 失败回滚、undo、journal；diff-libs 验证字节编码往返；但缺：外部修改检测（文件内容 hash/status 重对比 + 重新 diff）、hunk 级 patch 生成与应用、目标 ACL/owner/timestamps/ADS 保留（当前 rename 会丢目标元数据）、保留设备名/尾点/ADS 文件名预检、`LongPathsEnabled=0`、CR-only、Version filters、真实进程 kill/断电恢复（journal 内容 SHA 校验）、只读文件 UX 策略、Apply History SQLite、UI 人工批准门、禁止 auto commit/push/reset/checkout 的测试。→ Phase 7 在 fs_tx 原型上补齐并建真实仓库端到端测试：外部改文件→冲突拒绝；Apply 中途 kill→重启恢复一致；Undo 字节/属性精确还原；编码/BOM/EOL/元数据保留；不产生任何 git 写操作（检查 reflog/index/config/HEAD 不变）。
28. **§16 全部 23 项真实 Git 仓库测试 + AI 评估固定案例 + Windows 实测**：spikes 有零散真实 git 临时仓库测试（git-store gix_basics/snapshot_store/fs_tx），但无产品统一 fixture、未覆盖 23 项中的多数（大文件、中文注释 diff、A/B 切换、同文件并发修改、批注定位/失效、AI 四态/Override/多批注冲突、Apply 外部变化/中途失败、异常退出恢复 Session）。→ 建立带生成脚本的 `tests/fixtures` 真实 git 仓库矩阵（提交历史、rename、binary、BOM、CRLF/LF、中文注释、大文件、并发/异常用例）和固定 AI 评估案例集；按阶段补齐，最终每个阶段在 Windows 11 实跑；禁止用 mock 替代核心实现。
29. **后台计算/可取消任务模型与 UI 主线程约束**（§2.2 约束 8、§12、§14）：raw spike 只验证了一个 50M 求和后台任务经 `WeakEntity` 回 UI（首帧未阻塞），没有真实 git/diff/syntax 后台链路，也没有取消 API/延迟/结果丢弃验证；gix 无内建取消，Lenz engine 无内建取消且病理输入 17.7s；syntect `ParseState/HighlightState` 可 Clone 便于检查点/取消。→ Phase 1 设计 Job/Task 服务（generation token + cancel flag + deadline），git 扫描/diff/inline/syntax/import 全部后台、可取消、按可见性优先、渐进交付（文本→diff→inline→highlight）；测试快速切换文件/版本时旧任务被取消且不覆盖新状态，UI 线程无阻塞（长任务期间 frame 时间达标）。
30. **性能/缓存验收目标与实现**（§14）：普通文件首屏、10k 滚动、100k 虚拟化、大仓库后台扫描、多文件增量加载、A/B 切换复用缓存、批注切换不重算全 diff、大型 patch 后台。目前仅有 spike 微基准与 Lenz 文档；无产品缓存（diff cache/syntax cache/hunk 缓存）与 benchmark harness；共享机器波动 2–3×。→ Phase 1–7 建立独占 runner/可重复 bench + 每阶段性能门禁与预算（含 Lenz 100k diff 65–190ms、syntect 10k 0.8–1.7s、Lenz 病理 char refine 17.7s 的规避）。
31. **其他平台/硬件鲁棒性**：其他 Windows 11 机器/驱动/RDP/VM/多 GPU/HDR/高刷新；DirectComposition 关闭回退（`GPUI_DISABLE_DIRECT_COMPOSITION=1`）；缺失 `fxc.exe`（仅 SDK 版本）时的构建错误提示；GPU 设备丢失恢复。→ Phase 0 后持续加固；至少在文档/CI 记录要求（Windows SDK fxc.exe 或 `GPUI_FXC_PATH`），并在可用机器上做矩阵验证。
32. **鼠标/键盘之外的桌面基础**：剪贴板复制/粘贴（复制代码、复制路径+行号、Copy Prompt）、拖放、右键上下文菜单、Tooltip/Popover/Dialog/Notification、AccessKit 可访问性、窗口图标/任务栏/多窗口、异常退出提示。Kit 有组件源码但 spike 只编译运行了少量；`gpui-kit` 明确说 Windows 无 headless renderer，原生测试需真实窗口。→ 按需在 Phase 0/1 shell 验证，建立真实窗口截图 smoke harness（`tools/capture-window.ps1` 可复用）与结果记录。

---

## 5. 技术/架构决策

### 5.1 证据已支持的决策（建议写入 `docs/DECISIONS.md`）

| 决策 | 证据 |
|---|---|
| GUI 底座使用官方 crates.io **`gpui =0.3.0` + `gpui_platform =0.3.0`**，精确 pin + 提交 `Cargo.lock`，不采用 `gpui-ce`、不采用 Lenz 的 zed git `v1.29.2`（gpui 0.2.2） | gpui-validate 与 gpuikit-validate 均在本机编译/运行/截图；gpui-kit 1.0.0 的 workspace pin 同为 gpui =0.3.0 与 gpui_platform =0.3.0（features font-kit/wayland/runtime_shaders）；gpui-ce 是单维护者社区 fork（元数据核查，不同架构 wgpu）；Lenz lock 为 0.2.2 |
| UI 壳层采用 **`gpui-kit = "=1.0.0"`**（crates.io，Apache-2.0，debug 已实测；release 尚未测）；不依赖 `gpui-webview`/`gpui-shell`/`wry`/`webview2`/`tao`/`gpui-fast`，不采用 diffie 的 `sassman/gpui-kit#diff-conflict-resolv2` fork（基于 0.9.1 + gpui-pre 快照，且所有 Kit crate 须同源） | gpuikit-validate 373 normal 包 / 0 禁用项 / 0 tree-sitter；debug 构建运行、3-pane/主题/CJK/语法高亮/Diff/Editor/树/拖拽/点击均已复现；上游 1.0.0 已含 bulk collapse/sticky header/text pointer events（源码） |
| Windows 原生实现路线（禁止 WebView/CEF/Electron/HTML Diff/终端 UI）可行：D3D11 + DirectComposition 默认渲染，构建期需 `fxc.exe`（SDK 10.0.18362.0 x64 已存在），`runtime_shaders` 在 Windows 无作用；文本用 DirectWrite + 系统字体回退，CJK/emoji 正常 | 源 registry 代码 + build artifacts 32 cso + 截图/日志；字体列表含 Cascadia Mono/Consolas/Microsoft YaHei UI/Segoe UI Emoji 等 128 families |
| 业务/领域模型必须独立于 GPUI：`diff-engine`、`git-backend`、`annotation`、`persistence`、`ai-review`、`agent-bridge`、`core` 不引入 `gpui`/`gpui-kit` 类型；UI 通过 view model/adapter 连接 | spec §12/§13；diff-libs 模型/测试完全无 GPUI 依赖且可按 spec §13 建模；Lenz `view.rs` 是 gpui-free 先例但我们的适配层须自控 |
| 行级 diff 选用 **`gix-imara-diff = "=0.3.4"` + Histogram + IndentHeuristic**（Apache-2.0），并封装在自有 `diff-engine` API 后面，不暴露 imara/gix 类型 | diff-libs 与 gpuikit 依赖图；gix fork 与 git 在重复空行 fixture 一致、2000 随机对比 histogram 0 差异；gix-diff 0.71 自身依赖该 crate 可统一；兼容 API 已编译 |
| 行内 diff 使用 **`similar 3.3.0`**（`unicode+inline`；默认 Word = `from_unicode_words`，阈值 0.4，支持 Char/Grapheme），CJK 单字/emoji 边界测试通过；side-by-side 用相似度加权 LCS（>10,000 cell 回退 Positional），统一 `SideBySideRow`/`UnifiedRow` 模型与稳定 hunk ID（SHA-256 域分离，重复 hunk 加 ordinal） | diff-libs 52 单测与 release bench（427 行对 Word 1.5µs/row；fixture 对齐测试；hunk_id 稳定性测试） |
| 文本解码采用 **`encoding_rs 0.8.44 + chardetng 1.0.0`**，严格解码 + 反编码逐字节验证 + 无损兜底；支持 UTF-8(BOM 可选)/UTF-16 BOM/GB18030/GBK/非法字节；二进制启发式 8KiB NUL + UTF-16 BOM 例外；EOL 保留原始行尾；已验证 CRLF/LF 差异与 ignore-EOL 语义 | diff-libs `text.rs` 单测与 decode bench；git-store gix filter 交叉验证；fs_tx 保留 BOM+CRLF |
| 语法高亮第一阶段采用 **syntect 5.3.0**（`default-features=false` + `regex-fancy`，避免 onig C 依赖；`default-syntaxes` + `two-face` 补齐 TS/TSX/TOML/Dockerfile），但必须做**可视区懒高亮 + spans 缓存 + 后台异步 + ParseState/HighlightState 检查点 + 可取消**；不整文件同步高亮 | syntect 10k 行 0.81–1.7s、80–165µs/line、状态续算/UTF-8 边界单测；two-face 0.4.5 已在 gpui-kit lock；Lenz 证据说明 100k 全量不可接受 |
| Git 后端使用 **`gix = "=0.91.0"`** 最小 features（`sha1`、`status`、`attributes`；若不需要 add_worktree 则不启用 `worktree-mutation`），只读打开用户仓库，封装在 `rw-git-backend`；不调用 `write_changes()`/`worktree_file_to_object()` 写用户仓库 | git-store 19 测试：HEAD attached/detached/unborn、tree modes、index stages/flags、status 与 `git status --porcelain=v2` 13 项完全一致、rename opt-in、autocrlf/attributes 与 git hash-object 一致；用户 `.git` 33 个文件 hash/mtime 在 open/read/status/BaseSnapshot 后不变 |
| **Snapshot Store 用完全独立私有 Git 对象库（无 alternates）** + 用 `repo.objects.write_buf` 强制私有写入 + 将 Version tree 物化为普通目录供 AI 编辑后再 `commit_dir_changes`；**不要用 alternates、不要对用户仓库 `add_worktree`** | git-store 实测：alternates 在用户 `git gc --prune=now` 后丢 commit/blob；`write_blob` 遇 alternate 命中不落盘；独立库 9 对象在 prune 后仍可读；gix `add_worktree` 写入用户 `.git/worktrees` 并共享 ODB；物化/编辑/提交闭环测试通过 |
| 持久化使用 **`rusqlite = "=0.44.0"` + `bundled`（SQLite 3.55.0）**，WAL、`user_version` 迁移、事务、外键级联、busy_timeout；本机无需 vcvars（cc-rs 自动发现 VS 2026 MSVC），适合内嵌单一 writer 连接；SQLite 为唯一真相源（替代 diffie 的 TOML/lock-free 文件） | git-store sqlite 测试通过；toolchain-probe 纯 shell 编译运行成功；报告 04 指出 diffie TOML 模型缺事务/审计/锁 |
| Windows Apply 采用**预检 + 同目录 temp + fsync + 备份 + 原子 journal + rename-replace + 失败回滚 + undo 状态机**；必须在产品化时补目标元数据保留与恢复校验 | git-store `fs_tx` 3 项与 `win_fs` 5 项测试：modify/add/delete undo 往返（BOM+CRLF）、preflight 拒绝 conflict/case-collision/readonly、mid-commit rename 失败回滚、只读/被占用无 delete-share 目标报 os error 5、大小写/长路径/ACL 实测 |
| 异步模型至少有 GPUI 后台执行器 + `WeakEntity::update` 回 UI 这条已验证通路：后台重任务不阻塞首帧，结果回传 UI；后台任务/定时器可在真实窗口运行 | gpui-validate：50M sum 24–35ms 后台完成并回传、5 个 150ms timer、首帧 0.42–0.53s 未被阻塞；Kit 源码有后台 presentation 参考（仅源码） |
| 许可证义务清单明确：GPUI/gpui-kit Apache-2.0（保留 LICENSE/NOTICE、标注修改）；gpui-kit Lucide icons ISC + Feather MIT；docs 文案 CC BY 4.0（复制需署名）；syntect MIT；gix MIT OR Apache-2.0；similar Apache-2.0；gix-imara-diff/imara-diff Apache-2.0；encoding_rs (Apache-2.0 OR MIT) AND BSD-3-Clause（WHATWG 数据）；chardetng Apache-2.0 OR MIT；Lenz engine Apache-2.0 + JetBrains NOTICE；Lenz 其余 MIT；diffie MIT；rusqlite/libsqlite3-sys MIT；SQLite public domain；tree-sitter/grammars MIT | 源文件/license 字段/上游 LICENSE/NOTICE 实际核对；需在 CI 跑 cargo-deny/audit 并随产品附 THIRD-PARTY-NOTICES |
| Lenz/diffie 复用边界：**不做 wholesale 复制**；Lenz `view.rs`（MIT）与 `lenz-gpui` 绘制原语可移植（保留 MIT 声明）；`lenz-engine` 若要复用必须同时带 Apache-2.0 + JetBrains NOTICE 并标注修改；diffie 只参考锚定/relocation/人类决策概念，复制代码需 MIT 声明，不复制 TOML 存储与 fork UI | Lenz 报告许可证地图；diffie MIT；lenz-engine probe 通过；diffie 无本机构建证据；报告 04/03 的未验证项 |

### 5.2 仍开放、需要 lead 决定并写入 `docs/DECISIONS.md` 的问题

| 问题 | 选项 | 建议 |
|---|---|---|
| **D-A GPUI 来源/版本 pinning** | (1) crates.io `gpui =0.3.0` + `gpui_platform =0.3.0` 精确 pin（+ Cargo.lock）；(2) git 依赖 zed tag（Lenz 0.2.2）；(3) `gpui-ce` 0.3.0 | 选 (1)。已实测且与 gpui-kit 1.0.0 完全一致；应用尽量通过 gpui-kit re-export，若自研绘制必须直接用 gpui 则锁定同版本防止双份；拒绝 (2)(3)。 |
| **D-B GPUI Kit 用哪些组件 vs raw GPUI 自研 Diff Viewer** | (1) 全部用 gpui-kit，包括 `component::diff::Diff`；(2) 自研 `rw-ui-diff`（GPUI canvas/TextRun/PathBuilder，参考/移植 Lenz MIT `view.rs` 几何），Kit 只做壳层组件；(3) 混合：Kit Diff 作为初期展示 + 外挂 hunk/search/独立滚动 | 建议 **(2) 为产品主线**：Kit 用 Root/Theme/HStack/Resizable/Tree/Tabs/Textarea/Input/Button/StatusBar/Command Palette/Dialog/Menu/Tooltip/Kbd/Icons/只读 Editor；diff viewer 自研以原生支持独立滚动、hunk accept/reject/undo、搜索、空白显示、hover action bar、文本选区、批注锚点、与自有 Diff model 一一对应。允许先用 spike 调研 Kit Diff 的虚拟化/横向 strip/ScrollableMask 思路（需在 Phase 1 原型中验证成本）。若工期优先，先做只读展示可临时用 Kit Diff，但必须包在 `DiffView` 抽象后并记录替换条件。 |
| **D-C Lenz / diffie-rs 代码复用层级** | (1) 直接依赖/复制 `lenz-engine`；(2) 自建 `rw-diff-engine` 以 diff-libs spike 模型 + gix-imara-diff + similar 为基础；(3) 移植 Lenz `view.rs` + `lenz-gpui` 原语；(4) 参考 Lenz encoding/display/edit_session；(5) 参考 diffie 锚点/relocation/提示词/UI 思路 | 建议：**Phase 1 以 diff-libs 的 `rw-diff-engine` 实现为主**（已通过 52+1 测试、无 IntelliJ 归属复杂度、模型贴合 spec §13），把 `lenz-engine` 作为“行内/空白/合并质量升级选项”在 Phase 1 评估后决策（若采用须 Apache-2.0+NOTICE+修改标注）；`rw-ui-diff` 可移植/改写 Lenz MIT `view.rs` 几何与 ~200 行绘制原语并保留 MIT 声明；diffie 仅参考概念（移植 `map_line` 类算法需 MIT 归属，数据模型自行扩展 hash/session/version/stale）。 |
| **D-D imara-diff vs gix-imara-diff** | (1) gix-imara-diff `=0.3.4`；(2) 上游 imara-diff `0.2.0` | 建议 (1) 并记录为“imara-diff 的 gitoxide 维护派生”，理由是与 git 一致性/与 gix-diff 依赖统一；若合规要求严格按 spec 名称，则记录 (2) 及已知差异（myers 5/2000 随机差异、重复空行 fixture 不一致）与规避测试。 |
| **D-E similar / two-face 版本与是否启用 Kit syntect feature** | (1) core 用 similar 3.3.0；Kit 内部 2.7 保持（若用 Kit Diff 则并存）；(2) 统一为 2.7；(3) two-face：core 对齐 0.4.5 或 core 不用 two-face（仅 UI 用）；(4) 是否启用 `gpui-kit` 的 `syntect` feature（若自研 diff viewer，只用 Kit Editor 高亮则仍需 syntect） | 建议：core 用 similar 3.3.0（若最终采用 Kit Diff 并希望消除重复，再评估 2.7 API 差异）；two-face **统一到 0.4.5**（与 gpui-kit lock 对齐，避免两份语法 dump），或让语法高亮只在一个层（建议 diff-engine 暴露语义 span，UI/Kit 只做主题映射，减少两处 syntect 配置）；启用 Kit `syntect` 时固定 syntect 5.3.0 + `regex-fancy` 去 onig；记录重复版本如无法消除。 |
| **D-F syntect vs tree-sitter** | (1) syntect 5.3.0 lazy/cached（spec 默认）；(2) tree-sitter 现在上（性能/增量/AST，但 30 grammar 约 48.5MB + 构建成本）；(3) 混合：syntect 先上，AST 类需求（符号/锚点/折叠）再引入 tree-sitter | 建议 (1)，设硬性实测门槛：100k 文件首屏/diff 视口高亮延迟、10k 行滚动帧率、语言覆盖；若视口懒高亮仍不达标或大量 TSX/JSX/PS1 需求，则 Phase 1 末评估升级 tree-sitter。必须记录本机实测 syntect 吞吐与 Lenz 文档数据只是外部参考。 |
| **D-G Snapshot Store / Version 隔离（与 spec §4.3 “优先 Git Worktree”冲突）** | (1) 独立私有 Git 对象库（无 alternates）+ 物化普通目录；(2) 私有库 + alternates；(3) 用户仓库 linked worktree（gix/CLI）；(4) 私有仓库上的 linked worktree | 建议 (1) 为默认；明确在 DECISIONS.md 说明为何不用用户仓库 worktree/alternates，并保留 (4) 作为需要外部 git 工具时的可选扩展。定义私有库位置（`%LOCALAPPDATA%`）、仓库 ID、roots/GC 策略，确保用户 `.git` 零修改、用户 gc 后版本可用。 |
| **D-H SQLite 使用方式与 schema 设计** | (1) `rusqlite =0.44.0` bundled，单 writer 连接/Mutex/单线程 actor，WAL+busy_timeout，显式迁移；(2) 引入 ORM/异步 SQLx；(3) 多连接连接池 | 建议 (1)。已验证 bundled 无需 vcvars、WAL/事务/FK/迁移可用；schema 需在 Phase 3/4 定稿（sessions、versions、snapshot refs、annotations、assessments、human_decisions、overrides、apply_history、agent_imports、schema_migrations），所有跨表写用事务；WAL 失败时降级 DELETE；路径限本地 %LOCALAPPDATA%。 |
| **D-I 异步/取消模型** | (1) 仅用 GPUI `background_spawn` + WeakEntity；(2) 专用后台 worker pool + channel + 取消令牌 + generation；(3) 混合（GPUI executor 做 UI 协调，CPU/IO 重活进可控线程池/队列） | 建议 (3) 或 (2)：core/diff/git/syntect 任务带 JobId/generation + CancellationToken + deadline；按可见性优先级调度并渐进回传；所有重活离 UI 线程；diff 引擎加预算/超时（避免 Lenz 17.7s 病理）；在 Phase 1 证明取消延迟与结果丢弃（切换文件/版本不串数据），以及 UI 帧时间不受影响。 |
| **D-J Apply 元数据保留与事务/崩溃恢复细节** | (1) rename 前把目标的 DACL/owner/timestamps/attributes/ADS 复制到 temp；(2) 用 ReplaceFileW（可保留目标元数据，但需验证其对 ADS/占用/失败语义）；(3) 先备份再 ReplaceFileW/rename | 建议先做小 spike 对比 (1)/(2)，以实测为准；无论选哪种，Undo 必须能在目标被外部修改/部分成功后校验并拒绝静默覆盖；journal 记录 temp/backup 哈希与 done 标记，启动时 `recover_transaction` + 目标 SHA 校验；补并发/进程 kill 测试。 |
| **D-K 空白字符差异显示与 ignore-whitespace 语义** | (1) 空白 glyph 可视化 + 忽略空白切换（spec #17 字面）；(2) 仅忽略空白比较 + ignored 变更淡显/行内空白高亮（Lenz 风格）；(3) 两者都做（设置开关） | 建议 (3) 但先定 v1 最小：diff-engine 支持 4 种 whitespace 模式 + 行内空白高亮，UI 提供忽略空白开关并标明差异；是否渲染空格/制表符符号在 Phase 1 UX 决策（避免引入 20 万字符布局风险）。 |
| **D-L 编码/换行策略细节** | (1) 自动检测 + BOM/EOL 保留 + UI 显示编码徽标/手动覆盖；(2) 仅 UTF-8 拒绝其他编码；(3) 强制统一转 UTF-8 | 建议 (1)，并明确规定 CR-only 文件按 `\n` 还是 `\r` 切行、working-tree-encoding 是否支持（可先显式提示不支持）、GB18030 反编码验证性能优化、混合 EOL 展示。Phase 1/2 端到端测试。 |
| **D-M AI 评估与 Agent 文件协议 v1** | (1) 以外部 Agent/文件协议为主（v1 不内置模型），本工具只提供上下文包+结构化导入/校验+固定案例测试；(2) 内置本地模型调用（spec 称第一版不要求）；(3) 人工/脚本 fixture provider 作为 Phase 5 可重复演示，再接外部 Agent | 建议 (1)+Phase 5 用可替换 trait/fixture provider 做确定性验证（明确标注模拟数据来源，不伪造模型结论/测试结果）。先写 `docs/AI-REVIEW-POLICY.md`、`docs/AGENT-PROTOCOL.md`、JSON Schema（assessment & agent result）、导入校验（schema version、id 存在性、证据行校验、路径安全、幂等、审计）；Phase 5 固定案例集通过 validator 后方进 Phase 6 真 Agent 闭环。 |
| **D-N 性能基线环境与 release/CI 配置** | (1) 本机/独占 runner + 可复现 bench + 每阶段记录；(2) 共享机器测量加宽松阈值；(3) 先不设性能门禁 | 建议 (1)。共享机器波动 2–3× 已见；Release 当前 thin LTO + line-tables-only 需实测构建时间/二进制/运行时；`sccache`/shared target 与 Windows 命令行长度问题（diffie 注释提到 Kit 超 cmd 限制）需在 CI 方案中验证；benchmark 分别记录 raw core/完整管线/UI frame，不混用。 |
| **D-O GPUI Kit feature 面、字体/主题/i18n 策略** | (1) 完整默认 features + syntect + assets（当前已验证 spec）；之后裁剪；(2) 最小 features/子 crate；(3) 系统字体 vs 内置 OFL 字体（Inter/JetBrains Mono 等需 OFL 声明） | 建议 Phase 0/1 先用已实测配置（`gpui-kit = "=1.0.0"`, `features=["syntect"]`），测 release 体积/启动/内存后再决定裁剪；不启用 `tree-sitter`/`gpui-fast`/webview；字体先用系统 Cascadia Mono + Microsoft YaHei UI + Segoe UI Emoji（回退已验证），若需跨机一致再引入 OFL 字体并附许可证；UI 文案语言/深色主题先行，浅色和自定义主题在 Phase 1 补验证。 |

---

## 6. Phase 0–7 阶段计划（基于 spec §15 + 证据细化）

> 原则：不新增 spec 之外的产品范围；下述“额外退出标准/风险控制”都是让 spec 现有功能在本机/Windows 11 可验证的措施。任何研究建议与 spec 技术栈的冲突（§3.1 C1–C6）先写入 `docs/DECISIONS.md` 再实施。

### Phase 0：Windows 技术验证（产品 workspace 的剩余工作）

**当前状态**：根脚手架已建（rw-* crates 均为空 stub；`rw-app` 无窗口；无 docs 交付物）；研究 spike 已完成原语验证；未完成任何产品级验收。

**范围/剩余工作**：
1. 收尾脚手架：补齐各 crate 依赖/模块边界/lint 策略；创建 `docs/DECISIONS.md`（至少记录 D-A~D-O 相关已定项）、`docs/ARCHITECTURE.md`、`docs/ROADMAP.md`、`docs/PROGRESS.md`、`docs/AI-REVIEW-POLICY.md`（初稿）、`docs/AGENT-PROTOCOL.md`（初稿）、`docs/BUILD.md`。
2. 在 `rw-app` + `rw-ui-diff` 实现最小产品窗口：GPUI 0.3.0（经 gpui-kit 或精确 pin）+ GPUI Kit 1.0.0 深色主题；左右两个独立虚拟化代码面板（例如各显示一段代码/行号，独立滚动状态，带同步开关的雏形）；真实文本输入框（验证键盘输入与中文 IME）；菜单/快捷键最小集；tracing 日志。
3. 真实输入与 DPI 验证：真实硬件滚轮/触控板（vertical/horizontal/Shift+wheel）、滚动条拖动、键盘快捷键与文本输入（英文 + 微软拼音中文组合/提交/取消）、窗口 resize/maximize、125%/150%/200% 缩放与跨显示器移动（若只有单屏，通过临时修改显示缩放验证并记录）。
4. 构建与验证：`cargo build --release` 产品 EXE；记录构建时间/大小/启动到窗口延迟；用 `tools/capture-window.ps1` 截产品窗口（默认/高 DPI/中文/滚动/Release）；验证 `cargo tree -e normal` 无 WebView 相关 crate；记录 D3D11 渲染日志。
5. §17 门禁：在根 workspace 用 pinned 1.100.1 toolchain 执行 `cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test`、`cargo build --release`，保存输出；确认 `cargo fmt` 对全部 crate 无 diff。
6. 整理 Phase 0 Windows 11 技术验证报告（合并 01、02、本报告与本机产品新证据）、截图归档、后续开发计划；核对并清掉临时产物/进程。

**退出标准**（映射 §19 交付物与 §15 验收）：
- [ ] 可运行 `review-workbench.exe`（release）在 Windows 11 上打开真实原生双栏代码查看窗口，无 WebView/CEF/Electron（提供截图 + `cargo tree` 证据）。
- [ ] GPU 渲染（D3D11/DirectComposition）有日志或代码证据 + 真实截图；高 DPI（至少 125%/150%/200% 中两个）验证布局/字体正常并留截图；跨显示器或缩放变更记录结果。
- [ ] 鼠标滚动：真实滚轮/触控板/滚动条拖动驱动两栏独立滚动，结果与日志可查。
- [ ] 键盘输入：真实键盘在窗口文本框中输入英文+中文（IME 组合/提交/取消）成功；快捷键（至少退出、导航/切换动作）成功。
- [ ] 两个独立代码面板存在且状态独立（可选同步开关）；切页/滚动不串状态。
- [ ] §19 交付物齐全：可运行 EXE、完整 Rust 源码、Cargo.toml/Cargo.lock、编译说明、运行截图、Windows 11 验证报告、后续开发计划；§18 持续文档已创建并链接。
- [ ] §17 四门禁在根 workspace 成功：`cargo fmt --check`、`cargo clippy`（clean）、`cargo test`、`cargo build --release`；Windows 11 上实际执行。
- [ ] `docs/DECISIONS.md` 记录所有研究建议与 spec 冲突项（Worktree、imara-diff、Diff viewer、syntect/tree-sitter、版本 pin、许可证义务等）；没有未说明的栈变更。
- [ ] 无残留 GUI 进程；所有验证命令/输出/截图路径可在报告中复现。

### Phase 1：Diff Viewer

**范围（spec §15）**：双栏文件比较；行级高亮；Word Diff；Character Diff；同步滚动；语法高亮；虚拟化渲染。验收：能打开两个源代码文件并流畅比较。（结合 §3.2 的 Diff Viewer 功能集合，Phase 1 至少建立完整 UI/模型基础：行号、增删改背景、行内/词级差异、同步与独立滚动模式、语法高亮、长行横滚、文件内搜索、空白差异显示、Unified/Split/Word/Char/Ignore Whitespace 切换、大文件虚拟化；hunk 操作与批注入口由后续阶段接入但 UI/模型需预留。）

**基于证据的细化/风险控制**：
- 决策 D-B/D-C/D-D：确定 `rw-diff-engine` 模型（spec §13 + 对齐信息/稳定 hunk ID）与 `rw-ui-diff` 绘制方案；隔离 `gix-imara-diff`/`similar`/`syntect` 类型。
- 性能预算：100k 行纯文本虚拟化 + 10k 行带语法高亮流畅滚动；syntect 只高亮可视区及邻域，缓存 spans + 检查点 + 后台取消；避免 `FilePresentation::prepare` 类似的一次性全 hunk 准备；对超长行（Lenz 10k 阈值）与行内 diff 长度做上限和降级；benchmark 记录在独占环境（或至少标注负载）。
- 字符/词 diff：采用 similar 3.3.0（Word 默认、阈值 0.4、Char/Grapheme 可选）；side-by-side 相似度配对回退阈值；CJK/emoji/UTF-8 边界测试；验证默认 `TextDiff` 语义在真实代码上的质量（与 Lenz/IntelliJ 对比留作升级评估）。
- 滚动/布局：使用 GK 1.0.0 风格单一外层水平 strip/ScrollableMask 或自研可靠实现，避免依赖 GPUI 0.3.0 listener 顺序；实现 Shared/Aligned/Padded/Independent（如 D-B 自研可借鉴 Lenz `view.rs` MIT）。
- 语法：syntect 5.3.0 + two-face 0.4.5（或 D-E 决定）；语言矩阵补齐 TS/TSX/TOML/Dockerfile/JSX/PS1/`.h`；处理主题→语义色映射（参考 Kit semantic_name 思路，不依赖其 pub(crate) API）；决定并记录 tree-sitter 评估门禁。
- 文件加载：编码/EOL/BOM/二进制检测与显示；大文件确认/降级（如 >20MiB、超大行数）；CR-only 策略；错误类型显式，无 unwrap。
- UI：打开两个文件（文件对话框/命令行/拖放待定）、行号、颜色、选中/复制、hover 预留、模式切换、搜索栏；真实鼠标/键盘测试 + 截图。

**退出标准/额外验收**：
- [ ] 打开两个真实源代码文件（≥10k 行、含中文注释/emoji/CRLF/BOM 等 fixture）并流畅比较；10k 行滚动 p95 帧时间有记录；100k 行（或虚拟化压力测试）不卡死且内存受控。
- [ ] Side-by-side 与 Unified、Word/Character、Ignore Whitespace、同步/独立滚动模式均工作并有截图/交互证据；同步与独立模式在真实滚轮下行为正确。
- [ ] 语法高亮在视口内正确渲染（至少 Rust/C++/TS/TOML 等）、切换文件/滚动时懒加载可取消；10k 行全量打开不阻塞 UI；记录高亮延迟与内存。
- [ ] 长行（>3000 字符、10k 字符）横向滚动 gutter 固定且高亮对齐；空白差异/行尾差异显示符合 D-K 决定；二进制/大文件/编码徽标提示正确。
- [ ] 文件内搜索（若纳入 Phase 1）支持中文/大小写/下一处/大文件；`rw-diff-engine` 单元测试覆盖模型、稳定 hunk ID、对齐、inline、编码、ignore-whitespace；`rw-ui-diff` view model 有 GPUI-free 单元测试。
- [ ] §17 门禁 + GPUI/Kit 依赖图（无 WebView）干净；无 UI 线程长任务（大文件 diff/highlight 后台执行）。
- [ ] `docs/DECISIONS.md` 记录实际选定方案（diff viewer 所有权、engine 来源、similar/two-face/syntect 版本、imara-diff 选择）。

### Phase 2：Git 集成

**范围（spec §15）**：仓库打开；文件状态；Staged/Unstaged Diff；Commit Diff；文件历史；Commit 比较。验收：能浏览真实 Git 仓库。

**细化/风险控制**：
- `rw-git-backend` 用 gix 0.91.0 只读操作；先做 discovery/open（HEAD attached/detached/unborn、canonicalize/`\\?\` 路径差异处理）、tree walk（modes）、index stages/flags、status（对照 `git status --porcelain=v2 -z -uall`）、filters/hash-object；绝不能写用户 `.git`/index/工作区（测试前后 hash/mtime 快照）。
- 未在 git-store spike 验证的部分先做探针：revwalk/commit diff/commit compare/file history、packed objects、大仓库状态、合并冲突/rename/copy、submodule/symlink、rev parsing；实现后逐项 `git` CLI 差分测试。
- 后台/取消：状态扫描、commit 历史、patch 生成全部在后台任务，可取消/带优先级；大型仓库分页/增量；显式结果排序；处理 `LongPathsEnabled=0` 与路径编码。
- diff 生成：gix 读取树/工作区字节 → `rw-diff-engine` 生成 spec §13 模型（含 rename、binary、编码/EOL）；Stage/Unstaged 区分 index vs HEAD vs working tree/untracked；UI 不直接调用 gix/SQLite（经服务层）。
- 测试 fixture：按 §16 建真实 Git 仓库（提交历史、分支/commit 比较、rename、binary、中文注释、CRLF/LF、BOM、大文件、冲突等），Windows 上跑。

**退出标准/额外验收**：
- [ ] 打开真实 Git 仓库，文件树显示 staged/unstaged/untracked/修改/删除/新增/重命名状态，与 `git status --porcelain=v2` 全量一致；用户 `.git` 与工作区零写入（前后指纹一致）。
- [ ] Staged Diff、Unstaged Diff、Commit Diff、Commit 比较、文件历史在真实仓库（含重命名/中文/二进制/大文件）中正确显示，并与 `git diff`/`git show` 结果对照（至少 header/文件清单/变更行一致）。
- [ ] 大仓库扫描在后台运行、可取消，UI 保持响应；无 Git 操作在 UI 线程执行；记录扫描耗时与取消延迟。
- [ ] 二进制/重命名/编码/EOL fixture 端到端正确；§17 门禁通过；新增 gix 集成测试全绿。

### Phase 3：Review Session

**范围（spec §15）**：BaseSnapshot；Version A/B；多版本管理；独立快照；多版本比较。验收：多个 AI 修改版本互相隔离。

**细化/风险控制**：
- 采用 D-G 推荐的独立私有 SnapshotStore（无 alternates；`write_buf` 强制写；物化普通目录）；BaseSnapshot 记录 Git HEAD/index/worktree/untracked 四层内容与必要元数据（路径、状态、oid、blob hash、EOL/编码/BOM 元数据）；用户 `.git` 零写入。
- 测试驱动的边界：ALTERNATES 风险、`write_blob` 跳过、`git gc --prune=now` 后仍可读、用户仓库打开/读取/快照前后 33+ 文件 hash/mtime 不变；私有库 GC/保留策略（roots 在 SQLite、mark-sweep 或 refs）。
- Version 操作：创建/复制/删除未应用/描述/来源追踪；多轮修改（A1/A2）通过物化目录编辑 + `commit_dir_changes`；状态切换保留当前文件/滚动位置/批注/选择；Original 只读/不可变策略（至少 UI/服务层拒绝写 Original，文件系统权限可选）。
- EOL/attributes/encoding：物化与提交必须基于 Version tree 的 attributes/eol/元数据做 smudge/clean，避免用户仓库配置污染；至少覆盖 UTF-8 BOM、CRLF、UTF-16/GB18030（按 D-L），明确 symlink/submodule 支持/拒绝策略。
- SQLite schema：sessions、base_snapshots、versions、snapshot refs/commits、review_records；迁移用 user_version；异常退出后恢复 session（§16 #23）需事务/恢复测试。

**退出标准/额外验收**：
- [ ] 对真实 Git 仓库创建 Session + BaseSnapshot（区分 HEAD/Index/Worktree/Untracked），用户仓库/`.git` 指纹前后完全一致。
- [ ] 创建 Version A/B（及 A1/A2），各版本物化目录互不污染，可独立编辑/提交；对比 Original vs A、Original vs B、A vs B、Original vs Current、A1 vs A2 均正确；切换版本保留文件/滚动/批注状态（测试/截图）。
- [ ] 即使执行用户侧 `git gc --prune=now` / 清空 reflog，已存 Session 的 Base 与 Version 仍可读取和比较；私有 store 有 retention/GC 方案与测试。
- [ ] 版本创建/删除/复制/描述/来源、评分/修改记录可追溯；API 错误类型显式；SQLite 迁移/事务/异常退出恢复有测试。
- [ ] §17 门禁通过；§16 的 A/B 切换、同文件并发修改（隔离）用例通过。

### Phase 4：批注系统

**范围（spec §15）**：行级批注；选区批注；多行批注；Anchor；批注状态；SQLite 持久化。验收：重启后批注存在，代码移动后能正确定位或标记失效。

**细化/风险控制**：
- 数据模型：锚点保存 session/version/path/side/start_line/end_line/selected_text/content_hash/context_hash/blob_hash（以及旧行号/原 commit 可选）；批注正文（支持中文/IME）、创建时间、状态、AI 评估/人工决策/回复/修改记录关联。批注类型支持 line/multi-line/selection/file-level/global（按 §5.2）。
- 重定位算法：借鉴 diffie 的 blame/map_line 思路，但必须用 hash + 上下文验证候选；无法唯一/精确匹配时显式 `Stale`，严禁猜绑；重命名（稳定文件 ID 或 old_path）、删除/移动/插入/相同行歧义/合并冲突/多轮版本均建测试矩阵；测试失败时不得自动绑定。
- 持久化：SQLite 表结构 + 事务；批注与 Version/Anchor 外键/级联/软删除；崩溃恢复；中文/emoji 存取；重启后重新加载并定位/Stale；WAL 备份策略。
- UI：行级入口（hover `+`、行号/选区/右键）与右侧 Review Panel 列表/编辑器（含 IME）；选中连续范围添加批注（支持拖拽/Shift）；批注在代码附近显示并点击展开 Review Panel（§3.3）；批注切换不触发全量重算 diff；GPUI-free 交互逻辑单测。
- 状态机：Created → AI Assessment（评估结果单独存）→ Human Decision → Modification → Verification → Resolved/Reopened；与 §10 四轴分离一致；只有人工动作能 Resolved。

**退出标准/额外验收**：
- [ ] 可在行、多行、选区、文件、全局创建批注并持久化；重启产品后全部存在、中文内容完整、锚点重新定位正确。
- [ ] 确定性 relocation 测试矩阵通过：插入/删除/移动/重命名/改写/删除文件/重复代码块等场景下正确重定位或标记 Stale，无一次误绑（含中文注释行）。
- [ ] §16 的“批注定位/批注失效/相同文件并发修改/异常退出恢复 Session”用例通过；批注 CRUD/状态迁移/审计字段完整。
- [ ] UI 交互（真实鼠标/键盘/IME）与截图；批注切换不重算大 diff（性能验证）；§17 门禁通过。

### Phase 5：AI 技术评估

**范围（spec §15）**：批注意图理解；合理性评估；Accept；Partially Accept；Reject；Need Clarification；代码证据关联；风险分析；人工 Override；批注冲突检测。验收：AI 可以针对一条人工批注给出有代码依据的接受、部分接受、驳回或澄清意见；不能只是简单调用模型分类，必须提供上下文和结构化结果。

**细化/风险控制**：
- 先落盘 `docs/AI-REVIEW-POLICY.md`、评估 JSON Schema（字段对齐 §6.3：comment_id、assessment、confidence、intent、reasoning_summary、evidence[{file,start_line,end_line,description}]、risks、alternative、requires_human_decision）与验证器。证据必须能定位到真实文件和行，校验失败判为非法结果（不静默接受）。
- 上下文包（§6.1）：批注代码与上下文、函数/调用关系（可先用已有符号/文本分析，tree-sitter 可选）、项目架构/类型/接口、Original vs Version diff、修改意图、副作用、代码规范、批注间关系；不依赖特定厂商模型，v1 通过可替换 provider/外部 Agent/fixture 完成（D-M）。
- 四种评估 + 规则约束：无理由不驳回、不以偏好驳回、不把猜测当事实、证据不足判 Need Clarification、驳回不删除批注、置信度仅自评；人工 Override 记录原 AI 驳回理由/人工决定/最终结果/风险提示；AI 不得重新驳回已确认指令；批注冲突/重复/依赖检测只建议不擅自合并删除。
- UI：Review Panel 展示评估（状态徽标、意见、技术依据、风险、替代方案）、人工决策按钮（接受/坚持/要求解释/修改/暂缓）与 Override 审计；测试数据驱动而非纯视觉 mock。
- 固定案例集（§16）：正确批注、错误批注、个人偏好、缺少上下文、架构冲突、潜在性能问题、潜在并发问题 7 类；断言结构化输出、证据准确性与状态字段（不能只查文本）。

**退出标准/额外验收**：
- [ ] 固定案例集全部通过 validator：结构化字段合法、每个 evidence 文件/行存在且指向相关代码、四类评估与对应规则一致、Need Clarification 不臆测、Reject 必有依据/证据/风险/替代、Override 审计完整。
- [ ] 一条批注可在 UI 中完成“查看评估→人工接受/Override/要求解释/修改/暂缓”并持久化；重启后保留；AI 评估与人工决策分离存储。
- [ ] 多批注冲突/重复/依赖检测有测试和 UI 提示；AI 不得自动 Resolve/Approve/删除批注。
- [ ] §17 门禁通过；JSON Schema 文档与 `docs/AI-REVIEW-POLICY.md` 更新；Phase 6 导出/导入接口就绪。

### Phase 6：AI 修改闭环

**范围（spec §15）**：Prompt 导出；JSON 导出；Agent Result Import；修改计划；多轮修改；新版本生成；批注状态同步；修改结果验证。验收：完成批注、AI 评估、人工决策、AI 修改、重新 Review 的完整循环。

**细化/风险控制**：
- 文件协议（§9）：`docs/AGENT-PROTOCOL.md` + JSON Schema；Review Package 包含 Session ID、Base Snapshot、Source/Target Version、代码上下文、人工批注、AI 评估、人工决策、修改任务、修改约束；Markdown 导出、Copy Prompt（走真实剪贴板/导出文件）；Agent 返回结构化 JSON 校验（session/source/new version、changes[{comment_id,status,description}]、modified_files、tests、unresolved_comments）。
- 导入安全/健壮性：版本化 schema、未知/重复/冲突 ID、缺失字段、路径越界/绝对路径/ADS/Windows 保留名、超大/恶意 JSON、部分失败；仅允许写入指定 Target Version 的物化目录，绝不改 Original/用户仓库；导入幂等（内容 hash/updated_at/命名空间）；审计记录。
- 修改计划（§8.2）：source/target version、tasks（modify/skip + reason），人工确认或 Session 授权策略；可逐条/批量；生成新版本（A→A2）、保留旧版本；每轮记录修改文件、对应批注、Diff、测试结果、前后对比；测试结果由实际执行产生或明确标注“未运行/外部提供”，禁止伪造；批注仅在人工确认修改结果后才能进入 Resolved（AI 不能自行 Resolved）。
- UI：导出向导/导入审查/预览 Diff/新版本列表/状态同步；多轮修改版本谱系。

**退出标准/额外验收**：
- [ ] 从验收过的 Phase 4/5 Session 导出 JSON/Markdown/Copy Prompt；导入符合 schema 的 Agent Result 后生成新版本且仅修改目标 Version；Original 与用户仓库零变化。
- [ ] 完整手工/外部 Agent 闭环 E2E：批注→评估→人工决策→修改计划确认→Agent 修改→新版本→重新 Diff Review→人工确认，全部可追溯；无伪造测试结果。
- [ ] 导入校验测试通过：非法 schema/未知 ID/路径越界/重复导入/部分失败/未修改目标但声称 modified 等均被拒绝或标记；重放幂等。
- [ ] 多轮修改（A→A2→A3）版本隔离与比较正确；批注状态同步与人工确认门禁正确；§17 门禁通过；`docs/AGENT-PROTOCOL.md` 与示例包完整。

### Phase 7：Apply

**范围（spec §15）**：整体 Apply；文件级 Apply；Hunk 级 Apply；冲突检测；Apply Undo；Apply History。验收：通过人工批准后，可以安全落地选定代码。

**细化/风险控制**：
- 流程（§11）：Human Approved → 选择目标版本/文件/Hunk → 生成 Patch → 检查目标工作区（当前文件 hash/版本/status、是否与版本干净匹配）→ 检查外部修改/冲突（重新对比；冲突禁止静默覆盖）→ 预览写入内容（含编码/EOL/BOM 提示）→ 人工确认 → 执行 Apply → 记录 Apply History → 可 Undo。
- 写事务：复用/扩展 `fs_tx` 设计（预检 conflict/case-collision/readonly/reserved names/trailing dot/ADS/LongPaths；同目录 temp + fsync + backup + 原子 journal + rename-replace；失败回滚；启动 `recover_transaction` + SHA 校验）；目标元数据保留按 D-J（捕获 DACL/owner/timestamps/attributes/ADS 到 temp，或验证 ReplaceFileW）；处理被占用/共享锁（os error 5）与只读文件 UX（明确提示，不静默）。
- 内容精确性：Apply 内容来自 Version blob 经正确 smudge/EOL/BOM/编码转换的字节；保留原编码/BOM/CRLF（含 UTF-16/GB18030/非法字节策略）；Hunk 级只应用所选 hunk（考虑上下文/偏移/重叠冲突）；二进制/大文件/重命名/删除/新增文件处理；submodule/symlink 拒绝或显式提示。
- Undo/History：Apply Undo 恢复原始字节与元数据；SQLite `apply_history` 记录 tx_id、journal、version、selection、时间、操作者；禁止自动 commit/push/reset/checkout（不调用写 Git 命令；检查用户仓库状态/进度不变）；不覆盖用户其他未提交改动（预检/冲突处理）。
- 测试（§16 21–23 + 扩展）：外部文件变化后再 Apply 被识别/拒绝或重新对比；Apply 中途失败（rename 失败、锁定、权限）回滚；模拟进程 kill/崩溃后重启恢复 journal；Undo 精确还原；真实仓库端到端（含中文注释/BOM/CRLF/大文件/重命名/二进制）。

**退出标准/额外验收**：
- [ ] 人工批准后，整体 Version / 选定 Files / 选定 Hunks 可安全 Apply 到真实工作区；预览与最终字节一致；编码/BOM/换行/文件权限语义符合 D-L/D-J。
- [ ] 外部修改冲突、大小写冲突、只读/占用目标、非法文件名均被预检拒绝或明确处理，无静默覆盖；用户其他未提交修改保持完整。
- [ ] 中途失败自动回滚；进程被 kill/异常退出后重启可恢复一致状态（实际 kill 测试 + journal SHA 校验）；Apply Undo 精确恢复内容与元数据；Apply History 完整可查。
- [ ] 全程无 auto commit/push/reset/checkout（测试校验仓库 refs/index/reflog/config 未被工具改动）；AI/工具无法绕过人工 Approval 触发 Apply。
- [ ] §16 全 23 项测试矩阵在 Windows 11 上通过；§17 四门禁通过；最终交付文档（ROADMAP/ARCHITECTURE/DECISIONS/PROGRESS/AI-REVIEW-POLICY/AGENT-PROTOCOL/BUILD）与截图/验证报告齐全。

---

## 7. 复现命令与核查产物

- 本次复跑命令与关键输出已按 §2 记录；未构建的 clone：`e:\codex_ws\_upstream\diffie-rs`（按任务要求与 `spikes/04-diffie-rs/attempt.log`）。
- 重跑截图与日志：
  - `e:\codex_ws\ai-diff-rs\docs\research\crosscheck\gpui-validate-rerun.png` / `.stdout.txt` / `.stderr.txt`
  - `e:\codex_ws\ai-diff-rs\docs\research\crosscheck\gpuikit-validate-rerun.png` / `.stdout.txt` / `.stderr.txt`
- 关键既有证据路径：`spikes/gpui-validate/{selftest5.log,selftest-release.log,stress-debug.log,stress-release.log,shot-*.png,build-*.log,Cargo.lock}`；`spikes/gpuikit-validate/{build*.log,shots/*.png,Cargo.lock}`；`spikes/diff-libs/{git-parity.log,bench-*.log,compat-syntax-probe.log,Cargo.lock}`；`spikes/git-store/{test-run.log,test-run-detail.log,env-info.txt,build-clean-*.log,Cargo.lock}`；`spikes/lenz-engine-probe/{test-run.log,bench-run.log,examples/probe_api.rs,NOTICE,LICENSE*}`；`spikes/04-diffie-rs/attempt.log`。
- 临时验证状态：根目录产品脚手架（19:16–19:18 出现）未由本核查修改；`target/` 在根目录已存在（由 lead/其他进程生成），本核查未在根 workspace 执行构建以免与 lead 并发冲突；`docs/research/crosscheck/` 仅含本核查重跑证据。

---

## 8. 最终判定

- **研究阶段结论可信度**：高。六个 spike 的现存可运行断言（GPUI 窗口/截图、selftest、Kit WebView 排除、diff 库测试、gix/SQLite/文件事务测试、Lenz engine 测试）均能在核查时复现；许可证、版本 pin、依赖图均经源文件/registry/lock 交叉确认。
- **Phase 0 尚未通过**：按 spec §15/§19 的验收与交付物，以及 §17 门禁，当前只有原语级/研究级证据，产品 workspace 是刚出现的空 stub，必需补齐真实高 DPI、键盘文本+中文 IME、真实硬件滚轮、Kit release 构建、产品双栏窗口、§17 四门禁与全部 7 项交付物。
- **需要 lead 立即记录的决策**：§5.2 的 D-A~D-O，尤其是 C1（Worktree vs 独立 Snapshot Store）、C2（gix-imara-diff）、C3（syntect vs tree-sitter）、C4（Kit Diff vs 自研 ui-diff）、C5/C6（版本统一与 release 验证）必须写入 `docs/DECISIONS.md`，避免后续 Phase 1–3 出现技术栈漂移。
- **后续阶段风险最高点**：Diff Viewer 的完整功能与性能（需自研或补齐 Kit 缺口）、syntect lazy + 100k/10k 性能预算、批注 relocation 的 anti-misbinding、以及 Apply 的元数据/崩溃恢复。
