# Topic A：GPUI 在 Windows 11 上的技术验证（gpui 0.3.0 + gpui_platform 0.3.0）

> 报告日期：2026-12-15
> 机器：Windows 11 Enterprise x64，i7-10700（16 线程），32 GB RAM，2560×1440 主屏（96 DPI，scale_factor = 1.0）
> 工具链：rustc/cargo 1.100.1 stable x86_64-pc-windows-msvc；Visual Studio Community 2026 (v18) MSVC；Windows SDK 10.0.18362.0（唯一带 x64 `fxc.exe`/`rc.exe` 的 SDK）
> 依赖来源：rsproxy.cn sparse mirror（`~/.cargo/config.toml`）
> Spike：`e:\codex_ws\ai-diff-rs\spikes\gpui-validate`（独立 cargo 项目，`[workspace]` 空表，单文件 `src/main.rs` 1455 行）
> 报告文件：`e:\codex_ws\ai-diff-rs\docs\research\01-gpui-windows.md`

---

## 0. 结论（Verdict）

**PASS —— GPUI 0.3.0 通过本机 Windows 11 技术验证，可以作为本项目 GUI 基座继续推进。**

已实际验证（编译 + 运行 + 截图 + 程序化事件注入）：

1. `gpui = "=0.3.0"` + `gpui_platform = "=0.3.0"`（`default-features = false, features = ["font-kit", "wayland", "runtime_shaders"]`，与 `gpui-kit 1.0.0` **完全一致的 pin**）在本机 **从零编译成功** 并 **原生运行**（DirectX 11 + DirectComposition，非 WebView/非 Electron/非终端）。
2. Windows 渲染后端 = **Direct3D 11 + DirectComposition**（DXGI `CreateSwapChainForComposition`），构建时用 Windows SDK 的 **`fxc.exe`** 把 8 个 HLSL 模块（16 个 entry point）编译成 `.cso` 嵌入二进制；本机 **不需要 dxc、不需要 runtime_shaders**（`runtime_shaders` feature 只影响 macOS/iOS）。SDK 10.0.18362.0 足够。
3. Windows 文本系统 = **DirectWrite**，使用系统字体回退（`GetSystemFontFallback`）。截图中 **中文（CJK）、彩色 emoji（✅ 🚀）、Cascadia Mono 等宽字体** 全部正确渲染，无需手动加载字体文件。
4. 双栏虚拟化（`uniform_list` × 2，各 100,000 行）、行号 gutter、按行背景色（新增/删除/修改）、行内 `StyledText::with_highlights` 背景高亮、同步垂直滚动与 `Ctrl-Alt-S` 独立滚动切换、长行（~3060 字符）横向滚动（共享 `h_offset`）、行 hover 高亮与 hover `+` 按钮、行点击、鼠标拖拽范围选择、`Alt-↑/↓` hunk 跳转、后台线程 50M 累加任务回传 UI、定时器 tick、scale factor / 首帧耗时输出 —— **全部实现并经真实渲染或程序化事件自测（`--selftest`）验证**。
5. 压力测试（`--stress`，每帧滚动 100 行、跨 100,000 行、持续 5 s）：**debug 296 帧 / 5.004 s，平均 59.2 FPS，p50 16.63 ms，p95 17.88 ms，p99 33.82 ms**；**release 295 帧 / 5.013 s，58.9 FPS，p50 16.67 ms，p95 18.16 ms，p99 36.77 ms**（均受 60 Hz vsync 限制）。

需要注意的限制与风险（详见 §8）：

- `uniform_list` 本身**没有**提供面向"固定 gutter + 长行横向滚动"的现成 API。本 spike 采用"每行共享 `h_offset` + 外层裁剪"方案；为了阻止 GPUI 内置的轴重映射，需要把 list 的 `overflow.x` 设为 `Scroll` 并在每帧把 list 自身 x offset 归零。Shift+滚轮的垂直补偿依赖 0.3.0 的 listener 注册顺序（已在 `--selftest` 中验证）。
- GPUI 仍是 pre-1.0、API 变化快（例如 `TouchPhase::Moving` 已改名 `Moved`，`IsZero` trait 不自动导入，`overflow_x_scroll()` 只在 `StatefulInteractiveElement` 上）。
- **gpui-kit 1.0.0 本身未在本 spike 中编译**；但其 pin 的 gpui / gpui_platform 正是本 spike 编译运行的版本。源码审读发现 gpui-kit 1.0.0 自带一个 11k 行的虚拟化 `component::diff::Diff`（Split/Unified、横向滚动、标注 slot、选区、冲突、next/prev change），是本项目后续极高价值的复用候选，建议在 Phase 0 后续单独做一次 `gpui-kit` Windows 编译验证（其他 investigator 如已覆盖可直接引用）。

---

## 1. 验证环境与依赖 pin

### 1.1 Spike Cargo.toml（实际文件）

`e:\codex_ws\ai-diff-rs\spikes\gpui-validate\Cargo.toml`：

```toml
[package]
name = "gpui-validate"
version = "0.1.0"
edition = "2024"

[dependencies]
gpui = "=0.3.0"
gpui_platform = { version = "=0.3.0", default-features = false, features = ["font-kit", "wayland", "runtime_shaders"] }

[workspace]

[profile.dev]
opt-level = 1

[profile.dev.package."*"]
opt-level = 2
```

说明：`gpui-kit 1.0.0` 的 workspace 依赖（`e:\codex_ws\_upstream\gpui-kit\Cargo.toml` 第 62-63 行）写的是：

```toml
gpui = { version = "=0.3.0" }
gpui_platform = { package = "gpui_platform", version = "=0.3.0", default-features = false, features = ["font-kit", "wayland", "runtime_shaders"] }
```

因此本 spike 验证的版本/feature 组合 **就是 gpui-kit 1.0.0 所依赖的精确组合**。`gpui-kit` 自身在 `Cargo.lock` 中锁定的也是 `gpui 0.3.0`（`Cargo.lock` 3719 行）。

### 1.2 锁定版本（Cargo.lock）

- `Cargo.lock` 共 622 个包条目（含所有平台的 target-specific 依赖，如 `gpui_platform_apple/ios/linux/macos` 仅出现在 lock 中，Windows 上不编译）。
- 实际 Windows 编译的包（`build-dev.log` 中 `Compiling` 唯一包名）：**260 个**（含本 spike）。
- 关键版本：`gpui 0.3.0`、`gpui_platform 0.3.0`、`gpui_platform_windows 0.3.0`、`gpui_renderer_d3d11 0.3.0`、`windows 0.62.2`、`accesskit 0.24.1`、`taffy 0.16.1`。

---

## 2. 上游源码审读（gpui / gpui_platform 0.3.0）

crate 源码位于 `C:\Users\tengyang\.cargo\registry\src\rsproxy.cn-e3de039b2554c837\`。以下 `file:line` 均为实际读取位置。

### 2.1 0.3.0 的架构拆分（和许多旧文档/旧示例不同）

GPUI 0.3.0 不再是"一个 crate 包含所有平台"：

```
gpui (core, 无平台实现)
  ↑ 实现 Platform trait
gpui_platform (元 crate，按 target cfg 选平台)
  ├─ gpui_platform_windows  (Win32 窗口/事件/DirectWrite/剪贴板/IME/通知/vsync)
  │    └─ gpui_renderer_d3d11 (D3D11 + DirectComposition 渲染器, build.rs 编译 HLSL)
  ├─ gpui_platform_macos / gpui_platform_apple / gpui_platform_ios
  ├─ gpui_platform_linux (可选 gpui_renderer_wgpu)
  └─ gpui_platform_web
```

证据：

- `gpui_platform-0.3.0/src/gpui_platform.rs:16`：`pub fn application() -> gpui::Application { gpui::Application::with_platform(current_platform(false)) }`
- 同文件 `:62` `pub fn current_platform(headless: bool) -> Rc<dyn Platform>`，按 `cfg_select!` 选择 Windows 平台：`Rc::new(gpui_platform_windows::WindowsPlatform::new(headless).expect(...))`
- `gpui_platform_windows-0.3.0/src/gpui_platform_windows.rs` 导出 `WindowsPlatform`；`src/platform.rs:185` `WindowsPlatform::new(headless)`。
- `gpui_platform-0.3.0/Cargo.toml` 的 `[target.'cfg(target_os = "windows")'.dependencies]`：`gpui`（`features = ["windows-manifest"], default-features = false`）+ `gpui_platform_windows`。
- `gpui_platform_windows-0.3.0/Cargo.toml`：`default = ["gpui/default", "d3d11"]`；`d3d11 = ["dep:gpui_renderer_d3d11"]`。

**因此我们的应用必须同时依赖 `gpui` 与 `gpui_platform`，启动时用 `gpui_platform::application()`；只用 `gpui` 不会有平台实现。**（`gpui-kit 1.0.0` 内部做了同样的事并 re-export。）

实际生效的 feature（`cargo tree -e features -i gpui`）：

```
gpui v0.3.0
├── gpui_platform v0.3.0  (font-kit, runtime_shaders, wayland → 在 Windows 上均为 no-op)
├── gpui_platform_windows v0.3.0 (d3d11, default)
└── gpui_renderer_d3d11 v0.3.0
gpui features: default (font-kit, wayland, x11, windows-manifest), windows-manifest
```

`gpui_platform` 的 `font-kit` 只映射到 `gpui_platform_macos/font-kit`，`wayland` 只映射到 `gpui_platform_linux/wayland`，`runtime_shaders` 只映射到 `gpui_platform_macos/ios/runtime_shaders`（见 `gpui_platform-0.3.0/Cargo.toml` `[features]`）。**所以在 Windows 上照搬 gpui-kit 的 feature 组合不会引入 Wayland/X11 依赖。** `gpui/default` 里的 `windows-manifest` 会通过 `embed-resource` 用 `rc.exe` 嵌入 manifest（`gpui-0.3.0/build.rs`），本机 SDK 有 `rc.exe`，编译通过。

### 2.2 Windows 渲染器：DirectX 11 + DirectComposition

- `gpui_platform_windows/src/graphics.rs`：`#[cfg(feature = "d3d11")] pub(crate) use gpui_renderer_d3d11::{D3D11Renderer as GraphicsRenderer, D3D11Session as GraphicsSession};`；无 d3d11 时打开窗口直接 bail：`"Windows windowing requires the \`d3d11\` feature"`。
- `gpui_renderer_d3d11/src/directx_devices.rs`：`D3D11CreateDevice` + DXGI factory，feature level 11.1 / 11.0 / 10.1；失败重试逻辑 `try_to_recover_from_device_lost`（最多 5 次）；debug build 会尝试启用 DXGI debug layer。**硬件要求：D3D11 FL10.1 以上（本机实测通过）。**
- `gpui_renderer_d3d11/src/directx_renderer.rs:217`：默认创建 `DirectComposition::new(dxgi_device, hwnd)` 并 `set_swap_chain`；`:318` `swap_chain.Present(0, DXGI_PRESENT(0))`。
- 环境变量 `GPUI_DISABLE_DIRECT_COMPOSITION=true|1` 可关闭 DirectComposition（`gpui_platform_windows/src/platform.rs:255`），回退到 `CreateSwapChainForHwnd`（`directx_renderer.rs:1442`）；`directx_renderer.rs:192` 记录 `"Direct Composition is disabled."`。本机默认路径（DirectComposition）工作正常。
- 帧节奏：独立 vsync 线程 `gpui_platform_windows/src/platform.rs:452 begin_vsync_thread`，`src/vsync.rs` 用 `DwmGetCompositionTimingInfo` 取刷新周期 + `DwmFlush` 等垂直同步，无法等待时 sleep 兜底。`Present(0, 0)`（不传 sync interval，由 DWM/vsync 线程协调）。
- 针对 Windows 版本的特性有 build number 判断：`DWMWA_SYSTEMBACKDROP_TYPE` 需 22621+（Win11 22H2），`DWMWA_BORDER_COLOR` 需 22000+（`window.rs:1633,1655`），`SetWindowCompositionAttribute` 需 17763+（`window.rs:1675`）。Win11 本机均满足。

### 2.3 构建期要求：fxc.exe（不是 dxc，也不是 runtime_shaders）

`gpui_renderer_d3d11-0.3.0/build.rs`（全文关键逻辑）：

```rust
const SHADER_MODULES: [&str; 8] = [
    "quad", "opaque_quad", "shadow", "path_tile",
    "underline", "monochrome_sprite", "subpixel_sprite", "polychrome_sprite",
];
const SHADER_STAGES: [(&str, &str); 2] = [("vertex", "vs"), ("fragment", "ps")];
```

- Windows 构建时调用 `fxc.exe`，对每个 entry point 使用 profile `vs_4_1` / `ps_4_1`，debug build `["/Od", "/Zi"]`，release build `["/O3"]`，输出 `{module}_{vs|ps}.cso` 嵌入二进制。
- 查找顺序：环境变量 `GPUI_FXC_PATH`（存在即用）→ `find_msvc_tools::find_windows_sdk("x64")` 下的 `fxc.exe`。**本机未设置 `GPUI_FXC_PATH`，自动解析到 SDK 10.0.18362.0**（本机唯一含 `fxc.exe` 的 `C:\Program Files (x86)\Windows Kits\10\bin\10.0.18362.0\x64`）并成功编译。
- 交叉编译（非 Windows host）可设 `GPUI_SHADERS_DIR` 指向预编译的 `.cso` 目录。
- 实测编译输出：`target/debug/build/gpui_renderer_d3d11/ee794e0efc91d995/out/` 下 16 个 `.cso` 文件，共约 **2.3 MB**（debug `/Od /Zi`）。
- `runtime_shaders` feature 在 `gpui_platform` 里只转发给 `gpui_platform_macos`/`gpui_platform_ios`（见上），**与 Windows 无关**；Windows 不需要 `dxc.exe`。`dxc.exe` 仅 SDK 自带、未被使用。

### 2.4 Windows 文本系统：DirectWrite + 系统字体回退 + 子像素渲染

- `gpui_platform_windows/src/direct_write.rs`（2499 行）：`DirectWriteTextSystem`，`DWriteCreateFactory`，`IDWriteTextLayout` 排版；`GetUserDefaultLocaleName` 作为 locale；读取系统 `IDWriteRenderingParams1`（gamma、enhanced contrast、BGR）传给 D3D11 渲染器做灰度/子像素文字渲染。
- 字体枚举：启动时调用 `cx.text_system().all_font_names()` 实测返回 **128 个字体族**，其中与需求相关的有：
  `Cascadia Code`, `Cascadia Mono`, `Consolas`, `Microsoft YaHei UI`, `Segoe UI`, `Segoe UI Emoji`, `Segoe UI Historic`, `Segoe UI Symbol`, `Segoe UI Variable Display/Small/Text`, `SimSun-ExtB`, `SimSun-ExtG`。
  （`C:\Windows\Fonts` 中确实有 `CascadiaMono.ttf`、`CascadiaCode.ttf`、`consola.ttf`、`msyh.ttc`、`segoeui.ttf`、`seguiemj.ttf`；未安装 JetBrains Mono。）
- CJK / emoji 回退：`direct_write.rs:338 generate_font_fallbacks` 若 `Font` 指定了 `FontFallbacks` 则构建自定义 fallback list，否则使用系统 fallback（`:390 factory.GetSystemFontFallback()`）；`format.SetFontFallback(fallbacks)`（`:596`）。因此 `font_family("Cascadia Mono")` 下 CJK 自动落到微软雅黑/宋体，emoji 落到 Segoe UI Emoji 并以彩色 glyph 渲染 —— **截图实测确认**（见 §5.1）。
- 文本样式与高亮：`gpui/src/text_system.rs:1186 TextRun { len(usize, UTF-8 bytes), font: Font, color: Hsla, background_color: Option<Hsla>, underline, strikethrough }`；`gpui/src/style.rs:580 HighlightStyle { color, font_weight, font_style, background_color, underline, strikethrough, fade_out }`。
- IME / 剪贴板：平台提供 `Win32_UI_Input_Ime`、`Win32_System_Ole` 剪贴板、拖放、系统通知、AccessKit（`accesskit_windows 0.34`）等模块（源码存在；本 spike 未逐一验证 IME/剪贴板/无障碍）。

### 2.5 许可证

| crate | version | license |
|---|---|---|
| `gpui` | 0.3.0 | Apache-2.0 |
| `gpui_platform` | 0.3.0 | Apache-2.0 |
| `gpui_platform_windows` | 0.3.0 | Apache-2.0 |
| `gpui_renderer_d3d11` | 0.3.0 | Apache-2.0 |
| `gpui-kit` / `gpui-base` / `gpui-component` | 1.0.0 | Apache-2.0（`e:\codex_ws\_upstream\gpui-kit\LICENSE-APACHE`，Copyright 2024-2026 Longbridge） |

均为 Apache-2.0：可商用、可修改、可再分发，需保留 NOTICE/LICENSE 与变更声明；无 copyleft 传染。

### 2.6 `gpui-ce 0.3.0` 元数据（仅查询，未构建、未下载源码）

- 描述：**"A community fork of Zed's GPU-accelerated UI framework"**；repository：`https://github.com/gpui-ce/gpui-ce`；homepage：`https://gpui-ce.github.io/`；crates.io owner：`philocalyst`（Miles Wirht）；license：Apache-2.0（crates.io versions API）；created 2025-12-27；下载量约 3.9 万；rust_version 1.95（sparse index）。
- sparse index 显示 0.3.0 的 features：`custom-gpu`, `font-kit`, `image-default-formats`, `inspector`, `leak-detection`, `wayland`, `wgpu-surfaces`, `x11`；依赖为单 crate 形态（`accesskit`, `gpui_macros`, `collections`, `scheduler`, `skrifa`, `wgpu-surfaces` 等，仍包含 blade 时代残留/多后端设计），与官方 0.3.0 的"core + gpui_platform + d3d11 renderer"拆分不同。另有 0.3.2/0.3.3 等版本，其中 0.3.3 在 index 中 `yanked = true`。
- 结论：社区 fork、单一维护者，Windows 支持路径与官方不同（无独立 `gpui_platform_windows`/`gpui_renderer_d3d11` 拆分）；**不建议**在官方 0.3.0 + gpui-kit 1.0.0 路线下引入它，避免同一进程两份 GPUI。仅作备选记录。

---

## 3. Spike 设计与实现（逐项对照需求）

源码：`e:\codex_ws\ai-diff-rs\spikes\gpui-validate\src\main.rs`（1455 行，单文件）。命令行：

```
gpui-validate [--selftest] [--stress] [--scroll-row N] [--hscroll PX]
```

| 需求 | 实现方式（0.3.0 实际 API） | 验证 |
|---|---|---|
| 启动 app、1400×900 窗口、标题 `gpui-validate`、深色背景、关窗退出、Ctrl-Q action | `gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed).run(...)`；`WindowOptions { window_bounds, titlebar: TitlebarOptions { title: Some("gpui-validate".into()), .. } }`；根 `div().bg(rgb(0x0d0f13))`；`actions!(workbench, [Quit, ...])` + `cx.bind_keys` + `.on_action(cx.listener(Self::on_quit))` → `cx.quit()` | 截图标题栏 + `--selftest` 中 `ctrl-q handled=true`，退出码 0 |
| 两个并排 `uniform_list`，各 100,000 行，Cascadia Mono | `uniform_list("left-list", 100_000, cx.processor(...))` + `.track_scroll(&handle)`；每行固定 `h(px(22.))`；`.font_family("Cascadia Mono").text_size(px(13.)).line_height(px(22.))`；`with_args --scroll-row 4990` 直接跳转并通过 `scroll_to_item_strict` 验证虚拟化跳转 | 截图（默认 + 4990 行）+ 日志 `top_row=4990` |
| 行号 gutter | 每行内 `div().w(px(60.)).flex_none()`：左侧 18px `+` 槽位 + 右侧行号（Empty 行显示 `·`） | 截图两栏均显示行号 1..37 / 4991..5027 |
| 新增/删除/修改行背景色 | `RowKind::{Context, Added, Deleted, Modified, Empty}` → `row_bg()` 颜色：Context `#14161b`、Added `#11261a`、Deleted `#2a1519`、Modified `#292317`、Empty `#101216`；行 `div.bg(...)` | 截图：右栏 6/7 行绿、左栏 10 行红、两侧 3/11 行琥珀色 |
| 行内高亮范围 | `StyledText::new(text).with_highlights(vec![(byte_range, HighlightStyle { background_color: Some(rgb(...).into()), ..Default::default() })])`；UTF-8 byte range（对 CJK 用 `str::find` 计算） | 截图：`compute`/`compute_async`、`fetch_remote`、`legacy_call`、`应该`/`已经`、长行 `TOKEN_NEAR_OFFSET_1200` 均显示背景高亮 |
| CJK + emoji | 行 1 `这里应该使用异步处理 ✅` / `这里已经使用异步处理 ✅ 🚀`；行 4 中文注释；行 7 `let 状态 = 就绪; // 🚀 emoji ...`；行 5020 中文注释 | 截图：中文与彩色 emoji 正确渲染；`DirectWrite font families: 128 total` |
| 双栏同步垂直滚动 + `Ctrl-Alt-S` 切换独立滚动 | `UniformListScrollHandle.0.borrow().base_handle`（`ScrollHandle`）读取/设置 offset；`on_scroll` 记录源栏 `pending_sync_from`，下一帧 `render()` 开头 `apply_sync()` 把源 `offset` `set_offset` 到另一栏；`ToggleSyncMode` action 翻转 `synced` | `--selftest`：滚轮 -220 后 `left_offset=(0,-264) right_offset=(0,-264)` PASS；`ctrl-alt-s` 触发 `ToggleSyncMode -> synced=false/true` |
| 长行（约 3060 字符）横向滚动 | 每行代码区外层 `.overflow_hidden()`，内层 `ml(px(-h_offset))`；共享 `h_offset` 状态；用 `on_scroll` 监听水平 delta（`event.delta.pixel_delta(px(ROW_HEIGHT))`，`Shift+wheel` 时 `dx = delta.x + delta.y`）；为禁止 GPUI 单轴重映射，list 设 `style().overflow.x = Some(Overflow::Scroll)` 且每帧把 list 自身 x offset 归零；底部有近似水平滚动条指示 | 截图 `--scroll-row 4990 --hscroll 9000`：两栏同一行 5001 显示长行中段，`TOKEN...` 高亮对齐，gutter 保持固定；`--selftest` h_offset 150→270，竖直 offset 不变 |
| 行 hover 高亮 + gutter `+` 按钮 | 每行 `.id(("left-row", idx)).on_hover(...)`；hover 时 `this.hovered = Some((side, idx))`，重绘时显示 `+` 按钮（带独立 id、`on_click` 中 `cx.stop_propagation()` 防止触发行点击）并加深行背景 | 日志 `[ui] hover side=Left row=12`；`--selftest` stage2：`[ui] mouse-down side=Left row=18` → `[ui] gutter + clicked side=Left row=18`，且**没有** `row clicked` 行（stop_propagation 生效） |
| 点击行打印行号 | `.on_click(move \|_, _, _\| println!("[ui] row clicked side=... row={idx}"))` | 早期 selftest 日志出现过 `[ui] row clicked side=Left row=12`（当时 + 按钮尚未渲染被行接收） |
| 鼠标拖拽选择行范围并打印 | `.on_mouse_down(MouseButton::Left, ...)`, `.on_mouse_move(...)`（`ev.dragging()` = `pressed_button == Some(Left)`）, `.on_mouse_up(MouseButton::Left, ...)`；状态 `Selection { side, anchor, end }`；up 时打印 `[ui] selection range: side=Left rows 14..=16 (count=3)` | `--selftest`：drag 14→16 后回调打印 `selection range: ... 14..=16 (count=3)`，状态断言 PASS |
| `Alt-↓` / `Alt-↑` hunk 导航 | `HUNK_ROWS = [2, 9, 23, 48, 120, 500, 5000, 12345, 99500]`；action 里对两侧 `scroll_to_item_strict(row, ScrollStrategy::Top)` | `--selftest`：alt-down → hunk 0 row 2；alt-down → hunk 1 row 9；alt-up → hunk 0 row 2，全部 `handled=true` |
| 后台重任务 + 不阻塞 UI | `cx.spawn(async move \|this, cx\| { let (sum, d) = cx.background_spawn(async move { /* 50M sum */ }).await; this.update(cx, \|this, cx\| { ...; cx.notify(); }); }).detach()` | 日志 `compute=24~35ms total=... reached UI`，期间首帧/定时器正常；UI 头显示 `bg 50M sum = 10015811496901696 in 29 ms` |
| 定时器 | `cx.background_executor().timer(Duration::from_millis(150)).await` 循环 5 次，逐次 `this.update(...)` | 日志 `[timer] tick 1..5`，截图头 `timers=5/5` |
| scale factor + 首帧耗时 | 窗口创建时 `window.scale_factor()`；`window.on_next_frame` 回调里打印 `start.elapsed()`（`PROCESS_START` 在 `main` 第一行记录） | 日志：`scale_factor=1`、`first-frame ... elapsed=415.2~536.8ms from process start`（debug） |
| 程序化自测 | `--selftest`：`window.dispatch_keystroke(Keystroke::parse("alt-down")...)`、`window.dispatch_event(PlatformInput::{MouseMove,MouseDown,MouseUp,Scroll}(...))` 注入真实事件路径并断言 | 见 §5.2 全 PASS |
| 滚动压力模式 | `--stress`：`window.on_next_frame` 递归，每帧把两侧 `base_handle.set_offset` 前进 100 行（2200 px），记录帧间隔 5 s 后输出统计并 `cx.quit()` | 见 §5.3 |

### 3.1 截图看到的内容（精确描述）

**`spikes\gpui-validate\shot-default.png`**（1400×900 客户区，窗口外框 1416×939，96 DPI，`printwindow` 捕获）：

- 原生 Windows 11 标题栏，标题 `gpui-validate`，右上角最小化/最大化/关闭按钮。
- 顶栏：深色底（#1b1f27），白色粗体标题 `gpui-validate · AI Diff Workbench spike`；蓝色徽章 `SYNC: ON`；`scale=1.00`、`h_offset=0`、`top_row=0`、`hunk -/9`、`timers=5/5`、绿色 `bg 50M sum = 10015811496901696 in 29 ms`。
- 左右两个 pane 标题：`Original · left` / `Version A · right`，右侧灰字 `100,000 rows · Cascadia Mono 13px`。
- 行 1-37 可见：等宽 Cascadia Mono 渲染；行号列右对齐；行 2 左侧 `这里应该使用异步处理 ✅`（"应该" 黄色行内高亮），右侧 `这里已经使用异步处理 ✅ 🚀`（"已经" 绿色高亮，✅ 与 🚀 为彩色 emoji glyph）；行 3 Modified 琥珀色背景，`compute` vs `compute_async` 高亮；行 5 中文注释 `// 中文注释：读取配置文件并校验 ✅`；行 6-7 右侧绿色新增行（左栏对应行为空、行号 `·`），`fetch_remote` 深绿高亮；行 8 `let 状态 = 就绪; // 🚀 emoji in a context row`；行 10 左侧红色删除行（`legacy_call` 深红高亮），右栏空；行 11 琥珀色中等长度行在 pane 右边缘被精确裁剪；行 26/29/30/33 重复出现修改/新增/删除配色。
- 每个 pane 底部有 7px 高的水平滚动条轨道 + 蓝色滑块（近似指示，位于最左）。
- 底部状态栏快捷键提示。
- 像素级观察：字体抗锯齿正常（DirectWrite subpixel/grayscale），CJK 与拉丁字母基线对齐，emoji 为彩色（非单色）。无乱码、无豆腐块、无重叠。

**`spikes\gpui-validate\shot-longline.png`**（`--scroll-row 4990 --hscroll 9000`）：

- 顶栏 `top_row=4990`、`h_offset=9000`，水平滚动条滑块移动到约 37.5% 位置。
- 两侧行号 gutter 固定在左（4991..5027），行 5001（row 5000）显示 3060 字符长行的中段：`ijabcdefghij...TOKEN_NEAR_OFFSET_1200abcdefghij...`，`TOKEN_NEAR_OFFSET_1200` 黄色高亮在两栏同一水平位置；长行被 pane 右边界裁剪，不与另一栏重叠；行 4998 右侧绿色新增、行 5017 琥珀色修改、行 5024 红色删除仍按行背景着色。
- 注意：行 5020（line 5021）的中文注释因 `h_offset=9000` 被整体左移出可视区，故该行此时为空（符合"共享水平偏移"设计）。

---

## 4. 构建结果

### 4.1 Debug profile（opt-level: 本 crate 1，依赖 2；默认 debuginfo）

- **首次从零构建**：`10m 13.643s`，其中依赖全部编译成功，仅本 spike 因 3 个 API 错误失败：
  1. `error[E0599]: no method named 'is_zero' found for struct 'gpui::Pixels'` —— trait `IsZero` 未在作用域（0.3.0 中 `Pixels::is_zero()` 经 `gpui::IsZero` 提供；改用 `dx != px(0.)`）。
  2. `error[E0599]: no variant, associated function, or constant named 'Moving' found for enum 'TouchPhase'` ×2 —— 0.3.0 变体为 `TouchPhase::Moved`（`#[default]`）。
- 修复后增量重建：`9.13s`（`Finished dev profile [optimized + debuginfo]`），**0 warning**。
  因此 debug 从零到可运行二进制约 **10m 23s**（并行执行其他 spike 构建时；纯依赖阶段 10m13s）。
- Debug 二进制：`target/debug/gpui-validate.exe` = **16,655,360 bytes（约 15.9 MiB）**。
- 编译期 shader：`gpui_renderer_d3d11` build script 产出 **16 个 `.cso`（约 2.3 MB）** 并嵌入二进制（debug `/Od /Zi`）。
- 说明：Cargo 1.100 使用新的 build 布局，依赖 rlib/可执行 build script 位于 `target/debug/build/<pkg>/<hash>/out/`，最终可执行文件仍在 `target/debug/`。

### 4.2 Release profile（默认 `opt-level = 3`，无 debuginfo）

- **从零构建**：`Finished release profile [optimized] target(s) in 4m 42s`（`real 4m42.790s`，log 头 `Tue Dec 15 18:45:39 2026`，尾 `18:50:22`；期间的并行编译比 debug 少，且 release 无 debuginfo、依赖不再叠加 opt-level 2+debuginfo）。
- Release 二进制：`target/release/gpui-validate.exe` = **12,642,304 bytes（约 12.06 MiB）**。
- 编译期 shader：release 下同样用 `fxc.exe` 编译 16 个 `.cso`，因 `/O3` 体积合计仅 **101 KB**（debug 约 2.3 MB）。
- 0 warning；`stderr` 为空。

### 4.3 构建指标汇总

| 项目 | 结果 |
|---|---|
| 依赖编译 crates | 260（Windows target，unified lock 622 条） |
| Debug 从零构建 | 10m13.6s（含本 crate 首次 3 个错误）+ 9.3s 修复重建 |
| Debug 二进制 | 16,655,360 bytes |
| 编译 shader | 16 × `.cso`，debug 约 2.3 MB；使用 SDK 10.0.18362.0 `fxc.exe` |
| Release 从零构建 | 4m42.8s（`cargo build --release`） |
| Release 二进制 | 12,642,304 bytes（约 12.06 MiB）；release `.cso` 16 个共 101 KB |
| 警告 | 0（最终代码） |

---

## 5. 运行验证

### 5.1 默认运行（截图 + 日志）

`shot-default.stdout.txt` 关键行（pid 43940）：

```
[info] gpui-validate starting: pid=43940 ... at +0.0ms
[info] DirectWrite font families: 128 total; interesting: ["Cascadia Code", "Cascadia Mono", "Consolas", "Microsoft YaHei UI", "Segoe UI", "Segoe UI Emoji", "Segoe UI Historic", "Segoe UI Symbol", "Segoe UI Variable Display", "Segoe UI Variable Small", "Segoe UI Variable Text", "SimSun-ExtB", "SimSun-ExtG"]
[info] open_window: scale_factor=1 bounds=Bounds { origin: Point { x: 580px, y: 258px }, size: Size { 1400px × 900px } } at +483.2ms
[info] first render() at +512.2ms (scale_factor=1)
[bg] heavy task spawned (50M sum) at +536.2ms
[first-frame] callback after frame #1: elapsed=536.8ms from process start, scale_factor=1
[bg] heavy task done: sum=10015811496901696 compute=29.4ms total=29.5ms reached UI at +565.9ms
[timer] tick 1 fired at +700.7ms
...
[timer] tick 5 fired at +1322.1ms
```

- `stderr` 为空（无 GPUI/Win32 报错日志）。
- 捕获脚本 JSON：`window_found: true`, `title: "gpui-validate"`, `rect: "572,227 1416x939"`, `dpi: 96`, `capture_method: "printwindow"`, `seconds_to_window: 0.93`（第二次干净运行；第一次与多个并行构建同时进行时该外部计时为 7.31 s，说明 `seconds_to_window` 含 exe 加载/系统调度延迟，而程序内 `PROCESS_START` 从 `main` 起算）。
- 内部计时：`main` → 首次 `render()` ≈ 0.45-0.51 s；→ 首帧渲染完成回调 ≈ 0.42-0.57 s（debug，冷启动，多次运行范围 415-568 ms；release 见 §4/§5.4）。
- 后台 50M 累加在 debug（crate opt-level 1）下 compute 24~35 ms，`total` 26~36 ms；通过与首帧/定时器日志交错可见它运行在后台执行器且结果经 `WeakEntity::update` 回到实体并触发重绘。`Timer` tick 间隔实测 ~154-158 ms（请求 150 ms）。

> 说明：`on_next_frame` 回调在"当前帧渲染完成之后、present 之前"运行（`gpui-0.3.0/src/window.rs:3368-3369` 文档："Schedule the given closure to be run directly after the current frame is rendered"）。因此 `first-frame elapsed` 是"main 开始 → 第 1 帧场景绘制完成回调"的时间，不是 DWM 上屏时间；程序内部无法获取精确 present 时间戳。

### 5.2 `--selftest` 程序化事件注入（最终日志 `selftest5.log`，以下为节选，省略 bg/timer 与部分中间行）

```
[action] hunk index=0 row=2 (cursor=Some(0))          <- alt-down handled=true
[action] hunk index=1 row=9 (cursor=Some(1))          <- alt-down handled=true
[action] hunk index=0 row=2 (cursor=Some(0))          <- alt-up   handled=true
[action] ToggleSyncMode -> synced=false               <- ctrl-alt-s handled=true
[action] ToggleSyncMode -> synced=true                <- ctrl-alt-s handled=true
[ui] hover side=Left row=12
[selftest] hovered after MouseMove: Some((Left, 12))
[ui] mouse-down side=Left row=14
[ui] hover side=Left row=16
[ui] drag to side=Left row=16
[ui] selection range: side=Left rows 14..=16 (count=3)
[ui] hscroll side=Left h_offset=150.0                 <- horizontal wheel delta.x=-150
[ui] hscroll side=Left h_offset=270.0                 <- shift+wheel delta.y=-120
[selftest] stage 1: checking state after one rendered frame
[selftest] left_offset=(0.00,-264.00) right_offset=(0.00,-264.00) h_offset=270.00 sel=Some(Selection { side: Left, anchor: 14, end: 16 }) hovered=Some((Left, 23))
[selftest] sync check: PASS (left.y=-264.0, right.y=-264.0)
[selftest] vertical-only scroll check: PASS (expected -264.0 after hunk -44 + wheel -220; got left=-264.0 right=-264.0)
[selftest] hscroll check: PASS (h_offset=270.0)
[selftest] selection check: PASS (sel=Some(Selection { side: Left, anchor: 14, end: 16 }); expected displayed rows 14..=16 after hunk-row-2 offset)
[selftest] left.x=0.00 right.x=0.00 (must be 0; we render horizontal offset ourselves)
[ui] hover side=Left row=18
[selftest] stage 2: clicking hover '+' button; hovered=Some((Left, 18)) at y=207.0
[ui] mouse-down side=Left row=18
[ui] gutter + clicked side=Left row=18
[action] Quit at +561.0ms
[selftest] keystroke `ctrl-q` handled=true
[selftest] done
```

要点：
- 键盘绑定 + 焦点 + key context 全链路工作：`window.dispatch_keystroke` 返回 `true`，action 回调按预期修改状态 / 退出。
- 鼠标坐标解释：由于前一步 alt-up 已把列表滚到 row 2（offset −44 px），屏幕 y 对应 "row 10 的中心" 实际命中显示的第 12 行；因此选择范围为显示行 14..=16。这同时验证了滚动后 hit-test 与行内容的映射正确。
- 水平滚轮 `delta=(−150,0)` 只改 `h_offset`（150），不再被 GPUI 重映射成垂直滚动（修复前 `left.y = −414`，修复后 `−264 = −44 −220`）。
- Shift+滚轮 `delta=(0,−120), shift=true`：`h_offset` 150→270，垂直 offset 保持 −264（依赖内置监听器先于 `on_scroll` 执行的顺序并做补偿）。
- `+` 按钮仅在 hover 后的下一帧存在于 hit-test 树，故自测分成 stage1/stage2；点击命中的是 `+` 的 hitbox，`cx.stop_propagation()` 成功阻止了冒泡到行的 click 回调（日志中没有对应 `row clicked`）。
- 最终 `ctrl-q` 触发 `Quit` action → `cx.quit()`，进程以退出码 0 自行结束（没有残留 GUI 进程）。

已知 `--selftest` 的小细节：第一次运行（未加 `overflow.x=Scroll`）时，水平滚轮 `delta.x=−150` 被 GPUI 单轴重映射为垂直滚动，导致 `left.y=−414`；这既促成了修复，也作为 GPUI scroll 行为的文档化证据保留。

### 5.3 `--stress` 压力测试（debug profile，最终 `stress-debug.log`）

```
[stress] begin: 100 rows/frame for 5.0 s
[stress] frames=296 duration=5.004s avg_fps=59.2 mean_ms=16.90 p50_ms=16.63 p95_ms=17.88 p99_ms=33.82 min_ms=9.30 max_ms=40.65
[stress] done, quitting
```

- 模式：每帧两侧列表 offset 前进 100 行（2,200 px，约 2.7 屏），从 row 0 滚到 row ~29,600；每帧重新生成可见行（~37 行 ×2 栏）并做 StyledText 排版/绘制；计时为相邻 `on_next_frame` 回调间隔（即相邻两帧渲染完成的间隔）。
- debug 版以 60 Hz vsync 为上限稳定在 59.2 fps；p99 33.82 ms（偶发丢 1 帧，最大 40.65 ms），出现在 debug + 并行其他 investigator 构建的环境下。release 结果见 §5.4。

### 5.4 Release 运行

截图 `shot-release.png`（`printwindow` 捕获，与 debug 截图一致，顶栏显示 `bg 50M sum = ... in 24 ms`、`timers=5/5`）。`shot-release.stdout.txt`：

```
[info] open_window: scale_factor=1 bounds=Bounds { origin: Point { x: 580px, y: 258px }, size: Size { 1400px × 900px } } at +451.8ms
[info] first render() at +481.2ms (scale_factor=1)
[first-frame] callback after frame #1: elapsed=505.2ms from process start, scale_factor=1
[bg] heavy task spawned (50M sum) at +515.0ms
[bg] heavy task done: sum=10015811496901696 compute=24.3ms total=24.7ms reached UI at +539.9ms
[timer] tick 1..5 fired at +666.1ms .. +1280.5ms
```

- 捕获脚本：`window_found: true`, `seconds_to_window: 0.95`, `capture_method: "printwindow"`, `dpi: 96`。
- `selftest-release.log`：全部 checks `PASS`（sync / vertical-only / hscroll / selection；`gutter + clicked side=Left row=18`；`ctrl-q handled=true`；退出码 0；该次首帧回调 632.1 ms——单次冷启动波动）。
- `stress-release.log`（release `--stress`）：

```
[stress] frames=295 duration=5.013s avg_fps=58.9 mean_ms=16.99 p50_ms=16.67 p95_ms=18.16 p99_ms=36.77 min_ms=7.46 max_ms=51.80
```

  release 与 debug 基本一致（受 60 Hz vsync/DWM 限制；两侧列表每帧完全换行，瓶颈主要在 D3D11 绘制与 DirectWrite 文本 shaping，而两者依赖在 debug profile 中已用 opt-level 2 编译）。

---

## 6. GPUI 0.3.0 API Cheat Sheet（compile-verified）

> 以下片段全部来自本 spike 已编译通过的 `src/main.rs`（只有摘录与去噪，未改语义）。行号指向 gpui-0.3.0 源码，便于核对。**与旧 GPUI 文档/示例不同之处**逐条标注。

### 6.1 启动 + 打开窗口（必须同时依赖 `gpui` 与 `gpui_platform`）

```rust
use gpui::prelude::*;
use gpui::{
    App, Bounds, KeyBinding, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

fn main() {
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed) // 关最后一个窗口即退出；旧版默认行为不同
        .run(|cx: &mut App| {
            cx.bind_keys([
                KeyBinding::new("ctrl-q", Quit, Some("Workbench")),
                KeyBinding::new("ctrl-alt-s", ToggleSyncMode, Some("Workbench")),
                KeyBinding::new("alt-down", NextHunk, Some("Workbench")),
                KeyBinding::new("alt-up", PrevHunk, Some("Workbench")),
            ]);

            let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("gpui-validate".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let view = cx.new(|cx| WorkbenchView::new(cx, window, opts));
                    let weak = view.downgrade();
                    window.on_next_frame(move |window, cx| { /* 首帧渲染完成后回调 */ });
                    view
                },
            )
            .detach_and_log_err(cx); // 返回 Task<Result<WindowHandle<V>>>；必须 detach/await
            cx.activate(true);
        });
}
```

要点/差异：
- `gpui_platform::application()`（`gpui_platform-0.3.0/src/gpui_platform.rs:16`）替代旧示例里的 `Application::new()` / 平台手动初始化；`gpui` 不再内置 Windows 平台（`gpui-0.3.0/src/gpui.rs` 只导出 core）。
- `gpui::Application` builder：`.with_assets(...)`, `.with_http_client(...)`, `.with_quit_mode(QuitMode::{Default, LastWindowClosed, Explicit})`（`app.rs:296`），`.run(FnOnce(&mut App))`。
- `cx.open_window` 返回 `Task<anyhow::Result<WindowHandle<V>>>`（`app.rs:1768`），同步创建失败不会立刻 panic；示例统一 `.detach_and_log_err(cx)`。
- 窗口标题在 `WindowOptions.titlebar: Option<TitlebarOptions>` 的 `title` 字段（`platform.rs:3053`），**不是** `WindowOptions.title`。
- 窗口实际外框 1416×939（客户区 1400×900 + Win11 边框/标题栏）；`window.scale_factor()` 在 96 DPI 下为 1.0（`window.rs:3818`）。

### 6.2 Entity / Context / Render 视图

```rust
struct WorkbenchView {
    focus_handle: FocusHandle,
    count: u32,
    // ...
}

impl WorkbenchView {
    fn new(cx: &mut Context<Self>, window: &mut Window, opts: CliOptions) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx); // 构造函数里直接聚焦根元素
        Self { focus_handle, count: 0 }
    }
}

impl Render for WorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(format!("count={}", self.count))
    }
}
```

- 实体用 `cx.new(|cx| MyView::new(cx))` 创建（`AppContext::new`，`app.rs:3633` 附近）；构造闭包签名 `FnOnce(&mut Context<T>) -> T`。
- 状态变更后调用 `cx.notify()` 触发重绘（`app/context.rs:216`）；`Context<T>` 通过 `Deref` 可当 `&App`/`&mut App` 使用。
- 视图内访问自身状态的事件回调有两种写法：
  - `cx.listener(Self::method)`：方法签名 `fn(&mut Self, &EventOrAction, &mut Window, &mut Context<Self>)`（用于 action / on_scroll / on_click 等不需要捕获每项参数的场景）。
  - 每行动态参数：`let weak = cx.weak_entity();` + 在闭包里 `weak.update(cx, |this, cx| this.handle(...))`（`WeakEntity::update` 返回 `Result`；`read_with` 返回 `Result<R>`）。`cx.listener` 只能捕获 `Self` 方法本身，不能捕获 `idx`。

### 6.3 div / flex 布局与样式

```rust
div()
    .id("root")                 // 交互/有状态元素必须 .id(...)（见 6.7 差异）
    .size_full()
    .flex()
    .flex_col()
    .bg(rgb(0x0d0f13))
    .text_color(rgb(0xe6e8ee))
    .font_family("Segoe UI")
    .key_context("Workbench")
    .track_focus(&self.focus_handle)
    .on_action(cx.listener(Self::on_quit))
    .child(header)
    .child(
        div()
            .flex_1().min_h(px(0.)).min_w(px(0.))   // flex 子项收缩；避免内容撑破
            .flex().flex_row().items_center().justify_between()
            .gap(px(18.)).px(px(12.)).py(px(2.))
            .h(px(22.)).w_full().overflow_hidden()
            .border_1().border_b_1().border_r_1().border_t_1()
            .border_color(rgb(0x2a2f3a))
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x60a5fa)))
            .when(cond, |this| this.child("conditional")) // FluentBuilder（prelude）
            .child("text or element"),
    )
```

- 颜色：`rgb(0xRRGGBB) -> Rgba`（`.bg(rgb(...))`、`.text_color(rgb(...))` 均直接接收 `Rgba`）；转 `Hsla` 用 `.into()`。
- 单位 helper：`px(f32)`、`rems(f32)`、`relative(f32)`；`.size(px(16.))`、`.h(px(...))`、`.w(px(...))`、`.min_w(px(0.))`、`.line_height(px(22.))`、`.text_size(px(13.))`。
- 文本：`.font_family("Cascadia Mono")` / `.font(font("Cascadia Mono"))`、`.font_weight(FontWeight::BOLD)`、`.text_color(...)`、`.whitespace_nowrap()`；文本样式从父 div 向下继承给文本 child（`StyledText` 排版时读取 `window.text_style()`）。
- `.child(...)` 在 0.3.0 是**按值消费** `fn child(mut self, child: impl IntoElement) -> Self`（`element.rs:198`）；`String`/`SharedString`/`&str`/`Element` 均可作 child。`div()` 未 `id` 时是 `Div`；`.id(...)` 转为 `Stateful<Div>`，两者都实现 `Styled`/`ParentElement`/`InteractiveElement`。
- `.hover(|style| style.bg(...))` 可用在 `Stateful<Div>`（本 spike 的 `+` 按钮）；行级 hover 状态用 `.on_hover` 显式记录（因为还要渲染 `+` 按钮）。
- 边框速率：`border_1()`, `border_b_1()`, `border_r_1()`, `border_t_1()`, `border_color(...)`；`overflow_hidden()`；`cursor_pointer()`；`flex_1()`, `flex_none()`, `flex_shrink_0()`。

### 6.4 `uniform_list` + 滚动句柄

```rust
let left_scroll = UniformListScrollHandle::new();

// 在 Render::render 中：
let proc_left = cx.processor(
    move |this: &mut Self, range: std::ops::Range<usize>, _window: &mut Window, cx: &mut Context<Self>| {
        range.map(|idx| {
            Self::render_row(Side::Left, idx, &this.left_rows[idx], /* ... */).into_any_element()
        }).collect::<Vec<_>>()
    },
);

let mut left_list = uniform_list("left-list", ROW_COUNT, proc_left)
    .track_scroll(&self.left_scroll)
    .size_full();
// UniformList 没有公开的 overflow_x_scroll() 链式方法（见差异）；直接改 style：
left_list.style().overflow.x = Some(Overflow::Scroll);
let left_list = left_list.on_scroll(cx.listener(Self::on_left_scroll));

// 初始/程序化定位：
handle.scroll_to_item_strict(4990, ScrollStrategy::Top);
// 其他策略：ScrollStrategy::{Top, Center, Bottom, Nearest}
```

- 签名（`elements/uniform_list.rs:22`）：`uniform_list(id: impl Into<ElementId>, item_count: usize, f: impl 'static + Fn(Range<usize>, &mut Window, &mut App) -> Vec<R>) -> UniformList where R: IntoElement`。
- 常用链式：`.track_scroll(&UniformListScrollHandle)`、`.size_full()`、`.h_full()`、`.w_full()`、`.with_width_from_item(Some(ix))`、`.with_sizing_behavior(...)`、`.with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::{FitList, Unconstrained})`、`.with_decoration(...)`、`.y_flipped(bool)`。
- `UniformList` 实现 `InteractiveElement`（`uniform_list.rs:710`）与 `Styled`（`:257`），所以 `.on_scroll(...)`、`.id` 不适用（`id` 在 `InteractiveElement` 上，但 `UniformList` 的 `on_scroll` 可用；`InteractiveElement::on_scroll` 返回 `Self`）。
- `UniformListScrollHandle.0` 是 `Rc<RefCell<UniformListScrollState>>`（**字段公开**，`uniform_list.rs:80`），`UniformListScrollState { base_handle: ScrollHandle, deferred_scroll_to_item, last_item_size, y_flipped }` 字段公开（`:115`）。
- 行高由第 0 项（或 `with_width_from_item` 指定项）测量，所有行必须等高；本 spike 每行 `.h(px(22.))`。
- `scroll_to_item_strict(ix, Top)` 的定位在下一帧 prepaint 生效（deferred）；`scroll_to_item` 是非严格版本（已可见则不动）。`scroll_to_bottom()`、`is_scrollable()`、`is_scrolled_to_end()` 也在 `UniformListScrollHandle` 上。

### 6.5 读取 / 设置滚动 offset（同步滚动）

```rust
// 读取：
let off: Point<Pixels> = handle.0.borrow().base_handle.offset();       // 负数表示向下/右滚
let max: Point<Pixels> = handle.0.borrow().base_handle.max_offset();

// 写入（下一帧 prepaint 使用新值；不自动 notify）：
let base = handle.0.borrow().base_handle.clone(); // ScrollHandle: Clone（内部 Rc）
base.set_offset(point(px(0.), px(-44.)));         // 注意先释放 RefCell borrow
```

`ScrollHandle`（`elements/div.rs:4377`）：`offset() -> Point<Pixels>`（`:4392`）、`max_offset()`、`set_offset(Point<Pixels>)`（`:4528`）、`scroll_to_item(ix)`、`scroll_to_top_of_item(ix)`、`scroll_to_bottom()`、`bounds()`、`top_item()`、`bottom_item()`。`UniformList` 与 `ScrollHandle` 共享同一 `Rc<RefCell<Point<Pixels>>>`。

同步模式（已编译+实测）：

```rust
fn on_left_scroll(&mut self, event: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
    self.handle_scroll(Side::Left, event, cx);
}
fn handle_scroll(&mut self, side: Side, event: &ScrollEvent, cx: &mut Context<Self>) {
    let delta = event.delta.pixel_delta(px(ROW_HEIGHT)); // ScrollDelta::{Pixels, Lines} -> pixels
    // ... 处理 h_offset ...
    if self.synced {
        self.pending_sync_from = Some(side); // 真正的同步放在下一帧 render 开头
    }
    cx.notify();
}
fn apply_sync(&mut self) { // 在 Render::render 最开始调用
    if !self.synced { return; }
    let Some(src_side) = self.pending_sync_from.take() else { return; };
    let offset = match src_side {
        Side::Left => self.left_scroll.0.borrow().base_handle.offset(),
        Side::Right => self.right_scroll.0.borrow().base_handle.offset(),
    };
    let dst = match src_side {
        Side::Left => self.right_scroll.0.borrow().base_handle.clone(),
        Side::Right => self.left_scroll.0.borrow().base_handle.clone(),
    };
    dst.set_offset(point(offset.x, offset.y));
}
```

**重要陷阱（实测）**：`on_scroll` 回调与 GPUI 内置的 `paint_scroll_listener` 的先后顺序不是"先回调后滚动"：在 0.3.0 中，`paint_mouse_listeners`（注册用户的 `on_scroll`）在 `paint_scroll_listener`（内置滚动）**之前**注册（`elements/div.rs:2703` vs `:2709`），而 bubble 阶段按注册逆序遍历（`window.rs:6977`），所以**内置滚动先执行，`on_scroll` 后执行**。因此在 `on_scroll` 里直接读"源 offset"可能已经更新（当前实现可用），但为了不依赖这一顺序，本 spike 把同步延迟到下一次 `render()` 开头，此时所有监听器都已执行完。

### 6.6 文本与行内高亮

```rust
let styled = StyledText::new(row.text.clone()).with_highlights(row.highlights.clone());
// row.highlights: Vec<(Range<usize>, HighlightStyle)>，Range 是 UTF-8 字节范围！
let code_inner = div()
    .flex_none()
    .flex().flex_row().items_center()
    .ml(px(-h_offset))            // 共享水平偏移：负 margin 平移
    .whitespace_nowrap()
    .font_family("Cascadia Mono")
    .text_size(px(13.))
    .line_height(px(22.))
    .text_color(rgb(0xd2d6dc))
    .child(styled);

fn hl_bg(hex: u32) -> HighlightStyle {
    HighlightStyle { background_color: Some(rgb(hex).into()), ..Default::default() }
}
```

- `StyledText::new(...)`（`elements/text.rs:367`）实现 `Element`（可作为 child）；`with_highlights(impl IntoIterator<Item=(Range<usize>, HighlightStyle)>)`（`:409`）在 layout 时基于父级 `TextStyle`（`window.text_style()`）生成 `TextRun`。**范围必须是 UTF-8 字符边界、按 start 升序且不重叠**（`compute_runs` 会顺序遍历并补齐 gap；`debug_assert` 检查字符边界）。
- 也可以 `with_runs(Vec<TextRun>)` 或 `with_default_highlights(&TextStyle, highlights)`；三者互斥（`with_runs` 与 `with_highlights` 的 debug_assert）。
- `TextRun { len(bytes), font: Font, color: Hsla, background_color: Option<Hsla>, underline, strikethrough }`（`text_system.rs:1186`）；`Font { family, features, fallbacks, weight, style }`，`gpui::font("Cascadia Mono")` 构造（`:1270`）。
- `HighlightStyle`（`style.rs:580`）：`color`, `font_weight`, `font_style`, `background_color`, `underline`, `strikethrough`, `fade_out`；实现了 `From<Hsla>`、`From<FontWeight>`、`From<TextStyle>`。
- `StyledText` **没有内置文本选择/复制/点击命中**（需用 `TextLayout::index_for_position` / `position_for_index` 或 gpui-kit 的 selection layer 自行实现；本 spike 未做字符级选择）。
- CJK/emoji 无需手动加载 fallback 字体；如要指定额外 fallback，可用 `Font { fallbacks: Some(FontFallbacks::from_fonts(vec!["Segoe UI Emoji".into()])) }`。

### 6.7 鼠标事件（hover / click / down / move / up）与事件注入

```rust
let row = div()
    .id(("left-row", idx)) // .id 必需：交互元素必须有唯一 ID 才有 hitbox/state
    .w_full().h(px(ROW_HEIGHT))
    .flex().flex_row().items_center().overflow_hidden()
    .bg(bg)
    .on_hover(move |hovered: &bool, _window: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |this, cx| this.on_row_hover(side, idx, *hovered, cx));
    })
    .on_click(move |_ev: &ClickEvent, _window: &mut Window, _cx: &mut App| {
        println!("[ui] row clicked side={} row={idx}", side.name());
    })
    .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _w: &mut Window, cx: &mut App| {
        if ev.button == MouseButton::Left { /* weak.update(...) */ }
    })
    .on_mouse_move(move |ev: &MouseMoveEvent, _w: &mut Window, cx: &mut App| {
        if ev.dragging() { /* ev.pressed_button == Some(MouseButton::Left) */ }
    })
    .on_mouse_up(MouseButton::Left, move |ev: &MouseUpEvent, _w: &mut Window, cx: &mut App| {
        if ev.button == MouseButton::Left { /* weak.update(...) */ }
    });
```

事件结构（`interactive.rs`）：`MouseDownEvent { button: MouseButton, position: Point<Pixels>, modifiers: Modifiers, click_count, first_mouse }`（`:148`）；`MouseUpEvent { button, position, modifiers, click_count }`（`:185`）；`MouseMoveEvent { position, pressed_button: Option<MouseButton>, modifiers }` + `.dragging()`（`:494`）；`ClickEvent` 无公开位置字段（点击用 `.on_click`）；`ScrollEvent { position, delta: ScrollDelta, modifiers, touch_phase: TouchPhase, source: ScrollSource }`（`:522`）。

- `on_click` / `on_mouse_down` / `on_mouse_up` / `on_mouse_move` / `on_hover` 在 `StatefulInteractiveElement` 上（`div.rs:1352` 起）；`on_hover` 回调参数是 `&bool`。
- 阻止冒泡：在回调里 `cx.stop_propagation()`（`App::stop_propagation`，`app.rs:3034`；例：`+` 按钮的 `on_click`）。实测可阻止行的 `on_click`。
- 事件回调签名是 `Fn(&E, &mut Window, &mut App)`；若用 `cx.listener` 则是 `Fn(&mut Self, &E, &mut Window, &mut Context<Self>)`。
- **事件注入测试**（`--selftest` 使用，均为公开 API）：
  ```rust
  let handled: bool = window.dispatch_keystroke(Keystroke::parse("alt-down").unwrap(), cx);
  let _ = window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
      position: point(px(300.), px(295.)), pressed_button: None, modifiers: Modifiers::default(),
  }), cx);
  let _ = window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
      button: MouseButton::Left, position: pos, modifiers: Modifiers::default(),
      click_count: 1, first_mouse: false,
  }), cx);
  let _ = window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
      button: MouseButton::Left, position: pos, modifiers: Modifiers::default(), click_count: 1,
  }), cx);
  let _ = window.dispatch_event(PlatformInput::Scroll(ScrollEvent {
      position: point(px(300.), px(295.)),
      delta: ScrollDelta::Pixels(point(px(-150.), px(0.))),
      modifiers: Modifiers { shift: true, ..Default::default() },
      touch_phase: TouchPhase::Moved,   // 注意：不是旧的 Moving
      source: ScrollSource::Pointer,    // Default
  }), cx);
  ```
  `window.dispatch_event`（`window.rs:6605`）与 `window.dispatch_keystroke`（`:6563`）在非 test feature 下也是 public；鼠标坐标是窗口客户区坐标（左上 (0,0)）。`TouchPhase::Moved` 为 `#[default]`，可直接 `TouchPhase::default()`。

### 6.8 Actions + key bindings + focus

```rust
actions!(workbench, [Quit, ToggleSyncMode, NextHunk, PrevHunk]);

cx.bind_keys([
    KeyBinding::new("ctrl-q", Quit, Some("Workbench")),
    KeyBinding::new("ctrl-alt-s", ToggleSyncMode, Some("Workbench")),
    KeyBinding::new("alt-down", NextHunk, Some("Workbench")),
    KeyBinding::new("alt-up", PrevHunk, Some("Workbench")),
]);

impl WorkbenchView {
    fn on_quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        cx.quit(); // App::quit(&self) -> platform.quit()
    }
    fn on_toggle_sync(&mut self, _: &ToggleSyncMode, _window: &mut Window, cx: &mut Context<Self>) {
        self.synced = !self.synced;
        cx.notify();
    }
}
// render 根元素：
div()
    .key_context("Workbench")              // 与 KeyBinding::new(..., Some("Workbench")) 匹配
    .track_focus(&self.focus_handle)       // 根元素可聚焦（FocusHandle）
    .on_action(cx.listener(Self::on_quit))
    .on_action(cx.listener(Self::on_toggle_sync))
    .on_action(cx.listener(Self::on_next_hunk))
    .on_action(cx.listener(Self::on_prev_hunk))
```

- `actions!(namespace, [A, B])` 生成实现 `Action` 的单元结构；`#[derive(Action)]` + `#[action(namespace = ..., no_json)]` 也可（复杂 action 需要 serde/schemars derive，见 `gpui/docs/key_dispatch.md`）。
- 焦点：构造时 `let focus_handle = cx.focus_handle(); focus_handle.focus(window, cx);`。`Focusable` trait 仅在需要 `cx.focus_view(&entity, window)` 时实现（`fn focus_handle(&self, cx: &App) -> FocusHandle`）。
- 绑定可带 context（`Some("Workbench")`）或全局（`None`）；context 必须出现在焦点元素的祖先链的 `.key_context(...)` 上。本 spike 验证所有绑定均被触发（`dispatch_keystroke` 返回 true）。
- 关闭窗口：`window.remove_window()`（`window.rs:3039`）；`cx.on_window_closed(|cx, _| ...)` 注册回调（`app.rs:3132`）。`QuitMode::LastWindowClosed` 下关最后一个窗口自动退出。
- 快捷键字符串：`"ctrl-q"`, `"ctrl-alt-s"`, `"alt-down"`, `"alt-up"` 解析正确（Windows 上 `secondary-` 等同 ctrl）。

### 6.9 后台执行器、定时器、回传 Entity

```rust
fn spawn_background_tasks(&mut self, cx: &mut Context<Self>) {
    cx.spawn(async move |this, cx| { // 前台 executor（主线程），weak entity + AsyncApp
        let started = Instant::now();
        let (sum, compute_elapsed) = cx
            .background_spawn(async move { // 后台线程池；Future: Send + 'static，R: Send
                let t0 = Instant::now();
                let mut sum: u64 = 0;
                for i in 1..=50_000_000u64 {
                    sum = sum.wrapping_add(std::hint::black_box(i ^ (i << 3)));
                }
                (sum, t0.elapsed())
            })
            .await; // Task<R>: Future<Output = R>
        println!("[bg] done sum={sum} compute={:.1}ms", compute_elapsed.as_secs_f64() * 1000.0);
        let _ = this.update(cx, |this, cx| { // WeakEntity::update(&mut AsyncApp, ...)
            this.bg_status = format!("bg 50M sum = {sum}");
            cx.notify(); // 通知视图重绘
        });
    }).detach(); // 返回的 Task 必须持有或 detach；drop 会取消

    cx.spawn(async move |this, cx| {
        for tick in 1..=5u32 {
            cx.background_executor()
                .timer(Duration::from_millis(150)) // BackgroundExecutor::timer -> Task<()>, await 即可
                .await;
            let _ = this.update(cx, |this, cx| { this.timer_ticks = tick; cx.notify(); });
        }
    }).detach();
}
```

- `cx.background_spawn` 是 `AppContext` trait 方法（`app/context.rs:831`；`AsyncApp` 实现于 `app/async_context.rs:131`），需要 `use gpui::prelude::*`（prelude 导出 `AppContext as _`、`TaskExt as _`）。
- `Context::spawn` 闭包签名：`AsyncFnOnce(WeakEntity<T>, &mut AsyncApp) -> R`（`app/context.rs:225`）；`App::spawn` 则是 `AsyncFnOnce(&mut AsyncApp) -> R`。
- `BackgroundExecutor`（`executor.rs`）：`.spawn(future)`（`:120`）、`.spawn_with_priority`、`.timer(Duration) -> Task<()>`（`:200`）、`.now() -> Instant`（使用 GPUI 时钟，测试可 fake）。`Task` 来自 `gpui_scheduler`，`impl Future`（`gpui_scheduler/src/executor.rs:749`）。
- 实测：50M 累加 compute 24~35 ms（debug/crate opt-level 1），UI 无阻塞；`WeakEntity::update` 在任务结束后成功回到实体并触发重绘。取消任务 = drop Task（`detach` 表示不取消）。

### 6.10 首帧、scale factor、其他窗口 API

```rust
let start = *PROCESS_START.get_or_init(Instant::now); // main 入口记录
let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
cx.open_window(WindowOptions { titlebar: Some(...), window_bounds: Some(...), ..Default::default() },
    move |window, cx| {
        println!("scale_factor={} bounds={:?}", window.scale_factor(), window.bounds());
        let view = cx.new(|cx| WorkbenchView::new(cx, window, opts));
        window.on_next_frame(move |window, cx| {
            // 第 1 帧渲染完成之后回调（present 之前）
            println!("first-frame elapsed={:.1}ms", start.elapsed().as_secs_f64() * 1000.0);
            // 可在这里 dispatch_keystroke / dispatch_event / 启动 stress
        });
        view
    })
```

- `window.scale_factor() -> f32`（`window.rs:3818`）、`window.bounds() -> Bounds<Pixels>`（`:3541`）、`window.viewport_size()`（`:3618`）、`window.on_next_frame(FnOnce(&mut Window, &mut App))`（`:3369`）、`window.request_animation_frame()`（`:3389`）、`window.remove_window()`（`:3039`）、`window.dispatch_action(Box<dyn Action>, cx)`（`:3208`）、`window.dispatch_keystroke(Keystroke, cx) -> bool`（`:6563`）、`window.dispatch_event(PlatformInput, cx)`（`:6605`）。
- 多显示器 DPI 变化：`cx.observe_window_bounds` / `cx.observe_window_display` / `cx.on_window_closed` 可用（`app/context.rs:397,458`）；本机只验证了单屏 96 DPI（scale 1.0），未验证跨屏 DPI 切换（见未验证项）。
- 没有公开的"每帧前"钩子；逐帧驱动用 `window.on_next_frame` 递归（本 spike stress 模式）或 `AnimationExt`/`request_animation_frame`。

---

## 7. GPUI Kit 1.0.0 评估（源码审读，未在本 spike 编译）

### 7.1 版本与结构

- `e:\codex_ws\_upstream\gpui-kit` @ `a7abe7b`，包版本 1.0.0，Apache-2.0（Longbridge）；`crates/kit` 聚合 `gpui-base`（无样式行为/基础设施）+ `gpui-component`（75+ 样式组件）+ `gpui-kit-assets`。
- `crates/kit/Cargo.toml` 的 `[features] default = ["gpui-pre", "component", "assets", "x11", "web-threads"]`；`gpui-pre` 即官方 `gpui 0.3.0` + `gpui_platform 0.3.0`（features `font-kit, wayland, runtime_shaders`）。也支持 `gpui-fast` 引擎（另一套 `gpui-fast 0.1.23` crate）通过关闭默认 features + 打开 `gpui-fast` 切换；本项目若只用官方 GPUI 应保持默认。
- `x11` / `web-threads` 在 Windows 上是空操作（只映射到 `gpui_platform?/x11`、`gpui_platform?/multithreaded`）。语法高亮可选 `syntect` / `tree-sitter` feature（`crates/component/Cargo.toml`）。

### 7.2 高价值发现：`gpui_kit::component::diff`（11,159 行，无 feature 门槛）

`crates/component/src/lib.rs:48 pub mod diff;` —— 一个**只读、虚拟化、带主题的 patch 展示面**，几乎覆盖本项目 Diff Viewer 的核心交互：

- 文档（`crates/component/src/diff/mod.rs:1`）："Readonly, virtualized patch display inspired by Diffs from Pierre. Parse an externally supplied patch into `DiffFile`s, retain one `DiffState` for all of them in the owner, and build `Diff` during rendering."
- `DiffMode::{Split, Unified}`（`:103`；默认 Unified，本产品默认 Split）；Split 的 `split_ratio` 可调，文档注明两栏 "scrolls horizontally together"（`:351-356`）。
- 行号、hunk 分隔符（`DiffHunkSeparator::{Metadata, LineInfo, Simple}`）、变更指示（`DiffChangeIndicator::{Signs, Bars, None}`）、hover 高亮（`DiffHoverHighlight::{None, Line, LineNumber, Both}`）、行背景色、soft_wrap、水平滚动条模式、sticky file header。
- 行内 diff：`similar` crate，`DiffInlineUnit::{Word, Character}`（`presentation.rs`），可设 `inline_max_line_length`、相似度阈值 0.25 以下整行高亮；语法高亮通过 `DiffState::with_syntax_highlighter` 注入回调（`&str language, &str line -> Vec<(Range<usize>, HighlightStyle)>`），或打开 `syntect`/`tree-sitter` feature 内置。
- 后台准备：`presentation.rs` 注释明确 "Presentation prepared on a background thread: syntax captures ... inline changes between paired lines"。
- 批注/标记扩展点：`DiffAnnotation::line/file`（稳定 ID + path + line position，独立于折叠）、`on_add_annotation: Option<Rc<dyn Fn(&DiffLineRange, &mut Window, &mut App)>>`（范围选择后回调）、`on_line_click/hover`、`on_text_click/hover`、`DiffGutterMarker`、`DiffSpanHighlight`、`DiffDecoration`、`AnnotationRenderer` 等，用来挂接右侧 Review Panel 与行级 `+` 入口。
- 导航与选择：`DiffState::next_change/previous_change`、`scroll_to_line`、`selected_lines/selected_text`、`DiffEvent::{Scrolled, ...}`；内置键盘绑定（`mod.rs:66-96`：up/down/left/right/pageup/pagedown/home/end/shift-up/down/ctrl-c/ctrl-a，key context `"Diff"`）。
- 长行横向滚动实现（`mod.rs:661-830`）：单个外层 `div#diff-horizontal`（`overflow_x_hidden()` + `.track_scroll(&horizontal)`）+ 内层 `list(scrollbar, ...).w(content_width)`；Split 模式整行同时渲染两栏，`split_offset` 让左栏在水平滚动时保持占位；用 `gpui_base::ScrollBounce` 与 `ScrollableMask::new(Axis::Horizontal, &horizontal)` 处理滚轮输入（注释明确提到规避 GPUI 的 "single-axis wheel remapping"）。`measure_code_width` 用窗口文本系统测量最长行宽度（`content_width`）。**这比本 spike 的每行 `ml(-h_offset)` 更完整，可作为正式 UI 的实现蓝本或直接复用。**
- 冲突解决：`diff/conflict.rs` 提供 `DiffConflict`/`DiffConflictResolution`（合并冲突块展示与选择）。

**复用建议**：若后续 `gpui-kit 1.0.0` 在本机 Windows 编译通过，Diff 面板的默认实现可直接依赖 `gpui_kit::component::diff::{Diff, DiffState, DiffFile, ...}`；但必须注意：
1. 它消费的是 **patch 文本 / `DiffFile`**（由组件内含的 `parser.rs` 解析），而 spec §13 要求业务 `DiffFile/DiffHunk/DiffLine` 模型独立、`imara-diff` 内部结构不得暴露给 GUI。应让 `diff-engine` 用 `imara-diff` 产出统一业务模型，再转换为 gpui-kit 的 `DiffFile`（或为自研双层 viewer 提供数据源），不要让 UI 组件反向定义领域模型。
2. gpui-kit 1.0.0 依赖体量很大（75+ 组件、i18n、assets 等；`crates/component` 与 `crates/base` 还有 tree-sitter/syntect 可选依赖）。若只需 Diff 组件，仍需引入 GPUI Kit 全家桶（`gpui-kit` 一个依赖、内部传递；暂未验证是否可单独只依赖 component 且默认 features 关闭）。编译时间/二进制大小/许可证审查需在 Phase 0 后续实测。
3. gpui-kit 1.0.0 的 diff 组件是在官方 gpui 0.3.0 上开发的（`Cargo.lock` 锁定 0.3.0），与本 spike 验证的底座一致；但 gpui-kit 自身是否能在 Windows + MSVC 14.52 / SDK 18362 上无修改构建，**本 spike 未验证**（其他 investigator 若已验证请以其结论为准）。

### 7.3 参考项目对照（仅 Cargo.toml/源码读取）

- **Lenz**（`e:\codex_ws\_upstream\lenz`）：使用 **git 依赖** `gpui = { git = "https://github.com/zed-industries/zed", tag = "v1.29.2" }` + `gpui_platform`（同 tag），不是 crates.io 0.3.0；且自带 `crates/gpui`（scroll/tree 等封装）与 `vendor/gpui_linux`。其 UI 代码与 API 用法不能直接搬到 crates.io 0.3.0，需要按版本适配；参考其双栏 Diff 交互与组件划分即可（另有 investigator 负责 Lenz 细节）。
- **diffie-rs**（`e:\codex_ws\_upstream\diffie-rs`）：依赖 `gpui-kit = "=0.9.1"`（较老 GPUI API）+ `[patch.crates-io]` 指向作者 fork 分支 `sassman/gpui-kit#diff-conflict-resolv2`，`features = ["syntect"]`，`profile.dev` 同样设置 `opt-level = 1` 与依赖 opt-level 2。其 diff/annotation UI 代码基于 gpui-kit 0.9.x（GPUI 快照不同），迁移到 gpui-kit 1.0.0 + gpui 0.3.0 需要 API 适配，不能直接粘贴。
- **imara-diff / similar**：本 spike 未触及（由其他 investigator 验证）；gpui-kit Diff 源码使用 `similar` 做 word/char inline diff，与 spec 技术栈一致。

---

## 8. 限制、风险与缓解

| 风险/限制 | 严重度 | 说明/证据 | 缓解 |
|---|---|---|---|
| **最终验证缺口：gpui-kit 1.0.0 未在本机编译** | 中 | 本 spike 只验证了 gpui/gpui_platform 0.3.0；gpui-kit 1.0.0 依赖（component/base/assets 等）可能遇到自身编译/API/feature 问题 | Phase 0 紧跟一次 `gpui-kit 1.0.0` 最小 Windows 构建（`cargo build` + 打开窗口），验证后再决定直接复用其 Diff 组件还是仅用其基础组件/自研 viewer |
| **GPUI pre-1.0 API 不稳定** | 高 | 0.3.0 已有明显变更：`gpui`/`gpui_platform` 拆分、`TouchPhase::Moved`、`IsZero` 需 import、`overflow_x_scroll` 仅 Stateful、`Popup`/`WindowOptions` 字段变化；任何小版本升级都可能破坏代码 | 精确 pin `=0.3.0`（与 gpui-kit 1.0.0 对齐），锁定 Cargo.lock，升级时以编译+截图回归；业务层不依赖 GPUI（spec §12 已要求） |
| **水平滚动实现依赖细节** | 中 | 0.3.0 中 `uniform_list` 无内置"固定 gutter + 长行横向滚动"；本 spike 依赖 `style().overflow.x = Scroll` 禁掉轴重映射 + 每帧归零 list x offset + `on_scroll`/内置滚动的执行顺序补偿 Shift+wheel | 正式实现参考 gpui-kit Diff 的"外层水平 ScrollHandle + 宽 strip + ScrollableMask"方案；若保留本方案，把补偿逻辑封装并加 selftest；升级 GPUI 后重跑 `--selftest` |
| **拖拽选择仅覆盖当前已渲染行** | 中 | 行级 `on_mouse_move/up` 只在该行 hitbox 上触发；拖出可视区/跨滚动不会自动扩展（无自动滚动） | 参考 gpui-kit `SelectionLayer`：在 pane 容器/根节点捕获全局 mouse move/up，用滚动 offset + 坐标换算行号，并支持边缘自动滚动 |
| **`uniform_list` 仅支持等高行** | 低 | 所有行必须等高（本产品代码行固定行高满足）；行内批注卡片/折叠块等变高内容不能直接混排 | 需要变高行时改用 `gpui::list` + `ListState`（`elements/list.rs`，gpui-kit Diff 即用此）或分层 overlay |
| **3000+ 字符长行的单行 shaping 成本** | 低 | 长行每帧重新 `StyledText` 排版（Windows DirectWrite 一次成行）；本 spike 压力测试包含长行且 60 fps 稳定；>10k 字符行可能明显变慢 | 对超长行截断/分段虚拟化、syntax highlight 跳过长行（gpui-kit 有 `syntax_max_line_length`/`inline_max_line_length` 保护）、按行缓存 layout |
| **没有内置文本选择/复制/查找** | 低 | `StyledText` 只是绘制；本 spike 未实现字符级选择与 Ctrl-F 查找 | 后续在 `ui-diff` 基于 `TextLayout::index_for_position`/`position_for_index` 自建选区，或复用 gpui-kit Diff 的 `SelectionLayer` + `diff/selection.rs` |
| **On_next_frame 不是 present 时间** | 低 | 首帧耗时是"绘制完成"时间；DWM 上屏不可见；外部队列/启动延迟另计（首次 capture 7.3s vs 干净 0.93s） | 性能基准统一用可重复的 `--stress` 帧间隔统计 + 进程内部 elapsed；release 下单独记录 |
| **单屏 96 DPI 未验证高 DPI/多屏** | 低 | 本机主屏 scale=1.0（程序输出 `scale=1.00`，capture DPI=96）；GPUI 有 `scale_factor`/`observe_window_display`，但未实测 150%/200% 或跨屏拖动 | 在 125%/150% 缩放或多屏环境跑一次截图；布局全部用逻辑 px，避免硬编码像素宽度 |
| **DirectComposition/老驱动兼容** | 低 | 本机通过；GPUI 提供 `GPUI_DISABLE_DIRECT_COMPOSITION=1` 回退，要求 D3D11 FL10.1；VM/RDP 环境可能不同 | 发布前在目标客户机（含远程桌面/核显）做 GPU 兼容冒烟；保留环境变量开关与错误日志 |
| **gpui-kit 1.0.0 体量与构建时间** | 中 | 260 crates / 10分钟 debug 只是 gpui+platform；gpui-kit component/base 很可能更多（i18n、图标、编辑器等），Windows 上首次编译可能 15-30 分钟 | 评估 CI 缓存（rsproxy + target cache）、拆分 workspace 避免全量重编；必要时只依赖 `gpui-component` 子 crate 而非聚合 crate（需验证 feature 组合） |
| **许可证合规** | 低 | 核心 GPUI/GPUI Kit 均 Apache-2.0；但 gpui-kit 内嵌的 syntect/字体/图标资源（如 `gpui-kit-assets`）可能有第三方许可 | 发布前汇总依赖 license（cargo-about/cargo-deny）；保留 LICENSE/NOTICE；若引用 gpui-kit assets 检查其自带 license 文件与图标来源 |
| **Windows 11 独占假设** | 低 | GPUI 本身跨平台；我们的产品只面向 Win11；DirectWrite/`fxc`/Win11 build 判断均满足 | 无需额外限制；UI 不依赖 Linux/macOS 平台特性 |

---

## 9. 产物与复现命令

产物（绝对路径）：

- Spike 项目：`e:\codex_ws\ai-diff-rs\spikes\gpui-validate\`
  - `Cargo.toml`、`Cargo.lock`、`src\main.rs`
  - `target\debug\gpui-validate.exe`
  - `shot-default.png` + `shot-default.stdout.txt` / `.stderr.txt`（debug）
  - `shot-longline.png` + `shot-longline.stdout.txt` / `.stderr.txt`（debug，`--scroll-row 4990 --hscroll 9000`）
  - `shot-release.png` + `shot-release.stdout.txt` / `.stderr.txt`（release）
  - `selftest.log`（初版、含已知水平重映射 FAIL）、`selftest2.log`、`selftest3.log`、`selftest4.log`、`selftest5.log`（debug 最终全 PASS）、`selftest-release.log`
  - `stress-debug.log`、`stress-release.log`、`build-dev.log`、`build-dev2.log`、`build-release.log`
  - `gpui-ce-index.jsonl`（gpui-ce 元数据原始索引）
- 本报告：`e:\codex_ws\ai-diff-rs\docs\research\01-gpui-windows.md`
- 截图辅助工具：`e:\codex_ws\ai-diff-rs\tools\capture-window.ps1`

复现：

```powershell
# 构建（debug）
cd e:\codex_ws\ai-diff-rs\spikes\gpui-validate
cargo build                       # 首次 ~10-11 分钟（rsproxy 本地缓存后可增量）
# 截图（默认）
powershell -NoProfile -ExecutionPolicy Bypass -File e:\codex_ws\ai-diff-rs\tools\capture-window.ps1 `
  -Exe e:\codex_ws\ai-diff-rs\spikes\gpui-validate\target\debug\gpui-validate.exe `
  -Out e:\codex_ws\ai-diff-rs\spikes\gpui-validate\shot-default.png -WaitSeconds 60 `
  -WorkingDirectory e:\codex_ws\ai-diff-rs\spikes\gpui-validate
# 长行 + 横向偏移截图
powershell -NoProfile -ExecutionPolicy Bypass -File e:\codex_ws\ai-diff-rs\tools\capture-window.ps1 `
  -Exe e:\codex_ws\ai-diff-rs\spikes\gpui-validate\target\debug\gpui-validate.exe `
  -Out e:\codex_ws\ai-diff-rs\spikes\gpui-validate\shot-longline.png -WaitSeconds 60 `
  -Arguments "--scroll-row 4990 --hscroll 9000" `
  -WorkingDirectory e:\codex_ws\ai-diff-rs\spikes\gpui-validate
# 自测（事件注入 + 断言 + 自动退出）
cd e:\codex_ws\ai-diff-rs\spikes\gpui-validate
.\target\debug\gpui-validate.exe --selftest > selftest.log 2>&1
# 滚动压力（5 s 后自动退出）
.\target\debug\gpui-validate.exe --stress > stress-debug.log 2>&1
# Release
cargo build --release
```

---

## 10. 未验证 / 假设项（明确区分）

1. **gpui-kit 1.0.0 本机编译与运行**：未做；仅源码/元数据审读。其 pinned gpui/gpui_platform 已由本 spike 验证。
2. ~~Release 构建/运行~~：已补充验证（见 §4.2、§5.4）：4m42.8s 构建，12.64 MB，截图/自测/压力测试均通过；release 下仅测试了单次冷启动首帧（445-632 ms 波动，受环境负载影响），未做统计分布。
3. 高 DPI（125%/150%/200%）、多显示器 DPI 切换、窗口缩放（未实现 pane 拖拽分隔条）：未验证；只验证了 96 DPI 1400×900。
4. Windows IME 输入（中文输入法）、剪贴板复制、拖放、无障碍（AccessKit）、系统通知、菜单、弹窗：GPUI 0.3.0 Windows 后端有对应源码，本 spike 未动手验证。
5. `uniform_list` 在 `with_horizontal_sizing_behavior(Unconstrained)` 下的内建横向滚动：未实现/未测试（设计上会连 gutter 一起横移，不适合 diff viewer）；本 spike 采用共享 `h_offset`。
6. 真实硬件鼠标滚轮/触控板输入：本 spike 通过 `dispatch_event(Scroll)` 注入验证了逻辑；真实滚轮事件仅间接由默认截图时的鼠标 hover 证明事件路径可用（未做真实滚轮录制）。
7. 2k/4k、HDR、核显/无独显机器、RDP 环境下的渲染与 DirectComposition 兼容性：未验证。
8. 超过 100,000 行 / 超长单行（>10k 字符）/ 多文件同时打开的帧率：未测；压力测试只覆盖单文件 100k 行、行高 22px、每帧跳 100 行。
9. `gpui-kit` 的 `syntect`/`tree-sitter` feature 在 Windows 上的编译与性能：未测。
10. `gpui-ce 0.3.0` 功能/Windows 可用性：仅元数据，未构建（按任务要求）。
11. 进程创建到窗口出现的 OS 级延迟：受其他并行构建影响波动大（7.31 s vs 0.93 s）；内部计时从 `main` 起算。
