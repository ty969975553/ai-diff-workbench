# Topic B：GPUI Kit 1.0.0（原 gpui-component，Longbridge）在 Windows 11 上的技术验证

- 调查日期：2026-12-15
- 机器：Windows 11 Enterprise x64，i7-10700（16 线程），32 GB RAM，2560x1440 主屏（96 DPI）+ 1920x1080
- 工具链：rustc/cargo 1.100.1 stable `x86_64-pc-windows-msvc`
- 阅读用上游克隆（只读）：`e:\codex_ws\_upstream\gpui-kit` @ `a7abe7b88b74c8227d87473ef4e82bb10eacf7db`（2026-12-15，浅克隆单提交）
- 对比项目克隆：`e:\codex_ws\_upstream\diffie-rs` @ `94ca39711efa3d430c56f53056c79df85953663a`
- Spike：`e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate`（依赖 crates.io 发布版 `gpui-kit = "=1.0.0"`，非克隆源码）
- 本报告中的“已验证”均指在本机实际编译/运行/截图/读源码看到的结果；“仅源码/文档确认”与“未验证”单独标出。

---

## 1. 结论摘要

1. **GPUI Kit 1.0.0 可以在 Windows 11 x64 上成功构建并运行真实原生窗口**。使用 `gpui-kit = { version = "=1.0.0", features = ["syntect"] }`（默认 features + syntect），完成 3 栏可拖拽布局、33 个文件的状态树、约 5,000 行 Rust 文件的 side-by-side / unified Diff、只读代码编辑器（行号 + Rust 语法高亮 + CJK 注释）、中文多行批注输入框与中文按钮；截图确认全部正常渲染，拖拽分隔条、切换 Tab、点击按钮、折叠树节点均通过真实鼠标事件验证成功。
2. **许可证真相是 Apache-2.0（代码）+ ISC/MIT（图标）+ CC BY 4.0（仅文档）**，不是未知许可。根目录文件名为 `LICENSE-APACHE` 而非 `LICENSE`，且额外有 `LICENSE-DOCS.md`、`crates/assets/LICENSE-LUCIDE`，这很可能是 GitHub 显示 `NOASSERTION` 的原因（GitHub API 本次被限流，未直接复核）。所有已发布 crate 的 `Cargo.toml` 都写 `license = "Apache-2.0"`。
3. **WebView 被干净地隔离在可选 crate 中**：`gpui-kit` / `gpui-component` 自身没有任何 `wry`/WebView 依赖或 feature。正常依赖图（`cargo tree -e normal`）共 373 个包（含根包，372 个第三方包，357 个不同 crate 名；含 build-dependencies 392 个），`wry` / `webview2-com` / `gpui-webview` / `gpui-shell` / `tao` / `cef` / `electron` / `gpui-fast` 出现次数均为 **0**。`gpui-webview`（基于 `wry 0.57.3`）和 `gpui-shell`（**其默认 features 包含 `webview` → `wry`**）是独立发布 crate，不要依赖它们。
4. **Kit 1.0.0 确实包含一个成熟的 Diff 组件**（`crates/component/src/diff/`，含测试约 11,159 行），但它是 **只读的 patch 展示组件**：不计算 diff，只解析外部提供的 unified/Git patch；支持 Split/Unified、行号、增删背景、Word/Character 行内差异（依赖 `similar 2.7`）、Syntect 或 tree-sitter 语法高亮、行级虚拟化、sticky 文件头、行/文件批注卡片、悬停/选区“添加批注”按钮、gutter marker、行/文本点击与悬停回调、冲突解决（Accept Current/Incoming/Both + Undo）、跨文件 change 导航、批量折叠文件。
   - 它 **不包含**：hunk 接受/拒绝/撤销、Diff 内搜索、左右分栏各自独立的滚动（1.0.0 两栏共用一个水平偏移）、移动块 labeled fold rows、空白字符可视化/忽略空白模式。这些需要我们在应用层或 raw GPUI 层补齐。
5. **diffie-rs 的 fork 不应当直接拿来依赖**：diffie 固定在 `gpui-kit = "=0.9.1"` 并通过 `[patch.crates-io]` 整体替换 `gpui-kit / gpui-component / gpui-base / gpui-kit-assets` 到 `sassman/gpui-kit` 的 `diff-conflict-resolv2` 分支（基于 v0.9.1）。上游 1.0.0 已经合入了 fork 的一部分能力（批量折叠 `set_files_collapsed`/`set_all_files_collapsed`、sticky 文件头、文本指针事件 `on_text_hover`/`on_text_click`/`text_cursor`），只缺“per-panel split scrolling”和“labeled fold rows (`DiffFold`)”等。1.0.0 与 0.9.1 的 fork patch 不兼容，且 `gpui-base` 必须全家桶单一来源，混用会产生两份 `gpui-base` / 类型不匹配。
6. **建议路线：以 Kit 组件为主 + 关键部分自研 / 必要时 raw GPUI**。业务与 diff 模型完全 GPUI-free（imara-diff + similar 生成自有 `DiffFile/DiffHunk/DiffLine`，再转换为统一 patch 文本喂给 Kit 的 `DiffFile::parse`，或未来替换为自己的 raw GPUI diff 视图）；UI 采用 Kit 的 Bootstrap/Root、Theme（Dark）、Resizable、Tree、Tabs、Textarea/Input、Button、StatusBar、Command、Dialog/Notification/Tooltip/Menu、Kbd、Editor（只读预览/搜索）、Diff。自研 hunk 接受/拒绝/撤销、Diff 搜索、空白差异策略、编码/换行处理与对比缓存。版本必须精确锁定 `gpui-kit = "=1.0.0"`，不直接依赖 `gpui`（用 `gpui_kit::*` 再导出），并锁定 `Cargo.lock`。

---

## 2. 许可证与打包

### 2.1 许可证文件（已读源码/文件）

| 文件 | 内容 | 范围 |
|---|---|---|
| `LICENSE-APACHE` | Apache License 2.0，`Copyright 2024 - 2026 Longbridge <https://longbridge.com>` | 软件源码、文档中的代码示例 |
| `LICENSE-DOCS.md` | 额外以 CC BY 4.0 提供文档散文与原图 | `website/docs/`、`website/base/`、`website/component/`、`website/shell/` 及对应 `zh-CN/`；不适用于软件源码/网站实现/文档内代码示例 |
| `crates/assets/LICENSE-LUCIDE` | ISC License（`Copyright (c) 2026 Lucide Icons and Contributors`）+ 部分源自 Feather 的图标采用 MIT（`Copyright (c) 2013-present Cole Bemis`） | 图标 SVG 数据 |
| `crates/base/LICENSE-APACHE`、`crates/component/LICENSE-APACHE`、`crates/component-macros/LICENSE-APACHE` | Apache-2.0 副本 | 对应 crate |

各 crate `Cargo.toml` 的 `license` 字段（克隆内逐个读取）：`gpui-kit`、`gpui-component`、`gpui-base`、`gpui-kit-assets`、`gpui-fps`、`gpui-webview`、`gpui-shell`、`gpui-component-macros` 全部为 `license = "Apache-2.0"`；`gpui-kit-native-http`（`publish = false`）、`story`、`story-web`（`publish = false`）无对外许可义务。`README.md` 第 280-286 行明确：源码与代码示例 Apache-2.0；文档 CC BY 4.0；GPUI 本身（含 `gpui-pre-*` 快照）也是 Apache-2.0；`gpui-fast` README 写明 “Forked from Zed's GPUI; distributed under Apache-2.0”。

**对我们的义务**：分发二进制/源码时附带 Apache-2.0 许可证与 NOTICE 类归属、保留版权声明、对修改过的文件做变更说明；若内嵌默认图标资源，附 Lucide（ISC）与 Feather（MIT）版权与许可文本；不要把文档散文/插图拷进产品文档而不署名 CC BY 4.0（直接阅读/参考想法不受限）。GitHub 显示 `NOASSERTION` 的一点尚未通过 GitHub API 直接核实（本次 `api.github.com` 返回 `API rate limit exceeded`），最合理解释是根目录缺少标准命名的 `LICENSE` 且混有 `LICENSE-DOCS.md`、`LICENSE-LUCIDE`。

传递依赖的许可证未做 `cargo-deny` 审计（本机未见该工具）；diffie-rs 的 `deny.toml` 允许集合为 `0BSD, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause, BSD-3-Clause, BSL-1.0, CC0-1.0, ISC, MIT, MPL-2.0, Unicode-3.0, Zlib`，并注明 GPUI 快照树里存在 unmaintained crate、唯一弱 copyleft 是 MPL-2.0（链接不 vendor）。我们应自行跑一遍 cargo-deny（未验证）。

### 2.2 Crate 家族与用途

| Crate / 包 | 版本（crater.io 1.0.0 同期） | 作用 | 是否发布/默认进入依赖图 | 备注 |
|---|---|---|---|---|
| `gpui-kit` | 1.0.0 | 唯一应用门面 crate；再导出 `::gpui::*`、`gpui_kit::base`、`gpui_kit::component`、`gpui_kit::assets`、`gpui_kit::platform`；提供 `open_window`、`init`、`application`、`actions!` 宏 | publish=true；默认 features：`gpui-pre, component, assets, x11, web-threads` | 精确锁定 `gpui = "=0.3.0"`、`gpui_platform = "=0.3.0"`、`gpui-pre-macros = "=0.3.16"`、`gpui_sum_tree = "=0.3.0"`、`ropey = "=2.0.0-beta.1"` |
| `gpui-component` | 1.0.0 | 60+/75+ 样式化桌面组件（diff、editor、tree、table、dock、command、dialog、theme…） | publish=true；默认 `gpui-pre` | 依赖 `similar = "2.7"`、`markdown 1.0`、`html5ever 0.27`、`gpui-base`、`gpui-kit-assets`；`syntect` / `tree-sitter-*` 为可选 feature |
| `gpui-base` | 1.0.0 | 无样式行为/基础设施：输入编辑引擎（Rope 编辑器、textarea、input、搜索、LSP 钩子）、resizable、tree、dock 数据模型、滚动、无障碍、动画、Root 插件 | publish=true；默认 `gpui-pre` | 应用通常不直接依赖，经 `gpui_kit::base` 访问 |
| `gpui-kit-assets` | 1.0.0 | `IconName` 全量目录（1,818 个 Lucide 1.43.0 + 12 个保留图标）、默认内嵌 101 个组件图标 (`Assets`，约 44 KiB SVG 数据)；可选 `AllAssets` 内嵌 1,830 个 | publish=true；默认 `gpui-pre` + `bundled` | 图标许可 ISC/MIT；`gpui-component::IconName` 是兼容旧枚举 |
| `gpui-fps` | 1.0.0 | 应用内 FPS/帧时间/掉帧/CPU/GPU/内存 HUD（使用 GPUI `FrameTimingCollector`；Windows 上内存用 `GetProcessMemoryInfo`，GPU 用 PDH `GPU Engine`） | publish=true；默认 `gpui-pre` | 可选性能诊断工具，不必须 |
| `gpui-webview` | 1.0.0 | 基于 `wry 0.57.3` 的 WebView 集成（Windows 用 WebView2；macOS WKWebView；Linux WebKitGTK/X11）；实验性 | publish=true；默认 `gpui-pre`；dep: `wry` | **禁止引入**；文档明确 Windows 上 WebView 会覆盖 GPUI overlay |
| `gpui-shell` | 1.0.0 | QuickJS 可脚本化应用运行时 | publish=true；**默认 features 含 `webview`，会拉 `wry 0.57.3`** | **禁止引入** |
| `gpui-component-macros` | 1.0.0 | 组件过程宏（`icon_named` 等） | publish=true | 由 gpui-component 传递依赖 |
| `gpui-kit-native-http` | 1.0.0 | 内部 HTTP 辅助 | publish=false，crates.io 不存在 | 不使用 |
| `gpui-fast` / `gpui-fast-platform` / `gpui-fast-web` / … | 0.1.23 | Longbridge 的可选替代渲染/布局后端（“GPUI Fast”，fork 自 Zed GPUI，retained rendering/layout），通过 `gpui-kit` 的 `gpui-fast` feature 切换所有层，导入路径不变 | 可选；仅当显式启用 `gpui-fast` feature 或 `default-features=false` 时编译 | 本次未启用；`Cargo.lock` 中会出现未启用的 `gpui-fast` 条目但不在 `cargo tree -e normal` 中；本期不需要，作为未来性能备选 |
| `gpui-pre-macros` | 0.3.16 | 由 Kit 以别名 `gpui_macros` 依赖；宏展开通过 `::gpui_kit::` 路由到官方 GPUI 或 GPUI Fast | 传递依赖（proc-macro） | 与 `gpui-macros 0.3.0` 同时存在（GPUI 自身依赖） |
| `story` / `story-web` | 1.0.0 | 官方组件画廊（examples） | publish=false | 参考示例用 |

**结论**：依赖 `gpui-kit`（默认 features + `syntect`）即可，不需要也不应添加 `gpui-webview`、`gpui-shell`、`wry`、`webview2-com`、`tao`、`cef` 或 `gpui-fast`。

### 2.3 Feature 与 WebView 排除验证

- `crates/kit/Cargo.toml`：features 中没有 webview 相关项；只有 `component`、`assets`、`gpui-pre`/`gpui-fast`、`syntect`、`tree-sitter`、`tree-sitter-<lang>`、`decimal`、`speech`、`inspector`、`profiler`、`driver`、`test-support`、`x11`、`web-threads`。
- `crates/component/Cargo.toml`：features 没有 webview；仅 `syntect`、`tree-sitter`、各语言、`speech`、`decimal`、`inspector`、`test-support`。
- 只有 `crates/webview/Cargo.toml`（`wry = "0.57.3"`）与 `crates/shell/Cargo.toml`（`webview = [..., "dep:gpui-webview", "dep:wry"]`，且在 `default` 中）出现 wry/webview。
- Spike 实测（`e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate`，features = 默认 + `syntect`）：
  - `cargo tree -e normal --prefix none --format '{p}' | grep -v '(\*)' | sort -u | wc -l` → **373**（含根包 `gpuikit-validate`，即 372 个第三方包；`... | sed 's/ v.*//' | sort -u | wc -l` → **357** 个不同 name）。
  - `cargo tree -e normal ... | grep -iE 'wry|webview|webview2|tao|cef|electron|gpui-fast'` → **0 行**（退出 grep 的 rc=1，但计数为 0）。
  - `cargo tree -e normal --format '{p}'` 中 `tree-sitter` 也是 0（仅 `syntect` 生效时）。
  - 依赖图关键版本：`gpui v0.3.0`（来自 crates.io 的 `gpui` 包，不是改名包）、`gpui-macros v0.3.0`、`gpui-pre-macros v0.3.16`、`gpui_platform v0.3.0`、`gpui_platform_windows v0.3.0`、`gpui_renderer_d3d11 v0.3.0`、`gpui-kit/base/component/assets v1.0.0`、`similar v2.7.0`、`syntect v5.3.0`、`ropey` 等。
  - `Cargo.lock` 中确有 `gpui-fast 0.1.23` / `gpui-fast-platform` 条目（因为它们是 `gpui-kit` 的可选依赖，Cargo 解析 lock 时记录），但 `cargo build` 日志中 `Compiling`/`gpui-fast` 出现 0 次，未编译未链接。做 SBOM/合规扫描时应以 `cargo tree -e normal` 为准，而非直接扫 `Cargo.lock`。
  - 注意默认 features 含 `x11` 和 `web-threads`（Linux/wasm 相关），在 Windows 上构建成功；未来可考虑改为 `default-features = false, features = ["gpui-pre", "component", "assets", "syntect"]` 的最小集合，但该组合本次未单独构建验证，先用已验证的默认+syntect。
- `gpui-fast` 是什么：README 说明它是可选的“GPUI Fast”后端（retained rendering/layout 优化，仓库 `longbridge/gpui-fast`，0.1.23），通过 `gpui-kit` 的 `gpui-fast` feature 一键替换 GPUI、平台层和所有 Kit 层，用户代码导入不变。**对我们**：它不解决 WebView/业务问题；本期不要启用（一是未经本机验证，二是 diffie 与 Kit 默认都走官方 GPUI 0.3.0，三是两套后端共存会拉入额外约 392+ 包）。以后若遇到滚动/重绘性能瓶颈，可把它作为独立 spike 评估。

---

## 3. 组件目录（与我们的 UI 需求逐项对照）

以下路径均相对 `e:\codex_ws\_upstream\gpui-kit`。成熟度判断依据：源码规模/测试、文档（`website/component/*.md`）、是否被官方 `examples/tig`、`examples/dock`、`examples/editor`、`examples/syntect` 等使用、以及 README 声明“Longbridge Pro 生产使用、75+ 组件”。

| 需求 | 组件与路径 | 成熟度与关键 API | 是否满足 / 备注 |
|---|---|---|---|
| 3 栏可拖拽、可折叠面板 | `crates/base/src/resizable/{mod.rs,panel.rs}`；`crates/component/src/resizable.rs`；`website/component/resizable.md` | 成熟：`h_resizable("id")` / `v_resizable`、`resizable_panel().size(px).size_range(range).fixed().visible(bool)`、`on_resize`、`ResizableState::{sizes, resize_panel, insert_panel}`、独立 `resize_handle` 支持拖拽/双击复位；handle 有 hover/pressed/dragging 三级指示器。Spike 已编译并用真实鼠标拖拽两个分隔条（截图宽度变化）。 | **满足** 3 栏拖拽；折叠是 `.visible(false)` 或按条件不渲染（隐藏时兄弟面板自动占满空间，`ResizableState` 保留首选尺寸）；没有自带“折叠按钮”，按钮由应用放在标题栏。Spike 未测试程序化 `resize_panel` 与 `ResizablePanelEvent`。 |
| 文件树 + 状态徽标 | `crates/base/src/tree.rs`；`crates/component/src/tree.rs`；`website/component/tree.md` | 成熟：`TreeState::new(cx).items(Vec<TreeItem>)`、`TreeItem::new(id,label).folder(true).expanded(true).children(...)`、`tree(&state, |ix, entry, selected, window, cx| -> ListItem)` 自定义每行、`.context_menu(...)`、键盘上下左右/Enter、点击选择并展开文件夹、`set_selected_item`、`scroll_to_item`、`reveal_item`；基于 `uniform_list` 虚拟化。 | **满足**。Spike 用 33 个假文件（8 个文件夹）渲染 A/M/D/R 彩色徽标；点击 `crates/core` 折叠子树已验证。注意：`ListItem` 内部把 children 包在普通 `div().w_full()` 中（默认纵向），自定义多列行必须把内容放进一个 `h_flex()`，否则会叠在一起（我们第一版踩过）。 |
| 列表 / 虚拟列表（100k 行） | `crates/component/src/list/{list.rs,delegate.rs,list_item.rs}`；`crates/component/src/virtual_list.rs` + `crates/base/src/virtual_list.rs`；`website/component/{list,virtual-list}.md` | `ListState<D: ListDelegate>` + `List`：虚拟化、section、内置搜索 `perform_search`、`load_more`、`scroll_to_item`；`ListItem` 支持 selected/disabled/suffix/context menu。`v_virtual_list` / `h_virtual_list` 支持可变 item 尺寸（文档示例 1,000,000 项）。 | **满足**（虚拟化）。Spike 只用了 `Tree`/`ListItem` 与 Diff 内置 list，未单独编译 `ListDelegate` 或 `VirtualList`；100k 行性能未实测。 |
| 表格 | `crates/component/src/table/{table.rs,data_table.rs,delegate.rs,state.rs,column.rs}`；`website/component/{table,data-table}.md` | `DataTable` + `TableState<D: TableDelegate>`：行列虚拟化、列宽拖拽/双击 fit、列移动、固定列/冻结行、排序/多列排序、行/列/单元格选择、右键菜单、加载更多；README 宣称“hundreds of thousands of rows”。低层 `table::{Table,TableHeader,TableBody,TableRow,TableCell}` 语义表格。 | 满足若需要评估矩阵；我们三栏布局核心不需要复杂表格，主要用列表/树。 |
| 单行输入 / 多行输入 | `crates/component/src/input/{input.rs,textarea.rs,state.rs,gutter_style.rs,search.rs,overlay.rs}` + `crates/base/src/input/{base,textarea}`；`website/component/{input,textarea}.md` | `InputState::new(window,cx).placeholder(..).default_value(..)`、`Input::new(&state)`；`TextareaState::new(window,cx).rows(n).auto_grow(min,max).default_value(..)`、`Textarea::new(&state).h(px(..)).readonly(bool)`；输入事件 `InputEvent::Change`；`EntityInputHandler` 实现 IME 组合输入。 | **满足**。Spike 预填“这里应该使用异步处理”并正常显示，中文行高/换行正常。 |
| 代码编辑器（只读、行号、语法高亮、大文件、搜索） | `crates/component/src/input/editor.rs` + `crates/base/src/input/editor/*`；`website/component/editor.md`；示例 `examples/syntect`、`examples/editor` | `EditorState::new(window,cx).language("rust").line_number(true).indent_guides(true).folding(true).soft_wrap(false).tab_size(TabSize{..}).default_value(code)`；`Editor::new(&state).h(relative(1.)).readonly(true).bordered(false)`；搜索：`Ctrl-F`/`open_search(false,cx)`、`SearchPanel`（`component/src/input/search.rs` + `overlay.rs`）；`set_search_query`/`next_search_match`/`previous_search_match`/`close_search`；`set_highlighter(language,cx)`、`set_value`、光标/选区、LSP 诊断/补全/hover API。 | **满足大部分**。Syntect feature 下约 200 种语言（无语法树，folding 用括号规则）；`tree-sitter-<lang>` 才有结构性折叠与语法上下文编辑。Spike 实测只读 5,102 行 Rust 文件：行号 + Syntect 高亮 + 中文注释正常；只读时仍可聚焦/选择/复制/搜索（文档）。**未实测**：Ctrl-F 面板、只读拒绝键入、50K/200K 行性能。 |
| 滚动条 | `crates/component/src/scroll/*`、`crates/base/src/{scrollbar.rs,overscroll.rs,scroll_bounce.rs}`；`Scrollbar`、`ScrollableElement`、`ScrollableMask`、`ScrollbarMode` | 成熟，主题化滚动条、可配置 Always/Scrolling、隐藏式 scrollbar、鼠标滚轮与 Shift+wheel 横向滚动。Diff/Editor/List 内置。 | **满足**；Spike 截图可见 Diff 纵向滚动条与横向滚动支持（`.soft_wrap(false)`）。 |
| 主题（暗色、主题文件、字体缩放） | `crates/component/src/theme/{mod.rs,registry.rs,theme_color.rs,schema.rs,mono_font.rs,system_font.rs}`；`themes/*.json`（21 个文件）；`website/component/theme.md`、`website/docs/fonts.md` | `Theme::change(ThemeMode::Dark, Some(window), cx)`（Spike 使用）；`cx.theme()` / `ActiveTheme`；`Theme::update(cx, |t| ...)`；`ThemeRegistry::watch_dir(PathBuf, cx, callback)` 加载/监听主题目录（含 `name` 与 `colors`、`font.family`、`font.size`、`mono_font.family`、`mono_font.size`）；`Root` 将 `window.set_rem_size(cx.theme().font_size)` 联动 UI 缩放；文档称 38 个主题选择（36 个 variants + Default Light/Dark）。 | **满足**。Spike 暗色主题正常；主题文件加载与字体缩放未实测。默认等宽字体 Windows 为 Consolas（缺失时自动回退 Monaco/Cascadia Mono 等）。 |
| Tabs | `crates/component/src/tab/{tab.rs,tab_bar.rs}`；`website/component/tabs.md` | `TabBar::new("id").underline()/pill()/segmented()/folder().selected_index(i).on_click(|ix,..| ...).child(Tab::new().label("...").icon(..))`，溢出菜单、重排、右键菜单。 | **满足**。Spike 用 TabBar 切换 Diff/Editor；真实点击验证成功。 |
| Popover / Menu / 右键菜单 | `crates/component/src/popover.rs`、`menu/{popup_menu.rs,dropdown_menu.rs,context_menu.rs,app_menu_bar.rs,menu_item.rs}` + `native_menu.rs`；`website/component/{popover,menu}.md` | `Popover::new(id).trigger(...).content(...)`；`PopupMenu` + `PopupMenuItem::new(label).on_click(...).action(..).submenu`；`ContextMenuExt::context_menu`；`DropdownMenu` trait 用于按钮下拉；`NativeMenu`（编辑器右键用 OS 原生菜单）。 | **满足**；Spike 未编译验证菜单，仅源码/文档确认。 |
| Dialog / Modal | `crates/component/src/dialog/{dialog.rs,alert_dialog.rs,content.rs,footer.rs,header.rs,title.rs}`；`WindowExt::open_dialog` / `open_alert_dialog` / `close_dialog`；`sheet.rs` | 基于 `Root` 的模态层：`Dialog::new(cx).title(..).child(..).on_ok(..)`、`AlertDialog`、Sheet 侧边面板、焦点陷阱、关闭动画、`DialogButtonProps`。 | **满足**；源码/文档确认；spike 未实测。 |
| 通知 | `crates/component/src/notification.rs`；`WindowExt::push_notification` / `remove_notification` / `clear_notifications` | `Notification::success("..").title(..).icon(..).placement(..).autohide(..)`；`id()`/`id1()` 去重；支持 InApp / System（系统通知）delivery。 | **满足**；源码确认，未实测。 |
| Tooltip | `crates/component/src/tooltip.rs`；`Button::tooltip(..)` / `tooltip_with_action(..)` | `Tooltip::new(text).action(&action, Some("Context"))` 可显示动作键位；`ManagedTooltipExt`；避免顶边溢出示例。 | **满足**；源码/文档确认，未实测。 |
| Kbd / 快捷键 | `crates/component/src/kbd.rs`；`website/docs/keybinding.md`；`gpui_kit::actions!` 宏、`KeyBinding::new`、`cx.bind_keys`、`Kbd::{new, label, binding_for_action}` | 完整键盘上下文/优先级/和弦机制；`Kbd::format` 按平台格式化；`Kbd::binding_for_action` 反查当前绑定；Diff/Editor/Tree 各有内置 key context（`Diff`、`Editor`、`Tree`）。 | **满足**；Spike 编译了 `actions!` 风格的宏支持（未自定义快捷键）；文档完整。 |
| 命令面板 | `crates/component/src/command/{command.rs,state.rs,item.rs}`；`website/component/command.md`；diffie-rs 在 `crates/app/src/app/palette.rs` 中用它放在 Dialog 里 | `CommandState::new(window,cx)` + `Command::new(&state).group(CommandGroup::new().label(..).item(CommandItem::new().label(..).icon(..).action(Box::new(Action))))...on_query(..).on_confirm(..)`；支持分组、Action 自动显示 Kbd 提示、虚拟列表渲染、加载态、空状态；`open_palette` 可组合进 Dialog。 | **满足**；可直接用于 `Ctrl+Shift+P` 命令面板；Spike 未使用，但 diffie 生产用法可参考。 |
| 状态栏 | `crates/component/src/status_bar.rs`；Spike 使用 | `StatusBar::new().left(..).right(..).child(..)`；自动主题化。 | **满足**；Spike 截图左下/右下状态文本正常。 |
| Dock（可停靠工作区） | `crates/component/src/dock/{mod.rs,dock.rs,panel.rs,tab_panel.rs}` + `crates/base/src/dock/*`；`website/component/dock.md`；示例 `examples/dock` | `DockSkin::dock_area("main-dock", Some(version), window, cx)`；`BasePanel` + `Panel` trait；`DockLayout::h_split().child(DockLayout::tabs().panel_view(panel_handle(view), cx), Some(px(240.))).child(... , None)`；可拖拽 tab、嵌套 split、左右/底部可折叠 dock、`dump()`/`load()` 序列化布局；`DockSkin` 控制关闭/折叠按钮、分隔线。 | 满足，但对我们固定三栏布局 **偏重**；若不需用户自由重排/多 Tab 停靠，用 `h_resizable` 更简单稳定；Spike 未使用 Dock。 |
| 图标 | `crates/component/src/icon.rs`、`crates/assets/`（`IconName` 全量目录，默认 101 个内嵌 SVG、全部 1,830 个可按需启用）；`website/docs/assets.md` | `IconName::Folder/FileText/ChevronDown/...`；`Icon::new(name).size/ text_color`；`assets::Assets` 需在 `application().with_assets(...)` 注册，否则图标为空；`icon_assets!` 宏可追加自定义 SVG。 | **满足**。Spike 使用 Folder/ChevronDown/FileText/Bot 均正常渲染；默认 101 个图标够用（含 file-text、folder、chevron-*、bot、check、copy、search、panel-left 等）。 |
| IME / CJK 输入 | `crates/base/src/input/base/state.rs`（`impl EntityInputHandler`）、`element.rs`（`ElementInputHandler` 候选框定位、marked range 下划线）、`crates/component/src/input/overlay.rs`、`search.rs`；单元测试含中文“你”、日文“あ”组合与取消；`crates/kit/TESTING.md` 的 `TestInput` 提供 `compose_text`/`commit_text` 桥接 | `replace_and_mark_text_in_range`、`unmark_text`、`text_for_range`、选区/光标、撤销事务分组、UTF-16 范围；`tests` 验证 IME 选区/候选框回退/多行行尾候选框。 | **部分验证**：Spike 截图证实中文在 Diff 注释、Editor 注释/字符串、Textarea、按钮、状态栏中字形渲染正确（系统回退字体）；**未用真实输入法（如微软拼音）做组合输入测试**，Kit 文档也注明 OS IME 集成仍需原生人工测试。 |
| 其他可用组件 | `accordion`、`alert`、`attachment`、`avatar`、`badge`、`breadcrumb`、`bubble`、`carousel`、`chart`、`checkbox`、`clipboard`、`collapsible`、`color_picker`、`combobox`、`description_list`、`empty`、`form`、`grid_layout`、`group_box`、`hover_card`、`history`、`index_path`、`label`、`link`、`list`、`live_region`、`marker`、`message`、`message_scroller`、`pagination`、`plot`、`progress`、`questionnaire`、`radio`、`rating`、`select`、`separator`、`setting`、`sheet`、`shimmer`、`sidebar`、`skeleton`、`slider`、`speech`、`spinner`、`stepper`、`switch`、`tag`、`text`（TextView Markdown/HTML，非 WebView）、`time`、`title_bar`、`toolbar`、`touch_selection`、`window_border` | — | 可按需使用；`text::TextView` 可渲染 Markdown/受限 HTML，不涉及 WebView。 |

---

## 4. 最重要的 Diff 组件深度分析

### 4.1 位置、规模、版本一致性

- 路径：`e:\codex_ws\_upstream\gpui-kit\crates\component\src\diff\`
  - `mod.rs` 2,436 行（`Diff` 组件、渲染、header/annotation/fold、行渲染）
  - `state.rs` 2,065 行（`DiffState`：行模型、折叠、选择、滚动、后台呈现、事件）
  - `document.rs` 1,147 行（`DiffFile`、`DiffSide`、`DiffLinePosition/Range`、`SourceLine`、`Hunk`、`LinePair`）
  - `parser.rs` 702 行（unified/Git patch 解析，`DiffParseError`）
  - `selection.rs` 710 行（文本/行选择几何与复制）
  - `presentation.rs` 591 行（Syntect 语法、`similar` 行内 diff，后台准备）
  - `conflict.rs` 414 行（merge conflict 解析与 resolution）
  - `decoration.rs` 232 行（`DiffDecoration`、`DiffGutterMarker`、`DiffSpanHighlight`）
  - 测试：`tests.rs`、`parser_tests.rs`、`selection_tests.rs`、`scroll_tests.rs`、`review_tests.rs`、`pointer_tests.rs`、`header_tests.rs`、`decoration_tests.rs`、`copy_tests.rs`、`newline_tests.rs` 等。
- 发布版一致性：从 crates.io 拉取的 `~/.cargo/registry/src/rsproxy.cn-*/gpui-component-1.0.0/src/` 与克隆逐文件比较（忽略 CRLF）：`diff/` 目录全部一致；`component/src/lib.rs`、`accordion.rs` 等也一致；`gpui-kit/src/lib.rs` 一致；`gpui-base` 存在少量 1.0.0 之后的主干修复（如新增 `input/editor/display_map/bidi_caret.rs`，`calendar.rs`、`text/*` 有 diff）。因此**克隆阅读 diff 组件 API 对 1.0.0 有效**，但 `gpui-base` 的个别新 API 不能假设在 1.0.0 存在——以编译结果为准。

### 4.2 数据模型与渲染模型

- **只读 patch 展示**：“Readonly, virtualized patch display inspired by Diffs from Pierre”。`DiffFile::parse(patch: &str) -> Result<Vec<DiffFile>, DiffParseError>` 计算差异为零，只解析外部 unified/Git diff（支持 `diff.noprefix`、`diff.mnemonicPrefix`、`git format-patch`、多文件、rename/copy 头、二进制标记、`\ No newline at end of file`、CRLF 传输层；不支持 combined diff）。`DiffFile::new` 是 `pub(crate)`，**外部无法直接构造 `DiffFile`**；公开构造入口只有 `parse`、`parse_with(DiffParseOptions)`、`unchanged(path, text)`、`excerpts(path, [(line, text)])`、`parse_conflicts(path, working_text)`。
- **关键架构含义**：我们要用 `imara-diff` 计算行级 diff，必须自行渲染为统一 patch 文本（带足够上下文；若需整文件 side-by-side，就用大上下文单 hunk 或按配置生成上下文）再 `DiffFile::parse`。这也符合 spec 12“Diff Engine 不依赖 GUI、不能把 imara-diff 内部结构暴露给 GUI”，但需要序列化/解析成本，且 Kit 只能展示 patch 里提供的行（“Source outside the patch remains unavailable”）。
- **Pairing 模型**：`parser.rs::flush_changes` 在每个变更块内按索引把第 i 条删除行与第 i 条新增行配成 `LinePair { original, modified, changed }`；side-by-side 时两栏共享同一行列表，空位显空。行内差异只对配对的 `(old, new)` 行计算。
- **Hunk/折叠**：`Hunk` 记录 pairs 范围、两侧 source 行范围、`@@` label、是否截断。`DiffState` 根据 `context_lines`（默认 `Some(3)`）和 `min_collapsed_lines`（默认 2）把变更块之间较长的未变更区间折叠成可展开的 disclosure（`with_expansion_lines` 默认 20；`expand_unchanged`/`collapse_unchanged`/`set_context_lines(None)` 显示 patch 内全部行）。注意这是对 patch 已提供上下文的二次折叠，不能凭空补出 patch 未包含的源码行。
- **渲染**：`Diff` 内部用 GPUI `list(ListState)`（可变行高、虚拟化、跨所有文件一个列表），每个文件前有 header 行；`sticky_header(true)` 默认把当前文件 header 固定在视口顶部并由下一个 header 推出。布局在 `LayoutKey` 变化时重算，含等宽字体/字号/rem、line_number、soft_wrap、split_ratio(默认 0.5，clamp 0.1–0.9)、marker lane 等。
- **后台准备**：`DiffState::ensure_presentation` 在首次 render 后为每个文件 `cx.background_executor().spawn(FilePresentation::prepare(...))`，逐文件完成后更新并 `cx.notify()`；Syntect 高亮与行内 diff 都在后台线程完成。每个 hunk 的每侧源码独立解析，避免未闭合字符串/注释跨 hunk 污染。默认行长限制 `syntax_max_line_length = 1000` 字节、`inline_max_line_length = 1000` 字节；超长行只显示颜色而不做语法/行内强调（可调 `with_syntax_max_line_length` / `with_inline_max_line_length`）。这套后台呈现机制与 spec 14“语法高亮缓存/后台计算”方向一致，但缓存粒度与取消策略由组件内部管理。
- **行内 diff 算法依赖**：`similar = "2.7"`（features `["unicode"]`；注意 spec 指定 `similar 3.3.0`）。
  - `DiffInlineUnit::Word`（默认）：`TextDiff::from_unicode_words(old, new)`；仅当 `diff.ratio() >= 0.25`（`MIN_INLINE_SIMILARITY`）才强调；空白分隔的相邻变更在 Word 模式下合并为一个 run。
  - `DiffInlineUnit::Character`：`TextDiff::from_graphemes(old, new)`。
  - `None`：只整行变色。
  - 结果只是每行内的 byte-range 列表，由渲染层叠加背景/前景。
- **语法高亮**：启用 `syntect` feature 时走 `crates/component/src/highlighter/syntect_backend.rs`（syntect 5.3 + two-face/bat 语法集，约 200 语言，正则/逐行，无语法树）；启 `tree-sitter` 或 `tree-sitter-<lang>` 时走 tree-sitter（两者同时启用时 tree-sitter 优先）。`DiffFile::with_language("rust")` 可覆盖按扩展名探测的语言；也可用 `with_syntax_highlighter(Fn(&str,&str)->Vec<(Range<usize>,HighlightStyle)> + Send+Sync + 'static)` 注入完全自定义的高亮器（在后台执行）。
- **交互能力**：
  - 行选择：点击行号选单行、拖拽行号选范围、Shift+点击扩展；Split 模式换侧开始新选择；Unified 可跨删/增行。文本选择独立于行选择，支持跨虚拟化/折叠区域，`selected_text()` 复制去除行号/前缀/注释卡片；`Ctrl+C`/`Ctrl+A` 有绑定。
  - `on_add_annotation(range: &DiffLineRange, window, cx)`：启用后在悬停行或选中范围末尾显示 `+` 按钮；通过 `annotations([DiffAnnotation::line(id, pos), ::file(id, path)])` + `render_annotation` 可在行下/文件头下渲染任意卡片（高度可变、Split 对行拉伸）；annotations 不参与复制。
  - `gutter_markers(Vec<DiffGutterMarker>)` + `render_gutter_marker`：在行号与代码之间加一列（每行最多一个 marker，可渲染 ghost Button + tooltip）；点击不会触发行/文本选择。
  - `decorations(Vec<DiffDecoration>)`：整行范围背景色（诊断/引用/草稿选区），位于变更背景之上、行内强调之下。
  - `span_highlights(Vec<DiffSpanHighlight>)`：单行内 byte range 强调（搜索命中/链接），支持 `with_background/with_foreground/with_underline`；配合 `DiffFile::source_lines()` 可自行实现搜索高亮 + `scroll_to_line`。
  - 指针/文本：`on_line_click`、`on_line_hover`、`on_text_click`（返回 true 抢占行点击）、`on_text_hover`（返回 `DiffTextPosition {position, offset, text}`，含修饰键变化）、`text_cursor`；`DiffHoverHighlight::{None,Line,LineNumber,Both}`。
  - 文件头：`header_visible`、`sticky_header`、`render_header` / `render_header_prefix` / `render_header_title_suffix` / `render_header_suffix`（可加“已审阅”Checkbox、状态徽标、hunk 操作按钮等）；默认 header 有折叠控件、路径（重命名显示 `old → new`）、`+adds −dels`、状态。
  - 键盘（焦点在代码体时）：Up/Down/Left/Right 滚动、PageUp/PageDown、Home/End、Shift+Up/Down 扩展行选择、Ctrl+C/Ctrl+A（Windows）；Diff 没有内置 change 导航快捷键，由应用绑定 `next_change`/`previous_change`。
  - 导航/API：`scroll_to_line(DiffLinePosition, cx)`（必要时展开折叠文件/上下文，落到 pinned header 之下）、`scroll_to_file(path, cx)`、`has_line`、`top_visible_line(side)`、`next_change`/`previous_change`（跨文件，按文档会回绕）、`set_selected_lines`、`selected_lines`、`selected_text`、`set_files_collapsed(paths, bool, cx)`（一次重建）、`set_all_files_collapsed(bool, cx)`、`set_file_collapsed`、`is_file_collapsed`、`set_files`、`set_mode`、`set_inline_unit`、`set_context_lines`、`set_expansion_lines`、`set_min_collapsed_lines`、`set_syntax_max_line_length`，订阅 `DiffEvent::{SelectionStarted, SelectionChanged, SelectionEnded, FileCollapsed, FileExpanded, ConflictResolved, Scrolled}`。
  - 冲突解决：`DiffFile::parse_conflicts(path, working_text)` 解析工作区冲突标记（含 diff3 base），每个冲突有 Current/Base/Incoming 标题行与 Accept Current/Incoming/Both/Undo 按钮；`conflict_resolution`、`resolve_conflict`、`resolved_text`（全部解决时返回合并文本）；仅针对 merge conflict，不是通用 hunk accept/reject。
  - 外观：`line_number`、`syntax_highlight`、`change_background`、`change_indicator::{Signs,Bars,None}`、`hunk_separator::{Metadata,LineInfo,Simple}`、`soft_wrap`、`split_ratio`、`horizontal_scrollbar_mode`、`notice`/`render_*` header。
  - 行尾：显式渲染 `\ No newline at end of file` 以及仅行尾变化时的 `\ CRLF`/`\ LF` 标签（`line_extras`/`has_line_ending_change`）；Tab 按固定宽度展开显示，复制保留原始空白/Unicode/行尾。

### 4.3 diffie-rs fork 与上游 1.0.0 的能力对照

diffie-rs `Cargo.toml`：`gpui-kit = { version = "=0.9.1", features = ["syntect"] }`，`[patch.crates-io]` 将 `gpui-kit / gpui-component / gpui-base / gpui-kit-assets` 全部指向 `https://github.com/sassman/gpui-kit` 分支 `diff-conflict-resolv2`（注释称该分支在 v0.9.1 tag 上叠加 diff 功能；并要求全家桶单一来源否则两份 `gpui-base` 冲突）。其 `CHANGELOG.md` 描述 fork 功能及动机：

| Fork/应用功能 | 上游 gpui-kit 1.0.0 状态 | 证据 |
|---|---|---|
| bulk collapse（一次重建折叠全部文件） | **已有**：`DiffState::set_files_collapsed(paths, collapsed, cx)`、`set_all_files_collapsed` | `gpui-component-1.0.0/src/diff/state.rs:776-816`；changelog 称上游已合并 PR #3935 |
| pinned/sticky file headers | **已有**：`Diff::sticky_header(bool)` 默认 true + pinned header overlay | `diff/mod.rs:314-319, 723-756, 1424-1500` |
| text pointer events | **已有**：`on_text_hover`、`on_text_click`、`text_cursor`、`DiffTextPosition` | `diff/mod.rs:562-588, 2198-2245` |
| 行/文本左侧 gutter 评论气泡、review 卡片 | 组件提供 `gutter_markers`/`annotations` 原语，具体评论 UI 由应用实现；diffie 在应用层实现 | `diff/mod.rs:159-200, 1956-2010`；diffie `app.rs:6165-6625` |
| per-panel split scrolling（左右栏各自水平滚动） | **没有**：Split 共用单一 `horizontal_scroll` 与 `split_offset`；文档明确“the code of both columns scrolls horizontally together” | `diff/mod.rs:661-676, 849-865`；`website/component/diff.md` 外观节 |
| labeled fold rows（移动块折叠显示 “moved to … / moved from …”，`DiffFold` 类型） | **没有**：1.0.0 只有未变更上下文的 `DisplayRow::Fold` disclosure，没有公开 `DiffFold`/moved-block 检测；diffie 导入 `DiffFold` 来自 fork | `diff/mod.rs:1151,1243-1270`；diffie `app.rs:39` |
| 变更跳转聚焦标记（3px 边条、row wash、focus marker） | 1.0.0 无此专门样式（`next_change` 只设置滚动位置） | `diff/state.rs:1079-1105` |
| diff 应用层搜索（`/` 键、高亮、跳转、跨 branch） | 1.0.0 Diff 无内置搜索，但有 `DiffSpanHighlight` + `source_lines()` + `scroll_to_line`；diffie 应用层实现（`crates/core/src/search.rs` 等） | 文档与 diffie changelog |
| hunk accept/reject/undo | 两者都没有；diffie 也没有实现 hunk 接受/拒绝（它的冲突解决用 fork 的 conflict 功能） | diffie 源码 grep 未发现 hunk accept/reject 功能 |

**含义**：我们要的“per-panel split scrolling、labeled fold rows”若作为硬需求，1.0.0 不能直接给；但 spec 3.2 的 18 项里并没有 moved-block fold，只有“独立滚动模式”（可解释为同步 vs 独立滚动）需要注意。另外 diffie 的 fork 基于 0.9.1，不能直接用于 1.0.0；如果将来需要这两项，应基于 1.0.0 写最小上游补丁（或自己实现 diff 视图），而不是依赖旧 fork。

### 4.4 Spec 3.2（Diff Viewer 18 项）逐项覆盖

图例：✅ 组件原生支持并（除注明外）Spike 编译/截图/源码确认；◐ 部分支持或需应用层补齐；❌ 未提供。

| # | 需求 | 结论 | 说明与证据 |
|---|---|---|---|
| 1 | 左右独立代码区域 | ◐ | Split 模式两栏并排、语法高亮、空位对齐正常（Spike 截图 `diff-split-v2.png`）；但两栏垂直方向共享同一行模型/滚动，水平方向 1.0.0 共用一个 offset（文档明确 “both columns scroll horizontally together”）。真正的“独立滚动”需 fork/自研。 |
| 2 | 行号 | ✅ | `line_number(true)` 默认开启；Split 显示 Original/Modified 两套行号，Unified 显示两列行号；Spike 截图可见 1..30。 |
| 3 | 新增、删除、修改行背景高亮 | ✅ | `change_background(true)` 默认；新增绿、删除红；修改行通过配对显示（旧行红+新行绿+行内强调）；`DiffChangeIndicator::{Signs(默认),Bars,None}`。Spike 截图 22-25 新增绿底、23 旧行红底。 |
| 4 | 行内字符级差异 | ✅ | `with_inline_unit(Some(DiffInlineUnit::Character))` → `similar::TextDiff::from_graphemes`；默认 `Word`。限制：仅配对行、行 ≤ 1000 字节（可调 `with_inline_max_line_length`）、相似度 < 0.25 时退化为整行。Spike 用 Word 模式，源码确认 Character 分支。 |
| 5 | Word 级差异 | ✅ | 默认 `DiffInlineUnit::Word`（`from_unicode_words`）；Spike 截图新增行 `// async worker` 等处可见词级强调；源码 `presentation.rs:250-310`。 |
| 6 | 双栏同步滚动 | ✅ | 垂直：整个 Diff 是一个虚拟化 `list`，左右共用行；水平：共用同一 `horizontal_scroll`。Spike 截图为单一滚动条，源码确认。 |
| 7 | 独立滚动模式 | ❌/◐ | 1.0.0 无左右独立滚动（垂直始终同步、水平共用）；文档与源码确认无 API；fork 有 split-panel-scroll。若产品必须“取消同步、左右各自滚动”，需要在 raw GPUI 自研 diff 视图或维护 1.0.0 补丁。 |
| 8 | 文件内搜索 | ❌（需自建） | Diff 组件无搜索 UI/API；可用 `DiffFile::source_lines()` + `DiffSpanHighlight` + `scroll_to_line` 自建（文档给出示例），或对只读 Editor 用自带 Ctrl-F 搜索面板（`SearchPanel`，`EditorState::searchable(true)` 默认）。 |
| 9 | 代码语法高亮 | ✅ | 启用 `gpui-kit` 的 `syntect` feature + `DiffFile::with_language("rust")`；Spike 截图 Rust 关键字/类型/字符串/注释着色正确（Syntect 5.3.0，按 hunk 侧后台解析，>1000B 行跳过）。可换 tree-sitter 语言 feature 或注入 `with_syntax_highlighter`。 |
| 10 | 行级批注入口 | ✅ | `Diff::on_add_annotation(|range,..|)` 在悬停行/选区末尾显示 `+` 按钮；`gutter_markers`+`render_gutter_marker` 可放每行按钮/图标；`annotations` 渲染行下/文件头下卡片；`on_line_click`/`on_line_hover`/`on_text_click` 提供位置。diffie 已用相同方式实现评论气泡/草稿（`app.rs`）。Spike 只编译了 Diff 基础展示，未实际挂接 on_add_annotation。 |
| 11 | 选中连续代码范围添加批注 | ✅ | 行号单击/拖拽/Shift+点击选择连续行；`on_add_annotation` 收到 `DiffLineRange`（若选中行属于选区则给出整个选区）；`selected_lines()`/`DiffEvent::SelectionEnded` 可读取范围；Split 换侧开始新选择，Unified 可跨删/增行。源码/文档/测试确认，Spike 未做 UI 交互测试。 |
| 12 | Hunk 导航 | ✅ | `next_change(cx)` / `previous_change(cx)` 跨文件按变更组跳转（文档称到端点回绕；diffie fork 才改成不回绕）；`DiffState` 内部有 `change_rows`；快捷键需应用绑定。Spike 未绑定按键测试。 |
| 13 | Hunk 接受和拒绝 | ❌（需自建） | 组件只读，不提供 hunk 级接受/拒绝或写回文件；只有 merge conflict 的 Accept Current/Incoming/Both（`resolve_conflict`/`resolved_text`）。需要在 `diff-engine`/`core` 维护 hunk 决策模型，用 header suffix 或 popup menu / line click 触发，并通过重建 patch 或自建视图刷新。 |
| 14 | Hunk 撤销 | ❌/◐ | 无 hunk 撤销；只有冲突解决有 Undo（`resolve_conflict(..., None)`）。应用层需维护命令/决策历史；`set_files` 会重置展开/选择/滚动，需评估交互连续性。 |
| 15 | 大文件虚拟化 | ✅（5k 实测；100k 未测） | 行级虚拟化 `list` + `ListState`，含 annotation 高度测量与滚动条行高估算；Spike 单个 4995→5101 行 hunk（132 KB patch）在内置 2.5s 截图 settle 前完成高亮渲染并正常显示首屏，滚动条比例正常（拖拽后截图可见）；10,000/100,000 行滚动流畅度与首屏时间未实测。注意整文件单 hunk 时后台 `FilePresentation::prepare` 会一次性处理 5000 行两侧（Syntect + similar），100k 行需实测并可能需拆分/按需准备。 |
| 16 | 长行横向滚动 | ✅ | `soft_wrap(false)` 默认，水平滚动条 + `ScrollableMask`（wheel/Shift+wheel）、键盘 Left/Right；Split 下两栏共享水平偏移、行号 gutter 固定；`soft_wrap(true)` 改为换行并增高行。Spike 截图可见横向 scrollbar（dragged 截图右下区域/底部）。 |
| 17 | 空白字符差异显示 | ◐ | 保留源码空白用于复制；Tab 展开显示；仅行尾差异显示 `\ CRLF`/`\ LF`；配对行内空白变化可通过行内 diff 变色（若 ratio 通过）；**没有**空白字符可见化（显示空格/制表符符号）和“忽略空白比较”模式（diffie 应用层用 `git diff --ignore-all-space` 重新加载 patch 实现 pilcrow 按钮）。需在 diff-engine 生成 patch 时支持忽略空白/空白可见，或自建部分渲染。 |
| 18 | 编码和换行符正确处理 | ◐ | 行尾处理较好：解析器区分 CRLF 传输头与源码内 CRLF/LF、支持 `\ No newline at end of file` 并显式显示、行尾变化标签；`DiffFile::parse` 接收 `&str`（**仅 UTF-8**），二进制文件仅识别 `Binary files ... differ`/`GIT binary patch` 并显示摘要；编码探测/转码（GBK、UTF-16、BOM）、文件重命名探测（仅识别 patch 的 rename 头）需应用层完成。 |

### 4.5 Spec 3.3（行级交互）对照

- 鼠标悬停显示操作：`on_add_annotation` 提供 hover 行内 `+` 按钮；`gutter_markers` 可放行级图标/按钮；自定义更多行级操作（接受/拒绝 Hunk、复制代码、复制路径+行号）可用 `on_line_hover` 记录行 + 行尾/悬浮 toolbar（应用层 raw GPUI + Kit Button/Popover）或右键 `ContextMenu`/`PopupMenu`。
- 批注显示在代码附近：`DiffAnnotation::line` + `render_annotation` 直接在对应行下渲染卡片（Split 时行高拉伸），文件级用 `DiffAnnotation::file`；点击卡片打开右侧 Review Panel 由卡片 `on_click` 回调实现（应用保存 `Entity` 句柄更新状态）。
- 复制代码：拖选文本/行号选择 + `Ctrl+C` 或 `selected_text()`；复制路径+行号：`DiffLinePosition::{path, line}` 来自 `on_line_click`/`selected_lines()`（应用层做剪贴板写入）。
- Hunk 接受/拒绝：无原生，需应用层实现（见 4.4 #13/#14）。

---

## 5. Spike 实现与实测

### 5.1 工程结构与 Cargo.toml

`e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate\`：

```toml
[package]
name = "gpuikit-validate"
version = "0.1.0"
edition = "2024"

[workspace]

[dependencies]
gpui-kit = { version = "=1.0.0", features = ["syntect"] }

[profile.dev]
opt-level = 1

[profile.dev.package."*"]
opt-level = 2
```

- 空 `[workspace]` 防止加入父目录 workspace；target 目录在 spike 内。
- 生成脚本：`scripts/gen.py` → `assets/original.rs`（4,996 行/5,000 行级）、`assets/modified.rs`（5,102 行）、`assets/engine.diff`（由 `git diff --no-index --no-prefix --unified=100000 original.rs modified.rs` 生成并把头改为 `diff --git a/src/review/engine.rs b/src/review/engine.rs`，单 hunk `@@ -1,4995 +1,5101 @@`，132,272 字节，含 Rust 各种语法构造与一行中文注释）。
- `src/main.rs`（约 560 行）：`Workbench` 视图，3 栏 `h_resizable("workbench-panes")`：左 `TreeState` 33 个假文件/8 个文件夹 + A/M/D/R 徽标（初始文件窗口 290px，范围 200..460）；中 `TabBar` 切换 `Diff`（Split 或 `--unified` 启动参数）与 `Editor`（只读 5,102 行文件）；右 Review Panel（AI 批注卡片、中文 `TextareaState` 默认值“这里应该使用异步处理”、三个中文按钮“接受 AI 建议 / 坚持原始批注 / 要求进一步解释”、当前决策显示）；底部 `StatusBar`。`--editor` 启动参数用于直接截编辑器页。
- 脚本 `scripts/drag-resize.ps1`、`scripts/click-test.ps1`：真实 Win32 `SetCursorPos`/`mouse_event` 拖拽与点击 + `PrintWindow` 截图，仅结束自己启动的 PID。

### 5.2 构建度量

| 指标 | 实测值 | 说明 |
|---|---|---|
| 干净构建（依赖 + 首次编译 bin） | **808 s（13 分 28 秒），RC=101** | 首次 `cargo build` 600s 超时转后台，最终因我们 `main.rs` 的 6 个编译错误失败；此时依赖已全部编译完成。期间其他调查者并发编译（后续增量出现 `Blocking waiting for file lock on package cache`）。 |
| 修复后增量构建 | **17 s → RC=0**（后续小改 12 s / 11 s） | 仅重新编译 `gpuikit-validate`；依赖复用。 |
| 编译单元数 | 首轮日志 392 个 `Compiling` | 与 `cargo tree -e normal,build` 去重包数 **392** 一致；运行时正常图 `-e normal` 去重包数 **373**（含根包，372 第三方；357 个不同 crate 名）。 |
| 调试二进制 | **40,335,872 bytes（38.47 MiB）** | `target/debug/gpuikit-validate.exe`（dev opt-level=1，依赖 opt-level=2，带 debuginfo）；同名 `.pdb` 386,789,376 bytes；`target/` 3.2 GB。未测 release 构建（预计更小/更慢）。 |
| 窗口打开耗时 | 1.14 s – 7.21 s（capture JSON `seconds_to_window`） | debug 构建、并发编译机器负载下；窗口尺寸 1456x939（窗口外框，居中于 2560x1440），标题 `AI Code Review Workbench - GPUI Kit 1.0.0 Spike`，DPI 96，capture_method `printwindow`。 |
| 运行日志 | stdout/stderr 均为空（0 字节） | 全部截图运行正常退出（由脚本按 PID 停止，`stopped_by_script: true`）。 |
| 残留进程 | 无 | `Get-Process -Name gpuikit-validate` 为空。 |

### 5.3 截图结果与观察

截图均在 `e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate\shots\`：

- `diff-split-v2.png`（主界面，WaitSeconds 90；窗口找到 7.21 s）：
  - 暗色主题生效（背景近黑、顶部标题栏/状态栏深灰、边框可见）。
  - 左栏“Changed Files 33 files”：文件夹 `/` 图标、展开箭头、`crates/core` 等 8 个分组、文件等宽字体标签、右侧彩色 A（绿）/M（黄）/D（红）/R（蓝）徽标，行高 28px 正常不重叠。
  - 中栏顶部 TabBar（`Diff · Side-by-side` 选中下划线、`Editor · Read-only Code`），右侧说明 `Split · Word inline diff · Syntect Rust` 与 `Switch to Unified` 按钮。
  - Diff 区域：文件 header `src/review/engine.rs`、`+181 −75`；hunk 头 `@@ -1,4995 +1,5101 @@`；左右两栏各有行号 1..30，语法高亮（关键字紫、类型/函数蓝、字符串黄绿、注释灰、数字橙）；第 2 行中文注释 `中文注释：这里用于验证 CJK 字形渲染与语法高亮` 正确显示中文（右端因列宽裁切，需横向滚动）；第 22-25 行新增行绿色背景、第 23 旧行红色背景，词级强调可见；右侧滚动条可见；底部状态栏显示 `main · working tree | Added 13 Deleted 2 Modified 15 Renamed 3 | Review Progress 0 / 33 | UTF-8 · LF · Rust`。
  - 右栏 Review Panel：Bot 图标 + 标题；AI 批注卡片（黄色徽标“中等置信度”、路径 `src/review/engine.rs:42`、中文评估正文完整换行）；多行 Textarea 预填“这里应该使用异步处理”；白底主按钮“接受 AI 建议”、描边按钮“坚持原始批注”、幽灵按钮“要求进一步解释”；决策框“当前决策：尚未决策”。
  - 中文无缺字/豆腐块；窗口 1456x939 布局无溢出/错位。
- `diff-unified.png`（`--unified` 启动）：Unified 模式生效，两列行号（Original/Modified 同列显示）、删除行红底 `−`、新增行绿底 `+`、工具栏文案变为 `Unified · Word inline diff · Syntect Rust` / `Switch to Split`，布局正常。注意左侧树滚动位置从 `snapshot.rs` 开始（疑似因鼠标/滚动事件或 capture 时序，非功能问题）。
- `editor-readonly-v2.png`（`--editor` 启动）：中栏显示只读代码编辑器，行号 1..39、缩进参考、Rust Syntect 高亮（`pub struct Worker000`、`impl`、`async fn`、字符串、`//` 注释、数字），第 2 行中文注释完整显示，右侧评审面板不变。第一版 `editor-readonly.png` 只显示 2 行半（见 5.4 修复）。
- `diff-dragged.png`（`scripts/drag-resize.ps1`，真实鼠标拖拽）：左侧分隔条约从 x=300 拖到 x=370，右侧分隔条约从 x=1106 拖到 x=1036；截图显示左栏明显变宽（约 365px，树标签未被裁切）、右栏变宽（卡片文本重新换行）、中栏变窄、成对行在窄列中裁切并可横向滚动；证明 `h_resizable` 在 Windows 上拖拽真实有效。
- `interactive.png`（`scripts/click-test.ps1`，真实鼠标点击）：
  1. 点击 Tab `Editor · Read-only Code` → 切换到只读编辑器；
  2. 点击按钮“接受 AI 建议” → 决策框变成绿色文本 `当前决策：已接受 AI 建议：改为异步处理`；
  3. 点击树 `crates/core` → 该文件夹折叠（箭头变右、子项隐藏、选中有浅蓝底/边框）。
  证明 Kit 的 Tab、Button、Tree、状态刷新在真实窗口交互链路中可用。
- `crop-left.png`：第一版树布局错误的放大裁剪（见下）。

### 5.4 迭代修复的问题（精确错误/现象）

1. **`font_semibold` / `overflow_y_scroll` 编译错误**
   - 错误：`error[E0599]: no method named 'font_semibold' found for struct 'gpui::Div' in the current scope`（6 处）与 `no method named 'overflow_y_scroll' found for struct 'gpui::Div'`。
   - 原因：`font_semibold` 来自 `gpui_kit::component::StyledExt`，未导入；`overflow_y_scroll` 不是 GPUI `Div` 方法（需滚动容器/滚动条扩展，本布局不需要）。修复：导入 `StyledExt as _`；去掉 `overflow_y_scroll`（面板高度足够）。清理未使用的 `WindowExt`、`App` 导入后最终零警告。
2. **树行图标、文字、徽标重叠（第一版 `diff-split.png` / `crop-left.png`）**
   - 现象：文件标签与徽标纵向堆叠、互相覆盖。原因：`ListItem::render` 内部把 `self.children` 放进普通 `div().w_full()`（单列布局），我们直接把 icon/label/badge 作为多个 children 传给 `ListItem`。修复：把所有行内容放进一个 `h_flex().w_full().h_full()...` 单个 child，并用 `.h(px(28.)).py_0().px_0()` 控制行高；随后用外部 `Tree` 渲染 + 自己画展开箭头/Folder/FileText 图标。
3. **Editor 只显示约 2 行（第一版 `editor-readonly.png`）**
   - 现象：`Editor::new(&editor).flex_1().bordered(false).readonly(true)` 放在 `div().flex_1()` 中只渲染 2 行 + 半行第 3 行。修复：加 `.h(gpui::relative(1.))`（与 `examples/editor` 中 `.h(relative(1.))` 一致），之后填满中栏并显示 1..39 行。说明 `Editor` 的 `flex_1` 本身不会自动给出高度（API footgun，文档示例多用固定 `h` 或包一层给高）。
4. **`cmake` 不在 PATH**：Bash 中 `cmake: command not found`（未找到安装路径）；`website/docs/installation.md` 要求 CMake 在 PATH。但在本 feature 组合（默认 + `syntect`）下构建成功，说明这条依赖链不需要 cmake；若启用其他 feature 仍需核实。
5. **VS/链接环境**：未遇到 `link.exe` 或 Windows SDK 缺失问题（系统直接使用 VS 2026 MSVC 工具链构建成功）；未手动配置 `CARGO_TARGET_DIR`。

### 5.5 关键代码片段（均在 crates.io `gpui-kit = "=1.0.0"` 上实际编译通过，摘自 `src/main.rs`）

```rust
extern crate gpui_kit as gpui;

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _, Theme, ThemeMode,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffInlineUnit, DiffMode, DiffState},
    h_flex,
    input::{Editor, EditorState, TabSize, Textarea, TextareaState},
    list::ListItem,
    resizable::{h_resizable, resizable_panel},
    status_bar::StatusBar,
    tab::{Tab, TabBar},
    tree::{TreeItem, TreeState, tree},
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window,
    WindowBounds, WindowOptions, div, prelude::FluentBuilder as _, px, size,
};
use gpui_kit::TaskExt as _;
```

```rust
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let startup = StartupOptions {
        editor_tab: args.iter().any(|arg| arg == "--editor"),
        unified: args.iter().any(|arg| arg == "--unified"),
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workbench::new(window, cx, startup))
            })
            .detach_and_log_err(cx);
        });
}
```

```rust
// Workbench::new — Dark 主题、解析 patch、创建 DiffState / EditorState / TextareaState / TreeState
window.set_window_title("AI Code Review Workbench - GPUI Kit 1.0.0 Spike");
Theme::change(ThemeMode::Dark, Some(window), cx);

let files: Vec<DiffFile> = DiffFile::parse(include_str!("../assets/engine.diff"))
    .expect("generated patch parses")
    .into_iter()
    .map(|file| file.with_language("rust"))
    .collect();
let mode = if options.unified { DiffMode::Unified } else { DiffMode::Split };
let diff = cx.new(|cx| {
    DiffState::new(files, cx)
        .with_mode(mode)
        .with_context_lines(None)
        .with_inline_unit(Some(DiffInlineUnit::Word))
});

let code = include_str!("../assets/modified.rs");
let editor = cx.new(|cx| {
    EditorState::new(window, cx)
        .language("rust")
        .line_number(true)
        .indent_guides(true)
        .soft_wrap(false)
        .tab_size(TabSize { tab_size: 4, hard_tabs: false })
        .default_value(code)
});

let review_input = cx.new(|cx| {
    TextareaState::new(window, cx)
        .rows(4)
        .default_value("这里应该使用异步处理")
        .placeholder("写下你的批注…")
});

let (items, statuses) = build_tree();
let tree = cx.new(|cx| TreeState::new(cx).items(items));
```

```rust
// 3 栏布局
h_resizable("workbench-panes")
    .child(
        resizable_panel()
            .size(px(290.))
            .size_range(px(200.)..px(460.))
            .child(self.render_sidebar(cx)),
    )
    .child(
        resizable_panel()
            .size_range(px(420.)..px(1400.))
            .child(self.render_center(cx)),
    )
    .child(
        resizable_panel()
            .size(px(340.))
            .size_range(px(280.)..px(560.))
            .child(self.render_review_panel(cx)),
    )
```

```rust
// 树：tree(&state, |ix, entry, selected, window, cx| -> ListItem)
let tree_view = tree(&self.tree, move |ix, entry, _selected, _window, cx| {
    let theme = cx.theme();
    let indent = 6. + entry.depth() as f32 * 14.;
    let status = statuses.get(entry.item().id.as_ref()).copied();
    let icon = if entry.is_folder() { IconName::Folder } else { IconName::FileText };
    ListItem::new(ix)
        .h(px(28.)).py_0().px_0()
        .child(
            h_flex()
                .w_full().h_full().pl(px(indent)).pr(px(8.)).gap_1().items_center()
                // ...chevron / icon / 省略中段...
                .child(div().flex_1().min_w_0().truncate().text_sm()
                    .font_family(if entry.is_folder() { theme.font_family.clone() }
                                 else { theme.mono_font_family.clone() })
                    .child(entry.item().label.clone()))
                .when_some(status, |this, status| this.child(status_badge(status, theme))),
        )
});
```

```rust
// 中部：TabBar + Diff / Editor
let tab_bar = TabBar::new("center-tabs")
    .underline()
    .selected_index(self.center_tab)
    .on_click(cx.listener(|this, ix: &usize, _, cx| {
        this.center_tab = *ix;
        cx.notify();
    }))
    .child(Tab::new().label("Diff · Side-by-side"))
    .child(Tab::new().label("Editor · Read-only Code"));

// Diff 页
div().flex_1().min_h_0().min_w_0().child(
    Diff::new(&self.diff)
        .line_number(true)
        .syntax_highlight(true)
        .header_visible(true)
        .sticky_header(true)
        .hover_highlight(gpui_kit::component::diff::DiffHoverHighlight::Both),
)

// 模式切换
this.diff.update(cx, |state, cx| state.set_mode(next, cx));

// Editor 页（必须有高度）
div().flex_1().min_h_0().min_w_0().child(
    Editor::new(&self.editor)
        .flex_1()
        .h(gpui_kit::relative(1.))
        .bordered(false)
        .readonly(true),
)
```

```rust
// Review Panel 多行输入与按钮
Textarea::new(&self.review_input)
    .h(px(112.))
    .aria_label("批注内容")

Button::new("accept-ai")
    .primary()
    .w_full()
    .label("接受 AI 建议")
    .on_click(cx.listener(|this, _, _, cx| {
        this.last_action = SharedString::from("已接受 AI 建议：改为异步处理");
        cx.notify();
    }))

Button::new("keep-original")
    .outline()
    .w_full()
    .label("坚持原始批注")
    .on_click(cx.listener(|this, _, _, cx| { /* ... */ }))

Button::new("ask-explain")
    .ghost()
    .w_full()
    .label("要求进一步解释")
    .on_click(cx.listener(|this, _, _, cx| { /* ... */ }))
```

```rust
// StatusBar
StatusBar::new()
    .left("main · working tree")
    .left(
        h_flex().gap_2()
            .child("Added 13").child("Deleted 2")
            .child("Modified 15").child("Renamed 3"),
    )
    .right("Review Progress 0 / 33")
    .right("UTF-8 · LF · Rust")
```

### 5.6 复现命令（PowerShell）

```powershell
cd e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate
python scripts\gen.py
cargo build
# 主界面（Split Diff）
powershell -NoProfile -ExecutionPolicy Bypass -File e:\codex_ws\ai-diff-rs\tools\capture-window.ps1 `
  -Exe e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate\target\debug\gpuikit-validate.exe `
  -Out e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate\shots\diff-split-v2.png `
  -WaitSeconds 90 -WorkingDirectory e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate
# Editor Tab / Unified
powershell -NoProfile -ExecutionPolicy Bypass -File e:\codex_ws\ai-diff-rs\tools\capture-window.ps1 `
  -Exe ...\gpuikit-validate.exe -Out ...\editor-readonly-v2.png -WaitSeconds 90 -Arguments "--editor"
powershell -NoProfile -ExecutionPolicy Bypass -File e:\codex_ws\ai-diff-rs\tools\capture-window.ps1 `
  -Exe ...\gpuikit-validate.exe -Out ...\diff-unified.png -WaitSeconds 90 -Arguments "--unified"
# 拖拽与点击交互（自定义脚本，仅停止自己启动的 PID）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\drag-resize.ps1 `
  -Exe target\debug\gpuikit-validate.exe -Out shots\diff-dragged.png -WaitSeconds 30
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\click-test.ps1 `
  -Exe target\debug\gpuikit-validate.exe -Out shots\interactive.png -WaitSeconds 30
```

---

## 6. API Notes（编译验证 vs 源码验证）

### 6.1 已在本 spike 编译验证的 API

- **Kit 启动 / Root / 暗色主题**
  - `gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| { gpui_kit::init(cx); ... })`
  - `gpui_kit::open_window(WindowOptions { window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)), ..Default::default() }, cx, |window, cx| cx.new(|cx| Workbench::new(window, cx)))`；`open_window` 内部用 `gpui_kit::base::Root::new(view, window, cx)` 包装，提供 dialog/sheet/notification 宿主与 `window.set_rem_size(theme.font_size)` 缩放联动；返回 `Task<Result<(AnyWindowHandle, Entity<V>), _>>`，用 `.detach_and_log_err(cx)`。
  - `window.set_window_title("...")`（`WindowExt` 非必需；GPUI 原生 `Window::set_window_title` 可用，导入 `WindowExt as _` 会报 unused）。
  - `Theme::change(ThemeMode::Dark, Some(window), cx)` 开启暗色；`cx.theme()`（`ActiveTheme`）读颜色/字体。
  - `use gpui_kit::TaskExt as _;` 提供 `.detach_and_log_err(cx)`。
  - 若需要固定宏 `actions!` 用 `gpui_kit::actions!`；示例里 `extern crate gpui_kit as gpui;` 是为了让 GPUI 宏输出解析到 `gpui` 别名（Kit 文档称现在可直接用 `gpui_kit::*` + `#[gpui_kit::test]`，不强制 `extern crate`；我们的 spike 保留了示例惯例）。
- **Resizable（3 栏）**：`h_resizable("id")`、`resizable_panel().size(px(..)).size_range(px(..)..px(..)).child(..)`；已验证拖拽。
- **Tree / ListItem**：`TreeState::new(cx).items(Vec<TreeItem>)`、`TreeItem::new(id, label).folder(true).expanded(true).children(..)`、`tree(&state, |ix, entry, selected, window, cx| ListItem::new(ix).h(px(28.)).py_0().px_0().child(h_flex()...))`；注意 `ListItem` 多子元素要包在一个 `h_flex` 里。`ListState`/`ListDelegate` 与 `v_virtual_list` 本次未编译，仅源码/文档验证。
- **Editor**：`EditorState::new(window, cx).language("rust").line_number(true).indent_guides(true).soft_wrap(false).tab_size(TabSize { tab_size: 4, hard_tabs: false }).default_value(code)`；`Editor::new(&state).flex_1().h(gpui_kit::relative(1.)).bordered(false).readonly(true)`（`h(relative(1.))` 必须给，否则只按内容/默认行数塌缩）。`gpui-kit` 开启 `syntect` feature 后 `language("rust")` 自动高亮。
- **Textarea / Input**：`TextareaState::new(window, cx).rows(4).default_value("这里应该使用异步处理").placeholder("...")`；`Textarea::new(&state).h(px(112.)).aria_label("批注内容")`；`InputState::new(window, cx).placeholder(..).default_value(..)` 为同源 API（未在 spike 使用，但来自同一 `InputBaseState` 实现）。
- **Button**：`Button::new("id").primary()/outline()/ghost().w_full().label("接受 AI 建议").on_click(cx.listener(|this, _, _, cx| { ...; cx.notify(); }))`；`ButtonVariants` trait 提供 `primary/secondary/danger/warning/success/info/ghost/link/text/custom`，`.outline()` 是 `Button` 固有方法。
- **Diff**：`DiffFile::parse(patch)?.into_iter().map(|f| f.with_language("rust")).collect()`；`DiffState::new(files, cx).with_mode(DiffMode::Split).with_context_lines(None).with_inline_unit(Some(DiffInlineUnit::Word))`；`Diff::new(&self.diff).line_number(true).syntax_highlight(true).header_visible(true).sticky_header(true).hover_highlight(DiffHoverHighlight::Both)`；`state.set_mode(next, cx)`；已验证 Split/Unified/Word 截图。
- **TabBar/Tab**：`TabBar::new("center-tabs").underline().selected_index(0).on_click(|ix: &usize, _, cx| ...).child(Tab::new().label("..."))`；真实点击切换验证。
- **StatusBar**：`StatusBar::new().left(..).left(..).right(..).right(..)`。
- **StyledExt / FluentBuilder**：`font_semibold()` 等字体方法来自 `gpui_kit::component::StyledExt`；`.when_some/.when` 来自 `gpui_kit::prelude::FluentBuilder as _`；`px/relative/size` 来自 `gpui_kit::*`；`cx.listener`、`cx.notify`、`Context<Self>`、`Entity<T>` 均可用。
- **Icon**：`IconName::{Folder, FileText, ChevronDown, ChevronRight, Bot, ...}` 直接 `.child(icon)` 可渲染；需 `with_assets(gpui_kit::assets::Assets)`。默认 101 个图标清单见 `crates/assets/default-icons.txt`。

### 6.2 源码/文档确认、但本 spike 未编译验证的 API（使用前先写小测试）

- **Diff 高级能力**（`component/src/diff/{mod.rs,state.rs,document.rs,decoration.rs}`，`website/component/diff.md` 有完整示例）：
  ```rust
  // 行/文件批注 + 添加批注入口
  Diff::new(&self.diff)
      .annotations([
          DiffAnnotation::line("review-comment-42",
              DiffLinePosition::new("src/main.rs", DiffSide::Modified, 3)),
          DiffAnnotation::file("review-summary", "src/main.rs"),
      ])
      .render_annotation(|annotation, _, _| {
          // annotation.id() / path() / position()
          div().child(annotation.id().to_string())
      })
      .on_add_annotation(cx.listener(|this, range: &DiffLineRange, _, cx| {
          this.start_comment(range.clone(), cx);
      }))

  // 行背景、行内 span、gutter marker
  Diff::new(&self.diff)
      .decorations([DiffDecoration::new(
          DiffLineRange::new("src/main.rs", DiffSide::Modified, 10, 12),
      ).with_background(cx.theme().warning.opacity(0.2))])
      .span_highlights([DiffSpanHighlight::new(
          DiffLinePosition::new("src/main.rs", DiffSide::Modified, 10), 4..9,
      ).with_underline()])
      .gutter_markers([DiffGutterMarker::new(
          "overflow", DiffLinePosition::new("src/main.rs", DiffSide::Modified, 10),
      ).with_label("Possible overflow")])
      .render_gutter_marker(|marker, _, _| Button::new(marker.id().clone()).ghost().xsmall())

  // 自定义 header 槽位（放“接受/拒绝 Hunk”等按钮）
  Diff::new(&self.diff)
      .render_header_suffix(|file, _, _| div().child(format!("{} lines", file.additions())))

  // 后台自定义高亮器（返回每 side/hunk 的 byte range + HighlightStyle）
  DiffState::new(files, cx)
      .with_syntax_highlighter(|language, text| my_highlighter::highlight(language, text))

  // 导航/批量折叠/替换文件
  self.diff.update(cx, |state, cx| {
      state.set_all_files_collapsed(true, cx);                // 1.0.0 有
      state.set_files_collapsed(["a.rs", "b.rs"], true, cx);  // 1.0.0 有
      state.next_change(cx);
      state.previous_change(cx);
      state.scroll_to_line(DiffLinePosition::new("src/main.rs", DiffSide::Modified, 12), cx);
      state.set_files(updated_files, cx); // 会重置展开/选择/冲突/滚动
      state.set_inline_unit(Some(DiffInlineUnit::Character), cx);
  });

  // 非 patch 构造入口
  let source = DiffFile::unchanged("src/retry.rs", &text);
  let parts = DiffFile::excerpts("src/retry.rs", [(40, &a), (90, &b)]);
  let merge = DiffFile::parse_conflicts("src/retry.rs", &working_text)?;
  ```
  事件：`DiffEvent::{SelectionStarted, SelectionChanged, SelectionEnded, FileCollapsed, FileExpanded, ConflictResolved, Scrolled}`（`#[non_exhaustive]`，需通配分支）。`DiffFile::new` 为 `pub(crate)`，外部不能直接构造。
- **Editor 搜索/重设值/只读**：`editor.set_highlighter(language, cx)`、`editor.set_value(code, window, cx)`、`editor.open_search(false, cx)`、`editor.set_search_query("needle", true, cx)`、`editor.next_search_match(cx)`、`editor.previous_search_match(cx)`、`editor.close_search(cx)`；`EditorState::new(window,cx).searchable(false)` 可禁用内置 `Ctrl-F` 面板；文档确认 `readonly(true)` 仍可聚焦/选择/复制/搜索但拒绝用户编辑，程序化 `set_value` 仍生效（本 spike 未模拟键入验证后者）。
- **命令面板**（`component::command`）：`CommandState::new(window, cx)`；`Command::new(&state).group(CommandGroup::new().label("Review").item(CommandItem::new().label("Next Change").icon(IconName::...).action(Box::new(NextChange))))...on_query(..).on_confirm(..).on_cancel(..)`；可放进 `window.open_dialog(cx, |dialog, _, _| dialog.title("Commands").child(Command::new(&state)))`（diffie-rs `palette.rs` 有完整参考）。
- **Dialog / Notification / Tooltip / Popover / Menu**（`WindowExt`、`Root`）：
  - `window.open_dialog(cx, |dialog, window, cx| dialog.title("...").child(...).on_ok(|_, window, cx| true))`；`window.open_alert_dialog(cx, |alert,..| alert.warning().title(..).description(..))`；`window.close_dialog(cx)`。
  - `window.push_notification(Notification::success("已保存").title("Review"), cx)`；`Notification::new().info(..).autohide(true).placement(Anchor::TopRight)`。
  - `Popover::new("id").trigger(...).content(|_,_,_| ...)`；`ContextMenuExt::context_menu` 配合 `PopupMenu`/`PopupMenuItem::new("Accept Hunk").on_click(..)`；`DropdownMenu` trait 用于按钮下拉；`Tooltip::new("...")` 或 `Button::tooltip(..)`。
  - 这些需要 `gpui_kit::init(cx)` 与 `gpui_kit::open_window` 的 Root 宿主；在对话框 builder 中不要每次重建持久 Entity（文档明确 builder 可能重复调用）。
- **主题文件与缩放**：
  ```rust
  use gpui_kit::component::theme::{Theme, ThemeRegistry};
  ThemeRegistry::watch_dir(PathBuf::from("./themes"), cx, move |cx| {
      if let Some(theme) = ThemeRegistry::global(cx).themes().get("Ayu Dark").cloned() {
          Theme::update(cx, |current| current.apply_config(&theme));
      }
  })?;
  ```
  `theme.font_size` 同时作为 UI zoom（Root 调 `window.set_rem_size(cx.theme().font_size)`）；`theme.mono_font_size` 控制代码字号；可用 `Theme::update(cx, |t| { t.font_size = px(18.); t.mono_font_size = px(15.); })`。
- **Kbd / KeyBinding**：`gpui_kit::actions!(app, [NextChange, PreviousChange, OpenPalette]);`；`cx.bind_keys([KeyBinding::new("]", NextChange, Some("Workbench")), KeyBinding::new("ctrl-shift-p", OpenPalette, Some("Workbench"))]);`；视图元素 `.key_context("Workbench").on_action(cx.listener(...))`；`Kbd::new(Keystroke::parse("ctrl-shift-p").unwrap())` / `Kbd::binding_for_action(&OpenPalette, None, window)`。
- **Dock / DataTable / VirtualList / List**：参考 `website/component/{dock,data-table,virtual-list,list}.md` 与 `examples/dock/src/main.rs`；本次未编译。
- **Theme 内置主题**：`themes/` 21 个 JSON（含 catppuccin、gruvbox、ayu、tokyonight、solarized 等），文档称 38 个主题选择；`Theme::change(ThemeMode::Dark, None, cx)` 默认暗色。

---

## 7. 结论与建议（Verdict）

1. **GPUI Kit 1.0.0 可以作为本产品的 UI 基座（通过 Windows 11 验证）**。推荐 `gpui-kit = "=1.0.0"`（默认 features + `syntect`），**精确锁版本**并提交 `Cargo.lock`；应用不直接依赖 `gpui`/`gpui_platform`，统一 `use gpui_kit::*` 与 `gpui_kit::component::*`。若将来需要直接引用 GPUI，必须同样精确 `=0.3.0`，避免与 Kit 固定的 snapshot 产生类型冲突。
2. **UI 采用“Kit 组件为主 + 关键部分 raw GPUI/自研”的混合策略**：
   - **直接用 Kit**：`init`/`open_window`(Root)、Theme（暗色 + 主题文件 + 字号缩放）、`h_resizable` 三栏、`Tree` 文件树（自定义状态徽标）、`TabBar`、`Textarea/Input`、`Button`、`StatusBar`、`Command` 命令面板、`Dialog/Notification/Popover/Menu/Tooltip`、`Kbd`/KeyBinding、`Icon`、`Editor`（只读预览/搜索）、`Diff`（作为 v1 主 diff 渲染器）。
   - **自研（放在 `core`/`diff-engine`/`ui-diff` 应用层，GPUI-free 模型）**：规范 13 的 `DiffFile/DiffHunk/DiffLine` 模型（imara-diff 行 diff + similar 3.3.0 词/字符 diff，或与 Kit 对齐用 similar 2.7 以减少重复版本）；统一 patch 文本适配层（生成带完整上下文/可配置上下文的 patch 喂给 `DiffFile::parse`）；hunk 接受/拒绝/撤销与对应写回/重建逻辑；Diff 内搜索（基于 `DiffFile::source_lines` + `DiffSpanHighlight` + `scroll_to_line`）；忽略空白/空白字符显示策略；编码/换行转换、重命名/二进制识别；diff 缓存与后台可取消计算（`cx.background_spawn` + `Task`，或更上层的自己的 executor/channel，保证 UI 线程不做 Git/计算）。
   - **必要时 raw GPUI 自研 diff 视图**：如果产品把“左右独立滚动（spec 3.2 #7）”“hunk 级接受/拒绝/撤销后的局部重排”“空白字符可视化”“100k 行超大单 hunk 交互”列为 v1 硬需求，Kit Diff 的只读 + 共享滚动模型会限制实现；届时应评估基于自有 Diff 模型写 raw GPUI diff 视图（复用 Kit 的 `Scrollbar`、主题、按钮/菜单、`ListView` 原语），而不是 fork 整个 Kit。建议先做 v1 Kit Diff 版本，再用 10k/100k 行真实仓库 benchmark 决定是否自研。
3. **不要依赖 diffie-rs 的 Kit fork**：它固定 `=0.9.1`、基于 v0.9.1 的 `diff-conflict-resolv2` 分支、整体 patch 四个 Kit crate，不能用于 1.0.0；且 1.0.0 已合入其中三项能力（批量折叠、sticky header、文本指针事件）。只参考它的应用层实现（评论卡片、gutter marker、命令面板、主题/字体方案、`--ignore-all-space` 重新加载 patch）与启动/打包经验。
4. **不要引入 WebView 系**：不要加 `gpui-webview`、`gpui-shell`、`wry`、`webview2-com`、`tao`、`cef`；不要启用 `gpui-fast`（本期）；定期用 `cargo tree -e normal` 校验正常依赖图无 wry/webview/gpui-fast（不要只看 `Cargo.lock`，因为可选 `gpui-fast` 会出现在 lock 中）。
5. **版本/打包策略**：精确 pin `gpui-kit = "=1.0.0"`，`syntect` 按需；`similar` 若业务核心用 3.3.0 需意识到与 Kit 内部 2.7 并存（Cargo 允许，体积/编译略增）——建议核心 diff 引擎与 UI 解耦，核心按 spec 用 3.3.0，或者 v1 统一 2.7 并在报告中注明偏差；不启用 tree-sitter 语言包（Syntect 已满足 spec 的高亮与体积要求，除非需要语法感知折叠/LSP 语法树）；随包附带 Apache-2.0 + Lucide ISC + Feather MIT 许可文本，运行 cargo-deny 做传递依赖审计。

---

## 8. 风险与缓解

| 风险 | 严重度 | 说明与证据 | 缓解 |
|---|---|---|---|
| `gpui-kit` / GPUI API 高频演进 | 高 | 0.8.x → 0.13.x → 1.0.0；1.0.0 把 GPUI 从 `gpui-pre` 切到官方独立 `gpui 0.3.0`（kit 仍依赖 `gpui-pre-macros 0.3.16`）；克隆 main 与 1.0.0 在 `gpui-base` 已有小差异；`release-notes.md` 只写到 v0.8.0，部分网站文档仍写 `gpui-pre 0.3.8`，文档滞后。 | 精确 pin `=1.0.0` + 提交 `Cargo.lock`；升级前跑完整 spike/回归与截图对比；不直接依赖 `gpui`；以 crates.io 1.0.0 源码与编译结果为准而不是网站旧文档。 |
| Diff 组件能力缺口：无 hunk 接受/拒绝/撤销、无独立分栏滚动、无内置搜索、无空白可视化/忽略空白、`DiffFile::new` 私有 | 高 | spec 3.2 #7/#8/#13/#14/#17 与 3.3 的一部分必须应用层补齐；Kit 只读且只解析 patch；共享水平滚动见 `website/component/diff.md` 与源码。 | 自有 GPUI-free diff 模型 + patch 适配器；hunk 决策/撤销由 core 管理并通过 header suffix/菜单/自定义 UI 操作；搜索可用 `source_lines`+`DiffSpanHighlight`+`scroll_to_line`；若硬需求冲突大，v2/早期评估 raw GPUI diff 视图（复用 Kit 原语）而非 fork。 |
| `gpui-base` 单例冲突 / fork 分叉 | 高 | diffie 注释明确“全家桶必须单一来源，否则两份 gpui-base 冲突”；其 fork 基于 0.9.1。 | 所有 Kit crate 只来自 crates.io 同一版本 `1.0.0`；绝不 `[patch.crates-io]` 混用 git fork；如果必须定制 1.0.0，四个 crate 一起 patch 同一 commit 并在 CI 用 `cargo tree -d` 检查重复。 |
| 大文件性能（10k / 100k 行 Diff、5000 行整文件单 hunk） | 中 | 5,000 行单 hunk 在 debug + 2.5s settle 内正常；100k 未实测；`FilePresentation::prepare` 按文件侧一次处理，Syntect + similar 行内 diff 对 100k 行可能秒级占 CPU/内存；长行 >1000B 跳过；整文件 patch 文本序列化/parse 也需基准。 | 在 Phase 0/1 增加 10k/100k 行基准（diff 生成、patch 适配、首屏、滚动 FPS、内存）；后台线程 + 取消（新请求替换 `Task`）；按文件/按 hunk 懒加载，必要时调大 `inline_max_line_length` 限制或对超大文件禁用行内 diff；评估 `gpui-fast` 作为后期性能选项。 |
| Windows 平台测试/自动化能力受限 | 中 | `crates/kit/TESTING.md`：pinned GPUI 平台 crate 在 Windows 无 headless renderer，`rendering` 测试目标在 Windows 跳过；`docs/DRIVER.md`：Windows 无 offscreen renderer，无截图/录屏；我们只能真实窗口 + PrintWindow 截图验证。 | CI 在 Windows 跑交互/布局 test-support 套件 + 真实窗口截图基准（如本次 `capture-window.ps1`）；关键视觉/滚动/IME 写原生冒烟；不要把 headless 渲染测试作为 Windows 门禁。 |
| 中文 IME 组合输入未验证 | 中 | 代码有 `EntityInputHandler` 实现与单元测试（“你”/“あ”/候选框回退），但 Kit 自己注明 OS IME 原生集成仍需人工测试；本次只验证了 CJK 字形显示。 | 在真实 Windows + 微软拼音下测 Textarea/Input/Editor：组合字符、候选窗位置、取消、长文本、高 DPI、多 monitor；必要时用 Kit `TestInput` 做可重复回归。 |
| Windows 专项 UI footgun（树行布局、Editor 高度、字体 trait） | 中 | 本次亲历：`ListItem` 多 children 纵向堆叠；`Editor` 需 `.h(relative(1.))`；`font_semibold` 需 `StyledExt`；`overflow_y_scroll` 不存在。 | 在 `ui-*` 内封装自己的行组件/Editor 包装，避免每个页面重复踩坑；记录在团队开发指南；新增组件先做最小截图冒烟。 |
| 构建/开发反馈成本高 | 中 | 运行时正常图 373 包（392 含 build）；干净构建 808 s（机器并发）；debug 二进制 40.3 MB + PDB 387 MB；增量 11-17 s。 | 精确 feature 选择（无需 tree-sitter 语言包）；共享 target/cache；CI 缓存 cargo registry/target；关注 sccache/PGO；发布构建测时/测体积。 |
| 许可/合规遗漏 | 中 | 根目录无 `LICENSE` 文件名、文档 CC BY 4.0、图标 ISC/MIT；传递依赖未审计；GitHub 显示 NOASSERTION 原因未直接复核（API 限流）。 | 随产品附带 `LICENSE-APACHE`、`LICENSE-LUCIDE`、GPUI/Zed Apache-2.0 归属与 NOTICE；建立 THIRD-PARTY-NOTICES；运行 cargo-deny/audit；不复制网站文档/插图进发行物（或按 CC BY 4.0 署名）。 |
| 启动/首屏耗时（debug 观测 1.1–7.2 s） | 低/中 | 当前为 debug + 并发负载测量，含 40MB 调试二进制加载/驱动初始化；不代表 release。 | 后续做 release 构建与冷启动测量；优化资源内嵌/图标（默认只内嵌 101 个图标而非 AllAssets）；主题与文件后台加载。 |
| `similar` 版本分裂（2.7 vs 3.3） | 低 | `gpui-component 1.0.0` 依赖 `similar 2.7`，spec 指定 `similar 3.3.0`。 | 核心 diff-engine 用 3.3.0 并接受 UI 内部 2.7 并存（包体积小）；或评估 2.7 API 是否满足需求后统一，实测后决策。 |

---

## 9. 未验证 / 假设清单

- **未验证**：
  - 100,000 行 Diff 的虚拟化渲染、内存、滚动 FPS；10,000 行流畅度；超大单 hunk 的后台准备耗时与是否可取消。
  - hunk 接受/拒绝/撤销（Kit 不提供，未实现）；per-panel split scrolling（Kit 不提供，未实现）；Diff 内搜索 UI；空白字符显示/忽略空白比较；编码探测/转码（GBK/UTF-16/BOM）。
  - 真实中文输入法（微软拼音）组合输入与候选框定位；Clipboard 复制/快捷键（Ctrl+C/A 等）；只读 Editor 拒绝键入（源码/文档声称支持，未模拟按键）；Editor 内置 Ctrl-F 搜索面板；Tree 右键菜单/Popover/Dialog/Notification/Tooltip/Dock/Command/DataTable/VirtualList/List 的实际运行（仅源码/文档确认）。
  - 窗口 resize、Windows 150%/200% 缩放、多显示器、主题文件热加载、字体族/字号动态修改、浅色主题。
  - release 构建时间/二进制大小/启动耗时；安装包/签名/Windows manifest（gpui-kit 默认是否自带 DPI/Common Controls manifest 未检查产物）。
  - 传递依赖许可证合规（cargo-deny 未运行）；GitHub 许可元数据 NOASSERTION 的 API 直接复核。
  - `default-features = false` 最小 feature 组合构建；`gpui-fast` 后端；tree-sitter 语法高亮/折叠路径。
- **假设**：
  - GitHub 显示 NOASSERTION 是因为根目录 `LICENSE-APACHE` 命名 + 多许可文件，而非存在未声明限制（已从仓库文件与每个 crate 的 `license` 字段确认 Apache-2.0/ISC/MIT/CC BY 4.0 声明）。
  - 默认 icons 的 101 个 SVG 足以覆盖主要 UI 图标需求；若不足需用 `icon_assets!` 或 `AllAssets`（会增加二进制体积，文档给数据：默认 44.28 KiB SVG 数据，AllAssets 731.45 KiB，stripped release 约 +1.02 MiB，Linux 测量）。
  - `website/component/diff.md` 与 1.0.0 源码一致（已核对 diff 目录源码一致；文档的“`Split` 两栏一起水平滚动”与源码 `split_offset` 一致）。

---

## 10. 附件与可复现材料

- Spike 工程：`e:\codex_ws\ai-diff-rs\spikes\gpuikit-validate\`
  - `Cargo.toml`、`Cargo.lock`（含 `gpui-kit 1.0.0` checksum `2b2797e8...`、`gpui-component 1.0.0` checksum `9f7120d6...`、`gpui 0.3.0` checksum `92c89216...`）
  - `src/main.rs`（完整可运行视图）、`scripts/gen.py`、`scripts/drag-resize.ps1`、`scripts/click-test.ps1`
  - `assets/original.rs`（4,996 行）、`assets/modified.rs`（5,102 行）、`assets/engine.diff`（132,272 bytes，1 个 hunk）
  - `build.log`（首轮 808s，392 Compiling，末尾为我们的编译错误）、`build2.log`、`build3.log`、`build4.log`（最终成功、零警告）
  - 截图与日志：`shots/diff-split-v2.png`、`shots/diff-unified.png`、`shots/editor-readonly-v2.png`、`shots/diff-dragged.png`（+ `.before.png`）、`shots/interactive.png`、`shots/diff-split.png` & `crop-left.png`（第一版树布局问题）、各 `.stdout.txt`/`.stderr.txt`（均 0 字节）
- 只读上游：`e:\codex_ws\_upstream\gpui-kit`（`crates/component/src/diff/*`、`website/component/diff.md`、`website/component/resizable.md`、`website/component/editor.md`、`themes/*.json`、`LICENSE*`、`crates/assets/LICENSE-LUCIDE`、`crates/kit/TESTING.md`）；`e:\codex_ws\_upstream\diffie-rs`（`Cargo.toml`、`CHANGELOG.md`、`deny.toml`、`crates/app/src/app.rs`、`crates/app/src/app/palette.rs`）
- 报告：`e:\codex_ws\ai-diff-rs\docs\research\02-gpui-kit.md`
