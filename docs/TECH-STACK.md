# 技术栈、三方依赖与原创价值说明（写给 C++ 客户端程序员）

> 日期：2026-12-17（依赖版本与 GitHub star 数为当日快照）  
> 读者：熟悉 C++ 客户端 / Windows 桌面开发，对 Rust 生态、Cargo 和当前仓库的库选型不熟，希望在决定「继续加强阶段一体验」还是「推进阶段二 AI 工作流」之前，先把技术链路和价值边界看清楚。  
> 相关文档：[ARCHITECTURE](ARCHITECTURE.md)、[DECISIONS](DECISIONS.md)、[AI-WORKFLOW](AI-WORKFLOW.md)、[PROGRESS](PROGRESS.md)、[技术调研](research/)。

---

## 0. 一页结论（TL;DR）

1. **不是一个套壳 Demo**：仓库有 12 个内部 crate、约 6.98 万行 Rust 源码（`src/`，不含文档与测试辅助）、461 个通过的自动化测试。GPU 渲染、Git 对象解析、Diff 算法、语法分词、编码转换、SQLite 这些「底层引擎」确实由成熟库承担；我们的工作在**领域流程、正确性约束、性能编排和交互体验**上。
2. **直接第三方依赖并不多**：`rw-app` 直接依赖 9 个条目（其中 5 个是内部 crate），真正的外部运行库是 `gpui-kit`、`serde_json`、`anyhow`、`tracing`、`tracing-subscriber`；Git/Diff/高亮/编码/SQLite 等库分别落在下层 crate 中。Cargo.lock 里看起来有 900+ 条记录，是因为 Rust 生态会把一个项目拆成大量细粒度 crate（例如 `gix-*` 约 70 个、`windows-*` 面向各版本/目标），并且锁文件包含跨平台与可选依赖；Windows 下实际参与构建的包约 440 个，其中绝大多数是 `gix-*` / `gpui-*` / `windows-*` 的子 crate。
3. **最大价值不在「把库拼起来」本身**，而在三层：
   - **阶段一（当下可用的无 AI 工作台）**：原生 GPU 渲染、无 WebView、大文件/大仓库性能路径（虚拟化、懒语法高亮、并行扫描、Blame 提速与 LRU 缓存、快速打开排序模糊搜索）、兼容历史编码与换行语义；
   - **阶段二（已铺好的领域底座）**：只读用户仓库与私有不可变快照隔离、`Annotation` 锚点/重定位不猜绑、四轴独立状态机（AI 评估 / 人工决策 / 实现状态 / 审批）、受限 AI 文件协议与严格导入校验、人工批准 + 预检/事务/回滚/Undo 的 Apply；
   - **工程约束**：`tools/check.ps1` 强制分层依赖规则（业务层不碰 GPUI、UI 不碰 Git/SQLite、只有 `rw-apply` 能写用户工作区）、`unsafe_code = deny`、`unwrap/expect/panic = deny`、真实 Git 仓库端到端测试与差分对拍测试。
4. **主要风险/短板**：GPUI 0.3.0 年轻、生态与文档不如 Qt/MFC，锁定版本后升级需要投入；目前只面向 Windows 11（D3D11/DirectComposition/DirectWrite）；`git.exe` 仍是外部运行时依赖（Blame 与 `git config` 等）；Rust 编译时间与 47 MB 左右的 release 体积高于同类 C++ 小工具；阶段二底层在历史测试报告中仍有若干待收敛缺陷（见 `docs/reports/defects-r3a.md`）。
5. **下一步怎么选**：如果目标是「先形成团队每天愿意用的生产力工具」，优先做阶段一体验打磨的 ROI 更高（功能已成型、反馈周期短）；如果目标是形成**差异化的工作流/治理能力**（受控版本 + AI 评估 + 人工决策 + 可追溯 Apply），阶段二的代码底座已经写好大半，真正的门槛是产品规则拍板（`docs/AI-WORKFLOW.md` §11 的 14 个开放问题）与端到端验证，而不是从零起步。

---

## 1. 给 C++ 开发者的 Rust / Cargo 心智映射

先不急着看库表。把 Rust 工具链和 C++ 常见概念对照一下，读后面的依赖表会轻松很多。

| C++ 世界 | 本仓库 / Rust 世界 | 说明 |
|---|---|---|
| `.sln` / 多工程 | Cargo **workspace**（根 `Cargo.toml`，`members = ["crates/*"]`） | 12 个 crate 共用一个 `target/`、一份 `Cargo.lock` |
| 一个静态库工程 / vcxproj | 一个 **crate**（`crates/app`、`crates/core`…） | `lib.rs` 是库入口，`main.rs` 是可执行入口；`crates/app` 产出 `review-workbench.exe` |
| `CMakeLists.txt` + `vcpkg.json`/`conanfile` | `Cargo.toml` + `Cargo.lock` | 依赖、feature、构建配置都写在同一份 TOML；锁文件精确固定传递依赖版本与校验和 |
| `#include` + `namespace` | `mod` + `use` | `crate::foo::bar` 相当于同工程下的命名空间路径 |
| 纯虚类 / concepts | **trait** | 例如 `EventEmitter`、`Focusable`、`Render`；泛型是单态化，类似模板但不靠头文件展开 |
| `std::shared_ptr<T>` | `Arc<T>`（跨线程）/ `Rc<T>`（单线程） | 引用计数；`Arc` 配合 `Send + Sync` 才能跨线程 |
| `std::unique_ptr<T>` / 值语义 + RAII | `Box<T>` / 默认**所有权 + move** | 资源释放靠析构/所有权，不靠 GC；`Drop` 类似 RAII 析构，但编译器静态检查借用与移动 |
| `std::mutex` + 外部数据 | `Mutex<T>` / `RwLock<T>` | 数据被锁「包住」，不拿到锁就拿不到 `T`，从类型上杜绝忘记加锁 |
| `std::optional<T>` | `Option<T>` | `None` / `Some(v)`，配合 `if let` / `?` |
| 异常 / `std::expected<T,E>` / `HRESULT` | `Result<T, E>` + `?` | 库 crate 用 `thiserror` 定义明确错误枚举；应用边界用 `anyhow` 汇总。`?` 类似自动传播错误，不需要写 try/catch |
| `std::thread` + 线程池 + 消息队列 | `cx.spawn` / `cx.background_spawn` + `Entity` 更新 | GPUI 的 UI 线程是前台执行器；`background_spawn` 把阻塞工作放到后台线程池；结果通过 `WeakEntity::update` 回到 UI 实体 |
| 取消令牌 / 请求 id(gen) | `AtomicBool` 取消标志 + `generation: u64` | 每个后台任务带代次；新请求递增代次，旧结果回来直接丢弃 |
| 宏 / 代码生成（protobuf、Qt moc） | `derive` 宏（serde、thiserror 等） | 编译期生成序列化 / 错误实现；不是反射运行时 |
| 预编译脚本 / CMake custom command | `build.rs` | 本仓库只在 `crates/app` 用它嵌入 Windows `.rc` 版本资源 |
| `clang-format` / `clang-tidy` / `/W4 /WX` | `rustfmt` / `clippy -D warnings` | 门禁 `tools/check.ps1` 每轮都跑 |
| `/permissive-`、无裸指针要求 | `#![deny(unsafe_code)]`、`unwrap_used/expect_used/panic = deny` | 整个 workspace 禁止 `unsafe`；生产代码禁止随手 `unwrap`（测试模块除外） |
| Direct2D/Skia + 自绘控件 | GPUI（D3D11 + DirectComposition + DirectWrite） | 没有 WebView/CEF/Electron/HTML；界面树是 Rust 代码构造 |
| `toolchain` / vcpkg triplet | `rust-toolchain.toml` | 固定 `1.100.1`、`x86_64-pc-windows-msvc`、`rustfmt` + `clippy`；`edition = "2024"`，MSRV 1.95 |

> 对 C++ 程序员最重要的三点：  
> 1) **没有头文件 / ABI 兼容烦恼**：Rust crate 源码一起编译，类型系统和所有权由编译器检查；  
> 2) **库错误处理强制显式**：没有隐式抛异常穿越 FFI；我们的边界几乎是「每个调用都返回 Result」；  
> 3) **crate 很小、很多**：一个 `gix` 背后是几十个 `gix-*` 子 crate，一个 `windows` 背后是多个版本的 `windows-*`，这是 Rust 生态常规做法，不代表业务代码重。

---

## 2. 当前技术链路（从启动到一次文件读取 / Blame）

### 2.1 总图

```text
review-workbench.exe (rw-app)
  │
  ├─ 启动 / 参数解析 cli.rs（--data-dir / 仓库 / 比较文件 / --demo-review / --help …）
  ├─ app_env.rs：解析数据目录、human name（git config → 环境变量/用户名）
  ├─ logging.rs：tracing → stderr + <data-dir>/logs/workbench.log
  ├─ GPUI 窗口（gpui-kit → gpui 0.3.0 + gpui_platform_windows + gpui_renderer_d3d11）
  │    └─ 前台 UI 线程：输入、状态机、渲染树；不做阻塞 IO / Git / 大计算
  │
  ├─ Workbench（crates/app，UI 与后台任务编排的「组合根」）
  │    ├─ Welcome / Compare / Repo / Session 四种工作区状态
  │    ├─ 后台任务：cx.background_spawn + generation/cancel
  │    │    ├─ repo_job / diff_job / syntax_job / session_job / agent_job / apply_job
  │    │    └─ 结果回 UI：WeakEntity::update；过期代次直接丢弃
  │    ├─ 视图：rw-ui-diff（DiffView / FileView / CodePane）
  │    │         rw-ui-review（Review Panel）
  │    └─ 所有 Git / SQLite / 工作区访问只经 rw-service
  │
  └─ rw-service（应用服务层，与 GPUI 无关）
       ├─ rw-git-backend   ← gix（只读访问用户仓库）
       ├─ rw-diff-engine   ← gix-imara-diff / similar / syntect / two-face / encoding_rs / chardetng
       ├─ rw-annotation    ← 锚点哈希、重定位状态机
       ├─ rw-ai-review     ← AI 评估模型、校验、冲突检测、Prompt
       ├─ rw-agent-bridge  ← Review Package 导出 / Agent Result 严格导入（JSON 文件协议）
       ├─ rw-persistence   ← rusqlite（应用 SQLite）+ 私有 bare 快照库（gix）
       ├─ rw-apply         ← 唯一允许写用户工作区的组件：预检/备份/journal/原子替换/Undo
       └─ rw-core          ← 领域模型、版本、四轴状态机、审计事件（无 IO、无 GPUI）
```

依赖方向由 `tools/check.ps1` 的 `arch` 步骤检查，关键规则：

- 除 `rw-app`、`rw-ui-diff`、`rw-ui-review` 外，任何 crate 不依赖 GPUI；
- `rw-ui-diff` / `rw-ui-review` 不依赖 Git / SQLite / Apply / Service；
- `rw-app` 不直接依赖 `gix` / `rusqlite` / `rw-git-backend` / `rw-persistence` / `rw-apply`，统一走 `rw-service`（决策 D-022）；
- 依赖图禁止出现 `wry`、`webview2*`、`gpui-webview`、`gpui-shell`、`tao`、`cef*`、`electron*`、`gpui-fast*`（决策 D-001）。

### 2.2 阶段一的一次典型链路

**打开仓库（大仓库实测约 4.7 s 完成首屏扫描）**

```text
repo_job::open_repo / scan_repo
  ├─ 线程 1: rw-git-backend.status()      （gix status，HEAD ↔ Index ↔ Worktree + untracked）
  ├─ 线程 2: rw-git-backend.log()         （最近 200 条提交）
  └─ 线程 3: rw-git-backend.head_tree_paths()（HEAD 树路径，不读 blob）
        ↓
RepoSnapshot → RepoState（分组 / 文件树 / 徽标 A M D R U ?）
  → File 标签页：默认折叠的虚拟化目录树；筛选 / Ctrl+P 为按匹配度排序的扁平列表
  → 自动打开第一个变更文件的 Diff
```

**打开一个文件 Diff**

```text
点击变更文件 / 历史文件 / 文件树
  → DiffTarget（HeadWorktree / HeadIndex / IndexWorktree / Untracked / CommitFile / CompareFile / Conflict）
  → [后台] repo_job::run_repo_diff
        ├─ 读取两侧字节（工作区原始字节 / HEAD / Index / 某提交 / git 归一化工作区内容）
        ├─ rw-diff-engine：解码（BOM → 严格 UTF-8 → chardetng 猜测且要求逐字节往返）
        ├─ rw-diff-engine：行 Diff（gix-imara-diff Histogram/Myers + 缩进启发式 + hunk 合并 + 完整双栏对齐）
        └─ 行内 Diff 按需：similar（Unicode 词 / 字符 / 字素）+ 相似度配对
  → DiffView（GPUI uniform_list 只渲染可见行）
        ├─ 视口懒语法：SyntaxRangeRequested → syntax_job（syntect + 增量检查点，后台算可视区 ± 预取）
        └─ 行内高亮 / 空白显示 / 查找 / 跳转行 / 行选择复制 / Hunk 决策（仅内存）
```

**单文件阅读与 Blame**

```text
文件树点击（任意文件，无论是否变更）
  → open_repo_file → repo_job::read_repo_file
        ├─ 工作区文件存在：原始字节（超限先看 metadata 大小），解码按编码探测链路
        └─ 工作区文件缺失（已删除）：回退 HEAD 版本并标注
  → FileView：行号 + 视口懒语法 + 横向滚动 + 行选择/Ctrl+C + 查找/跳转 + 滚动指示条
        ├─ 每文件记忆阅读位置（视口顶部行）
        └─ 滚动 / 查找 / 键盘翻页均在 GPUI 视图内；语法请求回 Workbench 后台任务

Blame 模式
  → rw-service::RepoHandle::blame_file
  → rw-git-backend：只读 git blame -M --porcelain -- <path>（工作区含未提交行；删除回退 HEAD）
  → 解析 porcelain（作者/时间/摘要/完整提交 ID；短 ID 取前 7 位）
  → Workbench::blame_cache（最多 20 个文件 LRU，F5/新仓库清空）
  → FileView Blame 列（分组交替底色、未提交红色）
  → Blame 单元格右键菜单：
       查看提交记录与变更（History 标签页选中该提交，加载真实 commit_info：父提交/作者/变更列表）
       查看本文件在该提交中的 Diff（pending_commit_file → CommitFile Diff）
       复制完整提交 ID
```

**刷新 / 主题切换的并发一致性**

- 每个后台任务带 `generation` 与 `AtomicBool cancel`；新任务使旧任务失效并尽量 `kill`/提前返回。
- 阅读视图可见时按 `F5`：不切走「文件」标签页；后台记录需要延后重载的 `stale_repo_target`；当前打开文件静默重读并恢复顶部行，Blame 静默重载不抢状态栏；离开「文件」标签页或关闭阅读器时再重载过期 Diff。
- 只有用户点击「查看文件 / 比较 / 提交」等新目标时才正常显示加载状态与结果提示。

### 2.3 阶段二已经搭好的链路（虽未做端到端打磨）

```text
用户仓库（只读）
  └─ 创建 ReviewSession：捕获 HEAD / Index / Worktree 三层 BaseSnapshot
       └─ 写入应用私有数据目录：
            workbench.db（SQLite：会话、版本、批注、评估、决策、审批、Apply 历史）
            store/snapshots.git（独立私有 bare 仓库，无 alternates，不碰用户 .git）
            versions/<session>/<label>/（物化目录，供外部 Agent 修改）
                 ↓ 新版本 / 新轮次（A、A2、B…）
人工批注 → AI 评估（严格 JSON 校验：证据文件/行存在、置信度范围、未执行测试不得声称已通过…）
人工决策（Agree / Override / RequestReassessment / Defer）→ 审批（仅人工）→ 修改计划
外部 Agent（任意厂商）只读写导出包与物化目录，经文件协议返回 results/agent-result.json
  → 导入校验（幂等、防越权、路径安全、计划与版本匹配）
  → 再次人工审阅 → 人工批准具体版本
  → Apply：预检 → 事务写入（备份 + journal + 原子替换）→ 可 Undo（冲突则拒绝）
```

这条链路的底层代码（`rw-core`、`rw-persistence`、`rw-annotation`、`rw-ai-review`、`rw-agent-bridge`、`rw-apply`、`rw-service`、`rw-ui-review`）已经在仓库里，并且有端到端闭环测试；但交互规则仍有 `docs/AI-WORKFLOW.md` §11 的 14 个待拍板问题，历史测试报告也有若干待修缺陷。

---

## 3. 第三方依赖总表（直接依赖）

> Stars 为 2026-12-17 通过 GitHub API 抓取的近似值，仅表示社区关注度，不代表质量/许可证。许可证与版本以 `Cargo.toml`、`Cargo.lock` 为准。
> 星数很少的库有时反而是「被 bat/syntect 等成熟项目使用的小配套库」，表中也给出同类替代。

### 3.1 GUI / 渲染

| 库（版本） | Stars / 地址 | 许可证 | 它是什么 | 我们的用法 | C++ 类比 / 相似库 |
|---|---|---|---|---|---|
| **gpui-kit 1.0.0** | 23.1k · [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit) | Apache-2.0 | 面向 GPUI 的「一站式 GUI 套件」：聚合 GPUI、GPUI Base、GPUI Component（60+ 组件）与默认资源 | 所有窗口/界面基础：`TitleBar`、`h_flex`、`h_resizable`、`Input`/`InputState`、`StatusBar`、`Theme`、对话框/覆盖层样式基元 | 类似 Qt Widgets + Qt Quick 的自绘组件层，或「ImGui 的组件库 + 主题」但为混合即时/保留模式；没有 C++ 单一完全等价物 |
| **gpui 0.3.0** | 7.3k · [zed-industries/gpui](https://github.com/zed-industries/gpui) | Apache-2.0 | Zed 编辑器的 GPU 加速 UI 框架（Rust）；Windows 下用 Direct3D 11 + DirectComposition 上屏、DirectWrite 排版 | 由 gpui-kit 传递；我们直接使用其 `Entity`/`Context`/`cx.spawn`/`cx.background_spawn`/`uniform_list`/`canvas`/事件与动作系统 | 比 MFC/Win32 控件更接近 **DirectUI / Flutter / Slint / ImGui** 的「代码即界面 + GPU 绘制」；与 WebView/Electron 无关 |
| gpui-base 1.0.0 / gpui-component 1.0.0 / gpui-kit-assets 1.0.0 | 同上（同仓库） | Apache-2.0 | 输入/焦点/状态基元、样式组件库、图标与资源 | 主题颜色、输入框（含中文输入）、图标、字体回退 | 类似 Qt 基础控件 + 资源包；GPUI 本身不提供完整控件集，这层补足 |
| **embed-resource 3.0.12**（build 依赖） | 212 · [nabijaczleweli/rust-embed-resource](https://github.com/nabijaczleweli/rust-embed-resource) | MIT | Cargo 构建脚本辅助库：调用 RC 工具编译 `.rc` 并链接资源 | `crates/app/build.rs` 嵌入 `review-workbench.rc` 的 VERSIONINFO（版本 0.1.0、发布人 `kkteam-tengyang`、产品名等） | C++ 的 `.rc` 资源文件 + `rc.exe` + CMake `target_sources`；没有它也可手写 build.rs 调 rc.exe，这个库处理了 MSVC/SDK 路径探测 |

**GPUI 传递进来的重要底层库（我们没有直接写业务代码，但影响体验/体积）**

| 库 | Stars / 地址 | 作用 | C++ 类比 |
|---|---|---|---|
| taffy 0.16.1 | 3.9k · [DioxusLabs/taffy](https://github.com/DioxusLabs/taffy) | Flexbox/Grid 布局引擎（`h_flex`、可调整分栏等布局计算） | Yoga（React Native 的 Flexbox C++ 引擎）、Qt Layout、自写布局器 |
| resvg 0.49.0 | 4.3k · [linebender/resvg](https://github.com/linebender/resvg) | SVG 解析/栅格化（图标） | nanosvg、Skia SVG、Qt SVG |
| font-kit / fontdb / zed-font-kit | 847 · [servo/font-kit](https://github.com/servo/font-kit) | 字体发现与加载 | FreeType + DirectWrite 字体枚举、Skia 字体管理 |
| accesskit 0.24/0.25 | [AccessKit/accesskit](https://github.com/AccessKit/accesskit) | 可访问性树（屏幕阅读器/自动化） | Windows UIA / IAccessible |
| windows / windows-sys 0.57–0.62 | 13.1k · [microsoft/windows-rs](https://github.com/microsoft/windows-rs) | 微软维护的 Win32/COM API Rust 绑定 | Windows SDK 头文件 + ATL/WRL；用于平台层而不是业务层 |
| image 0.25 | [image-rs/image](https://github.com/image-rs/image) | 图片解码（PNG/JPEG 等） | stb_image / WIC / FreeImage |

> 注：决策 D-001 明确**禁止**引入 `gpui-fast*`（Zed GPUI 的布局/渲染优化分支）。它出现在 `Cargo.lock` 里是因为 gpui-kit 的 feature 声明，实际未启用，门禁 `forbidden-deps` 会拦截其进入依赖图。

### 3.2 Git / 文本 / Diff / 语法

| 库（版本） | Stars / 地址 | 许可证 | 它是什么 | 我们的用法 | C++ 类比 / 相似库 |
|---|---|---|---|---|---|
| **gix 0.91.0**（gitoxide） | 12.3k · [GitoxideLabs/gitoxide](https://github.com/GitoxideLabs/gitoxide) | MIT OR Apache-2.0 | 纯 Rust 的 Git 实现（对象库、pack、refs、index、tree diff、status、revwalk…；一个 facade 背后几十个子 crate） | `rw-git-backend`：打开/发现仓库、HEAD/Index/WorkTree/Untracked 状态、提交日志、文件历史、提交间树差异（含重命名检测 `track_rewrites`）、读 blob/工作区文件、`commit_info`、私有快照库写提交 | **libgit2**（C）/ LibGit2Sharp / JGit；比 libgit2 更「Rust 原生」，无需引入 C 构建；对最复杂的事件/Blame 场景仍不如官方 Git CLI 全 |
| **gix-imara-diff 0.3.4** | 12.3k（gitoxide 子项目）· [GitoxideLabs/gitoxide](https://github.com/GitoxideLabs/gitoxide) | Apache-2.0 | gitoxide 维护的 imara-diff 分支：高性能行级 diff（Myers / Histogram、indent heuristic、token intern） | 行级差异核心；我们自己做比较键归一化（精确/忽略空白/忽略 EOL）、缩进启发式后处理、hunk 合并、双栏对齐 | git 的 **xdiff/libxdiff**（C）、imara-diff、Google diff-match-patch（不同粒度） |
| **similar 3.3.0**（`unicode`） | 1.4k · [mitsuhiko/similar](https://github.com/mitsuhiko/similar) | Apache-2.0 | 通用 diff 库：文本/词/字符/字素级 diff、相似度比例 | 行内高亮（Word / Char / Grapheme）与双栏相似行配对启发式；行级主算法不用它 | diff-match-patch、libgit2 行内 diff、自家 LCS 实现 |
| **syntect 5.3.0**（`regex-fancy`、default syntaxes/themes） | 2.5k · [trishume/syntect](https://github.com/trishume/syntect) | MIT | 用 Sublime Text 语法定义（`.sublime-syntax`）与主题做语法高亮；纯 Rust 正则引擎（`fancy-regex`） | 语法高亮引擎：`SyntaxSet`/`ThemeSet`、行高亮；我们在外层实现**视口懒加载 + 增量检查点（每 256 行）+ 20k 行上限 + 取消** | Scintilla / Lexilla、KDE KSyntaxHighlighting、VS Code TextMate 着色器；不是 tree-sitter AST 分析器 |
| **two-face 0.4.5** | 27 · [CosmicHorrorDev/two-face](https://github.com/CosmicHorrorDev/two-face) | MIT OR Apache-2.0 | 为 syntect 额外打包 bat 项目整理的语法/主题（含更多语言与浅色主题） | 深色 `base16-ocean.dark`、浅色 `InspiredGitHub` 与扩展语言支持 | 「语法包」；单独星少但由成熟的 `bat` 项目维护 |
| **encoding_rs 0.8.44** | 482 · [hsivonen/encoding_rs](https://github.com/hsivonen/encoding_rs) | (Apache-2.0 OR MIT) AND BSD-3-Clause | 按 WHATWG Encoding Standard 实现的编码编解码（源自 Gecko） | GBK/GB18030/UTF-16/Shift_JIS 等解码与「重编码逐字节往返」校验 | **ICU**（C/C++ 的 ICU `ucnv`）、iconv、uchardet/Win32 MultiByteToWideChar（行为不完全一致） |
| **chardetng 1.0.0** | 132 · [hsivonen/chardetng](https://github.com/hsivonen/chardetng) | Apache-2.0 OR MIT | 传统网页编码检测（Firefox 同源算法） | 在 BOM 与严格 UTF-8 失败之后猜测编码，且仅在严格解码 + 回写一致时接受 | uchardet、ICU CharsetDetector、Mozilla Universal Charset Detector |
| **unicode-segmentation 1.14.0** | 688 · [unicode-rs/unicode-segmentation](https://github.com/unicode-rs/unicode-segmentation) | MIT OR Apache-2.0 | UAX #29 字素簇 / 词边界切分 | 行内高亮的 Grapheme 模式与 Unicode 词边界一致性 | ICU BreakIterator、utf8proc |

### 3.3 持久化 / 序列化 / 基础设施

| 库（版本） | Stars / 地址 | 许可证 | 它是什么 | 我们的用法 | C++ 类比 / 相似库 |
|---|---|---|---|---|---|
| **rusqlite 0.44.0**（`bundled`） | 4.6k · [rusqlite/rusqlite](https://github.com/rusqlite/rusqlite) | MIT | SQLite 的 Rust 安全绑定；`bundled` 直接编译 **SQLite 官方 amalgamation**（C 源码由 `libsqlite3-sys` 携带） | 应用数据库 `workbench.db`：会话/版本/批注/评估/决策/审批/审计/计划/Agent 导入/Apply 历史；WAL、外键、`user_version` 迁移；**没有 ORM**，SQL 与迁移在 `rw-persistence` 手写 | SQLite3 C API、SQLiteCpp、sqlite_orm；SQLite 官方 [sqlite.org](https://sqlite.org)（镜像 [sqlite/sqlite](https://github.com/sqlite/sqlite)，11.4k stars） |
| **serde 1.0.230 + serde_json 1.0.157** | 11.2k · [serde-rs/serde](https://github.com/serde-rs/serde) / 5.8k · [serde-rs/json](https://github.com/serde-rs/json) | MIT OR Apache-2.0 | Rust 事实标准的序列化框架与 JSON 实现 | 设置文件 `settings.json`、Review Package / Agent Result / AI 评估 JSON、测试夹具、持久化结构 | **nlohmann/json** + 自动生成 to/from JSON 的代码（Rust derive 宏在编译期生成，类似反射/IDL 生成代码）；同类还有 RapidJSON/yyjson、Boost.JSON |
| **uuid 1.29.3**（v7） | 1.4k · [uuid-rs/uuid](https://github.com/uuid-rs/uuid) | Apache-2.0 OR MIT | UUID 生成/解析；v7 按时间可排序 | `SessionId`/`AnnotationId`/`VersionId` 等强类型 ID 的底层 | libuuid、Boost.UUID、Win32 `UuidCreate`；v7 类似「时间戳前缀 ULID」 |
| **sha2 0.11.3** | 2.4k · [RustCrypto/hashes](https://github.com/RustCrypto/hashes) | MIT OR Apache-2.0 | 纯 Rust SHA-2 家族（SHA-256 等） | 稳定 Hunk ID、锚点内容/上下文哈希、Apply 备份校验等 | OpenSSL EVP / Crypto++ / Windows CNG |
| **thiserror 2.0.21** | 5.7k · [dtolnay/thiserror](https://github.com/dtolnay/thiserror) | MIT OR Apache-2.0 | 为错误枚举派生 `std::error::Error` 的宏 | 所有库 crate 的显式错误类型（`GitError`、`DiffError`、`PersistenceError`…） | 自定义 `std::error_code` 类别 + 错误码枚举；比异常更接近 `HRESULT` + 消息 |
| **anyhow 1.0.105** | 6.8k · [dtolnay/anyhow](https://github.com/dtolnay/anyhow) | MIT OR Apache-2.0 | 应用层「任意错误」封装（带上下文） | 仅 `rw-app` / 应用边界汇总错误，转成 UI 提示与日志 | `std::exception_ptr` 风格的边界汇总；或带堆栈的 `std::runtime_error` |
| **tracing 0.1.45 + tracing-subscriber 0.3.23** | 7.1k · [tokio-rs/tracing](https://github.com/tokio-rs/tracing) | MIT | 结构化日志 / span / 过滤器 | `target="workbench"` 日志到 stderr 与 `<data-dir>/logs/workbench.log`；桥接 GPUI 使用的 `log` | spdlog / glog / folly logging + 结构化字段；Async? 我们只把它当日志/span 用，不等同于引入 Tokio 运行时 |
| **tempfile 3.27**（dev） | [Stebalien/tempfile](https://github.com/Stebalien/tempfile) | MIT OR Apache-2.0 | 测试用临时目录 | 测试真实 Git 仓库/数据库/快照 | Google Test 的 `TempDir`、Boost.Filesystem 临时目录 |

---

## 4. 官方 / 系统组件与外部工具

| 组件 | 角色 | 与 C++ 的对应 / 说明 |
|---|---|---|
| **Rust 工具链 1.100.1**（`rust-toolchain.toml`） | `rustc` 编译器、`cargo` 构建与包管理、`rustfmt`、`clippy`、`std` 标准库 | 对应 MSVC toolset + CMake + clang-format/clang-tidy；固定版本保证可复现构建，MSRV 1.95（edition 2024） |
| **MSVC 2026 工具集 + Windows 10/11 SDK** | 链接器、`fxc.exe`（编译 GPUI 的 HLSL shader）、`rc.exe`（生成版本资源） | C++ 桌面标准工具链；本机 SDK 10.0.18362.0（含 x64 fxc/rc），GPUI 的 D3D11/DirectComposition/DirectWrite 依赖系统组件 |
| **`git.exe`（官方 C Git）** | 外部运行时工具：Blame（工作区未提交行、`-M` 重命名归属，gix 当前无法等价替代）；启动时 `git config` 解析 human name；`--demo-review` 与测试用 git CLI 构造真实仓库/对拍 | C++ 可以理解为「调用 libgit2 之外的官方 git CLI」；部署机需要可用 `git`（PATH 中）；构建/Demo/测试也依赖它 |
| **SQLite 官方源码**（rusqlite bundled） | 嵌入式数据库引擎 | 通过 `libsqlite3-sys` 编译 amalgamation；不需要系统安装 SQLite；C++ 直接用 sqlite3.c 链接 |
| **Sublime Text 语法/主题资源**（syntect + two-face 打包） | 语法高亮规则数据 | 类似 Scintilla lexers / Qt Creator 语法定义；不是运行时依赖 |
| **Rust 生态中的「官方」** | `rust-lang` 官方只提供 rustc/cargo/std 等；GUI、JSON、Git、SQLite 没有官方 crate | 我们选的库来自社区/公司：Zed GPUI、Longbridge GPUI Kit、Gitoxide、rusqlite、serde、RustCrypto、Microsoft windows-rs 等；许可证均为宽松型（MIT/Apache/BSD），适合内部/商业分发（发布前仍建议做一次许可证清单归档） |

---

## 5. 我们代码的规模与分层

| crate | 源码行数（`src/`） | 源码内 `#[test]` 数 | 职责 | 主要三方库 |
|---|---:|---:|---|---|
| `rw-app` | 28,725 | 92 | 组合根：启动、窗口、工作台 UI/交互、后台任务编排、Settings/命令面板/帮助、仓库 Files/Reader/Blame、Agent/Apply/Session UI、导出的自动化驱动入口 | gpui-kit、serde_json、tracing、anyhow |
| `rw-ui-diff` | 10,236 | 60 | CodePane / DiffView / FileView：虚拟化渲染、双栏/独立/Unified、行选择/复制、查找/跳转、懒语法请求、Blame 列、滚动指示条 | gpui-kit、rw-diff-engine |
| `rw-ui-review` | 6,150 | 18 | Review 面板：筛选、批注编辑/回复、四轴状态、AI 评估详情、决策按钮、审批 | gpui-kit、rw-core/annotation/ai-review |
| `rw-diff-engine` | 5,478 | 74 | 文本解码/编码探测、行/词/字符/字素 Diff、hunk、双栏对齐、相似配对、语法高亮与增量检查点、可取消 | gix-imara-diff、similar、syntect、two-face、encoding_rs、chardetng、sha2、unicode-segmentation |
| `rw-core` | 4,688 | 32 | 会话/不可变 BaseSnapshot/版本谱系/批注/四轴状态机/审计事件/权限不变量 | serde、uuid、thiserror |
| `rw-ai-review` | 4,126 | 32 | 评估模型与严格校验、证据/测试声明检查、关系检测、Prompt 生成 | serde、thiserror |
| `rw-agent-bridge` | 4,067 | 0（集成测试 1213 行） | Review Package 导出、评估请求、Agent Result 严格导入、幂等、Markdown 摘要 | serde、serde_json、sha2 |
| `rw-service` | 3,199 | 1（集成测试 3302 行） | 应用服务层：所有会话/版本/对比/批注/评估/导入/审批/Apply API；快照捕获与协调 | 内部各 crate、sha2、tracing |
| `rw-persistence` | 3,089 | 1（集成测试 1247 行） | SQLite schema/迁移/读写 + 私有 bare 快照仓库（gix）与物化目录 | rusqlite、gix、serde |
| `rw-apply` | 3,020 | 11（集成测试 1376 行） | 预检、备份、journal、原子写入、回滚、Undo 冲突检测 | rw-diff-engine、sha2 |
| `rw-git-backend` | 1,881 | 6（集成测试 1138 行） | 只读 Git 服务：状态/日志/树/提交 diff/文件读取/commit_info/blame（CLI）；零写入测试 | gix、git CLI（blame） |
| `rw-annotation` | 1,275 | 2（集成测试 919 行） | 锚点（内容/上下文哈希）、重定位 Exact/Moved/Ambiguous/Stale、行切分 | rw-core、sha2 |
| **合计** | **约 69,834** | **329** | 另有集成测试 / UI 逻辑测试，共 461 个测试通过（release 门禁） | 直接外部依赖约 16 组 |

> 行数统计口径：`crates/*/src/*.rs` 的物理行数；测试行数另计（如 `agent-bridge` 的 12 个集成测试 1213 行）。数字用于说明「价值重心在哪」，不作为 KPI。

---

## 6. 哪些是我们原创的？不止是「整合」

可以把代码按「库里拿现成的」到「完全自己设计的」排成一条光谱：

### 6.1 真正由库完成的部分（我们只做选型、封装和调度）

- **GPU 窗口、渲染、文字排版、输入法/焦点、布局**：GPUI / GPUI Kit / taffy / DirectWrite / D3D11。
- **Git 对象读取与 pack/index 解析**、树差异重命名检测：gix；**Blame** 的逐行归属：官方 `git blame`。
- **行级 diff 核心算法**：gix-imara-diff；**行内 diff 算法与词/字素切分**：similar + unicode-segmentation。
- **语法解析/着色规则**：syntect + two-face 的 Sublime 语法；我们不做语言 parser。
- **编码表/字符集转换**：encoding_rs、chardetng（但**探测顺序、候选接受策略与往返校验**是我们写的）。
- **SQLite 引擎**：SQLite；**JSON 编解码**：serde_json；**哈希原语**：sha2。

### 6.2 在库之上做了实质工程/领域创新的部分

| 领域 | 我们的原创/关键工作 | 为什么这不是薄封装 |
|---|---|---|
| **Diff 管线（`rw-diff-engine`）** | 比较键归一化（精确 / 忽略空白 / 忽略 EOL 各自映射 token）；Histogram/Myers + 缩进启发式后处理；hunk 合并；**基于内容的稳定 Hunk ID**；构造覆盖完整文件的双栏行对齐（不只是 unified 文本）；低相似度不强行配对；行内字节范围保证 UTF-8 边界；每阶段可取消；语法高亮**视口懒加载 + 每 256 行增量检查点 + 20k 行保护** | 三方库只给「两段文本的行/词差异」，给出可滚动、可选中、可导航、可回写决策、跨版本稳定的完整模型需要自己写 |
| **只读 Git 安全层（`rw-git-backend`）** | `ThreadSafeRepository` 多线程只读；三层快照内容读取（HEAD/Index/Worktree）；`git` clean 过滤器（autocrlf / .gitattributes）一致性处理；`head_tree_paths` 轻量树遍历；`commit_info`；blame porcelain 解析、取消、工作区缺失回退 HEAD；**对用户仓库零写入指纹测试**；与 `git` 输出对拍测试 | 「安全不写用户仓库」是产品承诺，不是库默认保证；快照/过滤器语义与官方 git 逐字节一致需要大量边角工作 |
| **批注锚点与重定位（`rw-annotation`）** | 内容哈希 + 上下文哈希；Exact / Moved / Ambiguous / Stale 状态机；**模糊时不猜绑定**、只给候选建议；与 TextDocument 相同行切分（含 CR/LF 等边界） | 这是阶段二「跨版本评审可追溯」的核心算法；一般 diff 工具没有 |
| **AI 评估校验与关系检测（`rw-ai-review`）** | 严格评估 JSON schema/语义校验：证据文件与行必须存在、置信度范围、未实际执行测试不得声称通过、仅风格理由驳回需警告；重复/冲突/同目标/包含关系检测；公司无关的 Prompt/上下文构造 | 把「AI 输出」变成可审计输入而不是聊天记录；错误输出被拒绝而非污染状态 |
| **领域模型与四轴治理（`rw-core`）** | `ReviewSession` / 不可变 `BaseSnapshot` / 版本谱系（A、A2、B…）；AI 评估、人工决策、实现状态、审批四轴独立；Override 保留原评估；**只有人工能决策/批准**；所有转换写审计事件；强类型 ID | 状态机不变量是业务规则护城河，库无法代劳 |
| **私有快照库与版本物化（`rw-persistence`）** | SQLite schema/迁移（WAL、外键、`user_version`）与**独立 bare Git 快照库**（无 alternates，不触碰用户 `.git`）；版本物化为普通目录供外部 Agent 修改；目录回收为新轮次；写树/提交/变更路径 | 用 Git 本身作为内容寻址存储隔离版本；保证 AI 改不到 Original 与用户工作区 |
| **受限 Agent 文件协议（`rw-agent-bridge`）** | 包格式（manifest / annotations / plan / context / prompt.md）；严格导入校验（角色权限、安全相对路径、计划匹配、测试记录检查）；幂等键；会话 Markdown 摘要 | 把任意外部 AI/脚本接入为受控参与者，不绑定某一家模型/厂商 |
| **事务化 Apply（`rw-apply` + 服务）** | 预检 → 备份 → journal → 原子替换 → 失败回滚 / Undo；审批必须批准**具体版本**；哈希校验冲突拒绝撤销；`rw-apply` 是**唯一**允许写用户工作区的组件 | 最接近「破坏性操作」的地方；需要崩溃恢复、幂等与拒绝不确定状态 |
| **应用编排（`rw-app`）** | 多工作区状态机；所有后台任务的 generation/cancel/静默重载/过期结果丢弃；大仓库并行扫描；**文件树 + 分级匹配（文件名优先 + 受限间隔子序列模糊）快速打开**；**逐文件 LRU 20 Blame 缓存**；Blame 右键提交菜单（真实 `commit_info` → 历史 / commit-file Diff）；F5 阅读视图保持位置；**Windows 资源管理器右键菜单 / 打开方式集成（设置页一键注册 / 移除 HKCU）与 `--read` / `--blame` 外部打开入口**；设置 JSON 持久化；命令面板/帮助；UI 自动化驱动脚本 | 桌面产品的响应性、焦点、并发一致性、状态不串台都在这一层解决 |
| **Diff / 阅读 UI（`rw-ui-diff`）** | 双栏同步/独立/Unified、行号/对齐/折叠空白/忽略空白/行内高亮；Hunk 操作条与内存决策；行选择/复制；查找/跳转；**FileView 阅读器**（语法懒加载、滚动指示条、键盘翻页、实时查找、Blame 列、右键菜单、视口位置记忆）；大文件虚拟化渲染 | GPUI 只给原语（`uniform_list`、`canvas`、鼠标/键盘事件），视图模型、渲染细节、命中与滚动逻辑全在我们代码 |
| **Review—Agent—Apply 的 UI 协作（`rw-ui-review` + `rw-app`）** | 批注生命周期 UI、四轴状态控权按钮、AI 评估证据定位、导出/导入对话框、Apply 预览/历史/Undo 交互、结果按 generation 丢弃 | 与领域模型和协议保持一致，防止 UI 绕过规则 |

### 6.3 「最大价值」在哪里

如果把价值拆成三块：

1. **底座整合价值（最容易被复制，但必须做好）**：选对 GPUI / gix / syntect / gix-imara-diff / rusqlite，在 Windows 11 上稳定跑起来，原生 GPU、无 WebView、编码兼容、大文件不卡。这一层我们做得不薄，但竞争对手照着库选型也能追上。
2. **阶段一的体验工程价值（当前已被验证）**：大仓库 21k 文件快速打开；大文件视口懒语法（8k+18k 行约 210 ms 出 Diff，改前 1–2.5 s）；大仓库 Blame 从 3.4 s 降到 0.31 s（424 ms 端到端）并带 20 文件 LRU 缓存；Blame 右键直接进入提交历史/提交 Diff；键盘可达、查找实时高亮、GBK/UTF-16/CRLF 无损阅读。这些直接决定 reviewer 是否愿意每天打开它。
3. **阶段二的治理价值（最高护城河，也是后续应投入的方向）**：把「人写意图 → AI 评估与修改 → 人做决策 → 审批 → 可撤销写入」做成可审计、可回滚、不可越权的流程；不绑定任何 AI 厂商。库只能提供原子能力，这套规则与数据隔离设计是产品核心。

**直白地说**：目前代码量的大头不是对三方库的胶水，而是「领域状态机 + 安全约束 + 交互与性能编排」。如果只保留第三方库而删掉我们的代码，你会得到一堆引擎，但不会得到这个工作台；反过来，如果没有这些库，我们也不可能在有限时间内写出 GPU 渲染器、Git 实现、语法高亮引擎和 SQLite。

---

## 7. 优缺点与风险（站在 C++ 客户端程序员视角）

### 优点

- **原生性能和体积可控**：D3D11 + DirectComposition + DirectWrite，无 WebView/JS 运行时；虚拟化列表 10 万行滚动历史实测 p95 ≈ 17 ms；懒语法/并行扫描/Blame 提速都来自真实数据驱动的优化。
- **内存/线程安全由编译器兜底**：全 workspace `unsafe_code = deny`、`clippy -D warnings`、`unwrap/expect/panic = deny`，后台结果带 generation 防陈旧覆盖；这类并发状态 bug 在 C++ 往往靠 code review 和 TSAN，这里能消掉一大类。
- **架构纪律可自动检查**：`tools/check.ps1` 检查 12 个 crate 的依赖方向、禁止 WebView/Electron 类库、禁止 UI 直连 Git/SQLite/Apply；业务模型可以脱离 UI 单元测试。
- **可复现构建**：toolchain、Cargo.lock、精确 pin（如 `=0.3.4`、`=5.3.0`）保证团队/机器一致；`embed-resource` 自动生成 Windows 版本信息；`--help`、日志、gate 日志齐全。
- **已有阶段二领域与协议资产**：不是空想；快照、四轴、校验、协议、Apply 都有实现和真实 Git 端到端集成测试。
- **历史编码与 Windows 工程细节处理认真**：GBK/UTF-16/Shift_JIS + 往返校验、CRLF/autocrlf/.gitattributes 与 git CLI 对拍、GUI 子系统无控制台窗口、`CREATE_NO_WINDOW`、锁屏环境可用的 `ui-driver.ps1` 验收脚本。

### 缺点 / 风险

- **GPUI 生态年轻且 API 迭代快**：0.3.0 是精确锁定的版本，升级到新版本可能需要改动；控件库/文档/社区远小于 Qt/MFC/WinUI；无障碍、IME、高 DPI 的细节需要自己验；渲染调试（无 headless）依赖截图驱动，测试成本高。
- **平台绑定**：Windows 11 x64 为主，图形走 D3D11/DirectComposition，DirectWrite 字体回退；跨 macOS/Linux 不是当前目标。
- **外部依赖 `git.exe`**：Blame 和部分启动/测试能力需要系统 Git；如果分发到无 Git 的环境需要另做方案（例如引入 gix-blame 或打包 git）。
- **依赖图看起来很大**：Cargo.lock 909 条、Windows 实际构建约 440 个包，大部分来自 `gix-*` 与 `gpui/windows-*` 细粒度拆分；好处是模块化、按需编译，坏处是首次编译慢（GPUI + gix + rusqlite bundled 的 clean build 数分钟级；需要 `tools/clean-cache.ps1` 清理增量缓存）、供应链审计面变大。release 已做体积优化（fat LTO + `codegen-units = 1` + `panic = "abort"` + `strip = "symbols"` + `debug = false`）：exe 从 49.4 MB 降到 29.3 MB（约 28 MiB），PDB 从 152.5 MB 降到 4.7 MB；代价是 clean release 构建约 12–14 分钟。
- **阶段二交互未定稿**：`AI-WORKFLOW.md` 尚有 14 个待拍板问题；历史统一测试仍有 26 项 OPEN / 17 项 PARTIAL 缺陷待收敛（`docs/reports/defects-r3a.md`；之后阶段一迭代顺手修了少数 UI / 大文件项，但仍需以最新复核为准）。
- **功能面广、维护成本不低**：12 个 crate、约 7 万行源码；如果后续阶段二全量铺开，需要明确优先级，避免「每个方向 80 分但没有一个方向形成闭环」。
- **Rust 团队上手成本**：对 C++ 同事来说所有权/借用/async/GPUI Entity 模型需要几天适应；但代码里已用独立纯逻辑 crate（无 GPUI/IO）降低学习曲线，并配了门禁与测试。

---

## 8. 类似库 / 替代技术选型对照（方便横向判断）

| 维度 | 当前选择 | 常见替代 | 为什么选当前 / 何时会换 |
|---|---|---|---|
| GUI 框架 | GPUI 0.3 + gpui-kit | Qt 6、MFC/WinUI 3、ImGui、Slint、egui、Tauri/Electron | 希望与 Rust 业务同语言、原生 GPU、无 WebView；若团队必须 C++ 或要求成熟控件/生态（表格、无障碍、IME），Qt 是更保守的选择；若只要内嵌简单工具，ImGui/egui 更轻但控件需自建 |
| Git 读取 | gix（Rust） + `git blame` CLI | libgit2（C）、JGit、go-git、全用 git CLI | gix 纯 Rust、无 C 依赖、ThreadSafeRepository，适合只读与并发；复杂 blame 仍用官方 git CLI 保证与 git 语义一致 |
| 行 diff | gix-imara-diff | git xdiff/libgit2、similar、diff-match-patch | 性能好、支持 Histogram/Myers 与缩进启发式；若需要与 git 输出逐行完全一致，可改用 git CLI/xdiff 但失去内存对齐控制 |
| 语法高亮 | syntect + two-face（Sublime 语法） | tree-sitter、Scintilla/Lexilla、LSP/语义高亮 | syntect 无需编译各语言 parser、覆盖语言多、可纯 Rust 增量；若需要语法树/跳转/重构，需引入 tree-sitter 或 LSP（当前未使用） |
| 编码 | encoding_rs + chardetng | ICU、iconv-lite、uchardet、Win32 代码页 API | 浏览器级 WHATWG 编码实现 + 可靠检测；ICU 更重更大；Win32 API 行为与浏览器/跨平台有差异 |
| 数据库 | SQLite（rusqlite bundled）+ 手写 SQL | SQLx、Diesel/SeaORM、LMDB、JSON 文件 | SQLite 单文件、事务/WAL、无服务进程；我们关心审计/事务与离线可移植，不需要 ORM 抽象层 |
| 快照/版本存储 | 独立 bare Git 仓库（gix 写入） | 自定义 blob 存储、对象存储、rsync 目录副本 | 复用 Git 内容寻址/去重/压缩/对象校验，且与用户仓库彻底隔离；是「最像 Git 的版本系统」的自然方案 |
| 序列化 | serde + serde_json | prost/protobuf、bincode、TOML、MessagePack | Agent 协议要人类可读/可审计、跨语言，JSON 最合适；大二进制可未来换 |
| 外部工具调用 | `git.exe`（blame/config/demo/test） | 全库化 | 仅 Blame 等 gix 尚未覆盖/需要与 git 完全一致语义处调用；未来可在 gix-blame 成熟后评估替换 |

---

## 9. 给下一步决策的参考（体验爽点 vs 阶段二）

读完上面后可以从三个问题判断：

1. **产品的主要使用场景是谁？**
   - 若近期主要是「团队内部日常看代码改动 / 读单文件 / 追 Blame」，阶段一的体验爽点还能直接提升满意度：例如软换行、编辑式阅读、跨文件搜索、更多快捷键/布局记忆、主题细节、启动/内存优化、Windows 资源管理器集成等；改动局部、风险低、当天可见。
   - 若目标客户/场景需要「AI 参与评审但必须人工把关、可追溯、可回滚」，阶段二才是差异化价值所在，阶段一只是入口。
2. **阶段二最大的不确定性是代码还是产品规则？**
   - 代码底座已有约 7 万行和 461 个测试，但 `AI-WORKFLOW.md` 还有 14 个开放问题（版本创建/Original 静态问题、谁触发 AI、批注/评估状态轴细节、审批粒度、Agent 失败重试、Apply 范围……）。这些不拍板，继续堆功能可能返工。建议先做一次产品规则评审，把开放问题收敛到 3–5 个关键决策。
3. **质量债是否要先清？**
   - 历史测试报告的 OPEN 项中，与阶段二强相关（服务层重命名/多轮重定位/并发版本/Apply 安全等）建议在阶段二放量前优先处理；与阶段一弱相关的可以并入体验迭代顺手解决。

我们的建议（非代替你决策）：

- **短期（1–2 个迭代）**：先用真实仓库实际跑阶段一，收集你作为 reviewer 的「不爽点」；只做高收益体验打磨（例如软换行/只读模式的浏览习惯、快速跳转/搜索、启动与内存、主题/反馈动画），不要大改架构。
- **中期**：把 `AI-WORKFLOW.md` §11 的开放问题逐条拍板；选一个窄场景（例如「单文件修改 + 人工批注 + 外部 Agent 评估 + 人工决策 + Apply 指定文件」）打通端到端演示，而不是一次铺齐全部流程。
- **长期**：阶段二治理能力（受控版本、审计、不可越权 AI、可回滚 Apply）是这款产品相对 gitComet / 普通 diff 工具真正的护城河；阶段一的快速阅读体验负责把人留住。

---

## 10. 快速自查清单（你可以在代码里核对）

- 直接依赖与版本：根目录 [`Cargo.toml`](../Cargo.toml)、`crates/*/Cargo.toml`；精确版本在 [`Cargo.lock`](../Cargo.lock)。
- 门禁与依赖规则：[`tools/check.ps1`](../tools/check.ps1)（fmt / clippy / test / release / forbidden-deps / arch）。
- 各 crate 职责：[`docs/ARCHITECTURE.md`](ARCHITECTURE.md)；关键决策：[`docs/DECISIONS.md`](DECISIONS.md)。
- 阶段一近期改动/数据：[`docs/PROGRESS.md`](PROGRESS.md)；截图：`docs/screenshots/framework-stage1/`。
- 阶段二设计草案与开放问题：[`docs/AI-WORKFLOW.md`](AI-WORKFLOW.md)（§11 开放问题）；协议/政策：[`docs/AGENT-PROTOCOL.md`](AGENT-PROTOCOL.md)、[`docs/AI-REVIEW-POLICY.md`](AI-REVIEW-POLICY.md)。
- 历史测试报告与缺陷：[`docs/reports/defects-r3a.md`](reports/defects-r3a.md)、[`docs/reports/performance.md`](reports/performance.md)。
- Windows 版本/发布人元数据：`crates/app/review-workbench.rc`、`crates/app/build.rs`、`Cargo.toml`（`version = "0.1.0"`）。
