# 性能基准与帧时间报告（ROUND 3a 统一测试）

> 日期：2026-12-16（本地时间）  
> 范围：spec §14 性能要求；引擎（`rw-diff-engine`）、服务层（`rw-service`）、UI 帧时间（`rw-app` compare 模式）。  
> 代码基线：`9ec5566` + 本轮新增的基准、`RW_FRAME_STATS` 仪表与 `tools/perf/`（未改动业务逻辑）。  
> 证据目录：`docs/reports/perf/`（原始输出、日志、截图、driver 摘要）。

## 1. 机器与构建

| 项目 | 值 |
|---|---|
| 机器 | Intel Core i7-10700（8 核 / 16 线程，2.90 GHz）；32 GB RAM（34,052,079,616 字节） |
| 系统 | Windows 11 企业版 x64（96 DPI，单屏 2560×1440） |
| GPU | NVIDIA GeForce RTX 2060（日志确认 GPU: NVIDIA GeForce RTX 2060，Direct3D 11.1 feature level）；另有 Intel UHD 630 / 虚拟显示器 |
| 工具链 | rustc / cargo 1.100.1（x86_64-pc-windows-msvc） |
| 构建配置 | `--release`（`opt-level=3` 默认、`lto = "thin"`、`debug = "line-tables-only"`），`target/release/review-workbench.exe` 47,859,712 字节（2026-12-16 00:34 构建） |
| 测量时环境 | 其他代理并行工作（编译/测试/写文件）；实测 CPU 负载 32%–69%，`ai-diff-rs` 工作区持续有新未跟踪文件。所有耗时有重复运行，见 §6 注意事项。 |

## 2. 结论摘要（对照 spec §14）

| spec §14 场景/要求 | 结果 | 证据 |
|---|---|---|
| 10,000 行 Diff 流畅滚动 | **通过**：滚动窗口 p95 帧时间 17.00–17.37 ms（< 33 ms），平均 58.0–60.0 fps，无 >100 ms 帧 | `ui-10k-scroll-posted*/workbench.log`、截图 |
| 100,000 行 Diff 虚拟化渲染 | **通过**：p95 16.86–17.15 ms，平均 58.5–60.5 fps，仅渲染可见行；截图可见第 1670–1704 行及 +2000/-2000~3000 / 5000 Hunk | `ui-100k-scroll-posted*/workbench.log`、`100k-after.png` |
| 后台计算、不冻结 UI | **通过**：10k 后台 1.91–2.54 s、100k 后台 0.24–0.28 s；期间帧循环保持约 57–60 fps，0 个 >100 ms 帧 | 各 `ui-*/workbench.log` |
| 普通文件首屏快速显示 | **部分通过/有缺陷**：100k 首帧 Diff 1.29–1.42 s；10k 首帧 Diff 2.76–3.96 s（受全量语法高亮拖累），见 PF-1/PF-2 | 各 `ui-*/workbench.log` |
| 语法高亮缓存 / 视口懒高亮 | **未达**：10k 整文件高亮每侧 951.67 ms（中位数）；>20,000 行整份跳过（100k 为纯文本），无视口懒加载/缓存 | `engine-bench.txt`、`ui-100k-load/100k-loaded.png`、PF-1/PF-2 |
| Diff 缓存 / A/B 切换复用缓存 | **未达**：代码中无 Diff 结果缓存与语法高亮缓存（仅共享 `SyntaxHighlighter` 实例）；已知缺口见 `docs/PROGRESS.md:33`、`target/handoff/app.md:45` | PF-2 |
| 大型仓库后台扫描 | **部分通过/有缺陷**：`create_session` 确实在后台且可取消，但 548 文件/12.5 MB 副本约 5.6 s、1023 文件/29.4 MB 副本约 8.3 s（中位数） | `service-bench.txt`、`service-diag.txt`、PF-3 |
| 大文件按需读取、增量加载 | 单个文件 `load_pair` 中位 4.8–5.2 ms（1.84 MB 最大文件 12.8–14.2 ms）；全量逐文件遍历 601/1023 文件 3.15/4.85 s | `service-bench.txt` |
| UI 主线程禁止耗时 Git 操作 | 代码路径经 `background_spawn`，界面帧统计在加载/滚动期间无停顿；未直接测量仓库/会话模式 UI | §6 |

**没有 blocker**：10k/100k 滚动流畅、虚拟化与后台计算均实测通过，无帧超过 100 ms。发现的性能缺陷见 §5（PF-1…PF-5）。

## 3. 引擎基准（release）

命令：`cargo run -p rw-diff-engine --release --example bench -- --runs 5`  
输出：`docs/reports/perf/engine-bench.txt`（首轮预热不计入，取中位数；语法 3 轮、解码 5 轮、行内每轮 300 行 × 20 次）。

生成输入：`crates/diff-engine/examples/bench.rs` 内确定性生成 Rust 风格行（含中文注释与 emoji），每 100 行在偏移 3/14/37/65/88 处改动一行（5% 分散修改，每次间隔 11–28 行，均独立成 hunk；其中空行被替换产生 200 个 Deleted+Added 行对、300 个 Modified 行）。

| 场景 | 10,000 行 | 100,000 行 |
|---|---|---|
| 旧/新字节 | 341,233 / 346,500 | 3,452,330 / 3,507,997 |
| 修改行数 | 500 | 5,000 |
| `diff_documents` 中位耗时（min–max） | **6.61 ms**（6.35–6.91） | **168.25 ms**（164.10–185.02） |
| 行对齐结果 | rows 10,200；hunks 500；added 200 / deleted 200 / modified 300 | rows 102,000；hunks 5,000；added 2,000 / deleted 2,000 / modified 3,000 |
| `InlineMode::Off` 对比（仅 10k 测） | 5.92 ms（5.63–5.99）；即默认 Word 行内高亮增量约 +0.69 ms | — |
| 行内高亮逐行成本（`highlight_inline`） | Word **1.981 µs/行**；Char **2.545 µs/行**（300 个 Modified 行） | — |
| 语法高亮（`SyntaxHighlighter`，Rust） | 初始化 2.74 ms；10k 行 **951.67 ms**（10,508 行/s、0.34 MiB/s、51,000 spans、skipped=false） | **0.00 ms，skipped=true**（超过 `MAX_SYNTAX_LINE_LIMIT=20,000`，spans=0） |
| `decode_bytes` | 0.317 ms（1,027.2 MiB/s） | 3.892 ms（846.0 MiB/s） |
| `TextDocument::from_bytes`（解码 + 行索引） | 0.745 ms（436.9 MiB/s、13.42 M 行/s） | 9.313 ms（353.5 MiB/s、10.74 M 行/s） |

> 噪声对照：首轮引擎基准在其他代理并行编译期间运行，100k Diff 中位 250.68 ms、10k 语法高亮 1,720.20 ms（5,813 行/s）、`decode_100k` 7.855 ms（419.2 MiB/s），约为安静轮次的 1.2–2.2 倍（该轮输出已被最终文件覆盖；第二次 UI 重复运行同样保留了负载更高时约 1.4 倍的差异，见 §5、§7）。本报告采用安静轮次的 `engine-bench.txt`；重复测量时应避开并行构建。

## 4. 服务层基准（release）

命令：
- 主基准：`cargo run -p rw-service --release --example bench_service` → `docs/reports/perf/service-bench.txt`
- 底层分解：`cargo run -p rw-service --release --example bench_service -- --diagnose` → `docs/reports/perf/service-diag.txt`

每个仓库使用独立 `tempfile::tempdir()` 临时数据根（不触碰真实 `%LOCALAPPDATA%\ReviewWorkbench`，不写入被测仓库）；`create_session`/`compare` 各重复 3 次取中位数，`load_pair` 遍历会话全部 Original 文件一次。

### 4.1 仓库（a）`e:\codex_ws\ai-diff-rs`

- 会话文件：601 个（548 个 tracked + **53 个并发未跟踪文件**）、`original_bytes=13,891,317`；HEAD/Index/Original 三层均存在。
- 快照体积：`store/snapshots.git` **8,823,453 字节 / 896 文件**；`workbench.db`（含 WAL/SHM）650,776 字节；临时数据根共 8,860,349 字节 / 899 文件。

| 操作 | 结果 |
|---|---|
| `ReviewService::open` | 49.70 ms |
| `create_session` 总耗时（3 次） | **5,580.29 ms** 中位（5,575.57–5,657.63） |
| 阶段分解（3 次范围） | `pre_open_head` 5.38–5.59 ms；`head_capture` 1,633.05–1,692.01 ms；`index_capture` 1,607.04–1,695.17 ms；`worktree_finalize` 2,182.91–2,411.86 ms；`trailing` 0.09–0.16 ms |
| `compare(Original, Head)` | 100.95 ms 中位（95.90–101.38）；changed=192（modified 139、deleted 53 即未跟踪文件） |
| `compare(Original, CurrentWorkspace)` | **1,989.71 ms** 中位（1,946.74–2,019.32）；changed=0 |
| `load_pair(Original, Head)` 遍历 601 文件 | wall 3,149.27 ms；每文件中位 5.247 ms、p95 6.663 ms、max 7.941 ms；both_sides=548；left 13,891,317 / right 12,460,833 字节 |
| 最大文件 `Cargo.lock`（242,885 字节） | 首次 3.171 ms；重复 5 次中位 3.266 ms（3.121–3.505） |
| 最小文件 `crates/diff-engine/tests/fixtures/binary_nul.bin` | 重复 5 次中位 5.696 ms（5.487–6.029） |
| 不存在的路径 `__perf_missing_file__` | 重复 5 次中位 1.899 ms（1.774–1.929） |
| `get_session`（SQLite 读取+解析） | 5 次中位 0.331 ms（0.240–0.432） |

### 4.2 仓库（b）`e:\codex_ws\_upstream\lenz`（只读上游数据，1023 文件）

- 会话文件：1,023 个、untracked=0、`original_bytes=29,424,310`。
- 快照体积：`store/snapshots.git` **23,796,174 字节 / 2,261 文件**；`workbench.db` 893,856 字节；临时数据根共 23,833,070 字节 / 2,264 文件。

| 操作 | 结果 |
|---|---|
| `ReviewService::open` | 47.21 ms |
| `create_session` 总耗时（3 次） | **8,278.34 ms** 中位（8,138.64–8,935.98） |
| 阶段分解（3 次范围） | `pre_open_head` 5.74–6.50 ms；`head_capture` 2,432.42–2,742.42 ms；`index_capture` 2,400.59–2,569.98 ms；`worktree_finalize` 3,153.07–3,614.92 ms；`trailing` 1.78–2.16 ms |
| `compare(Original, Head)` | 93.58 ms 中位（90.19–94.36）；changed=951（全部 modified） |
| `compare(Original, CurrentWorkspace)` | **2,735.00 ms** 中位（2,731.34–2,744.20）；changed=0 |
| `load_pair(Original, Head)` 遍历 1,023 文件 | wall 4,846.05 ms；每文件中位 4.764 ms、p95 5.893 ms、max 14.154 ms；both_sides=1,023；left 29,424,310 / right 29,048,975 字节 |
| 最大文件 `assets/lenz.icns`（1,844,897 字节） | 首次 14.154 ms；重复 5 次中位 12.779 ms（12.668–13.207） |
| 最小文件 `CLAUDE.md` | 重复 5 次中位 2.535 ms（2.426–2.750） |
| 不存在的路径 `__perf_missing_file__` | 重复 5 次中位 1.748 ms（1.710–1.891） |
| `get_session` | 5 次中位 0.335 ms（0.327–0.355） |

> 数据说明（非性能缺陷）：机器全局 `core.autocrlf=true`；`lenz` 有 952 个 tracked 文件工作区为 CRLF、Index/HEAD 为 LF，因此 `compare(Original, Head)` 报 951 个 modified（基本为仅 EOL 差异）；`ai-diff-rs` 有 136 个 tracked 文件 w/crlf，另有 3 个被并发修改的文本文件（main.rs / render.rs / README 等），合计 139 modified。UI 打开这类文件对时由 `eol_note` 提示启用 Ignore EOL。

### 4.3 底层分解（`--diagnose`）

| 步骤 | ai-diff-rs | lenz |
|---|---|---|
| `GitRepo::open` | 6.72 ms | 6.17 ms |
| `head_tree_files`（读全部 HEAD blob） | 268.45 ms / 548 文件 / 12,460,833 B | 76.41 ms / 1,023 文件 / 29,048,975 B |
| `index_files`（读全部 Index blob） | 160.16 ms / 548 文件 / 12,460,833 B | 48.55 ms / 1,023 文件 / 29,048,975 B |
| `worktree_snapshot_files` | 242.59 ms / 601 文件（untracked 53）/ 13,897,571 B | 441.59 ms / 1,023 文件 / 29,424,310 B |
| `SnapshotStore::open_or_init` | 34.11 ms | 34.24 ms |
| `SnapshotStore::write_tree_from_files`（仅 HEAD 548 / 1023 个 blob + trees） | **1,601.63 ms**（store 7,624,759 B / 634 文件） | **2,835.13 ms**（store 15,664,517 B / 1,171 文件） |
| `SnapshotStore::commit` | 2.781 ms | 7.595 ms |
| `SnapshotStore::read_file` 重复 5 次（最大文件 242,885 B / 1,844,897 B） | 中位 1.652 ms（1.557–7.165） | 中位 7.552 ms（7.199–13.173） |

结论：gix 只读遍历很快（每层 0.05–0.44 s），主要耗时在 `SnapshotStore` 逐文件私有 blob 写入（每个 blob 单独 zlib 压缩写盘，`write_tree_from_files` 548/1023 文件约 1.6/2.8 s）；`create_session` 对 HEAD、Index、Worktree 三层各写一遍全部 blob（同内容也不复用），且 `build_file_metadata` 调用 `list_files`（`crates/persistence/src/snapshot/mod.rs:259`）把工作区全部 blob 再读一遍只为取大小。

## 5. UI 帧时间与首屏 Diff（release，compare 模式）

### 5.1 仪表实现（`RW_FRAME_STATS=1`）

新增 `crates/app/src/frame_stats.rs`，并在 `crates/app/src/main.rs`（入口打点、窗口创建后启动帧循环）与 `crates/app/src/render.rs`（`Workbench::render` 中当前 Diff 存在时打点）各加一处调用；README 增加说明。

- **仅 `RW_FRAME_STATS=1` 启用**；未设置时只缓存读取一次布尔值，不注册帧回调、不写日志。对照测试（`ui-100k-noenv/workbench.log`）：`frame stats` 行数 = 0，`first frame rendered` 与 `diff loaded` 正常输出，行为不变。
- 采样：`Window::on_next_frame` 递归，记录「上一帧回调结束 → 本帧回调开始」的间隔（包含 GPUI 绘制/提交/vsync 等待；统计回调自身的日志写入耗时不计入样本）。每 120 帧或约 2 s 输出一行 `frame stats: window=N frames=... avg_fps=... avg_ms=... p50_ms=... p95_ms=... p99_ms=... min_ms=... max_ms=... over33ms=... over100ms=...`；单帧 >100 ms 立即输出 `slow frame`。
- 首帧/首 Diff：`mark_launch()` 在 `main()` 入口记录起点；`Workbench::render` 第一次渲染出已加载 Diff 时记录 `render_elapsed_ms`，下一帧回调输出 `frame stats: first diff rendered: render_elapsed_ms=... next_frame_callback_elapsed_ms=...`。
- 启用后会持续请求帧（空闲也按刷新率出帧），仅用于基准；这会让空闲基线也保持约 59–60 fps。

### 5.2 生成夹具与驱动

- `tools/perf/gen-pairs.ps1` 生成 `target/perf/pairs/demo_{10000,100000}_{left,right}.rs`（LF、UTF-8 无 BOM、中文注释与 emoji、每 100 行 5 处修改；10k 文件 343,233/348,500 B，100k 文件 3,472,330/3,527,997 B）。`target/perf` 已被 `.gitignore` 忽略，生成物不入库。
- `tools/perf/run-ui-case.ps1` 用 `tools/ui-driver.ps1` 启动 release EXE、设置 `--data-dir` 到 `target/perf/runs/<name>/data`、`RW_FRAME_STATS=1`，结束后仅停止自己启动的进程并复制 `workbench.log` 到 `docs/reports/perf/ui-<name>/`。
- 滚动步骤：`steps-scroll-10k-posted.txt` / `steps-scroll-100k-posted.txt` = 载入后 8 次 `wheel:0.45,0.5,-60`（WM_MOUSEWHEEL posted，每次 60 格、约 2.2 s，滚动阶段约 17 s），前后各一张 `PrintWindow` 截图；窗口客户区 1400×900，DiffView 居中区域 x≈303–960，坐标 (0.45, 0.5) 位于代码区。
- **真实滚轮路径的限制**：本会话桌面处于锁屏（`LockApp.exe` + `LogonUI.exe` 占用前台窗口「Windows 默认锁屏界面」），`ui-driver.ps1` 的 `realwheel`（SendInput，要求目标窗口可切到前台）全部返回 `skipped: target could not be brought to the foreground`（见 `ui-10k-scroll/driver-summary.txt`）；因此连续滚动测量使用 posted `wheel`。`steps-scroll-10k.txt` / `steps-scroll-100k.txt` 保留了 realwheel 突发 + posted wheel 的步骤，解锁桌面后可直接重跑。

### 5.3 首屏加载（`steps-load-*.txt`）

| 运行 | 启动→首帧回调 | 启动→首个 Diff 渲染 | 后台计算（compare started→diff loaded） | diff loaded→首个 Diff 渲染 | 日志 |
|---|---|---|---|---|---|
| 10k load #1（`ui-10k-load`） | 1,479 ms | **3,642 ms** | 2,169 ms | 12 ms | `ui-10k-load/workbench.log` |
| 10k load #2（`ui-10k-load-2`） | 868 ms | **2,764 ms** | 1,907 ms | 6 ms | `ui-10k-load-2/workbench.log` |
| 100k load（`ui-100k-load`） | 1,143 ms | **1,419 ms** | 283 ms | 4 ms | `ui-100k-load/workbench.log` |
| 100k load，可作滚动 run 的启动阶段 | 1,039–1,084 ms | **1,291–1,314 ms** | 241–261 ms | 0–5 ms | `ui-100k-scroll-posted*/workbench.log` |

- 10k 首次 Diff 需等左右两侧各 10,000 行全量语法高亮（约 1.9–2.5 s 后台，下载入/解码/`DiffViewModel` 建表），期间 UI 帧循环正常（`over100ms=0`）。
- 100k：`diff_documents` 约 168 ms（引擎中位）+ 解码/View 建表约 0.1 s；语法高亮因超过 20,000 行阈值整份跳过，所以显示为无色纯文本（`ui-100k-load/100k-loaded.png`）。
- 10k 对比截图 `ui-10k-load/10k-loaded.png`：状态栏 `+200 -200 ~300 · 500 Hunk`，Rust 语法着色、中文与 emoji 正常。
- 启动前段：`main()` 入口到第一条 `review-workbench starting` 日志为 282–770 ms（5 次保留运行：`ui-10k-load` 770 ms、`ui-10k-load-2` 282 ms、`ui-10k-scroll-posted` 503 ms、`ui-10k-scroll-posted-2` 304 ms、`ui-100k-load` 389 ms），期间 `app_env::startup_config` 同步执行 `git config --get user.name`（本机该子进程 86–95 ms 暖态，高负载更慢）并初始化日志。`ui-driver` 的 `seconds_to_window`（含进程创建、轮询）保存下来的范围为 0.91–1.63 s，一次高负载运行为 5.78 s。

### 5.4 连续滚动帧统计

所有滚动运行均在 Diff 加载完成后开始（10k wait 15 s、100k wait 6 s）；滚动期间无截图或键盘输入。窗口统计按 driver 步骤时间对齐（`ui-*-scroll-posted*/`）。

| 运行 | 滚动窗口数 | p95 范围（ms） | 平均 fps 范围 | max 范围（ms） | >33.3 ms 帧数 | >100 ms 帧数 | 非滚动窗口 p95 / >33.3 |
|---|---|---|---|---|---|---|---|
| 10k 滚动 #1（高负载） | 8（约 16 s） | **17.05–17.37** | 58.0–60.0 | 44.7–68.8 | 14（约 0.9 帧/s） | 0 | 17.15–17.89 / 15 |
| 10k 滚动 #2 | 8 | **17.00–17.19** | 58.9–59.6 | 37.2–45.5 | 15（约 0.9 帧/s） | 0 | 16.86–17.27 / 14 |
| 100k 滚动 #1 | 8 | **16.86–17.15** | 58.5–60.5 | 38.3–54.5 | 14 | 0 | 17.04–17.67 / 6（3 窗） |
| 100k 滚动 #2 | 8 | **16.87–17.07** | 59.0–60.0 | 42.6–47.5 | 15 | 0 | 16.93–17.79 / 5（3 窗） |
| 10k/100k 加载及空闲窗口 | — | 16.87–17.82 | 57.5–59.5 | 34.3–68.8 | 每 2 s 窗 1–2 帧 | 0 | 与滚动窗口相同 |

- 10k、100k 在滚动与空闲时的 p50 均约 16.66 ms、p95 约 17.0–17.4 ms，满足「p95 < 33 ms」；**没有 >100 ms 帧（`slow frame` 日志 0 条）**。
- 每个约 2 s 窗口中稳定出现 1–2 帧 37–69 ms 的偶发长帧，**空闲与滚动同样存在**，且 4 次运行均如此；因此本次测量未能将其归因于 Diff 滚动（更可能是并行代理占用 CPU 32–69% 时的调度/呈现抖动，或 GPUI/DWM 帧节奏）。p95 不受影响。
- 滚动距离：480 格 posted wheel 后顶部行号从第 1 行移到约第 1670 行（约 3.5 行/格；见 `ui-10k-scroll-posted-2/10k-after.png`、`ui-100k-scroll-posted-2/100k-after.png`）。100k 截图为纯文本（语法跳过），行号、增删行背景与 Hunk 导航正常。
- 渲染期间没有观察到「UI 阻塞」：`diff loaded` → 首个 Diff 渲染仅 0–14 ms（含 `DiffViewModel::set_diff` 的 `DerivedTables` 建表），加载期间帧循环保持 ≥57 fps，`over100ms=0`。

## 6. 缺陷（PF）

### PF-1（major）语法高亮整文件计算、无 100k 视口降级/懒加载，首屏 Diff 延迟 2.8–3.6 s

- **spec 引用**：spec §14（性能要求：语法高亮缓存、10,000 行 Diff、100,000 行虚拟化渲染）；ROADMAP Phase 1 补充退出标准「语法高亮只算可视区并缓存，后台可取消（D-005）」；DECISIONS D-005。
- **复现**：
  1. `powershell -File tools/perf/gen-pairs.ps1`
  2. `RW_FRAME_STATS=1 target\release\review-workbench.exe --data-dir <tmp>\data target\perf\pairs\demo_10000_left.rs target\perf\pairs\demo_10000_right.rs`
  3. 查看 `<tmp>\data\logs\workbench.log` 的 `compare started`、`diff loaded`、`first diff rendered`。
- **观察**：10k 行 compare 的 `compare started` → `diff loaded` 为 1,907–2,543 ms，启动→首个 Diff 渲染 2,764–3,959 ms；引擎单侧 10k 行 Rust 语法高亮中位 951.67 ms（每侧约 1 s，两侧各做一次全量高亮）。100k 行因 `MAX_SYNTAX_LINE_LIMIT=20,000` 整份 `skipped=true`，界面为无色纯文本（`ui-100k-load/100k-loaded.png`）。
- **期望**：只高亮视口及邻域并缓存，首屏 Diff 不必等整份文件高亮；超过阈值的 100k 文件至少对可见行高亮或明确降级说明，而不是整份放弃。
- **位置**：`crates/app/src/diff_job.rs:244-256`（`prepare_from_bytes` 在返回 Diff 前同步调用两侧 `highlight_side`）、`crates/app/src/diff_job.rs:320-338`（`highlight_document_cancellable(..., MAX_SYNTAX_LINE_LIMIT)`）；`crates/diff-engine/src/syntax.rs:29`（20,000 行上限）、`syntax.rs:292-309`（超限整份跳过）；`crates/app/src/workbench.rs:734-777`。
- **证据**：`docs/reports/perf/engine-bench.txt`、`docs/reports/perf/ui-10k-load/workbench.log`、`docs/reports/perf/ui-10k-load-2/workbench.log`、`docs/reports/perf/ui-10k-scroll-posted*/workbench.log`、`docs/reports/perf/ui-100k-load/workbench.log`、`docs/reports/perf/ui-100k-load/100k-loaded.png`。

### PF-2（major）缺少 Diff 结果缓存与语法高亮缓存（spec §14 要求）

- **spec 引用**：spec §14 表格「A/B 切换 | 复用缓存」「多文件 Diff | 增量加载」与要求「Diff 缓存」「语法高亮缓存」；ROADMAP Phase 1「语法高亮只算可视区并缓存」；`docs/PROGRESS.md:33`、`target/handoff/app.md:45` 自述为已知未做。
- **复现/核查**：`grep -rn "cache\|缓存" crates/app/src crates/ui-diff/src crates/diff-engine/src` 仅命中 `SyntaxHighlighter` 共享槽与注释，无 Diff 结果缓存/按（左快照、右快照、路径、选项）键缓存，也无按行语法 span 缓存；`Workbench::start_compare` 每次比较都调用 `diff_job::run_compare`（重读、解码、Diff、两侧语法高亮），`recompute_diff` 每次重新 `diff_file_cancellable`；`DiffViewModel::set_diff` 每次重建 `DerivedTables`（左右行表、unified 行、映射表、find 匹配）。
- **观察（由代码与既有记录确认，未做 A/B UI 实测）**：切换文件 / A/B 版本 / 对比预设没有可复用结果；对 10k 行文件，每次切换将重复支付约 1.91–2.54 s 的整文件语法高亮（见 PF-1 与 §5.3）。该条为缺口确认，具体切换耗时未在本轮 UI 中测量（见 §7 未覆盖）。
- **位置**：`crates/app/src/workbench.rs:734-777`（`start_compare`）、`crates/app/src/diff_job.rs:161-264`（`run_compare`/`prepare_from_bytes`）、`crates/ui-diff/src/diff_model.rs:402-486`（`set_diff` 全量重建派生表）。
- **证据**：代码检索结果；`docs/PROGRESS.md:33`；`target/handoff/app.md:45`（「viewport-lazy highlighting/caching and per-file diff cache are not implemented yet」）；`docs/reports/perf/ui-10k-load-2/workbench.log`。

### PF-3（major）`create_session` 捕获基准快照耗时 5.6 s / 8.3 s：三层重复全量写 blob + 元数据二次全量读

- **spec 引用**：spec §14（「大型仓库 | 后台扫描」「首屏快速显示」「大文件按需读取」；「重点保证交互体验」）；ROADMAP Phase 2「大仓库扫描在后台执行、可取消、UI 不卡顿并记录耗时」。
- **复现**：`cargo run -p rw-service --release --example bench_service`（以及 `-- --diagnose`）。输出见 `service-bench.txt`、`service-diag.txt`。
- **观察**：
  - `ai-diff-rs`（601 文件/13.9 MB）：`create_session` 中位 **5,580 ms**，`head_capture` 1.63–1.69 s、`index_capture` 1.61–1.70 s、`worktree_finalize` 2.18–2.41 s。
  - `lenz`（1023 文件/29.4 MB）：中位 **8,278 ms**，head 2.43–2.74 s、index 2.40–2.57 s、worktree+finalize 3.15–3.61 s。
  - 分解：读取三层原始数据很快（`head_tree_files` 76–268 ms、`index_files` 49–160 ms、`worktree_snapshot_files` 243–442 ms）；但 `SnapshotStore::write_tree_from_files` 写 548 / 1023 个 blob 已需 **1,602 / 2,835 ms**，而会话对 HEAD、Index、Worktree 三层分别调用一次（相同内容也重新压缩写入，无去重）；`build_file_metadata` 又调用 `SnapshotStore::list_files` 逐个 `find_blob` 读取工作区全部 blob 仅为获取大小。三层写入 + 二次全量读 + SQLite 写入导致总耗时约为原始读取的 10 倍。
- **期望**：三层共享内容只写一次（或复用已有对象/并行写入）；文件大小直接使用已读入的字节长度，不再从对象库全量重读；1k 文件/29 MB 仓库的会话创建应在约 1–2 s 级。
- **位置**：`crates/service/src/session.rs:115-160`（`capture_layers` 三层分别 `write_commit_from_files`）、`crates/service/src/session.rs:184-193`（`build_file_metadata` 调 `list_files`）、`crates/persistence/src/snapshot/mod.rs:130-159`（逐文件 `write_blob_private`）、`crates/persistence/src/snapshot/mod.rs:259-277`（`list_files` 逐个读取 blob 取长度）、`crates/persistence/src/snapshot/tree.rs:58-70`（`write_buf` 直接写对象）。
- **证据**：`docs/reports/perf/service-bench.txt`、`docs/reports/perf/service-diag.txt`。

### PF-4（minor）`compare(Original, CurrentWorkspace)` 每次重捕整个工作区并写临时提交，2.0–2.7 s/次且无缓存/GC

- **spec 引用**：spec §14「A/B 切换 | 复用缓存」「Diff 缓存」「大型 Patch | 后台计算」；`target/handoff/service.md:78` 已说明 CurrentWorkspace 每次创建不可达临时提交、无对象回收。
- **复现**：`cargo run -p rw-service --release --example bench_service`，查看 `compare_original_current_workspace` 行。
- **观察**：`ai-diff-rs` 1,989.71 ms/次（1,946.74–2,019.32，0 变化）；`lenz` 2,735.00 ms/次（2,731.34–2,744.20，0 变化）。同一会话的 `compare(Original, Head)` 仅 94–101 ms；多出的约 1.9–2.6 s 来自每次重读整个工作区并写入一个私有临时提交（`capture_current_workspace`），切换对比预设时不会复用。
- **期望**：缓存上次工作区捕获结果（按文件 mtime/内容哈希失效），或只对已变更路径按需捕获/比较；临时提交应有回收策略。
- **位置**：`crates/service/src/compare.rs:145-186`（`effective_commit`/`capture_current_workspace`）、`crates/service/src/compare.rs:188-205`（`side_bytes` 对 CurrentWorkspace 直接读工作区；本路径最坏耗时在 `capture_current_workspace` 写入 commit）。
- **证据**：`docs/reports/perf/service-bench.txt`、`docs/reports/perf/service-diag.txt`（`git_worktree_snapshot_files` 0.24–0.44 s + 写 blob 1.6–2.8 s 的量级）。

### PF-5（minor）启动阶段同步执行 `git config`，增加首帧/首 Diff 前的 0.28–0.77 s

- **spec 引用**：spec §14「普通文件 | 首屏快速显示」。
- **复现**：以 `RW_FRAME_STATS=1` 启动 compare 模式，比较 `main()` 入口打点（`mark_launch`）与 `review-workbench starting` 日志时间戳；或直接计时 `git config --get user.name`（本机暖态 86–95 ms，高负载更慢）。
- **观察**：`run_app` 在 `logging::init` 与 `let started = Instant::now()` 之前调用 `app_env::startup_config(&options)`，后者在 compare 模式（无 repo hint）下于 `current_dir()` 同步 spawn `git config --get user.name`。5 次保留运行中 `main()` 入口 → 首条日志为 282–770 ms；叠加 GPUI 初始化后，「入口 → 首帧回调」为 868–1,479 ms（10k 运行），「入口 → 首个 Diff 渲染」为 2,764–3,959 ms（10k）、1,291–1,419 ms（100k）。
- **期望**：人工身份解析异步化（窗口先显示，默认/缓存身份后补）或直接读取 gitconfig 文件，不在首帧前 spawn 子进程。
- **位置**：`crates/app/src/main.rs:80-85`（`startup_config` → `logging::init` 顺序）、`crates/app/src/app_env.rs:27-59`（`startup_config`/`resolve_human_name`）、`crates/app/src/app_env.rs:88-102`（`git_user_name` 同步 `Command::new("git")`）。
- **证据**：`docs/reports/perf/ui-10k-load/workbench.log`、`ui-10k-load-2/workbench.log`、`ui-10k-scroll-posted/workbench.log`、`ui-10k-scroll-posted-2/workbench.log`、`ui-100k-load/workbench.log`。

## 7. 注意事项与未覆盖

- **并行构建噪声**：所有基准运行期间其他代理持续编译/写文件（CPU 负载 32%–69%，`ai-diff-rs` 未跟踪文件从 53 增至 79）。多轮运行波动明显：同一 10k UI 用例的启动→首 Diff 在两次保留运行中为 2.85 s 与 3.96 s、后台计算 1.95 s 与 2.54 s；引擎/服务基准在高负载轮次曾慢约 1.2–2.2 倍（最终文件采用安静轮）。复测请在空闲机器上重复运行取中位数。
- **`ai-diff-rs` 工作区持续变化**：会话捕获包含并发代理新增的 53 个未跟踪文件；`compare(Original, CurrentWorkspace)` 在一次更早的运行中出现 `changed=1`（另一代理正在编辑 `crates/service/tests/spec16_matrix.rs`）。`lenz` 为稳定只读数据源，建议对比跨轮变化时以 `lenz` 为准。
- **EOL 数据说明**：机器 `core.autocrlf=true`，`Original`（工作区原始字节）与 `HEAD`（Git LF 形式）存在大量仅换行符差异（`lenz` 951 modified、`ai-diff-rs` 139 modified），不是性能缺陷；但会影响 `compare` 结果解释。
- **真实滚轮（SendInput）未实测**：当前会话处于 Windows 锁屏（LockApp/LogonUI 为前台），`ui-driver.ps1` 的 `realwheel` 被前台保护跳过（`ui-10k-scroll/driver-summary.txt` 中 6 次 `skipped: target could not be brought to the foreground`）。滚动帧统计来自 posted `WM_MOUSEWHEEL`（每次 60 格、约 32 格/s）；解锁桌面后可用 `steps-scroll-10k.txt` / `steps-scroll-100k.txt` 复跑 realwheel 突发。
- **帧统计本身的影响**：`RW_FRAME_STATS=1` 会持续请求帧并每 ~2 s 写一条日志（仅基准启用）；样本区间已排除统计回调耗时，但日志写入仍发生在 UI 线程（每 ~2 s 一条）。空闲与滚动窗口同样出现的 1–2 帧/窗 37–69 ms 长帧未能排除与外部 CPU 竞争/呈现节奏的关系。
- **未覆盖**：仓库/会话模式的 UI 路径（新建会话过程中的帧时间、大文件列表/多文件 Diff 增量加载）、A/B 版本切换与批注切换复用缓存、Unified/独立滚动模式帧时间、高 DPI（125%/150%/200%）、内存峰值（工作集/RSS）与连续多次切换的堆增长、120k 以上文件、真实 10k 行仓库文件（本轮使用生成夹具）。`load_pair` 逐文件遍历（601/1023 文件 3.15/4.85 s）是服务层观测值，未在 UI 多文件批量加载中测量。

## 8. 复现命令

```powershell
# 引擎（release；输出保存到 docs/reports/perf/engine-bench.txt）
cargo run -p rw-diff-engine --release --example bench -- --runs 5

# 服务层主基准 + 底层分解
cargo run -p rw-service --release --example bench_service
cargo run -p rw-service --release --example bench_service -- --diagnose

# UI 夹具与运行（需先 cargo build --release -p rw-app）
powershell -NoProfile -ExecutionPolicy Bypass -File tools\perf\gen-pairs.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File tools\perf\run-ui-case.ps1 `
  -Name 10k-load-2 -StepsFile tools\perf\steps-load-10k.txt `
  -Left target\perf\pairs\demo_10000_left.rs -Right target\perf\pairs\demo_10000_right.rs
powershell -NoProfile -ExecutionPolicy Bypass -File tools\perf\run-ui-case.ps1 `
  -Name 10k-scroll-posted-2 -StepsFile tools\perf\steps-scroll-10k-posted.txt `
  -Left target\perf\pairs\demo_10000_left.rs -Right target\perf\pairs\demo_10000_right.rs
# 100k 同理替换为 demo_100000_*.rs 与 *-100k*.txt

# 代码门禁（本轮已通过）
cargo fmt -p rw-app -p rw-diff-engine -p rw-service
cargo clippy -p rw-app -p rw-diff-engine -p rw-service --all-targets -- -D warnings
cargo test -p rw-app   # 70 passed
```

## 9. 证据索引（`docs/reports/perf/`）

| 文件/目录 | 内容 |
|---|---|
| `engine-bench.txt` / `.stderr.txt` | 引擎基准最终输出（安静轮） |
| `service-bench.txt` / `.stderr.txt` | 服务层基准最终输出（两仓库，3 次会话与对比、load_pair 分布、重复调用、session_load） |
| `service-diag.txt` / `.stderr.txt` | git-backend 读取与 SnapshotStore 写入/读取分解 |
| `ui-10k-load/`、`ui-10k-load-2/` | 10k 加载日志、driver 摘要、截图（`10k-loaded.png`） |
| `ui-10k-scroll-posted/`、`ui-10k-scroll-posted-2/` | 10k posted-wheel 连续滚动（两次运行），前后截图（`10k-before.png`、`10k-after.png`） |
| `ui-10k-scroll/` | realwheel 尝试记录（6 次因锁屏被跳过，仅作环境限制证据；统计使用旧版打点） |
| `ui-100k-load/` | 100k 加载日志、driver 摘要、截图（`100k-loaded.png`，语法跳过为纯文本） |
| `ui-100k-scroll-posted/`、`ui-100k-scroll-posted-2/` | 100k posted-wheel 连续滚动（两次运行），前后截图（`100k-before.png`、`100k-after.png`） |
| `ui-100k-noenv/` | 未设置 `RW_FRAME_STATS` 的对照运行：`frame stats` 行数 0，其余日志正常 |
| `tools/perf/` | `gen-pairs.ps1`、`run-ui-case.ps1`、`steps-load-*.txt`、`steps-scroll-*.txt` |

---

## 附：本轮代码门禁与改动范围

- 新增：`crates/diff-engine/examples/bench.rs`、`crates/service/examples/bench_service.rs`、`crates/app/src/frame_stats.rs`、`tools/perf/**`、`docs/reports/perf/**`、本报告。
- 修改：`crates/app/src/main.rs`（模块声明、入口/窗口帧循环钩子）、`crates/app/src/render.rs`（首个 Diff 渲染打点）、`README.md`（`RW_FRAME_STATS=1` 说明与报告索引）。
- 未修改任何业务逻辑 / `crates/*/src` 其余文件；未触碰真实 `%LOCALAPPDATA%\ReviewWorkbench` 或用户仓库（服务基准只读，临时数据根用完删除；UI 均为临时 `--data-dir`）。
- 门禁结果：`cargo fmt -p rw-app -p rw-diff-engine -p rw-service -- --check` 通过；`cargo clippy -p rw-app -p rw-diff-engine -p rw-service --all-targets -- -D warnings` 通过；`cargo test -p rw-app` 70 passed（含新增 2 个 `frame_stats` 单元测试）。
