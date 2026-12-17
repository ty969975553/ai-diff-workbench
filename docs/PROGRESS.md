# 开发进度（PROGRESS）

> 按时间倒序记录：完成内容、测试记录、证据位置、已知问题。阶段计划见 `docs/ROADMAP.md`，决策见 `docs/DECISIONS.md`。
> 开发节奏（D-020）：先完成全部框架功能，开发期间只做必要测试，详细测试统一放到最后。

## 2026-12-17

### 阶段一体验迭代 · 资源管理器 / RustyFiles 集成与 release 体积优化

- **Windows 资源管理器集成**（设置 `Ctrl+,` →「系统集成」）：一键注册 / 移除当前用户 HKCU 右键菜单（无需管理员）：文件右键「用 AI Code Review Workbench 阅读」（`--read "%1"`）与「查看 Blame」（`--blame "%1"`）；目录右键 / 目录空白处右键「在 AI Code Review Workbench 中打开仓库」（`"%1"` / `"%V"`）；同时注册 `Applications\review-workbench.exe` 打开方式与图标。Windows 11 在「显示更多选项」/ `Shift+F10` 经典菜单可见；移动 exe 后可在设置里重新注册。RustyFiles 等文件管理器可复用系统 Shell 菜单或配置外部命令 `review-workbench.exe --read "%1"` / `--blame "%1"`。
- **外部打开命令行**：新增 `--read <file>` / `--blame <file>`（及 `=` 形式）：向上发现文件所在 Git 仓库，仓库打开后把绝对路径换算为 `/` 分隔相对路径并在「文件」标签页打开阅读 / Blame 视图（自动展开祖先目录与定位树游标）；`--read` 对不在 Git 仓库内的文件回退为单文件比较（与空文档），`--blame` 给出明确提示。`--help`、README 已更新；新增 CLI 解析单元测试与注册表计划单测。
- **release 体积优化**：`[profile.release]` 调整为 `lto = "fat"`、`codegen-units = 1`、`debug = false`、`strip = "symbols"`、`panic = "abort"`；release exe **49,398,784 → 29,312,512 字节（约 47.1 → 28.0 MiB，-40.7%）**，PDB 152.5 MB → 4.7 MB；PE `.text` 35.8 MB → 23.8 MB、`.rdata` 11.7 MB → 4.9 MB、`.pdata` 1.45 MB → 0.29 MB。版本信息（0.1.0 / kkteam-tengyang）保持不变。代价是 clean release 构建约 12–14 分钟（`Cargo.toml` 注释说明如何切回 thin LTO）。
- **验证**：release 实测 `--read` / `--blame` 打开 `crates/app/src/repo_files.rs` 正确进入阅读 / Blame 视图、树定位、Blame 加载；设置页点击「注册右键菜单」后 `reg query` 确认命令路径正确并更新状态为「已注册」，点击「移除」后注册表键清理干净；`tools/check.ps1` 全套门禁 PASS。
- **右键启动体验（去掉慢与闪黑框）**：注册表动词直接调用 `review-workbench.exe`（不经 cmd）；闪黑框实际来自 `app_env` 在窗口出现前同步执行 `git config --get user.name`（子进程未设置 `CREATE_NO_WINDOW`）以及此前 demo/reg 子进程的同类问题。现在 `startup_config` 不再启动外部进程（先用 `USERNAME` 快速回退），Git 身份解析延迟到服务启动后台线程（隐藏控制台窗口），`git_user_name` / `demo_seed` git / `reg.exe` 统一使用 `hide_console_window`；窗口先出现，后台解析完成后更新为真实 `user.name` 并写入 `service ready` 日志。

### 阶段一体验迭代 · Blame 提速与提交右键菜单（`5bfee57`）

- **Blame 加载慢的根因与修复**：大仓库（`e:\code\2570`，21285 文件）上 `git blame -M --porcelain` 本身仅 0.35 s，但 `blame_file` 为输出里每个不同提交调用 gix `find_commit` + `shorten_or_id`，126 个提交累计约 3.0 s（总计 3.37 s）。改为短 ID 直接取提交 SHA 前 7 位（完整 40 位 ID 仍随 `BlameLine` 返回用于右键操作），`blame_file` 降至 0.31 s；应用内 `premake5.lua`（310 行）从开始加载到完成 424 ms（此前超过 2.5 s 仍未完成）。
- **逐文件 Blame 缓存**：`Workbench::blame_cache` 为有界 LRU（上限 20 个文件，`BLAME_CACHE_CAPACITY`，命中或写入都会刷新最近使用顺序，超出淘汰最久未用的文件），缓存 `Arc<Vec<BlameRow>>`，切回已看过文件或反复切换 Blame 即时显示；`F5` / 打开新仓库时清空。
- **Blame 提交右键菜单**：Blame 列右键（未提交行除外）弹出菜单——「查看提交记录与变更（历史）」经新 `GitRepo::commit_info` / `RepoHandle::commit_info` 读取真实提交元数据（父提交、作者邮箱等）后切到「历史」标签并选中该提交（显示提交详情与变更文件列表）；「查看本文件在该提交中的 Diff」使用 `pending_commit_file` 直接加载当前文件在该提交相对父提交的变更；「复制完整提交 ID」。`Esc` / 点击空白处关闭菜单并把焦点还给阅读视图。
- **测试/验证**：`blame` 测试固定 7 位短 ID；`history` 与 `readonly` 测试覆盖 `commit_info` 不写仓库；`blame_rows` 测试覆盖完整 `commit_id`；`tools/check.ps1` 全 PASS；release 实测大仓库 Blame 渲染、菜单三项操作（历史选中提交 / commit-file Diff / 复制 ID 状态）与 `Esc` 关闭菜单。

## 2026-12-16

### 阶段一体验迭代 · 夜间自迭代（独立复核修复 / 快速打开排序 / 阅读增强）

- **独立复核修复**（`db29ada`）：修复 11 条复核发现——`F5` / 主题切换在阅读视图中不切走「文件」标签页、不抢状态栏提示，静默重载当前文件并恢复顶部行；离开 Blame 模式或关闭阅读文件时取消在途任务并复位任务提示；切换 / 关闭文件时取消在途语法高亮任务并在取消后二次检查缓存槽；`Ctrl+P` / 打开新仓库与筛选输入框状态同步；打开文件前先 `metadata` 拒绝超大未跟踪文件；`git blame` 子进程加 `CREATE_NO_WINDOW`；`A+R` 等徽标优先暂存语义但保留工作区删除 `D`；重命名旧路径不再显示会报错的「查看差异」；加强 blame / 语法缓存测试。
- **快速打开（自动补齐）**：筛选文本非空时改为按匹配度排序的扁平结果列表——文件名完全匹配 > 前缀 > 包含 > 路径包含 > 受限间隔的路径子序列（`srcmain` → `crates/app/src/main.rs`，相邻命中最多跳过 4 字符，避免长路径噪声），行内显示所在目录提示与徽标；状态栏实时显示匹配数量；`Esc` 清空筛选取消回目录树；`Enter` 打开首个匹配后自动清空筛选、展开祖先目录并把树游标定位到打开的文件（`9d9eda4`、`b30eaf2`、`33540f7`）。
- **文件树**：「仅改动 N」按钮显示变更文件数量，开启时自动展开含变更目录，之后仍可点击 / `←` 折叠；文件树键盘增加 `Home` / `End` / `PageUp` / `PageDown` 并自动滚动到游标（`53ab6c1`）。
- **阅读视图**：右侧细滚动指示条；标题栏「复制路径」按钮与命令面板入口；每文件记忆上次视口顶部行，切回 / 重新打开恢复位置；静默重载（F5 / 主题）恢复顶部行且不覆盖状态提示；`↑` / `↓`、`PageUp` / `PageDown`、`Space` / `Shift+Space`、`Home` / `End` 键盘滚动；`Ctrl+F` 输入即实时高亮全部命中并跳到首个命中、状态栏显示 `当前/总数`（`0009b5f`、`3543dba`）。
- **复核与收尾**（`fcd2365`、`baeb1ce`、`b998bca`、`43890e8`、`b1f02ce` 等）：三轮独立只读复核发现并修复——显式记录延后重载的 Diff 目标且取消在途任务，避免 F5 后旧结果覆盖状态或丢失重载目标；离开「文件」标签页的直接切换（历史 / 提交 / 比较范围）也会重载过期 Diff；静默刷新取代在途任务时按精确任务标签复位；「仅改动」刷新只为新增变更文件展开祖先目录，保留手动折叠；滚动指示条按实际像素偏移计算且延迟滚动后补一帧；筛选 / 快速打开重置文件树滚动、点击当前「文件」标签不重置游标；查找栏预填上次查询；`F1` 可再次按下关闭帮助；`F1` 帮助新增文件树 / 阅读视图键位表；`Ctrl+Shift+P` 与阅读视图新增「复制当前阅读文件路径」命令。
- **截图**：[快速打开（模糊匹配）](screenshots/framework-stage1/quick-open-fuzzy.png)、[快速打开后回到文件树并定位](screenshots/framework-stage1/quick-open-tree-sync.png)、[阅读视图实时查找](screenshots/framework-stage1/reader-live-find.png)。
- **验证**：release 实测 F5 阅读视图保持文件与滚动位置；浅色主题切换后返回阅读视图语法配色刷新；大字库（21285 文件，`e:\code\2570`）文件树与模糊搜索正常；`tools/check.ps1` 全部 PASS（fmt、clippy、test、release、forbidden-deps、arch）。

### 阶段一体验迭代（无 AI 对比工具：文件列表 / 阅读 / Blame / 设置 / 懒语法）

- **无框窗口与设置**（`d5ee0cf`、`b1150a8`）：GPUI Kit `TitleBar` 自绘标题栏（拖动 / 双击最大化 / 最小化 / 最大化 / 关闭）；标题栏「设置」按钮需 `occlude()` 才能在 Windows 命中测试中得到 `HTCLIENT`（否则整个标题栏拖动区把按钮点击吃掉）。设置覆盖层（`Ctrl+,` / 标题栏「设置」/ 命令面板）：深色浅色主题（浅色切换语法主题为 InspiredGitHub）、强调色（蓝绿紫橙）、代码字体（Cascadia Mono / Consolas / JetBrains Mono / Fira Code）、字号 9..=32（与 `Ctrl+=` / `Ctrl+-` / `Ctrl+0` 同步）；持久化到 `<data-dir>/settings.json`，启动时读取、非法值回退并提示。比较 / 仓库模式不再保留 440px Review 占位（仅会话模式显示右栏）。
- **打开文件提速**（`afab9db`）：打开文件只做读取 / 解码 / 行级 Diff；语法高亮改为视口懒加载（`IncrementalHighlighter` + `SyntaxRangeRequested` → `set_syntax_spans`，错误的任务按代次丢弃）。release 下 8k+18k 行 C++ 文件约 210 ms 显示 Diff（改前 1–2.5 s），首屏语法颜色 40–140 ms 内在后台补齐。
- **文件标签页、阅读视图与 Blame**（`f861bd9`、`b5a60c6`、`3c1f17c`）：仓库模式新增「文件」标签页（`rw-git-backend::head_tree_paths` 轻量列出 HEAD 树 + 状态合并为 `A/M/D/R/U/?` 徽标，目录聚合徽标，默认折叠，虚拟化列表）；筛选框（`Ctrl+P` 快速打开，回车打开首个匹配）；只读阅读视图（`rw-ui-diff::FileView`：行号、懒加载语法、查找 `Ctrl+F`、跳转行 `Ctrl+G`、横向滚动、行选择与 `Ctrl+C` 复制、工作区缺失回退 HEAD 版本、二进制 / 过大的明确提示）；`Blame` 模式（`rw-git-backend::blame_file` 只读 `git blame -M --porcelain`，未提交行显示红色「未提交」，分组交替底色）；`查看差异` / `历史` / `关闭` 按钮；命令面板「文件 / 阅读」4 个入口；阅读模式状态栏显示文件、行数、编码与模式。
- **截图**：[文件树](screenshots/framework-stage1/file-tree.png)、[仅改动](screenshots/framework-stage1/file-tree-changed-only.png)、[筛选 / 快速打开](screenshots/framework-stage1/file-filter.png)、[阅读视图](screenshots/framework-stage1/reader.png)、[Blame](screenshots/framework-stage1/reader-blame.png)、[修改文件的 Blame](screenshots/framework-stage1/reader-blame-changed.png)。
- **测试记录**：`tools/check.ps1` 全部通过（fmt、clippy `-D warnings`、全部测试、release 构建、禁用依赖、架构规则）；`rw-git-backend` 新增 `tests/blame.rs`（blame 归属 / 未提交 / 删除回退 / 未跟踪错误 / 取消 / HEAD 路径列表列表），`readonly` 测试覆盖 `head_tree_paths` 与 `blame_file` 不修改用户仓库；`rw-ui-diff` 新增 `FileView` 纯函数测试（blame 分组、UTC 日期、选行文本、查找上下导航）；`rw-app` 新增文件树 / 条目合并测试。

## 2026-12-15

### 统一测试第 1 轮（3a）：测试与找缺陷

12 个 agent，约 3.4 小时，只记录缺陷不修复。测试资产与报告：

- **spec §16 测试矩阵**（[报告](reports/spec16-matrix.md)，`crates/service/tests/spec16_matrix.rs`）：23 项全部用真实 Git 仓库自动化，22 项通过；第 9 项「文件重命名」发现缺陷 MX-01（版本 / 工作区对比把重命名报成新增 + 删除），该测试暂以 `#[ignore]` 标注缺陷编号。AI 固定案例集 3/3 通过。10 万行文件解码 + Diff 0.25–0.33 s。
- **性能**（[报告](reports/performance.md)，新增 `RW_FRAME_STATS=1` 帧时间统计、`cargo run -p rw-diff-engine --release --example bench`、`cargo run -p rw-service --release --example bench_service`）：1 万行 Diff 滚动 p95 帧时间 17.0–17.4 ms，10 万行虚拟化滚动 p95 16.9–17.2 ms（约 58–60 fps），后台计算期间无超过 100 ms 的帧，满足 spec §14；发现 5 个性能缺陷（整文件语法高亮、缺少 Diff / 高亮缓存、创建会话 5.6 s / 8.3 s 偏慢等）。
- **真实输入 UI 验收**（[报告](reports/acceptance-ui.md)，`tools/acceptance.ps1`，证据在 `docs/screenshots/acceptance/`）：33 个场景覆盖 Phase 0–7，自动断言全部通过，发现 7 个界面缺陷（比较 / 仓库模式右侧占位不能隐藏、窄窗口布局不可用、版本对比预设重复等）。测试期间工作站锁屏，真实 SendInput、剪贴板读取、原生文件对话框改用等价方式验证，列为人工验收项。
- **四维对抗复核**（安全、模型合规、算法正确性、运行时与质量）：48 条发现经独立复核者确认（1 条被驳回）。
- **缺陷汇总**：去重后 54 条（blocker 5、major 33、minor 16），按修复归属分 6 组，见 [缺陷清单](reports/defects-r3a.md)。5 个 blocker：Hunk 级 Apply 破坏换行 / 结尾换行；Apply 预检与提交之间的外部修改会被静默覆盖；快照路径未检查 Windows 大小写冲突与保留名；多轮版本批注重定位遗漏；Original 侧批注按版本快照重定位导致绑错行。
- **门禁**：`tools/check.ps1 -SkipRelease` 全部通过。

### 框架第 2b 轮完成：全部功能接入主程序（框架阶段结束）

三个集成步骤依次完成并各自提交：`fc8d7c9`、`c7c0eb3`、`72d0790`。最后一步运行完整门禁 `tools/check.ps1`（含 release 构建）：fmt、clippy `-D warnings`、全部测试、release 构建、禁用依赖扫描、架构依赖规则全部通过。

- **会话与版本**：主程序只经 `rw-service` 访问 Git、SQLite 与工作区（`tools/check.ps1` 已强制此规则）；顶部会话 / 版本栏（Original、版本 A、A2、B、B2…，新建 / 复制 / 删除 / 编辑说明 / 打开目录 / 回收目录修改）；对比预设（Original ↔ 各版本、A ↔ B、上一轮 ↔ 本轮、Original ↔ 当前工作区）；左侧按对比列出变更文件；切换对比时保留当前文件与大致滚动位置；新增 `--data-dir` 与 `--demo-review <目录>`（一键生成示例仓库、会话、版本、批注与 AI 评估，供演示与验收，不碰真实数据目录）。[截图](screenshots/framework-r2/session-versions.png)
- **Review 面板接入**：三栏布局（右栏可隐藏，Ctrl+Alt+R）；Diff 悬停 / 选区添加批注、行号栏批注标记、点击证据定位到代码；编辑 / 删除 / 回复；人工决策；导入 AI 评估并显示校验结果；审批推进；切换到新一轮版本时自动重定位批注并提示失效。[截图](screenshots/framework-r2/review-integration.png)
- **Agent 协作与 Apply**：导出 Review 包（修改任务 / 评估请求；自动创建下一轮占位版本；人工确认修改计划；显示包目录与完整 Prompt，一键复制）；导入 Agent 结果（摘要：新版本、实现状态、评估、测试记录并标出未实际执行的测试、警告、重复导入提示）；应用到工作区（整个版本 / 勾选文件 / 已接受的 Hunk，逐文件预检结论，必须人工批准该版本才能执行），Apply 历史与撤销；命令面板 Ctrl+Shift+P（中英文模糊搜索）、F1 帮助；README 改写为完整流程演练。[导出截图](screenshots/framework-r2/export-package.png)、[Apply 预览截图](screenshots/framework-r2/apply-preview.png)
- **测试记录**：rw-app 68、rw-ui-diff 49、rw-ui-review 11，其余 crate 不变且全部通过。冒烟：用 `tools/ui-driver.ps1` 真实输入点通了命令面板、导出（复制 Prompt 3942 字符经剪贴板核对）、整个版本 Apply 与撤销、审批推进、批注创建（中文输入）。
- **已知未做（统一测试阶段处理）**：导入 Agent 结果未经真实文件对话框走通；「选中文件」「已接受 Hunk」两种范围只验证了预览、未实际执行；重启后不再显示 AI 评估的校验警告（服务层未持久化校验报告）；删除批注无确认框；命令面板长列表不随方向键滚动。

### 框架第 2a 轮完成：应用服务层与 Review Panel

- **`rw-service`（D-022）**：与 GPUI 无关的应用服务层，`ReviewService` 可跨线程共享。会话创建时捕获 BaseSnapshot 三层（HEAD / Index / 工作区 = Original，含未跟踪文件、排除忽略文件），全部写入独立私有快照库；版本创建（A、B…；多轮 A2、A3）与物化目录、目录回收为新一轮版本、复制 / 删除 / 说明；五种对比端（Original / HEAD / Index / 版本 / 当前工作区）的变更列表与文件对；批注创建（锚点）、编辑、删除、回复、跨版本重定位（Moved 更新锚点，Ambiguous / Stale 只标记失效）；AI 评估导入与校验、人工决策、关系检测、修改计划；Review Package 导出（含 Copy Prompt）、Agent Result 导入（幂等，重复导入不会二次修改）；只有人工能推进的审批；Apply（整个版本 / 文件 / Hunk）需人工批准指定版本才能执行，记录 Apply History，支持 Undo；启动时恢复未完成的 Apply 事务。为此对 `rw-core`、`rw-persistence`、`rw-git-backend` 做了少量只增不改的接口补充。
- **端到端闭环测试**（spec Phase 6 验收，真实 Git 仓库，含 CRLF 与中文）：创建会话（用户 `.git` 字节与修改时间前后完全一致）→ 版本 A 物化 → 模拟 Agent 修改 → 回收为 A2 → 批注 → 导入 AI 评估 → 人工决策 → 计划 → 导出包 → Agent Result 导入（重复导入被识别）→ A3 → 人工批准 A3 → Apply 后工作区与 A3 逐字节一致 → Undo 后恢复 Original 字节。
- **`rw-ui-review`**：Review Panel——筛选（全部 / 当前文件 / 待人工决策 / 已失效）、三条状态轴分开显示的徽标、AI 技术评估详情（自评置信度附说明、事实 / 推断证据可点击定位、风险、替代方案、澄清问题、校验警告）、五个人工决策按钮（按状态机启用，坚持原始批注需填写指令并逐条确认风险）、决策历史与审计、回复、实现状态、关联批注、人工最终审批（注明审批绝不自动完成）、新建批注（行 / 多行 / 选区 / 文件 / 全局，中文输入）。[截图](screenshots/framework-r2/review-panel.png)。
- **测试记录**：`tools/check.ps1 -SkipRelease` 全部通过（fmt、clippy `-D warnings`、全部测试、禁用依赖扫描、架构依赖规则：12 个 crate、23 条内部依赖）。新增：rw-service 1 + 7（含端到端闭环）、rw-ui-review 11。
- **已知未做**：对比接口暂不支持取消；被拒绝的 Agent 导入不落库；Undo 不会把版本状态从「已应用」改回；快照库无对象回收；Review Panel 列表未虚拟化、未做 IME 真实组合输入验证（统一测试阶段人工验收）。

### 框架第 1 轮 · 界面轨道完成

- **提交**：`8bddbe5`（Diff 引擎、Git 只读服务、Apply、双栏 Diff Viewer）与本次提交（主程序壳）。
- **主程序（`rw-app`）**：欢迎页；比较模式（`review-workbench.exe <左> <右>`、Ctrl+O、内置示例）；仓库模式（`review-workbench.exe <目录>`、Ctrl+Shift+O）：左侧「更改」（已暂存 / 未暂存 / 未跟踪 / 冲突，A / M / D / R / U 徽标）与「历史」（提交日志、提交的变更文件、文件历史、提交 A ↔ 提交 B 比较），顶部比较选择（HEAD ↔ 工作区 / HEAD ↔ 暂存区 / 暂存区 ↔ 工作区）；Git 读取、解码、Diff、语法高亮全部在后台执行并按代次丢弃过期结果；文件选择改用 GPUI 内置对话框，移除 `rfd` 依赖。
- **双栏 Diff Viewer（`rw-ui-diff`）**：同步双栏 / 独立滚动 / Unified；Word / Char / 关闭 行内高亮；显示空白、忽略空白；语法着色；Hunk 导航；悬停操作条（添加批注、接受 / 拒绝 Hunk、复制代码、复制位置）；行范围选择；Hunk 接受 / 拒绝的撤销 / 重做；双侧查找（含中文）。
- **测试记录**：rw-diff-engine 81（另有 git 对拍测试 148/148 一致，标记为 ignore）、rw-git-backend 14（含「对用户仓库零写入」指纹测试）、rw-apply 13、rw-ui-diff 45、rw-app 35，全部通过；各 crate fmt / clippy `-D warnings` 通过；release 构建成功。
- **截图**：[仓库模式](screenshots/framework-r1/repo-mode.png)、[比较模式](screenshots/framework-r1/compare-mode.png)、[Diff Viewer](screenshots/framework-r1/diff-view.png)、[独立滚动](screenshots/framework-r1/diff-view-independent.png)、[Unified](screenshots/framework-r1/diff-view-unified.png)。
- **已知问题（统一测试阶段处理）**：琥珀色行内高亮压在注释文字上可读性差；Diff 视图字号暂不可调（Ctrl+= 仅提示）；语法高亮为整文件后台计算（≤ 2 万行），尚未做视口懒加载与缓存；Hunk 决策只保存在内存；Unified 视图不显示 Hunk 之外的行；PowerShell 无语法高亮（two-face 0.4.5 缺该语法）。

### 框架第 1 轮 · 领域轨道完成

五个不依赖 GPUI 的 crate 完成并提交；crate 范围门禁全部通过（`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`）。

| crate | 内容 | 测试 |
|---|---|---|
| `rw-core` | 类型化 ID、Timestamp、Actor；ReviewSession / 不可变 BaseSnapshot（HEAD / Index / 工作区 = Original）/ Version（A、B…与 A2、A3 多轮标签）/ Annotation；四条独立状态轴（AI 评估、人工决策、实现状态、Review 审批）与批注生命周期；守卫：只有人工能决策、Override、Resolve、批准，Agent 只能评估 / 回复 / 推进实现状态；Override 保留原评估；全部转换写审计事件；ModificationPlan 推导 | 23 |
| `rw-persistence` | SQLite（WAL、外键、`user_version` 迁移，v1 表结构覆盖会话 / 快照 / 版本 / 批注 / 评估 / 决策 / 审批 / 审计 / 计划 / Agent 导入 / Apply 历史）；独立私有快照库（无 alternates，强制私有写入；写树、提交、读取、列表、变更路径、物化目录、从目录生成新提交） | 4 个集成测试（覆盖全部聚合与快照往返，含 CRLF / BOM / 二进制 / 可执行位） |
| `rw-annotation` | 锚点（内容哈希、上下文哈希）、重定位（Exact / Moved / Ambiguous / Stale，绝不猜测绑定，模糊候选只作建议）、批注行索引 | 32 |
| `rw-ai-review` | AI 评估严格解析与校验（四种结论的必备字段、证据文件与行必须存在、置信度范围、未附测试记录不得声称已测试、仅以风格理由驳回给出警告）、批注关系检测（重复 / 冲突 / 同目标 / 包含）、评估上下文、评估 Prompt；spec §16 固定案例集（7 类）；`docs/AI-REVIEW-POLICY.md` v0.2 | 32 |
| `rw-agent-bridge` | Review Package 导出（manifest / 批注 / 计划 / 上下文 / prompt.md，Copy Prompt 同源）、评估请求包、Agent Result 严格导入（ID 校验、禁止 Agent 设置 Resolved / Approved、安全相对路径、测试记录检查、幂等键）、会话 Markdown 摘要；`docs/AGENT-PROTOCOL.md` v0.2 | 10 |

已知未做（记录在各 crate 结果中，集成轮或统一测试阶段处理）：快照库不可达对象回收（GC）；跨聚合的单一事务 API；导入时源 / 目标目录逐字节对比与编码 / 换行规则检查由应用层完成；协议字段命名与 v0.1 草案的差异已写入 v0.2 文档。

### 框架迭代（第 1 轮）启动

- 用户指示：先推进功能迭代，保留必要测试，完成后统一做详细测试（D-020）。已停止 Phase 0 的逐场景验收与对抗复核流程，相关工作并入最后的统一测试阶段。
- 新增 `crates/apply`（`rw-apply`，D-021）；各 crate 依赖一次性声明在根 `Cargo.toml`，避免并行开发时的清单冲突。
- 第 1 轮分两条并行轨道：
  - **界面轨道**：`rw-diff-engine` Diff 引擎（行级 / Word / Character Diff、Hunk、双栏对齐、语法高亮）→ `rw-ui-diff` 双栏 Diff Viewer；`rw-git-backend` 只读 Git 访问；`rw-apply` 事务写入；`rw-app` 仓库浏览与文件比较界面。
  - **领域轨道**：`rw-core` 领域模型与四条状态轴 → `rw-persistence`（SQLite + 独立快照库）、`rw-annotation`（锚点与重定位）→ `rw-ai-review`（评估校验、冲突检测、上下文与 Prompt）→ `rw-agent-bridge`（Review Package 导出、Agent Result 导入）。

### Phase 0 框架完成（提交 `11c9349`）

- **调研与 Windows 验证**：`docs/research/01`–`07`（GPUI 0.3.0 / GPUI Kit 1.0.0 在本机构建运行；Lenz、diffie-rs、Diff / 高亮库、gix / SQLite 调研与交叉复核）。
- **产品**：`review-workbench.exe`——原生深色窗口、左右两个独立虚拟化代码面板、键盘导航、查找（支持中文）、跳转行号、字号调整、后台加载、日志；release 构建 29.7 MB。
- **测试记录**（2026-12-15，本机 Windows 11）：
  - `cargo test --workspace`：73 个测试全部通过（rw-app 23、rw-diff-engine 单元 17 + 夹具集成 10、rw-ui-diff 23）。
  - `cargo fmt --all -- --check`：通过；`cargo clippy --workspace --all-targets -- -D warnings`：通过。
  - release 构建成功（`target/release/review-workbench.exe`）。
- **截图**：[启动界面](screenshots/phase0/startup/startup.png)（左右代码面板、中文注释、状态栏显示 GPU: NVIDIA GeForce RTX 2060 / Scale 1.00）。
- **推迟到统一测试阶段**：真实输入逐场景验收（`tools/phase0-acceptance.ps1` 已写好，部分场景已跑出截图，未完成核对）、高 DPI 125% / 150% / 200% 人工验收、Windows 11 技术验证报告定稿。
