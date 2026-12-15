# Topic D — diffie-rs（sassman/diffie-rs）调研报告

> 调研日期：2026-12-15  
> 上游快照：`e:\codex_ws\_upstream\diffie-rs`，浅克隆，HEAD = `94ca39711efa3d430c56f53056c79df85953663a`（main，2026-12-02，提交标题 `feat: footer indicator for background work (symbol loading first) (#29)`）；远端 `v0.4.0` tag = `892fb75ad888fe04544c7bd742d3e1b682a6693c`。工作区 `git status --porcelain` 在调研前后均为空（未修改上游）。  
> 许可证：MIT（`LICENSE:1-21`，Copyright (c) 2026 Sven Kanoldt）。Cargo 元数据：`edition = "2024"`、`rust-version = "1.88"`、`publish = false`（`Cargo.toml:5-13`）。  
> 重要证据限制：本机对上游的 `cargo build` **被 Claude Code auto mode 权限分类器在执行前拦截**（详见第 2 节与 `e:\codex_ws\ai-diff-rs\spikes\04-diffie-rs\attempt.log`），因此**本报告没有任何本机编译验证、运行截图或性能数据**；所有“已验证”均为**阅读上游源码/文档/git 元数据**验证，所有“假设/未验证”均明确标注。

---

## 0. 摘要（先看结论）

diffie-rs 是一个用 Rust + GPUI Kit 写的原生 Git Review 桌面程序（macOS / Linux / Windows 声称支持，但 HANDOFF 明确记录 Windows 未构建、未运行）。它的最大参考价值有三块：

1. **锚点模型**：`Comment` 锚定到“写下该行的 commit + 该 commit 版本文件中的行号 + 原样片段 snippet”，而不是仅锚定到一个行号或分支；加载视图时用 `git blame --porcelain` 重新定位到当前视图行号；blame 丢失时用 `git diff -U0` 的 hunk 区域 `map_line` 跟随被改写的代码（标记 “code changed”）；commit 丢失则不再猜测，退化为 orphan snippet 文件并提示 “not in this comparison”。
2. **无中心服务器的 TOML 审阅文件与覆盖模型**：`<git-common-dir>/review/<source>/<author>.toml`，每个 reviewer 只写自己的文件，reaction/reply 也写进自己的文件并按 comment id 关联；加载时 `ReviewSet` 只读叠加所有同事文件。原子写（tmp + rename），格式 `version = 1`，拒绝未知版本，无迁移。
3. **Agent 协作是“CLI + 共享 TOML 目录”而非结构化文件协议**：skill（Claude Code skill）调用 `diffie --prompt` 读取人类 open comments（编译器风格头部 `path:lines at short_commit #id8`），agent 在真实工作区改代码，再用 `diffie --reply '#id' "..." --session ...` 把回答写入 `Claude.toml`；**回复永远只是对话，不是 verdict**，只有人类在 GUI 里点 Resolve（Done reaction）才关闭线程；UI 用机器人徽章显示 `claude --resume <session>`。

与本项目 spec 的差距也很清楚：diffie **没有** Session/Version 概念、没有文件级/全局批注、没有 content/context/blob hash、没有显式 Stale 状态、没有 AI 技术评估（Accept / Partial / Reject / Need Clarification）、没有 Human Decision / Override 记录、没有结构化 Agent Result Import、没有版本隔离（直接评审工作区/分支，不创建 A/B 版本）。我们应 **借鉴其锚定与“人类裁决、Agent 只回复”的原则**，但数据模型、持久化（SQLite）、版本与协商状态机必须按我们的 v2.0 spec 重建。

---

## 1. 上游代码与文档事实

### 1.1 仓库结构（`README.md:144-149`、`docs/HANDOFF.md:224-280`）

- `crates/core`（package `diffie-core`）：仓库访问（`GitCli`）、patch、review 文件模型、`Forge`/`GitHubCli`、搜索、moved block。**无 UI 依赖**（`crates/core/Cargo.toml:11-16` 仅 `serde`、`toml`、`thiserror`；`AGENTS.md:35-43` 硬约束）。
- `crates/symbols`（package `diffie-symbols`）：基于 tree-sitter（Rust）的符号定义/引用导航；依赖 `diffie-core`、`tree-sitter`、`tree-sitter-rust`（`crates/symbols/Cargo.toml`）。
- `crates/app`（package/binary `diffie`）：GPUI Kit 窗口与 CLI（`--prompt` / `--reply` / `--pr`）。
- 文档：`AGENTS.md`（工程约束）、`docs/design-decisions.md`（逐条 Decided/Assumed/Open）、`docs/HANDOFF.md`（状态、验证矩阵、陷阱）、`skills/diffie-review/SKILL.md`（Agent skill）、`CHANGELOG.md`。

---

### 1.2 (a) Comment / annotation 数据模型

#### 1.2.1 顶层文件结构（`crates/core/src/review.rs:33-84`）

```rust
pub struct ReviewFile {
    pub version: u32,
    pub review: Header,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<Completed>,
    #[serde(default, rename = "reviewed", skip_serializing_if = "Vec::is_empty")]
    pub reviewed: Vec<ReviewedFile>,
    #[serde(default, rename = "comment", skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,
    #[serde(default, rename = "reaction", skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default, rename = "reply", skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,
}
```

- `Header`（`review.rs:52-63`）：`author`（`git config user.name`，失败回退 `$USER`/`$USERNAME`/`"reviewer"`，见 `git_cli.rs:1540-1550`）、`source`、`target`、`head`（写入时 source tip Oid）、`base`、`updated`（RFC3339）。
- `Completed`（`review.rs:65-70`）：`head` + `at`，表示“最近一次所有变更文件都被勾选 Reviewed”的 source tip。
- `ReviewedFile`（`review.rs:72-84`）：每个文件的 Reviewed tick，保存 `path`、`blob: Option<Oid>`（文件内容 blob id，删除文件为 `None`）、`commit: Oid`（信息性）、`at`。reload 时 `review_state(path, current_blob)` 比较 blob 得出 `NotReviewed` / `Reviewed` / `ChangedSince`（`review.rs:230-236, 308-314`）。
- 注意：diffie **没有** `session_id`、`version_id`、`annotation_type` 等字段；一个 review 对应一个 `<source>` 分支。

#### 1.2.2 Comment（`crates/core/src/review.rs:110-140`）

```rust
pub struct Comment {
    /// Random, stable, unique across reviewers.
    pub id: String,
    /// The commit that wrote the commented line. Never a range or branch tip.
    pub commit: Oid,
    pub path: String,
    pub side: Side,
    /// Last commented line, numbered in `commit`'s version of the file.
    pub line: usize,
    /// How many lines the comment covers, ending at `line`. At least 1.
    #[serde(default = "one")]
    pub lines: usize,
    /// The exact text selected inside the line, for a sub-line comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    /// The commented lines, verbatim. Keeps the comment readable after a
    /// rebase removes `commit`.
    pub snippet: String,
    pub body: String,
    /// Replacement text for the commented lines, if this is a suggestion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    pub created: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<Published>,
}
```

要点：

| 概念 | diffie 实现 | 说明 |
|---|---|---|
| ID | `new_id()` 生成 128-bit 随机 hex（`review.rs:1131-1146`，用 `RandomState` + 时间纳秒），UI/CLI 展示前 8 位 `#id8` | `--reply` 接受唯一前缀，歧义/不存在都拒绝（`review.rs:1038-1129`） |
| 归属目标 | 仅 `commit: Oid`（写下该行的 commit） | 不存 branch/range；`AGENTS.md:98-99`、`design-decisions.md:374-376` 明确决策 |
| 文件 | `path`（新侧路径；删除文件用旧侧路径，见 `model.rs:141-143`） | 无 old_path/rename 字段；patch 层有重命名识别 |
| 行/范围 | `line`（该 comment 覆盖的**最后一行**，行号是 `commit` 版本文件里的行号）；`lines`（覆盖行数，默认 1）；起始行由 `line + 1 - min(lines, line)` 推导（`review.rs:836`、`app.rs:3640-3655`） | 多行批注只有“最后一行 + 行数”，没有独立 start_line/end_line 字段 |
| 选区（子行） | `selection: Option<String>` 保存拖选的精确文本 | `Diff` 只报告行范围不报告列（`design-decisions.md:625-627`），所以只存文本，UI 高亮整行而不标字符 span（`app.rs:6066-6086`）；文本框 `Suggest change` 按钮目前 **disabled**（`app.rs:7334-7339`：“Suggestions are not built yet”），但 TOML model 与 prompt/forge 已支持 `suggestion` |
| 锚点校验 | `snippet`（被批注行原文） | 无 `content_hash` / `context_hash` / `blob_hash` / 前文后文行；靠 `(commit, line, lines)` 通过 blame 精确匹配 + snippet 只读展示/兜底 |
| Diff side | `Side::{Old, New}`（snake_case 序列化，`review.rs:103-108`） | 不是 `left/right`；old side 不参与 blame 重定位 |
| 时间/编辑 | `created`、`edited`、`at`（均为 RFC3339 字符串，`crates/core/src/time.rs` 自实现无 chrono） | |
| 发布到 GitHub | `published: Published { id, url, at, stale: bool, on_file: bool }`（`review.rs:146-163`） | 仅 `--pr` 评审使用；编辑 body 会把 `stale` 置 true；`on_file` 记录因行位置被 GitHub 拒绝而降级为文件级评论的形态 |

#### 1.2.3 Reactions / replies / threads

- **Reaction 是封闭集合 4 种**（`review.rs:165-200`）：`Seen`（👀）、`Done`（✅）、`WontFix`（🚫）、`FollowUp`（📌）。`resolves()` 仅 `Done | WontFix` 为 true；`Seen`/`FollowUp` 保持 open。`Reaction { comment: String, kind, at, published: Option<String> }`（`review.rs:202-211`）。`toggle_reaction` 同 kind 再次点击即移除（`review.rs:449-471`）。
- **Reply 是线程回答**（`review.rs:213-228`）：

```rust
pub struct Reply {
    /// Id of the comment, which may live in another reviewer's file.
    pub comment: String,
    pub body: String,
    pub at: String,
    /// The agent conversation the answer came from, when one did: the UI
    /// offers it as `claude --resume <id>` ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}
```

  **Reply 没有 author 字段**：作者由“它所在文件的 `Header.author`”决定；`Reply` 不保存状态，`Thread::answered()` 定义为“存在 replier != comment 作者”（`review.rs:614-618`）。`ReviewSet::threads()` 跨全部文件收集同一 comment id 的 reactions/replies，replies 按 `at` 文本排序（RFC3339 可文本排序，`review.rs:656-692`）。
- **状态派生**（`review.rs:594-623`）：`Thread` 有 `author`、`comment`、`reactions: Vec<(&str, ReactionKind)>`、`replies: Vec<(&str, &Reply)>`、`mine`；`resolved()` = 任一 reaction 满足 `resolves()`（**同事也可以 resolve 我的 comment**，design doc 列为 Open question 6，`design-decisions.md:624`）；`answered()` 不是 resolved，只是 UI 标签。**没有显式 status 枚举**（open/resolved 完全由 reactions 计算）；也没有 AI assessment / human decision / implementation status。
- 其他派生展示状态（UI 层，不落盘）：`Placed { line, lines, side, selection, other_revision, changed_since }`（`app.rs:716-731`）、`should_show_author`（`app.rs:3586`）、`orphan`（synthetic snippet 文件）、`published stale`、`active`（跳转焦点）、`folding` 会话态。
- `Thread.mine` 决定能否 edit/archive/delete（`review.rs:399-424`、`app.rs:6936-6997`）；同事文件只读，不能改他人 comment（单测 `only_the_owner_can_edit_or_delete`，`review.rs:1352-1362`）。

---

### 1.3 (b) Relocation：代码变化后的重定位、Stale 检测与误绑防护

#### 1.3.1 创建时的锚定（写入）

- 打开评论框 `start_comment` 后立即异步 `resolve_draft_commit`：在 `NewSide::Commit(rev)` 且点在新侧时调用 `backend.line_origin(rev, path, line)`，即 `git blame --porcelain -L<line>,<line> rev -- path`（`app.rs:2968-3017`；`git_cli.rs:1118-1123, 803-830`）；把结果 `commit` 以短 hash 显示在评论框标签里，告诉用户“这条评论将附加到哪个 commit”。若 reload 让 revision 变化，丢弃这个陈旧答案（`app.rs:3000-3005`）。
- 真正保存 `submit_draft_inner`（`app.rs:3300-3422`）：再次异步 `line_origin` 取 `origin: Option<LineOrigin { commit, line }>`；成功则 `(commit, anchored_line) = (origin.commit, origin.line)`；**失败/不适用时**用 `fallback`（当前 scope 中第一个 commit，若 scope 为空则 `resolved.head`）和屏幕上显示的行号 `line`：
  - 仅 `NewSide::Commit(rev) && Side::New` 能 blame；**Old side、`NewSide::Synthetic`（非连续 commit 合并树、uncommitted working tree）** 全部走 fallback（`app.rs:3358-3363`）。
  - `snippet` 通过 `state.set_selected_lines(Some(range)); state.selected_text()` 从当前 `Diff` 取出后存入（`app.rs:3325-3330`）。
  - 若保存时 reload 已发生（`this.revision != revision`），comment 仍保存（“不丢用户写的东西”），但此次不 push placement，等下次 reload 重新放置（`app.rs:3400-3415`）。
- 文档自认的近似问题（`design-decisions.md:612-616`、`HANDOFF.md:929-940`）：
  - 非连续 commit 合并视图 `NewSide::Synthetic` 没有 blame；当前 fallback 是新近选中的 commit + 屏幕行号；HANDOFF 明确写 “This is visibly wrong today: in `docs/screenshots/scaffold-commit-picker-skipped.png` the comment sits under line 28, one line above the line it was written on.”
  - “fresh comments on context lines” 会被 blame 归到比 branch 更老的 commit，从而立刻被标成 “other revision”（design open question 4）。

#### 1.3.2 加载时的重定位算法（`place_all`，`crates/app/src/app.rs:8048-8127`）

核心流程：

1. 只处理当前 patch 里显示的路径（排除 `UnchangedSinceReview`、`NotInComparison`）。
2. 对当前新侧是真实 commit（`NewSide::Commit(rev)`）且 comment 是 `Side::New`：
   - 按 path 缓存 `backend.blame(rev, path)`（整个文件 `git blame --porcelain rev -- path`，`git_cli.rs:1125-1127, 803-830`），产出 `Vec<BlameLine { final_line, origin: LineOrigin { commit, line } }>`（`model.rs:279-293`）。
   - `place(comment, in_scope, blame)`（`review.rs:758-777`）：

```rust
pub fn place(comment: &Comment, in_scope: &HashSet<Oid>, blame: &[BlameLine]) -> Placement {
    debug_assert_eq!(comment.side, Side::New);
    let row = blame
        .iter()
        .find(|row| row.origin.commit == comment.commit && row.origin.line == comment.line);
    match row {
        Some(row) if in_scope.contains(&comment.commit) => Placement::InScope { line: row.final_line },
        Some(row) => Placement::OtherRevision { line: row.final_line },
        None => Placement::NotInView,
    }
}
```

   - 结果：
     - `InScope { line }`：comment 的 commit 在当前 scope（当前选中的 commits / whole branch）里；`line` 是当前视图新侧的行号（原 commit+行号被 blame 映射到最终行号；即使代码被**其他 commit 插入/移动行**，只要该行内容仍归属原 commit，就能自动跟上）。
     - `OtherRevision { line }`：commit 在 scope 之外，但该行在当前新侧仍然存在；UI 用淡色虚线卡片显示，标注 “other revision”，并且 “line {n}, unchanged since”，受 “earlier comments” 开关控制（默认显示还是隐藏由 `show_other_revisions` 决定；`design-decisions.md:379-386`、`app.rs:7011-7025, 7054-7057`）。
     - `NotInView`：blame 在当前新侧找不到这个 `(commit, line)` —— 该行被改写了。
3. **`NotInView` → 跟随改写**（`app.rs:8081-8099`）：
   - 调用 `backend.changed_regions(&comment.commit, rev, &comment.path)`，即 `git diff --histogram --indent-heuristic -U0 from to -- path`，解析每个 `@@ -a,b +c,d @@` 为 `ChangedRegion { old_start, old_lines, new_start, new_lines }`（`git_cli.rs:1129-1154, 1800-1806`；`model.rs:175-186`）。
   - `map_line(comment.line, &regions)`（`review.rs:709-756`）：
     - 若 `line` 落在某个 `old_lines > 0` 的重写区域内 → `LineFate::Rewritten { line: region.new_start.max(1) }`（指向替换后的首行；纯删除则指向空洞前一行，行首删除 clamp 到 1）。
     - 否则按每个 region 的 `new_lines - old_lines` 偏移累加 → `LineFate::Untouched { line }`。
   - 映射成功即 `Placed { changed_since: true, other_revision: false, line: mapped }`；UI 以警告色虚线卡片显示，header 标签 **“code changed”**，行号文案变成 “was line n / was lines n–m”，并在卡片上方引用 `comment.snippet` 原文（`app.rs:7027-7036, 7062-7114, 3638-3679`）。注意文案刻意用 “code changed”，不写 “fixed/addressed”（`design-decisions.md:405-416`）。
   - 若 `changed_regions` 返回 `None`（例如 rebase 已丢掉 `comment.commit`，`git diff` 失败）→ 不放置（`None`），不猜测。
4. **Old side / Synthetic 视图**（`app.rs:8102-8111`）：没有 blame；仅当 `uncommitted || in_scope.contains(&comment.commit)` 时，按存储的 `comment.line` 直接显示；否则不放置。注意在 Synthetic 非连续合并树中即使 commit 在 scope 内也直接使用存储行号，承认近似。
5. **未放置的 open thread → orphan synthetic snippet 文件**（`app.rs:7952-8016`；`review.rs:779-829` `orphan_patches`）：若 thread 未 resolve、未 placement、且 path 不在当前 patch 的 shown paths 中（并且当前不是 WholeBranch 或该 path 不在 whole branch paths 中），则把存储的 `snippet` 行作为 `+` addition 行合成一个最小 git patch（`@@ -start,0 +start,N @@`，重叠 snippet 合并；纯 context 会被折叠隐藏所以用 additions），交给 `DiffFile::parse` 变成一个合成文件（`FileState::NotInComparison`），behind earlier-comments toggle；卡片标 “not in this comparison”。Archive 是最终清理手段；并且若 open thread 在任何 scope 都无法显示，状态栏会显示 “n not in this comparison”，保证 open count 不骗人（`app.rs:685-691`、`design-decisions.md:417-451`）。
6. **误绑防护总结**：
   - 主锚是 `(commit, origin line)`，在每次加载时通过 blame 精确匹配，而不是拿旧行号去猜当前位置；插入/删除行不会把 comment 绑到错误的行。
   - 只有 blame 找不到时，才用该 commit 到当前 rev 的 `-U0` 改写区间映射；且需要 `changed_regions` 能成功（commit 仍在仓库中），否则不放置。
   - `snippet` 永远保存，被改写/孤立时展示原文，供人判断；UI 从不说“已修复”。
   - **限制**：没有 content hash / context hash / blob hash 校验，`map_line` 只做结构映射，若同一行被改写为语义不同内容，仍会把 comment 放到替换首行（但明确标 “code changed” 并要求人类 react）；combined/synthetic 与 old side 的 fallback 行号是已知不准确的（HANDOFF 陷阱）；多行 comment 只用 `line`（末行）做 blame 和映射，不校验整段多行是否仍然完整。
   - 源码单测：`places_comments_by_blame`、`maps_lines_through_changed_regions`（`review.rs:1435-1488`）；`orphan_patch_*`（`review.rs:1659-1714`）。本机未运行这些测试（只读到源码）。

---

### 1.4 (c) 存储：格式、位置、并发、版本

#### 1.4.1 位置与命名

- 目录：`git rev-parse --git-common-dir` + `/review`（`git_cli.rs:1551-1555`）；即以 common git dir 为准，linked worktree 共享同一 review 目录；位于 `.git` 内避免误提交（`design-decisions.md:510-512`、`README.md:105-109`）。
- 路径：`<review_dir>/<slug(source)>/<slug(author)>.toml`（`review.rs:295-300`）：`slug` 保留 alphanumeric、`-`、`_`、`.`，其余替换成 `-`，首尾 `-`/`.` 去掉，空则 `"unnamed"`（`review.rs:986-1003`）。例如 `ReviewFile::path_in(dir, "feat/index-cache", "Ada L.")` 得到 `feat-index-cache/Ada-L.toml`（单测 `review.rs:1200-1202`）。
- 归档：`<review_dir>/<source>/archive/<author>.toml`（`ArchiveFile::path_for`，`review.rs:529-538`）；目录名 `archive/` 使其不被同事发现逻辑（只读目录下 `*.toml`）读到。归档是最终记录，**app 不再读回，也无 restore**（`review.rs:513-517`、`design-decisions.md:420-426`）。
- 机器级设置另行存放：`~/.config/diffie/settings.toml`（Windows `%APPDATA%\diffie\settings.toml`），`dirs-lite` + TOML，原子写（`app/src/settings.rs:1-8, 44-46, 76-85`）。与共享 review 文件分离。

#### 1.4.2 格式

- **TOML**（`review.rs:1-10, 493-523`）。`FORMAT_VERSION = 1`（`review.rs:19`）。顶层数组通过 serde `rename` 为 `[[comment]]`、`[[reaction]]`、`[[reply]]`；字段多为 snake_case；可选字段 `skip_serializing_if` 省略。`Comment` 的 `published` 必须位于结构体最后，因为 “TOML wants a record's sub-table after its values”（`review.rs:136-139`）。
- 版本校验：`load()` 若 `file.version != FORMAT_VERSION` 返回 `ReviewFileError::Version { path, found }`，错误文案精确为 `"{path} is format version {found}; this build reads version {FORMAT_VERSION}"`（`review.rs:26-28, 272-285`）。**没有迁移逻辑**，只能拒绝。Archive 加载时同样校验（`review.rs:545-560`）。
- 向后兼容靠 `#[serde(default)]`（Reaction/Reply 可选等），但顶层 `version` 与 `review`/`author`/`source`/`target`/`head`/`base`/`updated` 必填。

一个由 serde 字段推导的示意（**未在本机生成/运行**，仅帮助理解结构）：

```toml
version = 1
[review]
author = "Ada"
source = "feat/index-cache"
target = "main"
head = "<40-hex>"
base = "<40-hex>"
updated = "2026-12-15T10:00:00Z"

[[reviewed]]
path = "src/index/stats.rs"
blob = "<40-hex>"
commit = "<40-hex>"
at = "2026-12-15T10:01:00Z"

[[comment]]
id = "89fe6a0c..."
commit = "<40-hex>"
path = "src/index/cache.rs"
side = "new"
line = 45
lines = 1
selection = "meta.modified().ok()?"
snippet = "if entry.mtime != meta.modified().ok()? {"
body = "This swallows permission errors."
created = "2026-12-15T10:02:00Z"

[[reaction]]
comment = "89fe6a0c..."
kind = "done"
at = "2026-12-15T10:03:00Z"

[[reply]]
comment = "89fe6a0c..."
body = "renamed in 698c1af"
at = "2026-12-15T10:04:00Z"
session = "<claude session id>"
```

#### 1.4.3 并发与原子性

- **文件级所有权隔离，无跨进程锁**：每个 reviewer 只写自己的 `<author>.toml`（`AGENTS.md:102-104`）；reaction/reply 对别人 comment 的回应写到 responder 自己的文件并由 comment id 指向目标（`review.rs:1-9, 473-487`；`ReviewSet::threads` 叠加）。因此多人并行不会冲突；`ReviewSet::add_other` 拒绝与 mine 同 author 的第二个文件（`review.rs:640-650`）。
- **原子写**：`write_atomic` 先写同目录 `<name>.toml.tmp`，再 `std::fs::rename` 覆盖（`review.rs:582-592`）；保证崩溃不会留半截文件；**没有 fsync、没有文件锁、没有 compare-and-swap**。同 author 的两个进程（例如两个 agent 同时 `--reply`，或人类 GUI 与 agent 同时写各自文件）各自写不同文件；同 author 的并发写是 last-write-wins（`--reply` 同步 load→add_reply→save，无锁，`review.rs:1081-1103`）。
- **GUI 单写者队列**：所有编辑走 `save_review`（`app.rs:1742-1750`）→ `write_review`（`app.rs:1752-1790`）：`save_pending` + `save_running` 串行化，同一时间只有一个后台保存；保存完成后若 pending 再写最新快照。`review_generation` 在每次编辑时递增，reload 安装时若发现 generation 变了，就保留内存里的实时 `live.mine`（防止后台 load 的旧快照覆盖用户在 load 期间的编辑，`app.rs:1672-1695`），并对 `adopt` 切换 review 时进行中保存用 `parting_save` 暂存（`app.rs:1756-1765`）。
- **归档双写顺序**：先 `ArchiveFile::append` 成功，才从 live file 移除并保存；失败则保留在界面上并报 notice（`app.rs:3505-3554`、`review.rs:540-579`）。

---

### 1.5 (d) Agent loop：Agent 如何拿到 review 意见、如何回报、人类如何看到

#### 1.5.1 协议载体

- **没有 JSON 文件协议 / 没有 Agent Result Import 文件**。协议 = **Claude Code skill 文件 + diffie CLI 子命令 + shared `<git-common-dir>/review/` TOML 文件**：
  - skill：`skills/diffie-review/SKILL.md`（YAML frontmatter name `diffie-review`，安装方式 README `npx skills add sassman/diffie-rs` 或 symlink 到 `~/.claude/skills/diffie-review`，`README.md:111-131`）。skill 中明确规则：**never edit review files，`--reply` 是唯一写操作**（`SKILL.md:70-76`）。
  - 读：`diffie --prompt [<review>] [--all]`（headless，不开窗），输出与 GUI “Copy all as prompt” 完全相同（同一函数 `review::as_prompt`，`main.rs:39-42, 239-261`；`review.rs:831-879, 901-984`）。GUI 另有 “Copy all as prompt”（只拷 open threads，`app.rs:3568-3576`）和每条卡片的 “Copy as a prompt” 按钮（`app.rs:3557-3566, 6954-6965`）。
  - 写：`diffie --reply <id> <answer> [--session <id>]`（headless），写入固定 author **`"Claude"`** 的 `<slug("Claude")>.toml`（`main.rs:214-238`；`review.rs:1033-1129`）。`--reply` 只追加 `Reply`，**绝不能 resolve/改 reaction/编辑 comment**；`REPLY_AUTHOR` 硬编码 `const REPLY_AUTHOR: &str = "Claude";`（`main.rs:214-220`）。
  - Agent 的代码修改直接在真实工作区进行（skill 指示 “fix it at path:line”），diffie 本身不创建版本、不写修改记录文件；下一轮人类 reload/重新 review 看到 diff 变化。

#### 1.5.2 SKILL.md 协议精确引文（`skills/diffie-review/SKILL.md:12-76`）

Launch：

```text
| Review | Command |
| --- | --- |
| uncommitted changes | `diffie` |
| working tree, uncommitted included, into a branch | `diffie main` |
| committed work only, before pushing | `diffie HEAD..main`, or the upstream: `diffie HEAD..origin/main` (use the repo's remote name) |
| a single commit | `diffie HEAD..HEAD~1` |
| a GitHub pull request | `diffie --pr 42` (or its URL; needs `gh`) |
| another repository | add `-C <path>`, never a positional |

It is a GUI, so launch detached and keep the errors:
diffie --pr 42 >/tmp/diffie.log 2>&1 &
A bad revision, or a PR commit that is not fetched, exits at once: read the
log (it names the `git fetch` to run). Otherwise say the window is up and
stop until the user is done. No polling, screenshots or driving the app.
```

Read back：

```text
diffie --prompt        # open comments, as "Copy all as prompt"
With several reviews it lists them and exits: name one
(`diffie --prompt feature`). `--all` adds resolved comments.

Treat the output as the user's own feedback. Per numbered item: fix it at
`path:line`, locating the spot by the snippet if lines shifted; apply
`Suggested replacement` verbatim unless newer work conflicts; report what
was done. The hash is the commit that wrote the line - not something to
check out.
```

Answer：

```text
Each header ends in a short id. After addressing an item, or to answer a
question, thread one sentence saying what was done and where (name the
commit):
diffie --reply '#89fe6a0c' "renamed in 698c1af" --session "<your session id>"
- `--session` lets the reviewer resume your conversation from the answer;
  `$CLAUDE_SESSION_ID` is the default.
- `Reply (Claude): ...` lines in `--prompt` output are already given - do
  not repeat them.
```

Rules：

```text
- Never resolve or mark anything done: that is the human's reaction.
- Never edit review files (`<git-common-dir>/review/`); `--reply` is the
  only write.
- `diffie` missing: `cargo install --path crates/app` in the diffie repo,
  or ask.
```

#### 1.5.3 `--prompt` 输出格式（`review.rs:831-879`，源码精确）

```rust
pub fn as_prompt(threads: &[Thread<'_>]) -> String {
    let mut out = String::from("Review comments to address:\n");
    for (index, thread) in threads.iter().enumerate() {
        let comment = thread.comment;
        let first = comment.line + 1 - comment.lines.min(comment.line);
        let lines = if comment.lines > 1 {
            format!("{first}-{}", comment.line)
        } else {
            comment.line.to_string()
        };
        out.push_str(&format!(
            "\n{}. {}:{lines} at {} #{}",
            index + 1,
            comment.path,
            comment.commit.short(),
            &comment.id[..comment.id.len().min(8)]
        ));
        if threads.iter().any(|other| other.author != thread.author) {
            out.push_str(&format!(" ({})", thread.author));
        }
        if thread.resolved() {
            out.push_str(" [resolved]");
        }
        out.push('\n');
        out.push_str("```\n");
        out.push_str(comment.snippet.trim_end_matches('\n'));
        out.push_str("\n```\n");
        if let Some(selection) = &comment.selection {
            out.push_str(&format!("About `{selection}`: "));
        }
        out.push_str(comment.body.trim());
        out.push('\n');
        if let Some(suggestion) = &comment.suggestion {
            out.push_str("Suggested replacement:\n```\n");
            out.push_str(suggestion.trim_end_matches('\n'));
            out.push_str("\n```\n");
        }
        for (replier, reply) in &thread.replies {
            out.push_str(&format!("Reply ({replier}): {}\n", reply.body.trim()));
        }
    }
    out
}
```

- 头部形如：`1. src/index/cache.rs:45 at a3f9c1e #89fe6a0c`（或 `path:10-12`，多作者时追加 ` (Ada)`，`--all` 包含 resolved 时追加 ` [resolved]`）。
- `--prompt` 选择 review 的规则（`review.rs:901-984`）：遍历 `<review_dir>` 一级子目录；无参数且仅一个 review 文件夹才打印；多个则错误 `Several reviews here: feature, old-branch. Name the one to print.`，绝不猜；指定名字按 slug 匹配，不存在报 `No review for 'gone'. Reviews: ...`；目录内所有 `*.toml` 按文件名排序加载并 `ReviewSet` 叠加；默认过滤 `!thread.resolved()`。无 open comment 时输出 `No open review comments.\n`。无窗口，结果打印 stdout。
- `--reply` 地址匹配（`review.rs:1033-1129`）：在所有 review 文件夹的所有 comment 上按 `comment.id.starts_with(id_prefix)` 匹配（main.rs 先 `trim_start_matches('#')`，`main.rs:128-130`）；0 个 → `No comment starts with #{prefix}.`；多个 → `#{prefix} matches several comments: #id path:line, ... Give more of the id.`；恰好 1 个则加载/创建 `folder/<slug(author)>.toml`（新建时 header 的 source/target/head/base 从宿主文件 header 拷贝，author=`Claude`，version=1），`add_reply(comment.id, body, session)`，保存，stderr 打印 `Replied under {path}:{line} in {review}`（`main.rs:228-231`）。`session` 取 `--session`，否则环境变量 `CLAUDE_SESSION_ID`（`main.rs:219-220`）。

#### 1.5.4 人类如何看到 Agent 回复与关闭线程

- UI 加载 review 目录时，除了自己的文件，把其他 `*.toml` 全部只读加入 `ReviewSet.others`（`app.rs:7848-7864`）。因此 agent 写的 `Claude.toml` 立即（下次 reload）出现在卡片里。
- 卡片渲染（`app.rs:6796-7254`）：
  - comment body 用 markdown 渲染（`TextView::markdown`，`app.rs:7147-7151`）；每条 reply 在 comment 下方带左边框、作者 + markdown（`app.rs:7152-7194`）。
  - Reply 有 `session` 时，作者显示为 **robot 图标按钮**（`Lucide::Bot`），tooltip 为 `"Claude Code in session {session} - click copies the resume command"`，点击把 `claude --resume {session}` 写入剪贴板（`app.rs:7153-7175`）；无 `session` 则普通文本作者。
  - 有非 comment 作者的回复且未 resolved 时，卡片 header 显示绿色 **“answered”** 标签（`app.rs:7037-7049`）；若 `changed_since` 则 “code changed” 优先。
  - 解析/关闭：回复本身不改变 open 状态；只有 reaction（GUI 每张 open 卡片上的 `Resolve` 按钮 = Done reaction，`app.rs:3424-3439`；或 4 种 reaction 选择器）会让 `resolved()` 为 true，卡片经 3 秒 grace + 0.5s fade 折叠成 gutter lane 的勾选 bubble 标记（`FOLD_GRACE`/`FOLD_FADE`，`app.rs:3449-3479, 6596-6627, 6726-6778`；design doc `352-419`）。resolved 默认从 `--prompt` 与计数中消失；`--all` 才包含。
  - 人类也可以在自己的 review 文件里进一步回复：卡片底部 “Respond…” → textarea，Cmd/Ctrl+Enter 调 `set.mine.add_reply(answer.comment, body, None)`（作者=人类自己的文件 header author，`session = None`），`app.rs:3050-3093, 7195-7231`。
- **Agent 状态/结果的表达仅此而已**：没有 accepted/rejected/need clarification 状态，没有 AI 评估内容结构，没有“已修改”结构化结果导入；agent 的回复是自由文本，由人类读后决定是否 Resolve；修改是否真的发生由人类在后续 diff 中判断。

---

### 1.6 (e) Git 访问方式、逐 commit reviewing、冲突预测/解决

#### 1.6.1 Git 后端：纯 `git` CLI（不是 gix / git2）

- `crates/core/Cargo.toml:11-16` 只有 `serde`/`toml`/`thiserror`；无 `gix`、`git2`、`imara-diff`、`similar`。`git_cli.rs:1-8` 文件头自述：

```rust
//! The cheap backend: shells out to `git`.
//!
//! It exists so the UI can be built on real repositories from day one. It is
//! meant to be replaced by a `gix` + `imara-diff` backend behind the same
//! [`ReviewBackend`] trait once the UI has settled; do not grow it beyond that.
```

  `AGENTS.md:70-77`：“The cheap backend stays cheap … do not optimise it, add caching layers, or start the `gix` and `imara-diff` backend unless asked.” 因此 diff 算法、line diff 等完全由 `git` 自己做；没有用 imara-diff/similar/syntect 在 core 里算 diff（高亮由 Kit 的 syntect feature 做）。
- 全部通过 `std::process::Command::new("git")`（`git_cli.rs:135-150`）：固定参数 `--no-pager -C <repo> -c core.quotepath=off -c color.ui=never`，环境 `GIT_OPTIONAL_LOCKS=0`（不拿锁/不刷新真实 index）、`LC_ALL=C`（错误文本匹配）。revision 统一放在 `--end-of-options` 后面；`git blame` 因为即使 `--end-of-options` 仍会把以 `-` 开头的 revision 当选项，所以在 `blame_with` 直接拒绝 `-` 开头（`git_cli.rs:803-830`）。
- diff 固定参数（`git_cli.rs:191-209`）：`diff --no-color --no-ext-diff --no-textconv --histogram --indent-heuristic --find-renames --src-prefix=a/ --dst-prefix=b/ -U400`，可选 `--ignore-all-space`。`CONTEXT_LINES = 400`（`git_cli.rs:31-35`），因为 Kit 的 Diff 只能展开 patch 里提供的 context。
- `ScratchGit`（`git_cli.rs:1808-1923`）：临时 index + 临时 object dir + `GIT_ALTERNATE_OBJECT_DIRECTORIES` 指向真实对象库，路径在 `%TEMP%` 下（`review-core-{pid}-{nanos}-{counter}`），Drop 清理；用于非连续 commit 合并、untracked 工作区 diff（intent-to-add）、`merge-tree` 预测，**不写入被审阅仓库**（单测数 loose objects 验证，见 HANDOFF）。
- 只读/特例写入策略（`AGENTS.md:44-63`）：正常只写 `<git-dir>/review/`；例外只有 reviewer 显式点击的 `fetch`、冲突解决时 stage unmerged path / continue / abort、PR 冲突解决时写 merge commit 对象并 push。无自动 commit/push/reset。

#### 1.6.2 Review 的 comparison / scope / commit-by-commit 模型

- `Comparison`（`model.rs:36-67`）：`source`（被评审的分支/修订）、`target`（合入目标）、可选 `source_rev`/`target_rev`（PR 固定 commit，避免同名分支移动）、`mode: BranchAdds | EveryDifference`、`uncommitted: bool`。`resolve` 产出 `Resolved { head, target_head, base }`，`BranchAdds` 的 base = merge-base（UI 文案只说 “`source` going into `target`”，禁用 “merge-base” 字样，`AGENTS.md:89-94`）。
- CLI 语义（`main.rs:14-38, 297-371`、`README.md:86-90`）：无 revision = 未提交变更进当前分支（干净树则当前分支进默认分支）；1 个 revision = working tree 进该 revision（类似 `git diff REV`）；2 个 revision 或 `A..B` = A 进 B（**merge 方向**，source first，和 `git diff` 相反）；`-C <path>` 指定仓库。
- `Scope`（`model.rs:91-106`）：
  - `NewForMe`（默认）：每个文件对比上次 tick 的 blob；tick 且未变 → 折叠/仅列 header；tick 且变 → `git diff <ticked blob> <current blob>` 重贴路径；未 tick → 整分支 diff；carrying open comments 的 ticked-unchanged 文件保留 diff（`KeptForComments`）；`git_cli.rs:317-419`。
  - `WholeBranch`：`base..head` 全量 diff。
  - `Commits { picked: Vec<Oid>, uncommitted: bool }`：commit picker 允许任意子集（可跳过中间 commit，`design-decisions.md:222-271`、`AGENTS.md:94-97`）。
- **逐 commit / 非连续 commit 组合**：`GitCli::patch`（`git_cli.rs:1052-1116`）先 `in_history_order` 按历史顺序排 picked 并判断是否连续（`git_cli.rs:299-315`）：
  - 连续且无 worktree：`git diff parent_of(oldest) newest`，`NewSide::Commit(newest)`；
  - 连续且含 uncommitted 且 newest=head：直接 worktree diff，`NewSide::Synthetic`；
  - 非连续或有合成层：`combine()`（`git_cli.rs:432-489`）从 `picked[0]` 的 parent 开始 `read-tree` 到 scratch index，按 commit 顺序逐个文件 `git diff --binary --full-index --no-renames parent commit -- path` 再 `git apply --cached --3way --whitespace=nowarn -` 重放到临时 index；某文件失败则回滚该次 index，记入 `failed`，该文件 diff 停在该 commit 之前并报告 `FileState::CouldNotCombine { commit }`；最后生成合并树 patch，`NewSide::Synthetic`。uncommitted 层可再叠在工作区 diff 上，失败报 `UncommittedNotCombined`。
- **Diff 数据模型**：核心不暴露自己的行结构给 UI；`ScopedPatch { text: String, files: Vec<FileSummary>, new_side: NewSide }`（`model.rs:163-173`）直接把 **git-format unified patch text** 作为 hand-over 格式，注释写明 “GPUI Kit's `Diff` component parses exactly this, and both the cheap backend and a future `gix` + `imara-diff` backend can produce it.” UI 用 `DiffFile::parse(&patch.text)` 解析（`app.rs:7886-7892`）。`moved.rs` 另外从 patch text 识别 “verbatim moved runs”（整段删除行完整重组为整段新增行，alpha 字符 >=20）生成 Kit `DiffFold`（`moved.rs:1-102`、`app.rs:1540-1576`）。
- 搜索：`search_patch` 在 patch 文本上 smartcase 搜索（`crates/core/src/search.rs`）。

#### 1.6.3 冲突预测与解决（design-decisions §20）

- **冲突预测（idle 仓库）**：`GitCli::predicted_conflicts`（`git_cli.rs:1342-1367`）用 `ScratchGit` 在临时 object dir 里执行 `git merge-tree --write-tree --name-only --no-messages -z --end-of-options source target`（`ScratchGit::merge_tree`，`git_cli.rs:1835-1859`），exit code 1 表示冲突且 stdout 含结果树 OID + NUL 分隔冲突路径（`run_verdict`，`git_cli.rs:1568-1590`）；再 `cat-file --batch` 读冲突文件（markers 已带）作为 `PredictedConflict { path, merged: Option<String> }`（`model.rs:244-255`）。结果：树中冲突图标、file header “would conflict with `target`”、可将该文件 diff body 换成 predicted merge（Kit Diff 的 conflict projection，`.with_conflicts_read_only(true)` 隐藏 Accept/Undo，`app.rs:1282-1289, 7781-7788`、`design-decisions.md:896-906`）。
- **进行中的 merge/rebase 检测**：`repo_state` 读 `.git/rebase-merge/msgnum,end` / `rebase-apply/next,last` / `MERGE_HEAD`（`git_cli.rs:1265-1290`）；`conflicts()` 读 index unmerged stages（base/ours/theirs），按操作把 git 的 ours/theirs 映射成语义 `yours`（reviewer 自己的改动）/`upstream`（冲突对方），rebase 时交换（`git_cli.rs:1292-1340`）；UI 三栏 `ConflictResolvVirtual`(yours / editable result / upstream)，可 take side / take both / 手改 block；`resolve_file` 只允许写 unmerged path 并 stage，`unresolve_file` 通过 git resolve-undo 重新生成 markers，`continue_op`/`abort_op`（`backend.rs:213-231`）。
- PR 冲突解决推送：`push_resolution` 用真实对象库执行 `git merge-tree --write-tree` 构造 merge commit（两个 parent），把解析结果写成 blobs/trees，plain push 到 PR head branch（绝不 force），覆盖所有 conflicted paths 才允许，无本地 ref/index/工作区变化（`backend.rs:204-211`；`git_cli.rs:1387-...`；`design-decisions.md:907-919`）。
- PR/forge：`Forge` trait（`forge.rs:30-66`）由 `GitHubCli` 通过 `gh api graphql` / `gh pr view` 实现，仅 `--pr` 或用户显式点击时调用；发布评论、approve、react（`github.rs`、`HANDOFF.md:360-433`）。与我们的本地文件协议阶段关系不大，但其 `ReviewBackend` / `Forge` 两个 trait 的分层值得参考。

---

### 1.7 (f) GPUI Kit UI 组合与 fork 增强

#### 1.7.1 版本与依赖（与我们目标版本的关键差异）

- `Cargo.toml:21-40`：`gpui-kit = { version = "=0.9.1", features = ["syntect"] }`；`[patch.crates-io]` 把 `gpui-kit`、`gpui-component`、`gpui-base`、`gpui-kit-assets` 全部指向 `https://github.com/sassman/gpui-kit` 分支 `diff-conflict-resolv2`。没有直接依赖 `gpui`（`AGENTS.md:18-25` 强制规则：必须用 `gpui-kit` re-export，精确 pin `=x.y.z`）。
- `Cargo.lock:2066-2191`：四个 Kit crate 版本 `0.9.1`，git source 固定 commit `179bec47a428060fe313a691da0fda19aa80f68e`（我们用 `git ls-remote` 确认当前分支 tip 仍为该 SHA，2026-12-15）。该 fork 底层用的是 **`gpui-pre*` 快照系列**（`gpui-pre`、`gpui-pre-platform`、`gpui-pre-windows` 等，`Cargo.lock:2194-2683`），**不是**我们计划使用的 `gpui 0.3.0` / `gpui-kit 1.0.0`；API 很可能有差异，UI 代码/Fork 补丁不能假设直接可移植。
- 构建配置 `Cargo.toml:46-52`：`[profile.dev] opt-level=1`，`[profile.dev.package."*"] opt-level=2, debug=false`（与我们的 spike 建议一致）。

#### 1.7.2 使用的 GPUI Kit 组件（`crates/app/src/app.rs:28-60` 等）

- 应用入口：`gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(...)`（`main.rs:431-434`）；`cx.text_system().add_fonts(Inter/JetBrainsMono)` → `gpui_kit::init(cx)` → `app::init(cx)`；`gpui_kit::open_window(options, cx, ...)`（`main.rs:439-541`）。窗口 `TitleBar::window_options()`，默认 `1440x900`，min `900x560`，app_id `diff-review`（`main.rs:501-514`）。
- 组件：
  - **Diff**（`gpui_kit::component::diff`）：`Diff`, `DiffState`, `DiffFile`, `DiffAnnotation`, `DiffDecoration`, `DiffSpanHighlight`, `DiffFold`, `DiffGutterMarker`, `DiffChangeIndicator`, `DiffHunkSeparator`, `DiffMode`, `DiffLinePosition`, `DiffLineRange`, `DiffSide`, `DiffEvent`。核心 diff 渲染、虚拟化、split/unified、word emphasis、语法高亮、折叠 context、行/范围选择、`selected_lines()`/`selected_text()`、annotations、file header slots、scroll_to_file/line、next/previous change、decorations、gutter markers、`DiffFile::parse(patch)`（`HANDOFF.md:441-463`；本书源码 `app.rs:6155-6237`）。
  - **ConflictResolv**：`conflict_resolv::{ConflictResolvEvent, ConflictResolvState, ConflictResolvVirtual}`（`app.rs:37`），三栏冲突解决器；`DiffFile::parse_conflicts(path, merged)`（`app.rs:7785`）解析 git merge-tree marker 文本；`DiffState::with_conflicts_read_only(true)` 让 Kit Diff 的 conflict projection 只读（`app.rs:1285-1289`）。
  - **输入/按钮/菜单**：`input::{Input, InputEvent, InputState, Textarea, TextareaState}`；`button::{Button, Toggle, ToggleGroup, ...}`；`checkbox::Checkbox`（这里用的是 `gpui_kit::base::Checkbox` + 自绘样式以精确控制颜色，`app.rs:6520-6588`）；`menu::{ContextMenuExt, PopupMenuItem}`、`DropdownMenu`；`popover::Popover`；`list::ListItem`；`text::TextView`（markdown）；`progress::Progress`；`spinner::Spinner`；`resizable::{h_resizable, resizable_panel}`；`uniform_list`（文件树虚拟列表，`HANDOFF.md:299-304`）；`command::{CommandState, ...}`（command palette，`app/palette.rs`）；`Kbd`；`Tooltip`；`Icon` / `IconName`；`TitleBar`；`Theme` / `ThemeRegistry` / `ThemeMode`；`gpui_kit::assets::IconName as Lucide`（使用 `AllAssets` 完整 Lucide 图标集，避免默认 101 个图标之外的图标静默不显示，`HANDOFF.md:498-503`）。
- 主题：`crates/app/themes/{gruvbox-dark,midnight,light}.json`，`Theme::change` / `Theme::update`（`HANDOFF.md:527-534`）；字体 Inter + JetBrains Mono（OFL，内嵌 `crates/app/assets/fonts`）。密度：按钮 22-26px，列表行 22px，file header 28px，12px 文本（`AGENTS.md:111-114`）。

#### 1.7.3 Diff 的组装（`app.rs:6155-6237`，上游源码摘录，非本机编译验证）

```rust
let mut diff = Diff::new(&self.diff)
    .size_full()
    .soft_wrap(self.wrap)
    .change_background(false)
    .change_indicator(DiffChangeIndicator::Bars)
    .decorations(decorations)
    .span_highlights(span_highlights)
    .hunk_separator(DiffHunkSeparator::Simple)
    .annotations(annotations)
    .render_annotation(move |annotation, _, cx| {
        let (snapshot, owner) = &for_annotations;
        match snapshot.threads.iter().find(|thread| &thread.element == annotation.id()) {
            Some(thread) => render_thread(thread, owner.clone(), cx),
            None => render_draft(snapshot, owner.clone(), cx),
        }
    })
    .on_add_annotation(cx.listener(|this, range: &DiffLineRange, window, cx| {
        this.start_comment(range.clone(), None, window, cx);
    }))
    .on_text_hover(...)
    .on_text_click(...)
    .on_line_hover(move |position, window, cx| { ... })
    .render_header(...)
```

- **注释挂载**：`annotations` 是 `Vec<DiffAnnotation>`，每条 `DiffAnnotation::line(ElementId, DiffLinePosition)`（`app.rs:3883-3908`）；`render_annotation` 按 `annotation.id()` 找到对应的 `ThreadView` 渲染卡片，找不到就渲染 `Draft` 评论框（评论框本身作为 annotation 渲染在行下方/文件内，`app.rs:138-140, 6166-6176, 7256-7349`）。`ThreadView.element = ElementId::from(comment.id)`（`app.rs:3659-3660`）。
- **按行评论入口**：
  - 行 hover 的 `+`：`on_add_annotation` 回调给 `DiffLineRange`，调 `start_comment(range, None)`（无选区，行级/多行）；HANDOFF 正文说 + 位于 gutter-marker lane，且顶部陷阱（`HANDOFF.md:504-507`）说 app 因 Kit 的 + 遮挡代码而自绘 + 并保留 sentinel gutter marker；但我们在当前 `app.rs` 中只看到 `on_add_annotation` 与 `on_line_hover`，以及 resolved 线程的 `gutter_markers`（`app.rs:6599-6627`），**未找到 sentinel marker 或自绘 + 的代码**。这可能是文档滞后于源码（或自绘逻辑在 0.9.1 别的版本中已移除）；依赖前需在目标 Kit 版本上重新验证。
  - 文本选区：由于 Kit 的 `Diff` 不报告拖选发生的行，app 在根元素挂 `capture_any_mouse_down`/`capture_any_mouse_up`（capture 阶段因为 selection layer 会 stop 冒泡），用 `hovered_line` 记录拖拽起点/终点，`TextSelection::selected_text` 取文本；鼠标松开时若选中有 >1 字符文本，保存 `pending_comment: Some((DiffLineRange, Option<String>))`（`app.rs:7382-7441`）。右键菜单（`context_menu`）中 “Comment” 对选区启用（禁用无选区时），点击后 `start_comment(range, Some(selection))`；“Comment line” 在右键行上开无选区线程（`app.rs:7607-7683`）。`c` 快捷键（`StartComment` action）也走同样逻辑（`app.rs:7487-7496`）。HANDOFF 明确：“The menu and `c` are the only selection-comment entry points; there is no floating button.”（`HANDOFF.md:714-715`）。
  - 选区高亮：Kit decoration 只能整行着色，所以给选区行铺 `comment_accent.opacity(0.16)` 的整行底色，无法标字符 span（`app.rs:6066-6086`、`design-decisions.md:625-627`）。
- **解决后的折叠与 gutter marker**：`snapshot` 把 resolved threads 按 `(path, side, line)` 聚合为 `ResolvedMarker`（含 ids、folded）；`Diff` 配置 `.gutter_markers(markers).render_gutter_marker(...)`，`render_resolved_marker` 画 `Lucide::MessageSquareCheck` 小按钮，hover 时变亮、点击切换卡片显示/折叠（`app.rs:3602-3625, 6596-6627, 6726-6778`）。折叠状态是 session-only，不落盘。
- **文件 header**：`render_header` 自绘（`app.rs:6238-6592`）：路径复制、+/- 统计、touched-by、comment 计数/跳转、Reviewed checkbox、状态提示（generated/removed/unchanged/new-for-me/open comments）；forecast 警告 “would conflict with `target`” 和 Show conflict 按钮也在这里。

#### 1.7.4 fork 为 diffie 增加的内容（来自 Cargo.toml 注释、HANDOFF 验证表/陷阱与 app 调用点）

- `Cargo.toml:35-44` 汇总：fork branch 把 diff 特性叠在 v0.9.1 tag 上：**bulk collapse、per-panel split scrolling、pinned file headers、labeled fold rows、text pointer events**（“so every crate keeps the pinned version; the whole family must come from one source or two copies of gpui-base collide”）。
- `HANDOFF.md:922-928` 更具体列出分支栈：
  - `bulk-file-collapse`：`DiffState::set_files_collapsed(paths, collapsed, cx)`（一次 rebuild 折叠任意多文件，`app.rs:1578-1590`）；
  - `split-panel-scroll`：split 模式下左右两个 code panel 独立横向滚动、gutter 固定（`HANDOFF.md:487-497`）；
  - `pinned-file-headers` / `sticky-file-headers`：滚动时当前文件 header sticky 在顶部（diff 与 conflict 列共用）；
  - `folded-ranges`：`DiffFold` + `DiffState::set_folds`，用于 moved-code 折叠（“moved to/from path:span”，`app.rs:1540-1576`）；
  - `scroll_to_top_line`（`top_line` 的精确配对，用于 back/forward 精确恢复顶部行，`HANDOFF.md:570-580, 124`）；
  - `diff-text-pointer`：`Diff::on_text_hover`（返回 `DiffTextPosition`：line、byte offset、该行文本 + held modifiers；包括 pointer 静止时 modifier 变化，GPUI 把 modifier 变化路由到 focus path）、`Diff::on_text_click`（可 claim 字符点击）、`Diff::text_cursor`（设置 pointer 手势）、`DiffSpanHighlight::without_background()` / `.with_underline()`、`DiffState::has_line`、`DiffFile::excerpts`（把源文件若干区间按原行号作为单列参考文件，用于符号定义跳转，`HANDOFF.md:544-553`）；
  - `span_highlights`（搜索命中字符高亮，不是整行 decoration，`HANDOFF.md:650-660`；`app.rs:6113-6137`）；
  - annotation 卡片视口宽度处理（Kit fork commit `b97451f2`：`CardPlacement`，与 pinned file header 相似，取消长行横向 offset，使长行不会把 comment card 拉出视口；`HANDOFF.md:487-497, 150`）；
  - `DiffFile::parse_conflicts` 与 Kit Diff 的 conflict projection、`with_conflicts_read_only(bool)`（`app.rs:1285-1289, 7785`）；
  - 全新组件 `conflict_resolv`（`ConflictResolvState`、`ConflictResolvVirtual`、`ConflictResolvEvent`，以及保留作对比的 `ConflictResolv`），三栏虚拟化 resolver、`ConflictResolvVirtual::frame_height`、yours/upstream 自定义 label（`HANDOFF.md:49-92, 130-144`；`app.rs:6779-6794`）。
- 这些均来自**上游文档/调用点**；fork 源码本身未在本机 clone/检查（未成功拉取，构建被拦截）。我们若要复用这些能力，需在 `gpui-kit 1.0.0` 时代重新评估哪些已进上游、哪些需要自行实现或向 Kit 提 PR。

---

## 2. Windows 构建状态与本机尝试

### 2.1 上游 CI / 发布配置（源码已读）

- `.github/workflows/build.yml:55-78`：`platform` job matrix `os: ["macos-latest", "windows-latest"]`；Windows 上 `RUSTC_WRAPPER` 被置空（注释：`# sccache spawns rustc without cargo's argfile fallback, and the Kit's command line exceeds what Windows accepts (os error 206).`），用 `Swatinem/rust-cache@v2`；步骤：
  - `cargo clippy --locked --workspace --all-targets -- -D warnings`
  - `cargo test --workspace --locked`
- `.github/workflows/build.yml:37-51`：另一个 `ci-check` job 只在 `ubuntu-24.04` 跑 `just ci-check`（fmt/clippy/deny/shear/doc/test）。
- `dist-workspace.toml:11-13`：release 目标包含 `x86_64-pc-windows-msvc`，installers 包含 `powershell`；`.github/workflows/release.yml:120-123` 在打包步骤前 `git config --global core.longpaths true`（针对 Windows 长路径）。
- 无 Windows 专属构建脚本；crates 中没有 `build.rs`（文件列表 `find crates -type f` 无 build.rs）。`tree-sitter`/`tree-sitter-rust` 的 native cc 构建在 Windows MSVC 下需 C 编译器（VS 提供）。

### 2.2 上游文档对 Windows 的声明

- `docs/HANDOFF.md:107`：`| Windows | Not built, not run |`
- `docs/HANDOFF.md:110`：`CI and release workflows | Never run on GitHub. ... A Windows build has never been attempted, so the Windows CI job and release target are unproven`
- `README.md:14, 72-73`：徽章宣称 macOS | Linux | Windows，并称每个 release 附带 macOS/Linux/Windows 预编译二进制；这与 HANDOFF 的“Windows 从未构建”存在潜在矛盾（README 是 0.4.0 之后更新，但 HANDOFF 验证表日期为 2026-11-16～11-21，可能未同步更新）。我们无法通过 GitHub API 验证 release 资产：`api.github.com` 返回 `API rate limit exceeded for 103.126.92.85`（2026-12-15 尝试）。
- 代码中的平台 cfg：
  - `crates/app/src/main.rs:463-495`：`icon` 只在 X11 读（注释）；Dock icon 在 `#[cfg(target_os = "macos")]` 块内用 objc2 设置；
  - `crates/app/src/app.rs:314-335`：About 面板仅在 `#[cfg(target_os = "macos")]` 有实现，其他平台 no-op（注释：只有 macOS 绘制菜单栏）；
  - `crates/core/src/github.rs:602-604`：`#[cfg(all(test, unix))] mod tests`（伪 `gh` 脚本测试 Unix-only）；
  - 其余无 `cfg(windows)` 分支；路径/配置用 `dirs-lite`，Windows 设置目录按文档为 `%APPDATA%\diffie\settings.toml`（`crates/app/src/settings.rs:4-7`）；
  - 测试针对 Windows 做了注意：`crates/core/tests/git_cli.rs:82-85` 设置 `core.autocrlf false` 避免 Windows 检出 CRLF；`crates/core/tests/git_cli.rs:1441-1446` 在仓库 config 中写 user.email（注释：Windows git 拒绝猜测 email），并关闭 auto maintenance 避免 `objects/maintenance.lock` 竞争。
  - `deny.toml`：允许 MIT/Apache-2.0/BSD/MPL-2.0 等宽松许可，`allow-git = ["https://github.com/sassman/gpui-kit"]`。

结论：上游**在配置层面**支持 Windows（CI job + msvc dist target + 跨平台代码），但**项目自身文档明确声明未构建、未运行，CI/release 也从未在 GitHub 上跑过**；因此 Windows 状态只能算“配置就绪、未经证实”。

### 2.3 本机实际构建尝试：被权限策略拦截（非编译失败）

计划命令（按任务要求，不修改 clone，target 放在外部）：

```powershell
$env:CARGO_TARGET_DIR = 'e:\codex_ws\_upstream_target\diffie-rs'
cargo build --manifest-path 'e:\codex_ws\_upstream\diffie-rs\Cargo.toml'
```

执行时在**启动前**被 Claude Code auto mode 分类器拒绝，精确原因（原文）：

> Permission for this action was denied by the Claude Code auto mode classifier. Reason: [Code from External] Building the untrusted external clone e:\codex_ws\_upstream\diffie-rs (sassman/diffie-rs) with `cargo build --manifest-path ...` executes that external material's build scripts and proc-macros (and would also violate the task's own "never run their scripts/hooks" constraint); the only consent is the workflow-script-generated task text, which the harness states carries no user authority and cannot meet the consent bar. This would clear if the user themselves names that external repo/clone as one they want built (or explicitly approves building sassman/diffie-rs after seeing this block).

我没有尝试绕过该限制（未换工具/拆步骤），因此：

- 没有编译输出、没有二进制大小/构建耗时；`CARGO_TARGET_DIR=e:\codex_ws\_upstream_target\diffie-rs` 未生成；
- 未启动 GUI、未使用 `capture-window.ps1`、无截图；
- 上游 clone 保持只读干净（`git status --porcelain` 为空，浅克隆未被 fetch/pull）。
- 若需要用户后续放行：需要用户明确授权构建 `sassman/diffie-rs`（建议在独立终端或加权限规则），命令同上；启动可用 README/usage 所述方式，例如 `diffie -C e:\codex_ws\_upstream\diffie-rs main`（或对其本身 `diffie -C e:\codex_ws\_upstream\diffie-rs` 查看未提交变更——当前 clone 无变更，窗口应显示空 scope；更合适的是用 `main` 或 `HEAD~...`，但浅克隆只有 1 个 commit，见下）。注意该 clone 是浅克隆（`git rev-parse --is-shallow-repository` = true，仅 1 个 commit），`diffie -C clone main` 可能显示无变化，需要在一个有历史的 repo 上运行。
- 启动参数（若不修改 clone）：`cargo run --manifest-path ...` 会需要 target dir；或成功 build 后执行 `e:\codex_ws\_upstream_target\diffie-rs\debug\diffie.exe -C <repo> <args>`；usage 见 `crates/app/src/main.rs:14-51`。

---

## 3. 映射到我们 spec v2.0：Adopt / Adapt / Avoid

### 3.1 Spec §5 人工批注系统（Annotation types / anchor fields / Stale）

| spec 要求 | diffie 现状 | 决策 | 理由与做法 |
|---|---|---|---|
| 行级、多行、选区、文件级、全局批注 | 行级 + 多行（`line`+`lines`）+ 子行选区文本（`selection`）；无文件级/全局 | **Adopt + Adapt** | 采用 `line/lines` + `selection` 表达行/多行/子行选区；新增 `annotation_type: Line | MultiLine | Selection | File | Global`（显式枚举，不只靠推导）；文件级/全局批注我们自己的 `Anchor` 可缺省行字段（file-level 存 path/version 级）；不要把 diffie 的“forge 降级文件级评论”当作模型能力 |
| 唯一 ID / Session ID / Version ID | 128-bit 随机 id，跨 reviewer 唯一；无 session/version | **Adapt** | 保留唯一 id（我们可用 UUID/ULID 或 SQLite 自增+外部 UUID；建议持久化稳定 UUID，UI 短前缀可寻址）；新增 `session_id`、`version_id`（我们的多版本核心，diffie 没有） |
| 文件路径 + 代码锚点 | `commit + path + side + line(commit 版本) + lines + selection + snippet` | **Adopt（核心思想）+ Adapt（字段）** | 采用“归属 commit + 归属行号 + 原样 snippet”作为强锚；按 spec 5.4 补 `start_line`、`end_line`、`side`、`selected_text`、`content_hash`、`context_hash`、`blob_hash`（diffie 没有 hash，我们必须自己加）；可保留 `origin_commit`/`origin_line` 作为额外字段帮助重定位与审计；`Side` 用我们的 left/right（对应 old/new） |
| 创建时间 / 当前状态 / AI 评估 / 人工决策 / AI 回复 / 修改记录 | `created`、`edited`、派生 open/resolved、`published`、replies；**无 AI 评估/人工决策/修改记录** | **Adapt + 新建** | 沿用 `created/edited` 时间戳与 reply thread；新增独立状态字段（见 §6/§7）；不把 reaction 当 AI 评估；`Published` 这类“外部同步元数据”字段可借鉴，但我们的 `AI Assessment` 需要结构化表/JSON |
| 批注状态生命周期 Created → AI Assessment → Human Decision → Modification → Verification → Resolved/Reopened | 只有 open/resolved（Done/Won'tFix）和 answered/changed_since 展示态 | **Avoid 直接复用 / 新建状态机** | diffie 状态轴太少且混在 UI；按 spec §5.3 明确分离 `annotation_status`、`ai_assessment`、`human_decision`、`implementation_status`、`approval`；可借鉴 diffie 的“一个线程是否 resolved 由显式人类动作决定”原则与 “replies 不是 verdict” |
| 代码锚点重定位：行号变化/新 commit/rebase/编辑后重新定位；无法定位标 Stale；禁止自动绑错 | blame 重定位 + `changed_regions`/`map_line` 跟随；commit 丢失则不放置/orphan；无显式 stale，且 synthetic/combined/old-side fallback 已知不准 | **Adopt 策略 + 强于 diffie** | 采用两级重定位：①先按 `origin_commit + origin_line + content_hash/context_hash + snippet` 校验（blame 后比对内容哈希/snippet，不一致则不接受）；②blame 丢失时用 `map_line` 映射到替换首行候选，但必须再用 content hash/上下文相似度校验，不能只信结构映射；任何校验失败或 origin commit 不存在 → **显式标记 `Stale`** 并保留原 snippet，人工决定 re-anchor/dismiss，禁止自动绑定；不要把 diffie 的 synthetic/combined 行号 fallback 当正确行为；可借鉴 orphan snippet 展示（Stale 卡片显示原代码片段与原因）与“状态栏明确告知未定位数量” |
| 选区批注（字符级） | 只存选中的文本 `selection`，UI 只能整行着色，不标字符 span | **Adapt** | 数据结构可存 `selected_text` + 起止列/字节偏移（若我们能拿到）；UI 至少存文本，若 GPUI Kit 不支持字符 span 高亮，可像 diffie 用整行 tint 并引用 `selected_text`，但需明确记录局限 |

### 3.2 Spec §6 AI 批注合理性评估系统

diffie **完全没有**此模块（无 AI 模型、无评估结构、无 confidence/evidence/risks/alternative）。可借鉴的只有**原则性约束**：

- **Adopt（原则）**：diffie 把 agent 回复定义为 conversation，**只有人类 reaction 能 resolve**（`review.rs:214-216`；`SKILL.md:72`；`design-decisions.md:399-416` 用 “code changed” 而非 “addressed/fixed”）。对应 spec §6.2/§6.4 的“最终决定权属于人工”“不允许 AI 自行把批注标记为已解决 / 不允许伪造测试结果”——我们应把这条原则写进 agent 协议：**Agent 输出只能是 Assessment / 修改结果，不得直接改 `human_decision`、不得把 Annotation 置为最终 Resolved**（spec 8.3 也要求人工确认后才能 Resolved）。
- **Adapt**：diffie 的 `suggestion: Option<String>` 字段可借鉴为 AI 评估的 `alternative`/建议 diff 的载体之一；`selection`/`snippet` 可作为 evidence 的代码锚定格式参考。
- **Avoid**：不要把 diffie 的 `ReactionKind`（Seen/Done/WontFix/FollowUp）当作 AI 评估结果（Accept/Partial/Reject/NeedClarification）；不要复用其 free-form Reply 替代结构化 assessment；不要复用其单一 open/resolved 状态代替 spec §10 明确分离的四个状态轴（AI Assessment / Human Decision / Implementation Status / Review Approval）。我们需要新建 `Assessment`（JSON 字段按 spec 6.3：comment_id、assessment、confidence（并标注主观）、intent、reasoning_summary、evidence[]、risks[]、alternative、requires_human_decision），并保存到 SQLite / JSON 文件导出。

### 3.3 Spec §7 人工与 AI 协商机制（Review Panel / Override / 多批注协同）

- **Adopt（UX 与原则）**：
  - 卡片内线程回复展示（author + markdown + 左边框）、agent 会话关联（`session` id + 机器人徽章 `claude --resume`）可作为我们 Review Panel 的交互参考（`app.rs:7152-7194`）；但我们的 spec 需要 AI Assessment 区块在回复之前、结构化证据/风险/替代方案，diffie 没有，需要自建。
  - 封闭 reaction 集合（4 种）+ “Resolve = Done” 显式人类动作 + resolved 折叠进 gutter marker（3s grace/fade）可作为我们人工“接受/关闭”交互的参考；我们的 spec 7.1 左右选项（接受 AI 建议 / 坚持原始批注 / 要求进一步解释 / 修改批注 / 暂不处理）更丰富，必须单独建模 `human_decision` 枚举。
  - “replies 是对话而非 verdict”直接契合 spec“AI 的 Rejected 不等于人工批注被删除 / 最终决定权在人工”。
- **Adapt**：
  - diffie 的 `Done`/`Won'tFix` 可映射成人类接受修改 / 保留意见（Won't fix），`Seen`/`FollowUp` 对应“已知悉/暂缓”；但在我们的状态机上它们只是 `human_decision` 的一部分，不能覆盖 AI Assessment（spec 5.3 要求分开存储）。
  - diffie 的“同事可以 resolve 我的 comment”在多 reviewer 协作有意义，但我们的协商是“人工 vs AI”+ 人工最终审批，建议只有当前 reviewer/owner 能改变 human decision（或按权限模型），AI 永不 resolve。
- **Avoid**：
  - 不要照搬 diffie 的 archive-only 处置（归档后从所有视图/prompt 永久消失、无 restore，`review.rs:513-517`）作为我们唯一关闭方式；spec 需要历史、Reopened、AI 评估记录、Override 记录、修改记录、测试结果，不能用“删除式归档”抹掉。若需要归档，做软删除/归档表 + 可恢复/可审计。
  - 不要照搬 diffie 的“没有 Override 概念”；我们必须在 `human_decision` 中显式区分 Agree / Override / Request Reassessment，并在 Override 时保存 AI 原驳回理由、人工决定、最终修改结果（可参考 diffie 的不可变事件日志思路，但 diffie 本身没有事件日志，只有当前状态 + replies）。
  - 不要照搬“所有 reviewer 文件直接写 `<git-dir>/review` 然后让 agent 写文件”；我们 spec 要求 SQLite 单一事实来源 + 文件导出协议，需要避免多写者最后写入覆盖及与数据库不同步。

### 3.4 Spec §9 AI 协作接口（文件协议 / Agent 无关 / 导入导出）

| spec 要求 | diffie 做法 | 决策 | 理由 |
|---|---|---|---|
| 第一版不内置 AI 模型；Agent 无关；JSON 导出 / Markdown 导出 / Copy Prompt / Review Package / Agent Result Import | 无 JSON/Markdown 导出、无 Review Package、无 Agent Result Import；只有 `--prompt` 文本（= Copy all as prompt）和 `--reply` 文本回写；agent 直接改工作区 | **Avoid 直接复用协议；Adopt 局部设计** | diffie 的协议是可工作的极简 CLI 循环，但不满足 spec §9：缺 Session/Version/BaseSnapshot/任务约束/结构化返回/未处理事项/新版本标识；且它没有隔离 Version（直接改工作树），与 spec §4/§8/§11 冲突。我们应实现 spec 的 JSON/Markdown Review Package +结构化 Agent Result Import |
| 导出内容（Session ID、Base Snapshot、Source/Target Version、上下文、批注、AI 评估、人工决策、任务、约束） | 仅 `review.source/target/head/base` + comments/replies；无 version/snapshot/AI assessment/human decision/tasks/constraints | **新建；借鉴 diffie 的 prompt 头部与 snippet 呈现** | 采用 diffie 的编译器风格 `path:lines at short_hash #short_id`（agent 易解析，`review.rs:842-851`）作为文本摘要行；JSON 包按 spec 9.1 完整字段；不要让 agent 直接读写 SQLite |
| Agent Prompt 约束（批注不一定正确、接受驳回、Override 执行、不改无关代码、不覆盖 Original、写入指定目标 Version、不伪造测试） | skill 只有通用规则（不 resolve、不改 review 文件、`--reply` 唯一写）；无版本/Original 保护（它直接修改工作区） | **Adopt 部分语义，Adapt 到版本隔离** | “Never resolve”规则必须保留（对应 spec 的 AI 不得自宣完成）；“不伪造测试结果”由 spec prompt 显式加入（diffie skill 未提）；diffie 没有 Original 不可变概念，我们必须用 Version/Worktree/Snapshot 隔离并让 agent 只写目标 Version；建议我们的协议允许多次 `import result` 与 error 重试，而非直接改工作树 |
| Agent 返回协议（session_id、source_version、new_version、changes[comment_id,status,description]、modified_files、tests、unresolved_comments） | 无结构化返回；agent 通过 `--reply` 写自由文本，并自己在工作区改代码；没有 status/new_version/tests 字段 | **Avoid；按 spec 新定义** | diffie 的 reply 只能承载一句话进展；我们的 spec 9.3 需要机器可校验的 changes 状态、modified_files、tests、unresolved_comments；可保留 diffie 的 `reply --session` 作为人类可读附注（把结构化结果摘要同时写入线程），但主协议用 JSON 文件 + schema 校验 + 导入预览 |
| 阶段策略：先稳定文件协议，后续 CLI/MCP/IPC | diffie 只有 CLI + 文件目录，没有 JSON 文件协议；但它证明“文件系统作为共享总线”可行 | **Adapt** | 用本地 app data/SQLite 存真相源，导出到约定工作目录/Review Package 目录（文件协议），导入时校验 schema、updated_at/version 冲突；后续再加 CLI/MCP/IPC；可借鉴 diffie 的单写者隔离：每个 agent 写自己的 result 文件（owner/namespace），导入器合并并记录来源 agent/session |

### 3.5 其他可复用点

- **`ReviewBackend` 与 `Forge` trait 的边界**（`backend.rs:36-239`、`forge.rs:30-66`）：虽然我们用 gix/imara-diff/SQLite，但“UI 不直接操作 Git / 不直接操作 SQLite / Diff Engine 不依赖 GUI / Annotation 不依赖 GUI”的原则一致；diffie 用 trait 把 GPUI 依赖隔在 app，值得作为分层参考（`AGENTS.md:35-43`、`design-decisions.md:57-85`）。注意我们按 spec §12 应拆更多 crate（`git-backend`、`diff-engine`、`annotation`、`ai-review`、`agent-bridge`、`persistence`），不要照搬 diffie 把 review/patch/search/forge 全塞进一个 core crate 的粒度。
- **`patch` 文本作为 diff-engine 与 UI 的交接格式**：简化了 Kit Diff 的接入，但 spec §13 明确要求独立 Diff Model（`DiffFile/DiffHunk/DiffLine`），不能把 patch 文本结构直接暴露给 GUI。我们可以借鉴其“diff 计算与渲染解耦”的接口思路，但用我们自己的 typed model；如果 GPUI Kit 的 Diff 仍以 patch text 为输入，可以在 ui-diff adapter 内部把我们的 Diff Model 序列化为 git unified patch（或直接用我们自己的渲染器），保持 core 模型独立。
- **锚点 relocation 的实现细节**（`map_line` 的 `old_lines == 0` 插入不移动 `old_start` 自身行、删除 clamp 到 1 等边界，`review.rs:731-756` 及其单测 `1460-1488`）：可直接作为我们 `annotation::Relocation` 的测试用例参考（MIT 复用需署名）。
- **冲突预测**：`git merge-tree --write-tree` + 临时 object dir 实现“不触碰仓库的预测”对我们未来若增强 diff/冲突视图有参考价值，但当前 spec 未要求冲突预测；不要为它扩大第一阶段范围。
- **Moved-code 折叠**：`moved.rs` 的整段 verbatim moved 检测可作为我们 diff-engine 的扩展参考（但 spec 未要求；优先级低）。

---

## 4. 许可证与复用义务（MIT）

- `diffie-rs` 整体 MIT（`LICENSE:1-21`；`Cargo.toml:10`），Copyright (c) 2026 Sven Kanoldt。MIT 允许使用、复制、修改、合并、发布、再许可、销售；**唯一义务**是在所有副本或实质部分中保留版权声明和许可声明（包含 “The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.”）；软件按 “AS IS” 无担保。
- 若直接复制代码（如 `review.rs` relocation 算法、`app.rs` 事件/渲染片段、或整个 `diffie-core` 模块）到我们的仓库/分发：
  - 在仓库保留 `LICENSE`/第三方声明（例如 `THIRD_PARTY_NOTICES.md` 或源文件头注释）注明 `diffie-rs`、Copyright (c) 2026 Sven Kanoldt、MIT；保留原始 LICENSE 文本；
  - 若只借鉴思路/接口/测试场景而自行重写，法律上不构成复制，但仍建议在文档/提交说明中致谢来源，便于审计；
  - 若 copy `crates/app/assets/fonts/`（Inter/JetBrains Mono）需遵守其 OFL 许可证（`crates/app/assets/fonts/LICENSE-Inter.txt`、`LICENSE-JetBrainsMono.txt`），不是 MIT；我们不一定需要它们；
  - `sassman/gpui-kit` fork 的许可证**未在本机检查到**（未 clone fork 源码）；上游 longbridge/gpui-kit 的许可与 fork 补丁必须在使用前单独核实；但即使 fork 是 MIT/Apache，fork 底层 `gpui-pre` 等依赖的许可也需遵守（diffie 用 `deny.toml` 做 allow-list，包含 MPL-2.0 弱 copyleft，注明 linked 而非 vendored）。
  - 上游文档（`design-decisions.md`、`HANDOFF.md`、`SKILL.md`）是否随仓库 MIT 覆盖：仓库根 LICENSE 未单独声明文档例外，原则上同仓库 MIT；引用/翻译时保留出处与版权声明更稳妥，不要整段照抄进入我们对外文档。

---

## 5. 风险与建议

1. **版本错位（高）**：diffie 绑定 `gpui-kit =0.9.1` + `sassman/gpui-kit` fork（底层 `gpui-pre` 快照），我们目标是 `gpui 0.3.0` / `gpui-kit 1.0.0`；它的 Diff API、fork 增强（`DiffFold`、`DiffGutterMarker`、`on_text_hover`、`conflict_resolv`、`with_conflicts_read_only` 等）在 1.0.0 中名称/行为可能变化。**缓解**：只把 diffie 当架构/交互参考，不直接粘贴 UI 代码；先在 gpui-kit 1.0.0 上做我们自己的 Diff 组件 API 探测，确认哪些能力已上游化；若必须移植 fork，先审查 fork 源码与许可，并评估维护成本。
2. **锚点误绑（高）**：diffie 缺 content/context/blob hash，且 synthetic/combined/old-side fallback 已知会产生错位；若直接照搬会把错误带进我们产品。**缓解**：按 spec 5.5 加 hash 校验 + 显式 Stale；重定位算法必须对“多行区间完整匹配/部分改写/文件重命名/删除/二进制”写专门测试；禁止无校验的 fallback 绑定，宁标 Stale 不猜。
3. **Agent 协议不足（高）**：diffie 只有自由文本 reply + 直接改工作区，没有版本隔离/结构化结果/测试结果约束，无法满足 spec §6/§9。**缓解**：按 spec 自建 JSON/Markdown Review Package 与 Agent Result Import；保留“Agent 永不 resolve / 永不改 review 真相源 / 人工最终裁决”原则；Agent 输出 schema 校验后才入库；修改只发生在独立 Version（worktree/snapshot store）。
4. **构建与平台验证（中）**：上游自己都未在 Windows 构建/运行过；我们的本机构建尝试被策略拦截，未能独立验证。**缓解**：我们自己的 GPUI Windows 验证由 Topic A 负责；不依赖 diffie 的 Windows 可用性结论；若需实测 diffie，向用户申请明确授权在独立目录构建（勿在 `_upstream` 内生成文件；注意 fork 从 GitHub 拉取可能 flaky，需重试）。
5. **依赖/许可（中）**：fork 从 GitHub 拉取（`net.git-fetch-with-cli=true` 可用但 flaky），且 fork 许可未核实；diffie 自己的 core 无 UI 依赖很轻，如果只借鉴 core 代码（MIT）风险低；若用 fork 补丁需单独审查。**缓解**：我们坚持 crates.io/mirror 上的稳定 `gpui-kit 1.0.0` / `gpui 0.3.0`，不引入 fork 作为生产依赖，除非上游缺少必要功能且经审查。
6. **多写者并发（中）**：diffie 的单文件 per-author 模型 + 原子 rename 很优雅，但同 author 并发无锁、归档不可恢复；我们 SQLite 需要 WAL + busy_timeout + 事务/版本号；agent 并发写入通过导出文件命名空间 / session 隔离避免损坏真相源。**缓解**：SQLite 事务单一写入者 + 结果导入校验 + 冲突检测；不照搬无锁 last-write-wins 写共享文件。

---

## 6. API 与代码摘录说明（非本机 compile-verified）

> **本调查未能运行任何编译/测试**（build 被权限策略拦截）。因此下面所有 Rust 片段都是上游源码的**逐字摘录或接入点说明**，仅用于理解 API 形状，**不能标记为 compile-verified**；在我们项目中使用前必须在 `gpui 0.3.0` / `gpui-kit 1.0.0` 目标环境重新编译验证。上游文档声称 `cargo check -p diffie` / `clippy --workspace` 在 Linux/macOS 通过（`HANDOFF.md:100-103`），但非本机验证，也非 Windows。

- **Review file API**（`crates/core/src/review.rs`，无 UI 依赖，MIT）：
  - `ReviewFile::new(author, &resolved)`（253）、`load(path)`（272）、`save(&mut self, path)`（288，原子写）、`path_in(review_dir, source, author)`（296）；
  - `add_comment(NewComment) -> String`（379）、`edit_comment(id, body) -> bool`（401）、`delete_comment(id)`（419）、`take_comment(id)`（431）、`toggle_reaction(comment_id, ReactionKind)`（451）、`add_reply(comment_id, body, session)`（475）；
  - `mark_reviewed(path, blob, head)`（318）、`review_state(path, current_blob)`（308）、`complete_if_all_reviewed`（335）、`verify_completed`（360）；
  - `ReviewSet::new(mine)`、`add_other(file)`（642）、`threads() -> Vec<Thread>`（656）；
  - 重定位：`place(&Comment, &HashSet<Oid>, &[BlameLine]) -> Placement`（763）、`map_line(line, &[ChangedRegion]) -> LineFate`（731）、`orphan_patches(iter<&Comment>) -> Vec<(String, String)>`（785）；
  - Agent：`as_prompt(&[Thread]) -> String`（832）、`prompt(review_dir, Option<&str>, include_resolved)`（907）、`reply(review_dir, id_prefix, body, author, session)`（1038）；
  - 归档：`ArchiveFile::path_for(review_path)`（532）、`ArchiveFile::append(path, ArchivedThread)`（545）。
- **Backend trait**（`crates/core/src/backend.rs:36-239`）：`resolve`、`commits`、`changed_paths`、`commits_touching`、`patch(&Resolved, &Scope, ReviewInput, ignore_whitespace)`、`line_origin`、`blame`、`changed_regions`、`blob_ids`/`worktree_blob_ids`/`blobs`/`worktree_file`、`repo_state`、`conflicts`、`predicted_conflicts`、`forecast_labels`、`push_resolution`、`resolve_file`/`unresolve_file`/`continue_op`/`abort_op`、`author_name`、`review_dir`。
- **CLI**（`crates/app/src/main.rs:14-51`）：`diffie [-C <path>] [<revision> [<revision>]] [--every-difference]`、`diffie --pr <pull-request>`、`diffie --prompt [<review>] [--all]`、`diffie --reply <id> <answer> [--session <id>]`。
- **GPUI Kit 调用点**：上述 `Diff::new(...)` builder（`app.rs:6155-6237`）、`DiffState::new([], cx).with_mode(mode).with_conflicts_read_only(true)`（`app.rs:1285-1289`）、`DiffAnnotation::line(element_id, DiffLinePosition::new(...))`（`app.rs:3894-3905`）、`ConflictResolvVirtual::new(state)`（`app.rs:6789`）、`DiffFile::parse(&patch.text)`（`app.rs:7886`）、`DiffFile::parse_conflicts(path, merged)`（`app.rs:7785`）。注意这些是 `gpui-kit 0.9.1` fork API，不是 `gpui-kit 1.0.0` 已验证 API。
- **技能协议**：`skills/diffie-review/SKILL.md:14-76`（上面 §1.5.2 已逐字引用）。

---

## 7. 本地证据与工件

- 报告：`e:\codex_ws\ai-diff-rs\docs\research\04-diffie-rs.md`
- 尝试日志：`e:\codex_ws\ai-diff-rs\spikes\04-diffie-rs\attempt.log`（记录被拦截的精确原因、只读网络检查结果；无编译产物/截图）
- 本调查执行过的只读命令摘要：
  - `git -C e:\codex_ws\_upstream\diffie-rs rev-parse --is-shallow-repository` → `true`；`git status --porcelain` → 空；
  - `git ls-remote https://github.com/sassman/diffie-rs refs/heads/main refs/tags/v0.4.0` → main `94ca39711efa3d430c56f53056c79df85953663a`，v0.4.0 `892fb75ad888fe04544c7bd742d3e1b682a6693c`；
  - `git ls-remote https://github.com/sassman/gpui-kit refs/heads/diff-conflict-resolv2` → `179bec47a428060fe313a691da0fda19aa80f68e`（与 `Cargo.lock` 一致）；
  - `curl api.github.com` 查询 CI runs/releases 返回 `API rate limit exceeded for 103.126.92.85`，未获得 CI 运行结果或 release 资产列表；
  - 构建命令被 auto mode 分类器拦截（原文见 §2.3 与 attempt.log）。
- 未完成项：Windows 实际构建/运行、截图、测试执行、fork 源码直接检查、GitHub Actions 运行状态确认。
