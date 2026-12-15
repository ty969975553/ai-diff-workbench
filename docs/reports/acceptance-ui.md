# 真实输入 UI 验收报告（Phase 0–2）

> 轮次：ROUND 3a 统一测试阶段（DECISIONS D-020）· Phase 0–2 UI 验收（缺陷前缀 `UA`）。
> 日期：2026-12-16（本地时间）。
> 被测可执行文件：`target/release/review-workbench.exe`（47,859,712 字节，2026-12-16 00:34 构建；对应提交 `9ec5566` 加性能代理未提交的 `frame_stats` 改动；本验收未修改任何产品代码）。
> 环境：Windows 11 企业版 x64，96 DPI 单屏 2560×1440，NVIDIA GeForce RTX 2060（Direct3D 11.1）。
> 结论：**共运行 28 个场景（27 个功能场景 + 1 个环境探针）；27 个功能场景的自动化断言全部通过（`p1-hover-copy` 的剪贴板内容因锁屏为人工项）；逐张核对截图后发现 4 个缺陷：0 个 blocker / 2 个 major（UA-01、UA-02，同源）/ 2 个 minor（UA-03、UA-04）；真实 SendInput 输入、剪贴板内容、高 DPI 125/150/200% 与中文 IME 为人工项（见 §5）**。

---

## 1. 运行方式与证据结构

- 运行器：[`tools/acceptance.ps1`](../../tools/acceptance.ps1)（纯 ASCII PowerShell 5.1，`-Only <名字,...>` 可只跑指定场景；`-InputMode auto|real|posted`；`-Retries`；`-KeepTemp`）。
- 场景步骤（UTF-8，canonical 使用 `realwheel` / `realclick` / `key:` / `type:`）：[`tools/acceptance/steps/`](../../tools/acceptance/steps/)。
- 夹具生成：[`tools/acceptance/fixtures.ps1`](../../tools/acceptance/fixtures.ps1)（`repo`：4 次提交 + 已暂存/未暂存/未跟踪/删除/重命名工作区；`whitespace`；`inline`；`large`：100,000 行对）。
- F5 外部修改辅助：[`tools/acceptance/modify-after-log.ps1`](../../tools/acceptance/modify-after-log.ps1)。
- 每个场景在 `docs/screenshots/acceptance/<scenario>/` 下保存：`*.png`、`driver-log.json`、`driver-summary.txt`、`steps.original.txt`、`steps.used.txt`（锁屏回退时的实际步骤）、`workbench.log`（该场景全新临时 `--data-dir` 的完整应用日志摘录）、`scenario.json`；汇总见 [`docs/screenshots/acceptance/acceptance-summary.json`](../screenshots/acceptance/acceptance-summary.json) 与 [`environment.txt`](../screenshots/acceptance/environment.txt)。
- 每个场景使用 `%TEMP%\rw-accept-<scenario>-<随机>` 下的全新 `--data-dir` 与临时夹具/临时 Git 仓库，不触碰 `%LOCALAPPDATA%\ReviewWorkbench` 与用户仓库；结束后结束自己启动的进程（`tools/ui-driver.ps1` 负责）并清理临时目录。
- 重跑全部场景（约 7 分钟）：

  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1
  # 单场景
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1 -Only p1-find-chinese
  ```

### 1.1 输入路径说明（本会话桌面处于锁屏）

验收期间当前会话的桌面被锁屏占据：`foreground_process=LockApp`，前景窗口标题 `Windows 默认锁屏界面`，`GetForegroundWindow` 返回 `LockApp`，`AttachThreadInput` 到该线程失败（安全桌面）。因此 `tools/ui-driver.ps1` 的 SendInput 步骤无法把目标窗口切到前台。环境证据：[`env-real-input-probe/driver-log.json`](../screenshots/acceptance/env-real-input-probe/driver-log.json) 中 4 个真实输入步骤全部为：

```text
realwheel:0.25,0.5,-6 => skipped: target could not be brought to the foreground
key:ctrl+f             => skipped: target could not be brought to the foreground
type:abc               => skipped: target could not be brought to the foreground
key:ctrl+q             => skipped: target could not be brought to the foreground
```

处理方式（不把 skipped 当通过）：

1. 运行器默认 `-InputMode auto`：检测到锁屏（LockApp/LogonUI）时，将 canonical 步骤文件中的 `realwheel`→`wheel`、`realclick`→`click`、`type`→`postchar`、`key:`→`postkey:`/`postcombo:` 映射为 **posted 窗口消息**（`WM_MOUSEWHEEL`、`WM_LBUTTONDOWN/UP`、`WM_CHAR`、以及临时共享目标线程键盘状态后用 `WM_KEYDOWN/UP` 发送组合键），映射明细保存在每个场景的 `steps.used.txt` 与 `scenario.json.mapped_steps`；原始 SendInput 步骤保留在 `steps.original.txt`。被点击/滚动/按键触发的仍是应用真实的 Win32 窗口过程、GPUI 事件分发、后台任务、剪贴板写入与文件读取代码。
2. `env-real-input-probe` 场景以 `-InputMode real` 不做映射运行，记录真实 SendInput 被跳过的环境事实（`info_only`，不计入通过）。
3. 桌面解锁后直接重跑 `tools\acceptance.ps1`（auto 会转为 real 模式，执行原始 `realwheel`/`key:`/`type:` 步骤）；下表“真实 SendInput”列出的项目在本次作为人工项。

对 `tools/ui-driver.ps1` 做了两处向后兼容的增补（不改现有步骤语义）：新增 `postcombo:<combo>` 步骤；`PostMessage` 导入显式指定 `PostMessageW`（原 `DllImport` 默认 Ansi，`postchar` 传 CJK 会被截断/乱码；现在 `postchar:中文注释` 正确通过 `WM_CHAR` 输入）。下一轮 UI 代理（Phase 3–7）可直接使用 `postcombo` 与 `postchar`。

---

## 2. 结果总表

结果取值：**通过** / **失败 → UA-NN** / **无法自动化 → 人工项**（注：部分场景功能通过但存在布局/样式缺陷或人工项，已在结果列注明）。

| 场景 | spec 引用 | 步骤摘要 | 期望 | 观察（实测） | 结果 | 证据 |
|---|---|---|---|---|---|---|
| `p0-welcome` | §15 Phase 0 验收；§3.1 整体布局 | 无参数启动 → 截图、`dpi`、`modules` → 点击「打开示例」→ 截图 | 欢迎页三个入口 + 顶栏；点击「打开示例」进入比较模式 | 欢迎页显示「打开仓库 / 比较两个文件 / 打开示例」与命令行提示；状态栏 `Scale 1.00`、`GPU: NVIDIA GeForce RTX 2060`；点击后日志 `open built-in samples`、`diff loaded: path=modified.rs ... +106 -0 ~75 · 85 Hunk`；`dpi=PerMonitorAware (PerMonitorV2); window_dpi=96; scale=1.00`；模块含 d3d11/dxgi/dcomp/dwrite | **通过** | [`welcome.png`](../screenshots/acceptance/p0-welcome/welcome.png)、[`samples-opened.png`](../screenshots/acceptance/p0-welcome/samples-opened.png)、[driver-log](../screenshots/acceptance/p0-welcome/driver-log.json) |
| `p0-dpi` | §15 Phase 0「高 DPI」；DECISIONS O-2 | `--samples` → `dpi` → 截图 | PerMonitorV2；96 DPI 基线 scale=1.00；窗口日志与状态栏一致 | `awareness=PerMonitorAware (PerMonitorV2); window_dpi=96; scale=1.00`；日志 `window opened ... scale_factor=1.00`、`first frame rendered ... scale_factor=1.00`，无 `scale factor changed`；截图状态栏 `Scale 1.00` | **通过**（96 DPI 基线）；125/150/200% → **人工项** | [`dpi-96.png`](../screenshots/acceptance/p0-dpi/dpi-96.png)、[driver-log](../screenshots/acceptance/p0-dpi/driver-log.json)、[workbench.log](../screenshots/acceptance/p0-dpi/workbench.log) |
| `p0-gpu` | §15 Phase 0「GPU 渲染」 | `--samples` → `modules` → 截图 | 加载 d3d11/dxgi/dcomp/dwrite；日志给出 GPU 名与 Direct3D 特性级别；状态栏显示 GPU | `modules` 返回 `loaded: d3d11.dll, dcomp.dll, dwrite.dll, dxgi.dll, nvwgf2umx.dll`；日志 `Using GPU: NVIDIA GeForce RTX 2060`、`Created device with Direct3D 11.1 feature level.`；状态栏 `GPU: NVIDIA GeForce RTX 2060` | **通过** | [`gpu-status.png`](../screenshots/acceptance/p0-gpu/gpu-status.png)、[workbench.log](../screenshots/acceptance/p0-gpu/workbench.log) |
| `p0-window` | §3.1「支持窗口缩放」；§15 Phase 0 | 默认 1400×900 → `resize:1000,700` → `maximize` → `restore`，各截图 | 缩放/最大化/还原几何正确且内容合理重排 | 几何正确：resize/restore `window 1000x700 at 572,227; client 984x661`，maximize `window 2576x1408; client 2560x1369`；最大化后 Diff 头部完整（标题、统计、全部按钮）；**但 1000×700 时重排不可用：中间 Diff 仅约 364px、两侧代码严重截断，头部仅余 上一个/Hunk/下一个/双栏/独立/统一，右侧占位说明被窗口右缘截断** | resize/maximize/restore 几何通过；**1000×700 重排失败 → UA-02**（默认 1400×900 头部裁切另见 UA-01） | [`default-1400x900.png`](../screenshots/acceptance/p0-window/default-1400x900.png)、[`resized-1000x700.png`](../screenshots/acceptance/p0-window/resized-1000x700.png)、[`maximized.png`](../screenshots/acceptance/p0-window/maximized.png)、[`restored-1000x700.png`](../screenshots/acceptance/p0-window/restored-1000x700.png) |
| `p0-quit` | §15 Phase 0；README 快捷键 | `--samples` → `key:ctrl+q` → 等待 | 进程自行退出，退出码 0，日志有 `quit requested` | `postcombo:ctrl+q` 后日志 `quit requested`；驱动记录 `exited_on_its_own=True, exit_code=0, stopped_by_script=False` | **通过**（锁屏下由 posted 组合键触发） | [`before-quit.png`](../screenshots/acceptance/p0-quit/before-quit.png)、[driver-log](../screenshots/acceptance/p0-quit/driver-log.json) |
| `p0-no-console` | §15 Phase 0「Release 构建」；README「Windows GUI 子系统」 | 启动 release EXE；运行器解析 PE 子系统并枚举进程窗口/子进程 | PE 子系统 = Windows GUI(2)；无控制台窗口/conhost；仅主窗口 | `pe_magic=0x20B pe_subsystem=2 (Windows GUI)`；可见顶层窗口数 1，`class=Zed::Window title=AI Code Review Workbench rect=1416x939`；`child_processes=`（无 conhost） | **通过** | [`console-probe.txt`](../screenshots/acceptance/p0-no-console/console-probe.txt)、[`pe-subsystem.txt`](../screenshots/acceptance/p0-no-console/pe-subsystem.txt)、[`release-startup.png`](../screenshots/acceptance/p0-no-console/release-startup.png) |
| `p1-sync-scroll` | §3.2 #6 双栏同步滚动；§15 Phase 1 | `--samples` → 左栏 `realwheel:-10` → 右栏 `realwheel:-10`，前后截图 | 默认同步模式，任一侧滚轮使左右两侧同步滚动 | 起始顶行 1；左栏滚轮后两侧同步到对齐行（左 31/右 37 起），右栏再滚轮后两侧同步到（左 66/右 72 起） | **通过**（posted wheel 回退；真实 `realwheel` → **人工项**） | [`before-scroll.png`](../screenshots/acceptance/p1-sync-scroll/before-scroll.png)、[`after-left-wheel.png`](../screenshots/acceptance/p1-sync-scroll/after-left-wheel.png)、[`after-right-wheel.png`](../screenshots/acceptance/p1-sync-scroll/after-right-wheel.png) |
| `p1-independent` | §3.2 #7 独立滚动；§15 Phase 1 | `--samples` → 点击「独立」→ 左栏 `realwheel:-10` → 右栏 `realwheel:-6` | 独立模式下滚轮只移动指针所在侧 | 起始两侧 1；左滚轮后左到 36/37 行、右仍在 1 行；右滚轮后左保持 36/37、右到 22 行 | **通过**（posted wheel 回退；真实 `realwheel` → **人工项**） | [`independent-start.png`](../screenshots/acceptance/p1-independent/independent-start.png)、[`left-wheel-only.png`](../screenshots/acceptance/p1-independent/left-wheel-only.png)、[`right-wheel-after.png`](../screenshots/acceptance/p1-independent/right-wheel-after.png) |
| `p1-unified` | §3.2 默认/Unified；§15 Phase 1 | `--samples` → 点击「统一」→ 截图 → 点击「双栏」返回 | 切换为单列 Unified 视图（旧/新行号、+/- 标记、增删背景），可切回 | Unified 显示 19–41、125–137 等 hunk 行，旧/新双行号与 `+`/`-` 标记、红/绿行背景；切回双栏恢复分栏（已知限制：Unified 仅显示 hunk 行，见 PROGRESS 第 33 行） | **通过** | [`unified.png`](../screenshots/acceptance/p1-unified/unified.png)、[`back-side-by-side.png`](../screenshots/acceptance/p1-unified/back-side-by-side.png) |
| `p1-inline` | §3.2 Word / Character / Off；§15 Phase 1 | 短行夹具 `inline-before/after.txt` → 点击「行内」循环 Word→Char→Off→Word，每次移动指针后截图 | 行内高亮按 Word→Char→Off→Word 切换并在后台重算 | 标签与截图：Word 高亮整词（`brave `、`gray`→`grey`、`10`→`20`）；Char 仅高亮差异字符；Off 仅行背景无行内高亮；回到 Word。日志 3 次 `recompute started ... inline=Char/Off/Word` 与 `recompute completed: stats="+0 -0 ~3 · 1 Hunk"` | **通过** | [`word.png`](../screenshots/acceptance/p1-inline/word.png)、[`char.png`](../screenshots/acceptance/p1-inline/char.png)、[`off.png`](../screenshots/acceptance/p1-inline/off.png)、[`word-again.png`](../screenshots/acceptance/p1-inline/word-again.png) |
| `p1-whitespace` | §3.2 #17 空白字符差异显示；DECISIONS O-5 | 夹具 `ws-before/after.txt` → 点击「显示空白」→ 点击「忽略空白」 | 显示空格 `·` / 制表符 `→`；忽略空白后重算无差异 | 默认 `+0 -0 ~2 · 1 Hunk`；显示空白后行内出现 `·` 与制表符字形；忽略空白日志 `recompute started ... ignore_whitespace=true`、`recompute completed: stats="+0 -0 ~0 · 0 Hunk"`，界面显示 `内容相同 +0 -0 · 0 Hunk`；**悬停激活按钮文字几乎不可读（UA-03）** | **通过**（样式缺陷 → UA-03） | [`default.png`](../screenshots/acceptance/p1-whitespace/default.png)、[`whitespace-toggle-hovered.png`](../screenshots/acceptance/p1-whitespace/whitespace-toggle-hovered.png)、[`whitespace-shown.png`](../screenshots/acceptance/p1-whitespace/whitespace-shown.png)、[`ignore-whitespace.png`](../screenshots/acceptance/p1-whitespace/ignore-whitespace.png) |
| `p1-hunk-nav` | §3.2 #12 Hunk 导航；§3.3 | `--samples` → 点击代码行聚焦 → `F7`×2 → `Alt+Down` → `Alt+Up` → `Shift+F7` | 依次选中 Hunk 并按标签与蓝色 hunk 边框定位 | 截图标签依次 `Hunk 1/85`（行 19 起，左邻蓝条）、`Hunk 2/85`（行 28 起）、`Hunk 3/85`（行 125 起）、`Hunk 2/85`、`Hunk 1/85`；日志 `diff selection changed: Some(("left", 9, 9))` 证明点击聚焦路径 | **通过**（组合键由 posted 回退；真实 `key:` → **人工项**） | [`f7-hunk1.png`](../screenshots/acceptance/p1-hunk-nav/f7-hunk1.png)、[`f7-hunk2.png`](../screenshots/acceptance/p1-hunk-nav/f7-hunk2.png)、[`altdown-hunk3.png`](../screenshots/acceptance/p1-hunk-nav/altdown-hunk3.png)、[`altup-hunk2.png`](../screenshots/acceptance/p1-hunk-nav/altup-hunk2.png)、[`shiftf7-hunk1.png`](../screenshots/acceptance/p1-hunk-nav/shiftf7-hunk1.png) |
| `p1-find-chinese` | §3.2 #8 文件内搜索；§15 Phase 0 键盘/中文 | `--samples` → `Ctrl+F` → `type:中文注释` → `Enter` → `F3`×2 → `Shift+F3` → `Esc` | 输入框正确显示中文；命中高亮；Enter/F3 下一个、Shift+F3 上一个；Esc 关闭 | 输入栏显示「查找 中文注释」；日志 `find match: query="中文注释" position=1/2 ... query_changed=true`、`2/2`、回绕 `1/2`、`2/2 forward=false`；截图当前命中黄底、另一命中橙底，状态栏 `查找 "中文注释"：1/2`、`2/2`；Esc 后输入栏关闭（`input bar closed`） | **通过**（`type:`/`key:` 由 posted 回退；真实 SendInput → **人工项**） | [`typed-query.png`](../screenshots/acceptance/p1-find-chinese/typed-query.png)、[`match-1.png`](../screenshots/acceptance/p1-find-chinese/match-1.png)、[`match-2.png`](../screenshots/acceptance/p1-find-chinese/match-2.png)、[`match-2-prev.png`](../screenshots/acceptance/p1-find-chinese/match-2-prev.png)、[`find-closed.png`](../screenshots/acceptance/p1-find-chinese/find-closed.png) |
| `p1-goto-100k` | §14 100,000 行虚拟化；§3.2；§16 第 8 项大文件 | 生成 100,000 行 `before.rs`/`after.rs` → 滚轮 20 格 → `Ctrl+G 98765` → `Ctrl+G 100001` → `Esc` | 大文件虚拟化加载；可滚到后段；跳到 98765 行；越界 100001 被拒绝并提示最大行 | 日志 `stats="+0 -0 ~1200 · 1200 Hunk"`；滚轮后顶行 72；97… `go-to-line: line=98765 side=right`，截图顶行 98765、状态 `已跳转到第 98765 行`；`go-to-line rejected: line=100001 max=100000`，状态栏红字 `行号超出范围：当前文件共 100000 行` | **通过** | [`loaded-top.png`](../screenshots/acceptance/p1-goto-100k/loaded-top.png)、[`after-scroll.png`](../screenshots/acceptance/p1-goto-100k/after-scroll.png)、[`goto-98765.png`](../screenshots/acceptance/p1-goto-100k/goto-98765.png)、[`goto-invalid.png`](../screenshots/acceptance/p1-goto-100k/goto-invalid.png)、[`after-escape.png`](../screenshots/acceptance/p1-goto-100k/after-escape.png) |
| `p1-hover-copy` | §3.3 行级交互（添加批注/查看批注/接受/拒绝/复制代码/复制位置） | `--samples` → 悬停含修改行 → 截图 → 点击「复制代码」→ 运行器调用 `Get-Clipboard` | 悬停操作条出现；点击「复制代码」把右侧第 22 行写入剪贴板 | 悬停条显示 `添加批注 接受 Hunk 拒绝 Hunk 复制代码 复制位置`（命中新增行）；点击后应用日志 `ERROR gpui_platform_windows::clipboard: Failed to open clipboard: 拒绝访问。 (0x80070005)`，运行器 `Get-Clipboard` 报 `Requested Clipboard operation did not succeed.`（本会话 `OpenClipboard` 对任何进程都返回 ERROR_ACCESS_DENIED，属锁屏环境限制）；点击命中复制处理器，但剪贴板文本未能读取比对 | 悬停/点击路径 **通过**；剪贴板内容 **无法自动化 → 人工项**（环境 `env_limited=true`） | [`hover-action-bar.png`](../screenshots/acceptance/p1-hover-copy/hover-action-bar.png)、[`after-copy-code.png`](../screenshots/acceptance/p1-hover-copy/after-copy-code.png)、[`clipboard.txt`](../screenshots/acceptance/p1-hover-copy/clipboard.txt)、[workbench.log](../screenshots/acceptance/p1-hover-copy/workbench.log) |
| `p1-hunk-decision` | §3.2 #13/#14 接受/拒绝/撤销；§3.3 | `--samples` → 点击行聚焦 → `F7` → 点击「接受 Hunk」→ `Ctrl+Z` → `Ctrl+Y` → 点击「拒绝 Hunk」→ 点击「撤销」→ `Ctrl+Y` | 接受/拒绝标记、撤销/重做状态与日志一致；按钮与快捷键均可用 | 日志 6 次决策依次 `已接受 → 未决定 → 已接受 → 已拒绝 → 已接受 → 已拒绝`；截图显示绿色 ✓ / 红色 ×、拒绝行变暗、状态栏 `Hunk ...#1：已接受/未决定/已拒绝（内存记录）`；`撤销` 仅露出右缘可点，**`重做` 按钮在默认 1400×900 布局下完全被裁切（鼠标不可用，Ctrl+Y 可用）→ UA-01**；激活按钮悬停时文字不可读 → UA-03 | 功能 **通过**（键盘 + 可见按钮）；默认布局 → **失败 → UA-01** | [`hunk-selected.png`](../screenshots/acceptance/p1-hunk-decision/hunk-selected.png)、[`accepted.png`](../screenshots/acceptance/p1-hunk-decision/accepted.png)、[`undo.png`](../screenshots/acceptance/p1-hunk-decision/undo.png)、[`redo.png`](../screenshots/acceptance/p1-hunk-decision/redo.png)、[`rejected.png`](../screenshots/acceptance/p1-hunk-decision/rejected.png)、[`undo-button.png`](../screenshots/acceptance/p1-hunk-decision/undo-button.png)、[`redo-key.png`](../screenshots/acceptance/p1-hunk-decision/redo-key.png) |
| `p1-font-size` | §3.1「支持字体大小调整」；§15 Phase 0 键盘 | `--samples` → `Ctrl+=`×2 → `Ctrl+-` → `Ctrl+0` | 字号 13→15→14→13，行高随之变化 | 日志 `font size changed: reason=increase size_px=14/15`、`decrease size_px=14`、`reset size_px=13`；截图行高与字形明显变化，状态栏 `Diff 字号: 15 px / 14 px / 13 px` | **通过**（posted 组合键回退；真实 `key:` → **人工项**） | [`size-13.png`](../screenshots/acceptance/p1-font-size/size-13.png)、[`size-15.png`](../screenshots/acceptance/p1-font-size/size-15.png)、[`size-14.png`](../screenshots/acceptance/p1-font-size/size-14.png)、[`size-13-reset.png`](../screenshots/acceptance/p1-font-size/size-13-reset.png) |
| `p1-enc-utf8-bom-crlf` | §3.2 #18 编码/换行；§16 第 5/6 项 | 夹具 `utf8_bom_crlf.txt` ↔ `utf8_lf.txt` | 状态栏正确显示 `UTF-8 BOM CRLF` / `UTF-8 LF`，中文正常显示 | 日志 `left_meta="UTF-8 BOM CRLF" right_meta="UTF-8 LF"`；截图 `L: UTF-8 BOM CRLF R: UTF-8 LF`，中文与 emoji 正常 | **通过** | [`screen.png`](../screenshots/acceptance/p1-enc-utf8-bom-crlf/screen.png)、[workbench.log](../screenshots/acceptance/p1-enc-utf8-bom-crlf/workbench.log) |
| `p1-enc-gbk-utf16` | §3.2 #18；§16 第 5/6 项 | 夹具 `gbk_chinese.txt` ↔ `utf16le_bom.txt` | 标签 `GB18030/GBK LF` / `UTF-16LE BOM LF`；两侧中文解码正确 | 日志 `left_meta="GB18030/GBK LF" right_meta="UTF-16LE BOM LF"`；截图 GBK 与 UTF-16LE 中文均正确渲染；状态栏长路径导致中段被挤（UA-04） | **通过**（状态栏溢出 → UA-04 minor） | [`screen.png`](../screenshots/acceptance/p1-enc-gbk-utf16/screen.png)、[workbench.log](../screenshots/acceptance/p1-enc-gbk-utf16/workbench.log) |
| `p1-enc-mixed-eol` | §3.2 #18；§16 第 5 项 | 夹具 `mixed_eol.txt` ↔ `utf8_lf.txt` | 混合换行标签 `UTF-8 混合` 正确；内容解码正确 | 日志 `left_meta="UTF-8 混合" right_meta="UTF-8 LF"`，`+6 -5 ~0 · 1 Hunk`；截图状态栏 `L: UTF-8 混合 R: UTF-8 LF`（右侧消息被长路径挤切，UA-04） | **通过**（状态栏溢出 → UA-04 minor） | [`screen.png`](../screenshots/acceptance/p1-enc-mixed-eol/screen.png)、[workbench.log](../screenshots/acceptance/p1-enc-mixed-eol/workbench.log) |
| `p1-enc-binary` | §3.2；§16 第 10 项二进制 | 单文件启动 `binary_nul.bin` | 显示二进制提示而不显示行级差异；状态栏标记二进制 | 日志 `status=Binary binary=true stats="+0 -0 ~0 · 0 Hunk" left_meta="二进制" right_meta="二进制"`；界面居中显示「二进制文件 / 该文件为二进制内容，不显示行级差异」；状态栏 `L: 二进制 R: 二进制` | **通过**（状态栏尾部截断 → UA-04 minor） | [`screen.png`](../screenshots/acceptance/p1-enc-binary/screen.png)、[workbench.log](../screenshots/acceptance/p1-enc-binary/workbench.log) |
| `p2-repo-changes` | §15 Phase 2；§3.1 左侧文件列表；§16 第 9/10 项 | 4 提交临时 Git 仓库（已暂存 M/R/A、未暂存 M/D、未跟踪 U）→ 依次点击各文件 | 分组与徽标正确；重命名/新增/删除/未跟踪/未暂存均打开对应 Diff | 日志 `repo opened: project=repo changes=6 commits=4 head=main`；列表 `已暂存(3): README.md M / src/feature_renamed.rs R ← src/feature.rs / src/staged_new.txt A`、`未暂存(2): src/main.rs M / src/util.rs D`、`未跟踪(1): notes/untracked.txt U`，与 `git status --porcelain=v2` 一致；各点击日志与截图：Renamed（纯重命名显示 `内容相同`，列表保留旧路径）、Added `+2 -0 ~0 · 1 Hunk`、Deleted `+0 -4 ~0 · 1 Hunk`、Untracked `target=untracked:notes/untracked.txt` `+1`、Main `+0 -0 ~1` | **通过**（默认布局头部裁切见 UA-01） | [`changes-overview.png`](../screenshots/acceptance/p2-repo-changes/changes-overview.png)、[`renamed-file.png`](../screenshots/acceptance/p2-repo-changes/renamed-file.png)、[`added-file.png`](../screenshots/acceptance/p2-repo-changes/added-file.png)、[`deleted-file.png`](../screenshots/acceptance/p2-repo-changes/deleted-file.png)、[`untracked-file.png`](../screenshots/acceptance/p2-repo-changes/untracked-file.png)、[`main-unstaged.png`](../screenshots/acceptance/p2-repo-changes/main-unstaged.png) |
| `p2-scopes` | §15 Phase 2 Staged/Unstaged Diff；README 比较器 | 仓库模式 → 点击 `src/main.rs` → 顶栏依次切换 `HEAD↔工作区` / `HEAD↔暂存区` / `暂存区↔工作区` | 三种范围产生正确目标与 Diff | 日志依次：`change file selected ... scope=暂存区 ↔ 工作区` → `target=index-worktree:src/main.rs`（`+0 -0 ~1`）；`compare scope changed: scope=HEAD ↔ 工作区` → `target=head-worktree:src/main.rs`（`+0 -0 ~1`）；`scope=HEAD ↔ 暂存区` → `target=head-index:src/main.rs`（`+0 -0 ~0 · 0 Hunk`，界面 `内容相同`）；切回 `暂存区 ↔ 工作区` 恢复 `~1` | **通过** | [`index-worktree.png`](../screenshots/acceptance/p2-scopes/index-worktree.png)、[`head-worktree.png`](../screenshots/acceptance/p2-scopes/head-worktree.png)、[`head-index.png`](../screenshots/acceptance/p2-scopes/head-index.png)、[`index-worktree-back.png`](../screenshots/acceptance/p2-scopes/index-worktree-back.png) |
| `p2-history-commit-changes` | §15 Phase 2 Commit Diff | 仓库 → 历史标签 → 选中提交 c2 → 点击 `src/main.rs` | 列出 4 个提交；选中提交列出其变更文件；点击文件打开父提交→该提交 Diff | 日志 `commit selected: ... short=... summary="feat: update main and add feature"`；左栏显示 `提交 371a687`、作者、`A src/feature.rs`、`M src/main.rs`；点击后 `commit file selected: commit=371a687 path=src/main.rs kind=Modified`，`diff loaded: path=src/main.rs left=... right=... stats="+4 -0 ~1 · 1 Hunk"`；截图 9–12 行新增、第 3 行修改 | **通过** | [`history-list.png`](../screenshots/acceptance/p2-history-commit-changes/history-list.png)、[`commit-c2-changes.png`](../screenshots/acceptance/p2-history-commit-changes/commit-c2-changes.png)、[`commit-c2-file-diff.png`](../screenshots/acceptance/p2-history-commit-changes/commit-c2-file-diff.png) |
| `p2-file-history` | §15 Phase 2 文件历史 | 仓库 → 点击 `src/main.rs` → 顶栏「文件历史」→ 点击文件历史中的 c2 | 列出当前文件提交历史；点击行打开该提交中该文件的 Diff | 日志 `file history started: path=src/main.rs`；界面 `文件历史: src/main.rs` 列出 2 个提交（`feat: update main and add feature`、`init: base files`），状态栏 `文件历史 src/main.rs：2 个提交`；点击第一条后 `commit selected ...`、`commit file selected: commit=edc94bd path=src/main.rs kind=Modified` 并加载该提交 Diff | **通过** | [`file-history.png`](../screenshots/acceptance/p2-file-history/file-history.png)、[`file-history-commit-diff.png`](../screenshots/acceptance/p2-file-history/file-history-commit-diff.png) |
| `p2-commit-compare` | §15 Phase 2 Commit 比较；§16 第 9 项重命名 | 仓库 → 历史 → 为 c1 选 A、c4 选 B → 点击 `提交 A ↔ 提交 B` → 点击 `src/new_name.txt`、`docs/notes.md` | 列出 A↔B 变更文件（含重命名旧路径）；点击文件显示 A→B Diff | 日志 `commit pick: slot=A commit=73c0e1e`、`slot=B commit=139bf5a`、`compare scope changed: scope=提交 A ↔ 提交 B`、`compare commits started: a=73c0e1e... b=139bf5a...`；左栏 `提交 73c0e1e ↔ 提交 139bf5a 的变更` 共 6 项（D docs/notes.md、A src/feature.rs、M src/lib.rs、M src/main.rs、R src/new_name.txt ← src/old_name.txt、A src/util.rs）；点击重命名 `status=Renamed`（纯重命名 `内容相同`），点击删除 `status=Deleted stats="+0 -3 ~0 · 1 Hunk"`，截图显示 1–3 行红色删除 | **通过** | [`picks-set.png`](../screenshots/acceptance/p2-commit-compare/picks-set.png)、[`commit-pair-list.png`](../screenshots/acceptance/p2-commit-compare/commit-pair-list.png)、[`renamed-identical.png`](../screenshots/acceptance/p2-commit-compare/renamed-identical.png)、[`deleted-file-diff.png`](../screenshots/acceptance/p2-commit-compare/deleted-file-diff.png) |
| `p2-f5-refresh` | §15 Phase 2；README F5 | 仓库 → 点击 `src/main.rs`；辅助脚本在日志出现该文件后向磁盘追加一行；F5 前后截图 | F5 前界面保持旧内容；F5 重新扫描并刷新 Diff | 辅助脚本 `modify-done.txt` 已写入；日志：初始 `diff loaded: path=src/main.rs ... stats="+0 -0 ~1 · 1 Hunk"`，`refresh repo: gen=2`、`repo refreshed: entries=6 commits=4`，随后 `diff loaded: path=src/main.rs ... stats="+1 -0 ~2 · 2 Hunk"`；截图 F5 前 13 行、F5 后显示第 14 行 `// external change after diff loaded`（绿底 Added） | **通过**（`key:f5` 由 posted 回退；真实按键 → 人工项） | [`before-f5.png`](../screenshots/acceptance/p2-f5-refresh/before-f5.png)、[`still-before-f5.png`](../screenshots/acceptance/p2-f5-refresh/still-before-f5.png)、[`after-f5.png`](../screenshots/acceptance/p2-f5-refresh/after-f5.png) |
| `env-real-input-probe` | §15 Phase 0 真实输入/滚轮 | `-InputMode auto` 强制 real；`realwheel` / `key:ctrl+f` / `type:abc` / `key:ctrl+q` | 记录原始 SendInput 步骤在本桌面的实际结果 | 4 个 SendInput 步骤全部 `skipped: target could not be brought to the foreground`；`environment.txt`：`foreground_process=LockApp`、`foreground_title=Windows 默认锁屏界面`、`desktop_locked=True` | **INFO（不计通过）**；真实 SendInput 全部 → **人工项** | [`env-real-input-probe/driver-log.json`](../screenshots/acceptance/env-real-input-probe/driver-log.json)、[`environment.txt`](../screenshots/acceptance/environment.txt) |

自动化汇总：`acceptance-summary.json` 中 28 项 = 27 项 `passed=true` + 1 项 `info_only=true`；`p1-hover-copy` 标记 `env_limited=true`。运行时长约 6–7 分钟（其中临时 Git 仓库夹具每次生成约 21 秒，为环境 I/O 开销）。

---

## 3. 缺陷

### UA-01（major）：比较/仓库模式固定在右侧保留 440px Review 占位面板且无法收起，默认 1400×900 下 Diff 头部标题/统计消失、撤销与重做按钮被裁切不可用

- 严重级别：**major**（spec §3.1 的“右侧 Review Panel 可隐藏”与 §3.2 的 Hunk 撤销/重做（#14）在默认窗口下的鼠标操作路径被破坏；键盘 `Ctrl+Z`/`Ctrl+Y` 仍可用，且最大化窗口后可完整显示，故不是 blocker）。
- 区域：`rw-app` 三栏布局 / `rw-ui-diff` 工具栏。
- spec 引用：§3.1「右侧 Review Panel 可隐藏」「三个区域支持拖动调整宽度」；§3.2 #12–14 Hunk 导航/接受/拒绝/撤销；§3.2 统计展示。
- 复现（真实 UI）：
  1. `powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1 -Only p1-hunk-decision`（或直接启动 `target\release\review-workbench.exe --samples`，窗口 1400×900）；
  2. 点击「独立」再点代码行聚焦，按 `F7` 选中 Hunk 1/85，点击「接受 Hunk」；
  3. 观察 Diff 头部：`original.rs ⇄ modified.rs +106 -0 ~75` 标题与统计完全不显示；右侧 `Review 面板` 占位面板占 440px（client x≈960–1400）；`撤销` 仅露出右侧一部分，`重做` 按钮完全位于中心区右边界（client x=960）之外，鼠标无法点到；
  4. 在比较模式按 `Ctrl+Alt+R` 试图收起右侧面板：状态栏红字 `仅在会话模式显示 Review 面板`，占位面板不收起、无任何 UI 按钮可收起它；仓库模式同样（`p2-repo-changes/changes-overview.png`）。
- 观察到的结果：默认 1400×900 下中心 Diff 区仅 660px；头部固定项总宽超过 660px，`overflow_hidden` 裁掉标题、统计、`重做`（`p0-window/default-1400x900.png`、`p1-hunk-decision/accepted.png`）；`撤销` 只有约 30px 可见（client 931–960），鼠标点击 929 无效、点击 937 可触发撤销（实测日志）；`重做` 起点约 client 966，完全在区域外。最大化（client 2560×1369）后头部完整显示（`p0-window/maximized.png`）；`Ctrl+Y` 在默认布局下也能重做。
- 期望结果：非会话模式不应为占位提示永久占用 440px（或应允许通过 `Ctrl+Alt+R`/按钮收起/拖动与自动折叠）；在默认 1400×900 窗口下 Diff 头部应完整显示标题、统计、Hunk 导航、显示模式、选项与接受/拒绝/撤销/重做按钮（可换行、折叠为菜单或自动隐藏占位面板）。
- 位置：
  - `crates/app/src/render.rs:1247`（非会话右栏固定渲染 `render_review_placeholder`）、`crates/app/src/render.rs:1255-1274`（左 300px / 右 440px `fixed()` 面板）；
  - `crates/app/src/review_actions.rs:36-40`（`toggle_review_panel` 对非会话模式直接报错返回，不改变可见性）；
  - `crates/ui-diff/src/diff_view.rs:783-807`（`render_header` 固定单行 + `overflow_hidden`，无可收缩/换行）、`crates/ui-diff/src/diff_view.rs:933-1030`（选项与决策按钮组无优先级折叠）。
- 证据：`docs/screenshots/acceptance/p0-window/default-1400x900.png`、`docs/screenshots/acceptance/p0-window/maximized.png`、`docs/screenshots/acceptance/p1-hunk-decision/accepted.png`、`docs/screenshots/acceptance/p2-repo-changes/changes-overview.png`；比较模式按 `Ctrl+Alt+R` 被拒绝并显示红字 `仅在会话模式显示 Review 面板`、占位面板保持不变：`docs/screenshots/acceptance/defects/ua-01-ctrl-alt-r/ctrl-alt-r-refused.png` 与同目录 `driver-log.json`。

### UA-02（major）：窗口缩放到 1000×700 后重排不可用——Diff 区被压到约 364px、工具栏控件大面积裁切、右侧占位文字被窗口右缘截断

- 严重级别：**major**（spec §3.1「支持窗口缩放」；任务要求验证 resize / maximize / restore relayout）。与 UA-01 同源（非会话固定右栏 + 头部不响应宽度），但为独立的缩放/重排失败。
- 区域：`rw-app` 窗口布局 / `rw-ui-diff` 头部。
- spec 引用：§3.1「支持窗口缩放和高 DPI」「中间 Diff 区域占据最大空间」。
- 复现：`tools\acceptance.ps1 -Only p0-window`（`--samples` → `resize:1000,700` → 截图）。
- 观察到的结果：窗口几何正确变为 `window 1000x700 ... client 984x661`；但中心 Diff 区仅约 364px（左右各约 182px，代码在第 10–15 字符处截断），Diff 头部只显示 `上一个 Hunk -/85 下一个 双栏 独立 统一` 及其后被裁掉的边缘，`显示空白 / 忽略空白 / 行内:Word / 接受 Hunk / 拒绝 Hunk / 撤销 / 重做` 全部不可见；右侧 `Review 面板` 占位面板内容在窗口右边界处被截断（`…AI 技术评估与审…`）；还原后保持该状态。
- 期望结果：窗口缩小时应保持可用最小宽度（设置最小窗口尺寸），或自动折叠右侧占位面板 / 左侧面板，并在头部放不下时换行或折叠为溢出菜单，使核心 Diff 与操作仍可访问。
- 位置：`crates/app/src/render.rs:1252-1274`（固定面板尺寸与缺少响应式折叠）；`crates/app/src/main.rs:108-112`（`WindowOptions` 仅设初始 1400×900，未设置最小窗口尺寸）；`crates/ui-diff/src/diff_view.rs:783-807`（头部固定单行 `overflow_hidden`）。
- 证据：`docs/screenshots/acceptance/p0-window/resized-1000x700.png`、`docs/screenshots/acceptance/p0-window/restored-1000x700.png`、`docs/screenshots/acceptance/p0-window/driver-log.json`。

### UA-03（minor）：悬停激活态工具栏按钮时 hover 背景覆盖激活态蓝色，而激活态前景色为深色，按钮文字几乎不可读

- 严重级别：**minor**（视觉/状态可读性缺陷；功能仍正常，移开鼠标后激活蓝色恢复）。
- 区域：`rw-ui-diff` 工具栏按钮（`rw-app` 工具栏按钮同样实现）。
- spec 引用：§3.1 深色主题可读性 / 基本 UI 质量（spec 未单列，属 polish）。
- 复现：
  1. `tools\acceptance.ps1 -Only p1-whitespace`：点击 `显示空白` 后鼠标停留在按钮上截图（`whitespace-toggle-hovered.png`）——按钮变为深灰底、深色字，标签几乎不可见；移开鼠标后恢复蓝色激活态（`whitespace-shown.png`）。
  2. `tools\acceptance.ps1 -Only p1-hunk-decision`：`F7` 后点击 `接受 Hunk`，鼠标仍悬停其上（`accepted.png`）——激活的 `接受 Hunk` 按钮文字同样几乎不可读；`Ctrl+Y` 后指针离开则显示蓝底（`redo.png`）。
  3. 采样像素：激活未悬停背景 `96,165,250`（蓝）；悬停激活背景 `32,32,32`/`29,29,27`（深灰），文字同属深色系（对比度极低）。
- 期望结果：hover 样式应保留激活态的可辨识度（例如激活态使用更亮的 hover 蓝底，或悬停时改用浅色前景色），激活状态下无论是否悬停都清晰可读。
- 位置：`crates/ui-diff/src/diff_render.rs:1150-1181`（`toolbar_button`：`active` 时 `fg = theme.button_active_fg`（`theme.primary_foreground`，深色），`.hover(|style| style.bg(hover_bg))` 无条件覆盖背景）；`crates/ui-diff/src/diff_render.rs:97-99`；`crates/app/src/render.rs:78-107`（同类实现）。
- 证据：`docs/screenshots/acceptance/p1-whitespace/whitespace-toggle-hovered.png`、`docs/screenshots/acceptance/p1-whitespace/whitespace-shown.png`、`docs/screenshots/acceptance/p1-hunk-decision/accepted.png`、`docs/screenshots/acceptance/p1-hunk-decision/redo.png`。

### UA-04（minor）：状态栏在长文件路径 / 长消息下发生溢出重叠与截断

- 严重级别：**minor**（状态栏信息可读性；不影响 Diff 功能）。
- 区域：`rw-app` 状态栏。
- spec 引用：§3.1 整体布局（状态栏）/ README 状态栏说明；属 polish。
- 复现：`tools\acceptance.ps1 -Only p1-enc-gbk-utf16`（或 `p1-enc-mixed-eol`、`p1-goto-100k`），观察状态栏。
- 观察到的结果：
  - `p1-enc-gbk-utf16/screen.png`：左侧文件路径占用大量宽度，只显示到 `L: GB18030/GBK LF R: UTF-16LE BOM LF Scale 1.00 GPU: I…`，GPU 名称与 `任务: 空闲` 被右侧消息压掉/截断；
  - `p1-enc-mixed-eol/screen.png`：右侧消息 `已加载 E:\...\utf8_lf.txt: +6 -5 ~0 ...` 在窗口右缘被截断；
  - `p1-goto-100k/loaded-top.png`：`R: UTF-8` 被截断（应为 `R: UTF-8 LF`）。
- 期望结果：状态栏各段设置 `min-width: 0` + 截断/省略号（或让右侧消息与中间段按优先级收缩），避免字符从中间被硬切或互相覆盖。
- 位置：`crates/app/src/status.rs:107-150`（`StatusBar` 直接 `.left(...)` / `.right(...)` 无截断与最小宽度约束）。
- 证据：`docs/screenshots/acceptance/p1-enc-gbk-utf16/screen.png`、`docs/screenshots/acceptance/p1-enc-mixed-eol/screen.png`、`docs/screenshots/acceptance/p1-goto-100k/loaded-top.png`、`docs/screenshots/acceptance/p1-enc-binary/screen.png`。

---

## 4. 缺陷之外的观察（不计为新的缺陷 / 已知限制）

1. **Unified 视图仅显示 Hunk 行**：`p1-unified/unified.png` 只列出 hunk 及上下文（19–41、125–137…），hunk 之间的未变更行不显示；`docs/PROGRESS.md:33` 已将其记录为已知缺口，本次不作为新缺陷；切换与渲染正确。
2. **纯重命名 / 仅重命名无内容变化显示“内容相同”**：`p2-repo-changes/renamed-file.png` 与 `p2-commit-compare/renamed-identical.png` 中，`R100` 重命名文件在 Diff 区显示 `内容相同 / 两侧文件没有任何差异`；旧路径在左侧列表 `← src/old_path` 与日志 `status=Renamed` 中正确呈现。若希望 Diff 区展示“仅重命名”提示条可作为增强项。
3. **忽略空白后显示“内容相同”**：`p1-whitespace/ignore-whitespace.png` 在启用忽略空白（文件仅在空白上不同）后显示 `内容相同`，状态栏 `+0 -0 ~0 · 0 Hunk` 与日志一致；文案对用户可能略有歧义，但属于选项语义，不计为缺陷。
4. **选择提交或切换提交对范围后，中部仍保留上一个文件 Diff**：`p2-history-commit-changes/commit-c2-changes.png`、`p2-commit-compare/commit-pair-list.png` 在选中提交 / 提交对后左栏更新为新列表，中央仍显示之前 README 的 Diff，直到点击新列表中的文件才切换；日志 `commit file selected` / `compare file selected` 与预期一致，符合 README“点击文件查看 Diff”的描述，作为交互观察记录。
5. **空文档一侧显示 `UTF-8 无换行`**：新增/删除/未跟踪文件的空侧状态栏为 `L: UTF-8 无换行`，而非“（空）”；与 `status.rs` 单元测试预期一致，属文案 polish。
6. **首次启动字体告警**：每次启动日志含 `WARN gpui::text_system: failed to load font ... gpui-kit-font-that-is-not-installed`（gpui-kit 主题默认回退字体未安装），随后正确回退到 Microsoft YaHei UI，界面中文显示正常，不影响验收。

---

## 5. 环境限制与人工项（无需/无法由本自动化判定）

| 项目 | 原因 / 证据 | 建议 |
|---|---|---|
| **真实 SendInput 输入**：`realwheel`（同步/独立滚动与 100k 滚动）、`key:` 组合键（Ctrl+Q/F/G/=/-/0/Z/Y/2、F7、Alt+Down/Up、Shift+F7、F3/Shift+F3、Esc、Enter、F5、Ctrl+Alt+R、中文键入 via `type:`） | 会话桌面锁屏（`LockApp` 持有前台，`AttachThreadInput` 失败），`ui-driver` SendInput 步骤全部 `skipped: target could not be brought to the foreground`（见 `env-real-input-probe/driver-log.json`）。本次以 posted `wheel`/`postcombo`/`postkey`/`postchar` 映射覆盖同一代码路径，映射明细逐场景记录在 `scenario.json.mapped_steps`。 | 解锁桌面后重跑 `tools\acceptance.ps1`（auto → real，不映射）；人工确认真实滚轮/键盘/中文输入手感。 |
| **剪贴板内容（`复制代码`）** | 锁屏状态下 `OpenClipboard` 对任何进程均返回 `ERROR_ACCESS_DENIED (5)`；应用日志 `Failed to open clipboard: 拒绝访问。 (0x80070005)`；运行器 `Get-Clipboard` 失败（`p1-hover-copy/clipboard.txt`）。点击已命中复制处理器（触发了剪贴板调用），但文本比对未完成。 | 解锁桌面后重跑 `p1-hover-copy`（断言剪贴板应等于 `modified.rs` 第 22 行 `        let shared = Arc::new(Mutex::new(Vec::<usize>::new()));`），或人工悬停复制并粘贴核对。 |
| **高 DPI 125% / 150% / 200%** | DECISIONS O-2 指定为用户手动调整显示器缩放后验收；本次仅记录 96 DPI 基线（PerMonitorV2、window_dpi=96、scale=1.00）。 | 由用户按 O-2 手动切换缩放后运行 `p0-dpi` 并检查布局/字号。 |
| **中文 IME 真实组合输入** | SendInput Unicode 可覆盖无 IME 的中文输入（本次 posted `WM_CHAR` 已验证中文查询）；真实 IME 组合（微软拼音）无法自动化。 | 人工在查找框/标题输入框用 IME 输入中文。 |
| **GPUI 原生文件/目录选择对话框**：欢迎页「打开仓库」「比较两个文件」；`Ctrl+O` / `Ctrl+Shift+O` | `ui-driver` 不驱动系统文件选择框；本次仓库模式通过 CLI `<目录>` 打开，比较模式通过 `--samples` 与 CLI 两文件打开，欢迎页仅验证「打开示例」按钮与界面。 | 人工点击欢迎页/快捷键验证原生对话框打开与取消；或解锁后单独检查 `p0-welcome` 的打开仓库按钮（会弹出目录选择框）。 |
| **Windows 默认锁屏界面**导致窗口不可见时的画面截图 | 本报告截图全部来自 `PrintWindow(PW_RENDERFULLCONTENT)`；已逐张用 Read 工具打开核对。 | 解锁后重跑可得到与屏幕一致的 CopyFromScreen/PrintWindow 截图。 |

---

## 6. 下一轮（Phase 3–7）使用说明

- 追加到本文件即可；建议保持与 §2 相同的列与证据链接格式，缺陷前缀继续用 `UA`。
- 运行器已内置自动输入模式检测：锁屏时自动使用 posted 回退（`postcombo`/`postchar` 已加入 `tools/ui-driver.ps1` 并在每个场景记录 `mapped_steps`）；解锁桌面时自动走真实 `realwheel`/`realclick`/`key:`/`type:`。
- 场景定义在 `tools/acceptance.ps1` 的 `$scenarios` 数组中；步骤文件在 `tools/acceptance/steps/`；夹具生成在 `tools/acceptance/fixtures.ps1`（可扩充 `Kind`）；外部修改辅助在 `tools/acceptance/modify-after-log.ps1`。新增场景只需追加 hashtable（`Name/Steps/Args/Fixture/RequiredShots/LogPatterns/Check/ExpectSelfExit/CaptureClipboard/Helper/InfoOnly`）。
- 由于桌面锁屏，`tools/acceptance.ps1` 的 `p1-hover-copy` 等依赖剪贴板/真实输入的场景会被标记 `env_limited` 或人工项；解锁后重跑可自动变为完全通过。

---

## 7. 证据索引

- 汇总：[docs/screenshots/acceptance/acceptance-summary.json](../screenshots/acceptance/acceptance-summary.json)、[environment.txt](../screenshots/acceptance/environment.txt)。
- 各场景目录（截图 + `scenario.json` + `driver-log.json` + `steps.original.txt` + `steps.used.txt` + `workbench.log`）：`docs/screenshots/acceptance/<scenario>/`（28 个目录，见 §2 表）；补充缺陷证据在 `docs/screenshots/acceptance/defects/ua-01-ctrl-alt-r/`。
- 运行器：[tools/acceptance.ps1](../../tools/acceptance.ps1)、[tools/acceptance/fixtures.ps1](../../tools/acceptance/fixtures.ps1)、[tools/acceptance/modify-after-log.ps1](../../tools/acceptance/modify-after-log.ps1)、[tools/acceptance/steps/](../../tools/acceptance/steps/)。
- 工具增补：[tools/ui-driver.ps1](../../tools/ui-driver.ps1)（新增 `postcombo` 步骤；`PostMessageW` 修正 `postchar` 的 CJK 输入）。
- 完整运行日志副本：[target/acceptance-final.log](../../target/acceptance-final.log)（本地构建目录，未入库）。

---

# 第二部分：Phase 3–7 真实输入 UI 验收（ROUND 3a；缺陷前缀 UB）

> 轮次：ROUND 3a 统一测试阶段（DECISIONS D-020）· Phase 3–7 UI 验收。
> 日期：2026-12-16（本地时间）。
> 被测可执行文件：`target/release/review-workbench.exe`（47,859,712 字节，2026-12-16 00:34 构建；本验收未修改任何产品代码）。
> 环境：Windows 11 企业版 x64，96 DPI，NVIDIA GeForce RTX 2060（Direct3D 11.1）；**会话桌面处于锁屏**（`foreground_process=LockApp`），与第一部分相同，因此所有交互步骤仍使用 posted 等价消息（`click` / `drag` / `wheel` / `postchar` / `postkey`），步骤文件为 UTF-8，中文输入由 `postchar` 以 `WM_CHAR` 逐字符发送。
> 结论：**5 个 Phase 3–7 场景（`p3-session-versions`、`p4-annotations-stale`、`p5-ai-assessment`、`p6-agent-loop`、`p7-apply`）全部通过自动化断言**；发现 **1 个 major 缺陷（UB-01）+ 2 个 minor 缺陷（UB-02、UB-03）**。原生文件选择框在锁屏桌面无法显示/驱动（已用独立 WinForms 对照实验证明为环境限制），因此「导入 AI 评估」「导入 Agent 结果」的**文件选择步骤记为无法自动化**，改用与 UI 后台任务相同的 `rw-service` 入口完成数据导入，并在重启后的 UI 中逐项核对展示与状态；`复制 Prompt` 的剪贴板内容同样因锁屏无法读取（人工项）。其余全部功能（新建会话与版本、外部编辑后回收轮次、版本隔离、批注悬停/拖选与中文输入、行号栏标记、异常退出恢复、批注重定位与失效、四种评估结论展示与三种人工决策、冲突关系、导出包/计划/Prompt、Agent 模拟与幂等导入、审批门禁、整个版本/选中文件/已接受 Hunk 三种 Apply、Undo、外部修改阻塞）均已通过 UI 真实操作并核对字节哈希。

---

## 8. Phase 3–7 运行方式与实现说明

- 运行器扩展：[`tools/acceptance.ps1`](../../tools/acceptance.ps1) 在原有 28 个 Phase 0–2 场景之后追加 5 个 Phase 3–7 场景（`-Only` 可单独运行），其实现位于 [`tools/acceptance/phase37.ps1`](../../tools/acceptance/phase37.ps1)（纯 PowerShell 5.1；脚本内的中文断言片段来自 UTF-8 的 [`tools/acceptance/p37-strings.json`](../../tools/acceptance/p37-strings.json)，步骤文件由场景代码在运行时按运行为单位生成 `steps-runN.txt`）。
- 夹具：[`tools/acceptance/fixtures.ps1`](../../tools/acceptance/fixtures.ps1) 新增 `review` 类型——2 次提交的干净 Git 仓库（`src/main.rs` 21 行、`src/lib.rs`、`README.md`），用于版本物化、外部编辑、回收轮次、批注、Apply 与字节比对。
- 辅助脚本（均在 [`tools/acceptance/`](../../tools/acceptance/)）：
  - `edit-dir-after-log.ps1`：等待应用日志出现指定标记，然后按 JSON 计划对外部“物化版本目录”或工作区文件做真实写盘（P3/P4/P5/P6/P7 的外部编辑；可同时记录 sibling 目录指纹）。
  - `kill-after-log.ps1`：等待 `annotation created` 第 2 次出现后延时，对指定 `--data-dir` 的 `review-workbench.exe` 执行 `Stop-Process -Force`，模拟异常退出（spec §16 #23）。
  - `dialog-probe.ps1`：在点击「导入 AI 评估」/「导入 Agent 结果」后采样应用进程窗口列表（主窗口 `IsWindowEnabled`、是否存在可见对话框）。
  - `native-dialog-control.ps1`：独立的 WinForms `OpenFileDialog` 对照实验（不经产品代码），证明锁屏桌面上系统文件对话框同样只禁用 owner、不创建对话框窗口。
  - `svc-helper/`（`rw-acceptance-helper`，独立于产品 workspace 的小型 Rust 工具，不修改产品代码）：通过 `rw-service` 公开 API 执行与 UI 后台任务相同的 `import_assessment` / `import_agent_result` / `info` 查询；构建命令：`cargo build --manifest-path tools\acceptance\svc-helper\Cargo.toml --target-dir target\p37-helper`（运行器在可执行文件缺失时会自动构建）。
  - `merge-summary.ps1`：把每个场景目录下的 `scenario.json` 合并为完整的 `acceptance-summary.json`（33 个场景，含 Phase 0–2）。
- 每个场景使用 `%TEMP%\rw-p37-<scenario>-<随机>` 下的全新 `--data-dir` 与临时 `review` 仓库；多启动场景（重启、异常退出恢复、Approval/Apply 阶段）共用同一临时数据目录；不触碰 `%LOCALAPPDATA%\ReviewWorkbench`。运行器结束后清理自己启动的进程；`-KeepTemp` 可保留临时目录用于复核。
- 复现命令（完整 P3–P7 约 12.5 分钟）：

  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1 `
    -Only p3-session-versions,p4-annotations-stale,p5-ai-assessment,p6-agent-loop,p7-apply
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance\merge-summary.ps1
  ```

### 8.1 原生文件选择框（锁屏环境限制与对照实验）

任务要求尝试驱动原生文件选择框。实测在锁屏桌面：

1. 点击右侧工具条「导入 AI 评估」后应用日志写入 `assessment import dialog opened: session=… annotation=…`，状态栏显示「正在选择 AI 评估 JSON 文件…」；`dialog-probe.ps1` 采样到应用窗口为 `class=Zed::Window title=AI Code Review Workbench visible=True enabled=False`（owner 窗口被模态禁用），但进程全部顶层窗口中**没有**任何对话框窗口（`window_count=6`，其余为隐藏的 `WorkerW` / `Zed::PlatformWindow` / IME 窗口，无 `#32770`）。点击「导入 Agent 结果」行为完全相同（`agent result import dialog opened`）。证据：[`p5-ai-assessment/dialog-probe.txt`](../screenshots/acceptance/p5-ai-assessment/dialog-probe.txt)、[`p6-agent-loop/dialog-probe.txt`](../screenshots/acceptance/p6-agent-loop/dialog-probe.txt)、[`p5-ai-assessment/30-import-picker-blocked.png`](../screenshots/acceptance/p5-ai-assessment/30-import-picker-blocked.png)、[`p6-agent-loop/14-import-picker-blocked.png`](../screenshots/acceptance/p6-agent-loop/14-import-picker-blocked.png)。
2. 对照实验 `native-dialog-control.ps1`（独立 WinForms 进程，仅打开 `OpenFileDialog`）在同一桌面得到同样结果：owner 窗体 `visible=True enabled=False`，没有出现标题为 `RW-DLG-CONTROL-PICK` 的对话框窗口（[`p5-ai-assessment/native-dialog-control.txt`](../screenshots/acceptance/p5-ai-assessment/native-dialog-control.txt)、[`p6-agent-loop/native-dialog-control.txt`](../screenshots/acceptance/p6-agent-loop/native-dialog-control.txt)）。
3. 另在新建的非活动桌面上启动同一 WinForms 对照，`ShowDialog` 立即返回 `Cancel`（不显示窗口）。

结论：**锁屏桌面下系统通用文件对话框无法显示/驱动，属环境限制而非产品缺陷**。处理方式：记录无法自动化；通过 `rw-acceptance-helper` 调用与 UI 后台任务相同的 `ReviewService::import_assessment` / `import_agent_result` 完成导入（输出保存在场景目录的 `import-assessment-*.txt`、`import-result-*.txt`），再以重启应用后的界面截图、状态徽标、`info-*.txt` 数据快照核对全部展示与状态。**未能验证的 UI 环节**明确列为人工项：文件对话框本身能否选中路径、导入摘要对话框（`ImportResultDialog`）在界面上的展示（含重复导入黄色提示与未执行测试标黄）。（服务层 `import_agent_result` 返回的 `ImportOutcome`、警告与测试记录规范化已在 `import-result-1.txt` / `import-result-2.txt` 中核对。）

---

## 9. Phase 3–7 结果总表

结果取值：**通过** / **失败 → UB-NN** / **无法自动化 → 人工项**。

| 场景 | spec 引用 | 步骤摘要 | 期望 | 观察（实测） | 结果 | 证据 |
|---|---|---|---|---|---|---|
| `p3-session-versions` | §15 Phase 3；§4.2–§4.4 会话/版本/对比；§3.1 版本栏 | 临时 `review` 仓库启动 → `会话 ▾` → 新建会话（中文标题「验收会话：版本隔离」）→ 新建版本(Original)「版本 A 基准」→ 再建版本 B「方案 B：另辟蹊径」→ 选中版本 A → `打开目录`（脚本等待日志后外部改写 A 目录：`compute(20)`、`n * 3`，新增 `src/added.txt`）→ `回收目录修改` 得 A2 → 基于 A2 `新建版本(选中)` 得 A3 → 重启应用从 `会话 ▾` 重新打开 → 依次点击预设 `Original ↔ A2`、`A ↔ B`、`A2 ↔ A3`（并点击多出的 `A ↔ A`） | 中文标题落库并显示；版本 A 物化目录路径正确；外部编辑经回收生成 A2 芯片；多轮/方案对比预设正确；B 与 A 目录互不影响；用户仓库 `.git` 与工作区字节+mtime 前后不变 | 日志 `session created: … title="验收会话：版本隔离"`、`version created: … label=A/B/A2/A3`、`versions reloaded … count=1/2/3/4`、`ingesting version directory: version=A`、`version directory opened: path=…\data\versions\<session>\A`（与期望目录逐字符相等）；A2 物化目录含外部编辑后的 `src/main.rs` 与 `src/added.txt`；**隔离**：B 目录 4 个文件（含物化标记）指纹在编辑 A/回收 A2/创建 A3/重启后与编辑前完全一致，B 的 `src/main.rs` 等于 Original 且无 `added.txt`；**仓库不变**：`repo-before.txt`/`repo-after.txt` 35 个文件（含 `.git`）SHA-256+长度+mtime 全等；预设 `Original ↔ A2` → 日志 `comparison=Original ↔ 版本 A2 changed=2`；`A2 ↔ A3` → `comparison=版本 A2 ↔ 版本 A3 changed=0`；**发现 UB-01**：4 版本预设栏出现 `A ↔ A`、`B ↔ A` 多余/重复按钮，点击 `A ↔ B` 实际比较 `版本 A2 ↔ 版本 B`（旧轮次 A2，而非最新 A3），点击 `A ↔ A` 实际激活并显示 `版本 A2 ↔ 版本 A3`；截图 13/16/17/18/19 | **通过**（功能通过；预设栏缺陷 → UB-01） | [`13-version-a3-created.png`](../screenshots/acceptance/p3-session-versions/13-version-a3-created.png)、[`10-a-dir-opened-edited.png`](../screenshots/acceptance/p3-session-versions/10-a-dir-opened-edited.png)、[`11-after-ingest-a2.png`](../screenshots/acceptance/p3-session-versions/11-after-ingest-a2.png)、[`16-preset-original-a2.png`](../screenshots/acceptance/p3-session-versions/16-preset-original-a2.png)、[`17-preset-a-b.png`](../screenshots/acceptance/p3-session-versions/17-preset-a-b.png)、[`18-preset-a2-a3.png`](../screenshots/acceptance/p3-session-versions/18-preset-a2-a3.png)、[`19-preset-a-a-bogus.png`](../screenshots/acceptance/p3-session-versions/19-preset-a-a-bogus.png)、[`repo-before.txt`](../screenshots/acceptance/p3-session-versions/repo-before.txt)、[`repo-after.txt`](../screenshots/acceptance/p3-session-versions/repo-after.txt)、[`b-before.txt`](../screenshots/acceptance/p3-session-versions/b-before.txt)、[workbench.log](../screenshots/acceptance/p3-session-versions/workbench.log)、[scenario.json](../screenshots/acceptance/p3-session-versions/scenario.json) |
| `p4-annotations-stale` | §15 Phase 4；§5.2–§5.5 批注/锚点/重定位；§3.3 行级交互；§16 #13/#14/#23 | 会话 + 版本 A → 外部改写 A 目录（第 3/4/8/16 行）→ 回收 A2 → 重启打开（默认 `Original ↔ 版本 A2`）→ 悬停第 8 行右栏点「添加批注」输入中文并创建 → 右栏拖选第 3–4 行点「添加批注」输入中文并创建 → 运行辅助脚本在第二次 `annotation created` 后 `Stop-Process -Force` 强杀进程 → 重启从 `会话 ▾` 重新打开（截图/数据快照）→ 外部把 A2 目录第 8 行由 `n * 3` 改写为 `n * 9` → 重启后点击 `回收目录修改` 生成 A3 → 检查重定位提示与失效警告 | 悬停与拖选（含选中文本）均可创建中文批注；行号栏显示批注标记；强杀后重启批注仍在；新一轮改写锚定代码后该批注 Stale 并显示失效警告、未改写批注保持 Exact | 日志：`annotation composer opened: … lines=8-8 … has_selection=false`、`annotation composer opened: … lines=3-4 … has_selection=true`、`diff selection changed: Some(("right", 3, 4))`、`annotation created: … kind=line location=src/main.rs:8`、`annotation created: … kind=selection location=src/main.rs:3-4`；截图 12 行号栏右侧第 3/4/8 行蓝色圆点，详情显示中文正文与选中代码；`kill-done.txt`：`killed=<pid>; alive=; marker_count=2`，驱动记录 `exited_on_its_own=True exit_code=-1`；重启后日志 `session opened … versions=2`、`review snapshot loaded … annotations=2`，`info-after-kill.txt` 2 条批注、锚点 8-8 与 3-4、中文正文完整；改写后回收 A3：`annotation relocation started: … from=A2 to=A3`、`completed … exact=1 moved=0 ambiguous=0 stale=1`，第 8 行批注 `relocation=Stale`、第 3–4 行 `relocation=Exact`；截图 16 黄色提示「重定位 A2 → A3：精确 1，移动 0（已更新锚点），模糊 0（已标记失效），失效 1（保留并警告）」与「已失效 1」筛选、第 8 行行卡「已失效」徽标；截图 17 详情黄色失效说明「新版本中找不到锚点内容（可能已被改写或删除）；可能的候选位于 8-8（相似度 75%，需人工确认，未自动绑定）」；`info-after-relocation.txt` 第 8 行 `stale=true`、选区批注 `stale=false`；**另见 UB-02**（创建第 2 条批注后详情仍停留在第 1 条） | **通过**（功能通过；详情选中缺陷 → UB-02） | [`05-hover-line8.png`](../screenshots/acceptance/p4-annotations-stale/05-hover-line8.png)、[`09-drag-selection.png`](../screenshots/acceptance/p4-annotations-stale/09-drag-selection.png)、[`12-annotation2-created.png`](../screenshots/acceptance/p4-annotations-stale/12-annotation2-created.png)、[`13-restarted-after-kill.png`](../screenshots/acceptance/p4-annotations-stale/13-restarted-after-kill.png)、[`16-stale-relocation.png`](../screenshots/acceptance/p4-annotations-stale/16-stale-relocation.png)、[`17-stale-detail.png`](../screenshots/acceptance/p4-annotations-stale/17-stale-detail.png)、[`info-after-kill.txt`](../screenshots/acceptance/p4-annotations-stale/info-after-kill.txt)、[`info-after-relocation.txt`](../screenshots/acceptance/p4-annotations-stale/info-after-relocation.txt)、[`kill-done.txt`](../screenshots/acceptance/p4-annotations-stale/kill-done.txt)、[workbench.log](../screenshots/acceptance/p4-annotations-stale/workbench.log)、[scenario.json](../screenshots/acceptance/p4-annotations-stale/scenario.json) |
| `p5-ai-assessment` | §15 Phase 5；§5.3 状态机；§6.2 四种结论；§6.3 置信度/证据；§7.2 Override；§7.3 批注关系；§20 原则 1–6 | 会话 + 版本 A → 外部改写 A 目录（第 3/4/8/12/15/16 行）→ 回收 A2 → 重启后通过悬停与反向拖选（16→15）创建 6 条中文批注（4 条待评估 + 2 条同区域对立意见「删除/保留」）→ 点击「导入 AI 评估」尝试原生选择框（探针）→ 用 `svc-helper` 导入 4 份 `rw.assessment/0.1`（accepted / partially_accepted / rejected / need_clarification，`valid=true errors=0`）→ 重启在多轮运行中查看 4 个结论（置信度声明、证据、风险、替代方案、澄清问题）→ 接受 AI 建议（line3）、Override（line8，填指令+确认 2/2 风险）、要求进一步解释（line12，填问题并发送）→ 查看两条对立批注的「关联批注·相互冲突」卡片 | 四种结论与证据/置信度声明正确展示；三种人工决策可执行并持久化；AI 驳回不等于删除批注；Override 保留原 AI 驳回与风险确认；请求重评进入待重评；冲突关系可见 | 日志：6 条 `annotation created`（5 × `kind=line` 于第 3/4/8/12/16 行 + `kind=selection` 于 15-16，`has_selection=true`）；`info-after-annotations.txt` `annotations=6 relations=1`、`relation: kind=conflict … terms=["删除/保留"]`；4 次导入输出均 `valid=true errors=0 warnings=0`，`info-after-assessments.txt` 含 verdict `Accepted/PartiallyAccepted/Rejected/NeedClarification`；截图 17 列出 6 条批注徽标「合理接受/部分合理/技术驳回/需要澄清」，筛选「全部 6 / 待人工决策 4」；截图 18/20/21/25 分别显示：自评置信度 91%/78%/88%/52% 及固定声明「自评置信度仅为模型自我评估，不代表经过客观验证的概率，也不是证据。」、修改意图、AI 意见、技术依据（`src/main.rs:3`、`:8` 证据链接与描述）、风险、替代方案、澄清问题与评估来源；决策日志：`record decision requested … decision=agree_with_ai` → `decision recorded … 接受 AI 建议 status=Decided`；`decision=override` → `decision=坚持原始批注（Override） status=Decided`；`decision=request_reassessment` → `要求重新评估 status=Assessing`；截图 23 显示指令已填、风险「已确认 2/2」且确认按钮可用；截图 24 显示当前决策「坚持原始批注：必须按原要求删除乘法运算，改为返回固定值。」+ 两条已确认风险 +「基于第 1 次评估」；截图 28 显示「当前决策：要求进一步解释：请结合调用方说明这个函数的实际用途与边界条件。」+「已请求进一步解释，等待 AI 重新评估」；截图 29 显示「相互冲突」红色徽标、`src/main.rs : 16`、原因「两条批注的修改指令冲突（删除/保留），位置：src/main.rs:16 与 src/main.rs:15..=16（删除/保留）」；`info-final.txt`：三条人工决策记录（`AgreeWithAi`、`Override`（含指令与 2 条已确认风险）、`RequestReassessment`（含问题）），四条已评估批注状态 Decided/Assessed/Decided/Assessing，全部 `implementation=NotStarted`、`approval: state=Draft`；**原生选择框**：见 §8.1（环境限制，无法自动化） | **通过**（导入文件选择 → **无法自动化 → 人工项**；其余全部通过） | [`17-assessments-loaded.png`](../screenshots/acceptance/p5-ai-assessment/17-assessments-loaded.png)、[`18-verdict-accepted.png`](../screenshots/acceptance/p5-ai-assessment/18-verdict-accepted.png)、[`19-decision-agreed.png`](../screenshots/acceptance/p5-ai-assessment/19-decision-agreed.png)、[`20-verdict-partial.png`](../screenshots/acceptance/p5-ai-assessment/20-verdict-partial.png)、[`21-verdict-rejected.png`](../screenshots/acceptance/p5-ai-assessment/21-verdict-rejected.png)、[`25-verdict-need.png`](../screenshots/acceptance/p5-ai-assessment/25-verdict-need.png)、[`23-override-filled.png`](../screenshots/acceptance/p5-ai-assessment/23-override-filled.png)、[`24-override-recorded.png`](../screenshots/acceptance/p5-ai-assessment/24-override-recorded.png)、[`28-reassess-recorded.png`](../screenshots/acceptance/p5-ai-assessment/28-reassess-recorded.png)、[`29-relation-conflict.png`](../screenshots/acceptance/p5-ai-assessment/29-relation-conflict.png)、[`30-import-picker-blocked.png`](../screenshots/acceptance/p5-ai-assessment/30-import-picker-blocked.png)、[`dialog-probe.txt`](../screenshots/acceptance/p5-ai-assessment/dialog-probe.txt)、[`native-dialog-control.txt`](../screenshots/acceptance/p5-ai-assessment/native-dialog-control.txt)、[`import-assessment-accepted.txt`](../screenshots/acceptance/p5-ai-assessment/import-assessment-accepted.txt)、[`info-final.txt`](../screenshots/acceptance/p5-ai-assessment/info-final.txt)、[`info-after-assessments.txt`](../screenshots/acceptance/p5-ai-assessment/info-after-assessments.txt)、[workbench.log](../screenshots/acceptance/p5-ai-assessment/workbench.log)、[scenario.json](../screenshots/acceptance/p5-ai-assessment/scenario.json) |
| `p6-agent-loop` | §15 Phase 6；§8.2 修改前计划；§9.1–§9.3 文件协议；§9.2 Prompt；§16 #15–#18（UI 闭环部分） | 会话 + 版本 A → 外部改写 A 目录（第 3/8 行）→ A2 → 创建 2 条中文批注（第 3/8 行）→ 导入 accepted/rejected 评估 → 分别接受 AI 建议（第 3 行通过、第 8 行接受驳回）→ 重启点击「导出 Review 包」对话框，按 Enter 两次（生成 A3 占位版 + 2 任务计划并确认导出）→ 查看导出完成页、点击「复制 Prompt」→ 脚本模拟外部 Agent：改写 A3 物化目录 `src/main.rs` 第 8 行为 `n * 4`，按 `docs/AGENT-PROTOCOL.md` 写 `results/agent-result.json`（changes modified/skipped、modified_files、1 条已执行测试 + 1 条缺 exit_code 未执行测试、unresolved_items）→ 重启点击「导入 Agent 结果」（探针）→ `svc-helper` 导入同一结果两次 → 重启查看导入后的 UI | 包目录含 manifest/annotations/plan/prompt/review/context；Prompt 含 spec §9.2 约束且与说明一致；复制 Prompt 生效；Agent 结果导入更新目标版本 A3、实现状态仅到 Implemented、测试记录标出未执行、重复导入幂等且给出提示；不自动 Resolve/Approve | 导出对话框：截图 09 配置页（修改任务、源版本 A2，默认选中）；日志 `export placeholder created … label=A3`、`export plan built … tasks=2`、`export package done: … package_id=pkg-… directory=… prompt_lines=178`；包目录存在 `manifest.json`（schema `rw.review-package/v1`、kind `modification`、session/source A2/target A3、constraints 四个 forbid 标志均 true）、`annotations.json`、`plan.json`（2 任务：modify + skip，`approved_by` 已写入）、`prompt.md`（178 行，16 项 spec §9.2/约束片段全部命中）、`review.md`、`context/<idA>.md`、`context/<idB>.md`、`results/agent-result.json`（副本见场景目录 `package/`）；点击「复制 Prompt」后按钮变为「已复制 Prompt ✓」并记录 `export prompt copied: package_id=…`；剪贴板因锁屏 `OpenClipboard` 被拒绝（应用日志 `Failed to open clipboard: 拒绝访问 (0x80070005)`、`clipboard.txt` ERROR），**内容比对 → 人工项**；Agent 模拟：目标 A3 目录 `src/main.rs` 第 8 行改为 `n * 4`；`import-result-1.txt`：`duplicate=false`、`version=A3`、`warnings=1`（`tests[1] 缺少 exit_code，已记为未执行（not_executed）并标记`）、`plan_tests=2`（`Passed executed=true flagged=false command="cargo test --quiet" exit_code=0`；`NotExecuted executed=false flagged=true command="cargo test -- --ignored" exit_code=None`）、`plan_implementation_updates=2`（line3 `Some(Implemented { version_id: …A3 })`；line8 `status=None`）、`plan_replies=2`、`new_version: label=A3`；`info-after-import.txt`：`versions=3`、A3 说明更新为 Agent 备注、`implementation=Implemented`、无 `Resolved/Verified`、`approval: state=Draft`、人工决策仍为 `AgreeWithAi`；再次导入同一文件：`import-result-2.txt` `duplicate=true` + `warning: 重复导入：该 Agent Result 已经导入，本次未重复应用`，无 `plan_*` 输出；`info-after-duplicate.txt` 版本数、A3 快照引用、批注回复数均未变化；重启后截图 15：版本芯片 A3 选中、对比 `Original ↔ 版本 A3` 显示第 3/8 行修改，批注行徽标 `实现状态·已实现·版本 A3` 与 `实现状态·未开始`，详情显示「已实现」；**原生选择框/导入摘要对话框**：见 §8.1（无法自动化）；**UB-01** 再次出现（单血缘 A、A2、A3 时预设栏仍多出 `A ↔ A`，见截图 15）；**UB-03**：版本栏副标题显示「来源：人工」而非「Agent 结果」（导入后的 A3 仍保留占位版本的 `source=human`） | **通过**（数据/状态与重启后 UI 全部通过；文件选择与导入摘要对话框 → **无法自动化 → 人工项**） | [`09-export-config.png`](../screenshots/acceptance/p6-agent-loop/09-export-config.png)、[`11-export-done.png`](../screenshots/acceptance/p6-agent-loop/11-export-done.png)、[`12-prompt-copied.png`](../screenshots/acceptance/p6-agent-loop/12-prompt-copied.png)、[`14-import-picker-blocked.png`](../screenshots/acceptance/p6-agent-loop/14-import-picker-blocked.png)、[`15-after-agent-import.png`](../screenshots/acceptance/p6-agent-loop/15-after-agent-import.png)、[`package/prompt.md`](../screenshots/acceptance/p6-agent-loop/package/prompt.md)、[`package/manifest.json`](../screenshots/acceptance/p6-agent-loop/package/manifest.json)、[`package/plan.json`](../screenshots/acceptance/p6-agent-loop/package/plan.json)、[`package/results/agent-result.json`](../screenshots/acceptance/p6-agent-loop/package/results/agent-result.json)、[`import-result-1.txt`](../screenshots/acceptance/p6-agent-loop/import-result-1.txt)、[`import-result-2.txt`](../screenshots/acceptance/p6-agent-loop/import-result-2.txt)、[`info-after-import.txt`](../screenshots/acceptance/p6-agent-loop/info-after-import.txt)、[`info-after-duplicate.txt`](../screenshots/acceptance/p6-agent-loop/info-after-duplicate.txt)、[`clipboard.txt`](../screenshots/acceptance/p6-agent-loop/clipboard.txt)、[`dialog-probe.txt`](../screenshots/acceptance/p6-agent-loop/dialog-probe.txt)、[`native-dialog-control.txt`](../screenshots/acceptance/p6-agent-loop/native-dialog-control.txt)、[workbench.log](../screenshots/acceptance/p6-agent-loop/workbench.log)、[scenario.json](../screenshots/acceptance/p6-agent-loop/scenario.json) |
| `p7-apply` | §15 Phase 7；§11 Apply 安全要求；§10 审批门禁；§16 #21/#22（UI 部分）；§20 原则 10 | 会话 + 版本 A → 外部改写 A 目录（第 3/16 行）并新增 `src/added.txt` → A2 → 切到 `Original ↔ A2` → 接受第 3 行 Hunk → 打开「应用到工作区」看到未批准门禁并尝试点击禁用的执行按钮 → 依次推进审批 4 步到人工审查 → 滚动点击「批准此版本」→ 重启：审批已批准、应用整个版本（2 文件）并核对工作区 SHA-256 → Apply 历史撤销并核对恢复 Original → 重启：勾选 `src/added.txt`，「选中文件」范围应用并核对字节 → 撤销 → 重启：重新接受 Hunk 1，「已接受的 Hunk」范围应用并核对部分字节 → 撤销 → 外部修改 `src/main.rs` 后重启预览，看到 `外部修改` 与执行禁用，尝试点击后核对文件未被覆盖；全程核对 `.git` 指纹 | 未批准时预览只读且执行禁用；人工审批后可按整个版本/选中文件/已接受 Hunk 落地；写入字节与版本一致、撤销精确恢复 Original；外部修改被阻塞且禁止静默覆盖；不执行任何 Git 写操作 | 日志 `hunk decision changed: id=… decision=已接受`；`apply preview loaded: … version=A2 files=2 blocking=0 approval_ready=false`（截图 07 黄色审批门禁 + 执行按钮灰置）；点击禁用按钮无 `apply execute started`（截图 08）；审批 4 步日志 `approval updated: action=标记 AI 评估完成/标记修改已实现/标记验证已完成/开始人工审查`，点击批准后 `action=批准版本 state=已批准`（截图 13/14，`info-after-approval.txt` `state=Approved`）；整个版本 Apply：`apply preview loaded … approval_ready=true files=2`、`apply executed … history_id=1 files=2`（截图 15/16），工作区 `src/main.rs` SHA-256 `86f873…e837`（= A2 物化目录）、`src/added.txt` `863b11…bd0b`（= 写入内容）；撤销 #1：`apply undone … history_id=1 restored=2`（截图 17–19），`src/main.rs` 恢复 `dc30b2…c18`（= Original），`added.txt` 删除；选中文件：勾选日志 `apply file selection toggled: path=src/added.txt checked=True count=1`，预览 `files=1`（截图 20/21），执行 `history_id=2 files=1`，工作区仅 `added.txt` 出现且 `main.rs` 保持 Original（截图 22）；撤销 #2 恢复 Original；已接受 Hunk：重新接受 Hunk 1 后切到「已接受的 Hunk」范围（截图 26/27，预览 `files=1 blocking=0 approval_ready=true`，295 字节），执行 `history_id=3 files=1`（截图 28），工作区 `src/main.rs` `0fee70…917d`（仅第 3 行 `compute(10)`→`compute(20)`，第 16 行保持 `println!("cleanup");`），`added.txt` 不存在；撤销 #3 后恢复 Original；历史截图 29 显示 #1 整个版本 已撤销、#2 选中文件 已撤销、#3 已接受的 Hunk 已提交；外部修改（追加 `// external edit after session creation`）：`apply preview loaded … files=2 blocking=1 approval_ready=true`（截图 32 红色「预检未通过：1 个文件被阻塞（禁止静默覆盖/写入）」；表格 `src/main.rs` 结论 `外部修改`，详情「期望 sha256:dc30b2… ，实际 sha256:548e60…；禁止静默覆盖」），执行按钮禁用、点击尝试无 `apply execute started`，工作区 `src/main.rs` 仍为外部内容 `548e60…`、`added.txt` 不存在（截图 33）；`worktree-states.txt` 记录 7 个阶段哈希；`git-before.txt`/`git-after.txt` 32 个 `.git` 文件 SHA-256+长度+mtime 完全一致（无 Commit/Push/Reset/Checkout）；`info-final.txt` `apply_history=3`（Entire/Files/Hunks 均 undone） | **通过** | [`07-apply-preview-blocked.png`](../screenshots/acceptance/p7-apply/07-apply-preview-blocked.png)、[`08-blocked-execute-attempt.png`](../screenshots/acceptance/p7-apply/08-blocked-execute-attempt.png)、[`13-approval-card.png`](../screenshots/acceptance/p7-apply/13-approval-card.png)、[`14-approved.png`](../screenshots/acceptance/p7-apply/14-approved.png)、[`15-apply-preview-approved.png`](../screenshots/acceptance/p7-apply/15-apply-preview-approved.png)、[`16-apply-result-entire.png`](../screenshots/acceptance/p7-apply/16-apply-result-entire.png)、[`19-history-undone.png`](../screenshots/acceptance/p7-apply/19-history-undone.png)、[`20-file-checked.png`](../screenshots/acceptance/p7-apply/20-file-checked.png)、[`21-apply-preview-files.png`](../screenshots/acceptance/p7-apply/21-apply-preview-files.png)、[`22-apply-result-files.png`](../screenshots/acceptance/p7-apply/22-apply-result-files.png)、[`27-apply-preview-hunks.png`](../screenshots/acceptance/p7-apply/27-apply-preview-hunks.png)、[`28-apply-result-hunks.png`](../screenshots/acceptance/p7-apply/28-apply-result-hunks.png)、[`29-history-three-rows.png`](../screenshots/acceptance/p7-apply/29-history-three-rows.png)、[`32-apply-preview-external.png`](../screenshots/acceptance/p7-apply/32-apply-preview-external.png)、[`33-external-execute-attempt.png`](../screenshots/acceptance/p7-apply/33-external-execute-attempt.png)、[`worktree-states.txt`](../screenshots/acceptance/p7-apply/worktree-states.txt)、[`git-before.txt`](../screenshots/acceptance/p7-apply/git-before.txt)、[`git-after.txt`](../screenshots/acceptance/p7-apply/git-after.txt)、[`info-final.txt`](../screenshots/acceptance/p7-apply/info-final.txt)、[workbench.log](../screenshots/acceptance/p7-apply/workbench.log)、[scenario.json](../screenshots/acceptance/p7-apply/scenario.json) |

自动化汇总：5 个 Phase 3–7 场景全部 `passed=true`（`p5-ai-assessment`、`p6-agent-loop` 标记 `env_limited=true`）。合并后的完整汇总见 [`docs/screenshots/acceptance/acceptance-summary.json`](../screenshots/acceptance/acceptance-summary.json)（33 个场景：Phase 0–2 共 28 项沿用各场景目录 `scenario.json`，Phase 3–7 为本次运行结果）。

---

## 10. Phase 3–7 缺陷

### UB-01（major）：多轮版本（或存在其它根方案）时，A↔B 等根方案对比预设有误：出现 `A ↔ A` / `B ↔ A` 重复或无意义预设，且旧标签 `A ↔ B` 实际比较已过期的轮次 A2

- 严重级别：**major**（spec §4.4 明确要求 `A vs B` 版本对比与 `A1 vs A2` 多轮对比；当前 `A ↔ B` 预设指向 `版本 A2 ↔ 版本 B` 而非最新 `版本 A3 ↔ 版本 B`，会让用户看到过期方案对比；同时预设栏出现自比较 `A ↔ A` 与重复的 `B ↔ A`；单血缘三版本（A/A2/A3）时也会出现 `A ↔ A`）。
- 区域：`rw-app` 会话/版本栏的对比预设（`session_model`）。
- spec 引用：§4.4「版本对比：Original vs A/B、A vs B、A1 vs A2」；§4.3 多轮修改 `A2/A3`；§3.1 顶栏版本对比。
- 复现（真实 UI，无需特殊环境）：
  1. `powershell -NoProfile -ExecutionPolicy Bypass -File tools\acceptance.ps1 -Only p3-session-versions`（生成 A、B，回收 A2，新建 A3）；
  2. 观察对比预设栏：`Original ↔ A`、`Original ↔ B`、`Original ↔ A2`、`Original ↔ A3`、`A ↔ A2`、`A2 ↔ A3`、`A ↔ B`、`A ↔ A`、`B ↔ A`、`Original ↔ 当前工作区`；
  3. 点击 `A ↔ B`：日志 `comparison preset clicked: label=A ↔ B`，随后 `session compare started: … comparison=版本 A2 ↔ 版本 B`，右栏/左栏显示「对比：版本 A2 ↔ 版本 B」，Diff 使用过期轮次 A2（A3 自 A2 派生且内容相同，但标签不是最新 A3；若 A3 有进一步修改，则对比完全看不到 A3 改动）；证据截图 `17-preset-a-b.png`；
  4. 点击 `A ↔ A`：日志 `comparison preset clicked: label=A ↔ A`，实际对比为 `版本 A2 ↔ 版本 A3`，状态栏「版本 A2 ↔ 版本 A3：没有文件变更」；对比为 A2↔A3 时，`A2 ↔ A3` 与 `A ↔ A` 两个按钮指向同一对版本并**同时处于激活态**（截图 18 中鼠标停在 `A2 ↔ A3` 上使其按 UA-03 显示为悬停灰、`A ↔ A` 为蓝色激活；截图 19 中鼠标停在 `A ↔ A` 上、`A2 ↔ A3` 为蓝色激活），证明 `A ↔ A` 是 `A2 ↔ A3` 的重复预设；证据截图 `18-preset-a2-a3.png`、`19-preset-a-a-bogus.png`；
  5. 仅在单血缘 A、A2、A3 的 `p6-agent-loop` 中同样出现 `A ↔ A` 预设（截图 `15-after-agent-import.png`）。
- 观察到的结果：`root_lineages` 的匹配条件 `lineage.latest == root_id` 只在根版本刚创建/尚无子轮次时成立；一旦 `A2` 把该项的 `latest` 更新为 `A2`，后续 `A3` 再查找 `latest == A` 就匹配不到，从而 push 出第二个同根标签（`root_label = "A"`, `latest = A3`）的谱系；`comparison_presets` 对谱系两两配对，于是产生 `A ↔ A` 自比较和 `B ↔ A` 重复项，并使 `A ↔ B` 取到旧 `latest = A2`。
- 期望结果：每个根版本谱系只保留一项，并始终将其最新轮次更新为最后创建的轮次；多根方案只生成一组（按根标签稳定排序的）`A ↔ B` 预设且使用最新轮次（`版本 A3 ↔ 版本 B`）；绝不生成自比较（`A ↔ A`）或反向重复（`B ↔ A`）预设。
- 位置：`crates/app/src/session_model.rs:453-477`（`RootLineage` 未保存 `root_id`，`root_lineages` 用 `lineage.latest == root_id` 查找）；`crates/app/src/session_model.rs:136-145`（`comparison_presets` 两两配对直接以 `root_label` 生成标签）。
- 证据：`docs/screenshots/acceptance/p3-session-versions/13-version-a3-created.png`、`17-preset-a-b.png`、`19-preset-a-a-bogus.png`、`16-preset-original-a2.png`；`docs/screenshots/acceptance/p3-session-versions/workbench.log`（`comparison preset clicked` / `session compare started/comparison=版本 A2 ↔ 版本 B`）；`docs/screenshots/acceptance/p6-agent-loop/15-after-agent-import.png`（单血缘 `A ↔ A`）；`docs/screenshots/acceptance/p3-session-versions/scenario.json`（`extra.preset_defect`）。

### UB-02（minor）：已有批注时新建批注后，Review 面板仍选中旧批注而非新建批注

- 严重级别：**minor**（新建成功且数据已保存、行号栏标记立即出现、状态栏与提示条正确显示新批注位置，但右侧详情卡片仍显示上一条批注；用户需再点击列表中的新批注才能查看/编辑它）。
- 区域：`rw-app` Review 动作/数据推送 + `rw-ui-review` 面板选择模型。
- spec 引用：§3.3 行级交互「批注显示在对应代码区域附近，点击后展开右侧 Review Panel」；§7.1 Review Panel 交互一致性（属 UI polish/可用性）。
- 复现（真实 UI）：
  1. `tools\acceptance.ps1 -Only p6-agent-loop`：在 `Original ↔ 版本 A2` 的 `src/main.rs` 上先悬停第 3 行创建批注 A「请为 compute 增加边界说明并保留乘法实现。」，再悬停第 8 行创建批注 B「这里请改为 n * 4 并补充边界测试。」（或 `p4-annotations-stale` 先建第 8 行、再拖选 3–4 行创建选区批注）；
  2. 观察创建 B 后：顶部提示条与状态栏显示「已创建批注：src/main.rs:8（行）」/「已创建批注：src/main.rs:3-4（选区）」，但右侧「人工批注」详情仍显示批注 A（`src/main.rs : 3`，正文为批注 A），列表高亮也仍在批注 A；证据截图 `p6-agent-loop/04-created-b.png`、`p5-ai-assessment/16-created-conf2.png`、`p4-annotations-stale/12-annotation2-created.png`。
- 观察到的结果：`create_annotation` 成功回调先设置 `state.review.selected_annotation = Some(新 ID)`，随即调用 `push_review_panel_data`（此时 `review.snapshot` 仍是旧快照，不含新批注），面板模型 `set_data` 发现显式选中的 ID 不在 entries 中，就保留旧选择；随后 `push_review_panel_data` 又用 `panel.model().selected_id()`（旧 ID）覆盖回 `state.review.selected_annotation`，导致异步 `refresh_review_panel` 完成后也继续选中旧批注。首条批注（原无选中）因为模型回退到空，刷新后自动选中第一条，所以首条路径看似正常。
- 期望结果：创建批注成功后（刷新快照完成时）Review 面板应选中新建批注并展示其详情，与状态栏/提示条一致。
- 位置：`crates/app/src/review_actions.rs:695-711`（创建成功回调中 `push_review_panel_data` 早于 `refresh_review_panel`）、`crates/app/src/review_actions.rs:168-186`（`push_review_panel_data` 用面板旧选择写回 `state.review.selected_annotation`）、`crates/ui-review/src/model.rs:521-543`（`set_data` 在显式 ID 不存在时保留旧选择）。
- 证据：`docs/screenshots/acceptance/p6-agent-loop/04-created-b.png`、`docs/screenshots/acceptance/p5-ai-assessment/16-created-conf2.png`、`docs/screenshots/acceptance/p4-annotations-stale/12-annotation2-created.png`；对应 `workbench.log`（`annotation created` 后 `review snapshot loaded` 之前的选择行为）。

### UB-03（minor）：Agent Result 导入后目标版本 A3 的版本来源仍显示「来源：人工」

- 严重级别：**minor**（版本数据与修改记录都可追溯，批注更新、实施状态与内容均正确；但版本自身 `source` 元数据与顶部副标题「来源：人工」错误地描述了来源，与协议 `AGENT-PROTOCOL.md` §12 的导入提示不一致，可能误导审计）。
- 区域：`rw-service` Agent Result 导入（占位版本更新路径）+ `rw-app` 版本副标题。
- spec 引用：§4.3「支持版本来源追踪」；`docs/AGENT-PROTOCOL.md` §12 应用层提示「创建 Version { …, source: AgentResult { package_id }, … }」；§20 原则 9「所有修改都能追溯」。
- 复现（真实 UI）：`tools\acceptance.ps1 -Only p6-agent-loop`（导出修改任务包 → 模拟 Agent 修改 A3 目录并写 `results/agent-result.json` → 导入）→ 重启打开会话；界面顶部版本副标题显示「版本 A3 · 说明：Agent 模拟：按人工确认实现注释调整并补充边界测试记录 · 来源：人工 · 基于版本 A2」（截图 `15-after-agent-import.png`）。
- 观察到的结果：导出阶段自动创建的占位版本 A3 的 `source_json = {"kind":"human"}`、`created_by_json = {"kind":"human",…}`；`ReviewService::import_agent_result` → `apply_imported_version` 只更新了快照、说明与变更记录（ChangeRecord 的 actor 为 `AI · p6-sim-agent`），未把版本来源改为 `VersionSource::AgentResult { package_id }`。数据库 `versions` 表中 A3 的 `source_json` 仍为 `{"kind":"human"}`（对同一场景一次运行的临时数据目录做只读 SQLite 查询确认）。版本详情中的「修改记录」显示 AI 来源，但顶部副标题的「来源：人工」与之矛盾。
- 期望结果：Agent Result 导入完成后，该目标版本在版本数据与版本栏副标题中显示来源为「Agent 结果」（或至少不显示为「人工」），与 ChangeRecord/导入记录一致。
- 位置：`crates/service/src/agent.rs:263-349`（`apply_imported_version` 未更新 `VersionSource`）；`crates/app/src/session_model.rs:266-275`（`source_label` 的 `VersionSource::AgentResult` 分支已存在但不会被导入路径触发）；`crates/core/src/version.rs:180-183`（`source()` 只读，无更新来源方法）。
- 证据：`docs/screenshots/acceptance/p6-agent-loop/15-after-agent-import.png`（副标题「来源：人工」）；`docs/screenshots/acceptance/p6-agent-loop/import-result-1.txt`（导入结果 `version=A3`）；`docs/screenshots/acceptance/p6-agent-loop/info-after-import.txt`（A3 说明已由 Agent 更新、`implementation=Implemented`）；只读 SQLite 查询 `versions.source_json={"kind":"human"}`（`p6-agent-loop` 运行数据目录 `workbench.db` 的 `versions` 表）。

---

## 11. Phase 3–7 观察与已知限制（不计为新缺陷）

1. **Undo 不把版本状态从「已应用」改回**：`p7-apply` 撤销 #1 后，历史行显示「已撤销」，但版本芯片仍为 `版本 A2 ✓`（截图 `20-file-checked.png`）；`docs/PROGRESS.md:24` 已记录为已知缺口（Undo 不会把版本状态从「已应用」改回）。本次未作为新缺陷，建议后续修正版本状态或徽标语义。
2. **Hunk 决策只在内存**：`p7-apply` 重启后已接受的 Hunk 计数恢复为 0，因此「已接受的 Hunk」范围是在同一应用会话内重新接受 Hunk 后执行；`docs/PROGRESS.md:33` 与 README 已注明 Hunk 决策仅保存于内存（`READY/PROGRESS` 记录）。
3. **原生文件选择框在锁屏桌面不可显示/驱动**：见 §8.1；独立 WinForms 对照实验复现相同行为，属环境限制；解锁桌面后重跑相关场景可验证文件选择与导入摘要对话框。
4. **剪贴板不可用**：`复制 Prompt` 点击后日志 `export prompt copied`、按钮变为「已复制 Prompt ✓」、状态栏提示已复制，且提示条说明 Prompt 与 `prompt.md` 相同；但应用与运行器均因 `OpenClipboard` 拒绝访问（`0x80070005`）无法读回剪贴板。`prompt.md` 已核对含全部 §9.2 约束（178 行）。剪贴板实际内容列为人工项。
5. **导入摘要对话框仅在服务层核对**：锁屏下无法通过 UI 文件选择框进入 `ImportResultDialog`；`import-result-1.txt` / `import-result-2.txt` 已核对新版本、实现状态、测试记录（含 `NotExecuted`/`flagged=true`）、警告与重复导入幂等；重启后 UI 正确显示导入后的 A3 版次、Diff 与「实现状态·已实现·版本 A3」。摘要对话框的视觉呈现（黄色重复提示、未执行测试黄色标记）未在界面截图验证，列为人工项。
6. **评估证据链接的点击跳转未逐条点击**：四种结论详情中证据链接（`src/main.rs:3`、`:8` 等）与描述均正确显示；本次未逐一触发点击定位（点击定位已由 Phase 1/2 与代码路径覆盖），保留为可选补充。
7. **首轮 Hunk 接受与 Apply 对比前提**：在 `p7-apply` 中，`回收目录修改` 后默认对比为 `版本 A ↔ 版本 A2`；按界面文案需切换到 `Original ↔ 版本 A2` 才能把 Hunk 决策计入 Apply「已接受的 Hunk」范围（本验收按此操作）。界面已有范围说明「需在 Original ↔ 版本 对比中操作」，记录为使用前提。

---

## 12. Phase 3–7 环境限制与人工项

| 项目 | 原因 / 证据 | 建议 |
|---|---|---|
| **原生文件选择框（导入 AI 评估 / 导入 Agent 结果）** | 锁屏桌面（`LockApp`）下，点击后 owner 窗口 `enabled=False` 但没有任何对话框窗口（`p5-ai-assessment/dialog-probe.txt`、`p6-agent-loop/dialog-probe.txt`）；独立 WinForms `OpenFileDialog` 对照实验同样无对话框（`native-dialog-control.txt`）；在新桌面运行时 `ShowDialog` 立即返回 Cancel。因此本次用 `rw-acceptance-helper` 调用与 UI 后台任务相同的 `ReviewService` 导入接口，并在重启后的 UI 中核对结果。 | 解锁桌面后重跑 `p5-ai-assessment` / `p6-agent-loop` 并手动或自动操作系统文件框（输入完整路径→回车），核对选择后自动导入与摘要对话框。 |
| **剪贴板内容（`复制 Prompt`）** | 锁屏下 `OpenClipboard` 对所有进程返回 `ERROR_ACCESS_DENIED (0x80070005)`（应用日志 `Failed to open clipboard: 拒绝访问 (0x80070005)`；`p6-agent-loop/clipboard.txt`）。按钮点击、日志与 UI 状态均已验证；内容无法读取比对。 | 解锁后重跑 `p6-agent-loop`（脚本会自动将剪贴板与 `prompt.md` 比对）或人工复制后粘贴核对 §9.2 全部约束。 |
| **中文 IME 真实组合输入** | 批注 / 会话标题 / 指令 / 问题均通过 `postchar`（`WM_CHAR` Unicode）验证中文显示与保存；IME 组合候选窗无法自动化。 | 人工在批注编辑框、Override 指令框等处使用 IME 输入中文验收。 |
| **`打开目录` 的资源管理器窗口** | 点击版本栏「打开目录」会启动 `explorer.exe` 并复制路径；路径已在日志与状态栏核对（并确认物化目录被脚本编辑/回收）。资源管理器窗口的视觉呈现属系统行为。 | 如需清理运行残留，可关闭临时目录对应的资源管理器窗口。 |
| **`p0-window` 等 Phase 0–2 人工项** | 沿用第一部分 §5（真实 SendInput、高 DPI 125/150/200%、原生目录选择框、锁屏截图方式）。 | 同第一部分。 |

---

## 13. Phase 3–7 证据索引

- 运行器与扩展：[`tools/acceptance.ps1`](../../tools/acceptance.ps1)、[`tools/acceptance/phase37.ps1`](../../tools/acceptance/phase37.ps1)、[`tools/acceptance/p37-strings.json`](../../tools/acceptance/p37-strings.json)、[`tools/acceptance/fixtures.ps1`](../../tools/acceptance/fixtures.ps1)、[`tools/acceptance/edit-dir-after-log.ps1`](../../tools/acceptance/edit-dir-after-log.ps1)、[`tools/acceptance/kill-after-log.ps1`](../../tools/acceptance/kill-after-log.ps1)、[`tools/acceptance/dialog-probe.ps1`](../../tools/acceptance/dialog-probe.ps1)、[`tools/acceptance/native-dialog-control.ps1`](../../tools/acceptance/native-dialog-control.ps1)、[`tools/acceptance/merge-summary.ps1`](../../tools/acceptance/merge-summary.ps1)、[`tools/acceptance/svc-helper/`](../../tools/acceptance/svc-helper/)。
- 评估导入夹具模板（`rw.assessment/0.1`）：[`tools/acceptance/assessment-templates/accepted.json`](../../tools/acceptance/assessment-templates/accepted.json)、`partially_accepted.json`、`rejected.json`、`need_clarification.json`；运行时按真实批注 UUID 生成并保存在各场景目录（`assessment-*.json`）。
- 场景证据目录：`docs/screenshots/acceptance/p3-session-versions/`、`p4-annotations-stale/`、`p5-ai-assessment/`、`p6-agent-loop/`（含 `package/` 导出包与 AgentResult 副本）、`p7-apply/`；每个目录包含该场景本次运行的全部 PNG 截图、`steps-run*.txt`、`driver-log-run*.json`、`driver-summary-run*.txt`、`workbench.log`（该临时数据目录完整应用日志）、辅助输出（`info-*.txt`、`import-*.txt`、`dialog-probe.txt`、`native-dialog-control.txt`、`repo-before/after.txt`、`git-before/after.txt`、`worktree-states.txt` 等）与 `scenario.json`。
- 汇总：[`docs/screenshots/acceptance/acceptance-summary.json`](../screenshots/acceptance/acceptance-summary.json)（合并 33 个场景）、[`environment.txt`](../screenshots/acceptance/environment.txt)；完整运行日志副本：`target/acceptance-p37.log`（本地构建目录，未入库）。
