# Topic E — Diff 与语法高亮库调研：API、行为与性能

> 调研对象：`imara-diff 0.2.0`、`gix-imara-diff 0.3.x`、`similar 3.3.0`、`syntect 5.3.0`（纯 Rust regex）、`two-face 0.5.3`、`encoding_rs 0.8.44`、`chardetng 1.0.0`、`unicode-segmentation 1.14.0`、`sha2 0.11.3`。
>
> 环境：Windows 11 Enterprise x64，i7-10700（16 线程），32 GB RAM，rustc/cargo 1.100.1 stable `x86_64-pc-windows-msvc`，git 2.56。所有依赖通过 rsproxy.cn sparse 镜像拉取。
>
> Spike：`e:\codex_ws\ai-diff-rs\spikes\diff-libs`（独立 cargo 项目，`[workspace]` 为空表；lib + 单元测试 + 集成测试 + release bench binary）。本报告中的代码片段均来自该 spike 中实际编译/测试通过的代码；命令与输出见 `artifacts`。

---

## 0. 结论摘要（Verdict）

1. **行级 diff 推荐 `gix-imara-diff 0.3.4`，而不是上游 `imara-diff 0.2.0`。** 两者同为 Apache-2.0，API 几乎完全一致（切换只需改一行 `use`）；`gix-imara-diff` 是 gitoxide 维护的 `imara-diff` 修改副本，发布更活跃（0.3.4 发布于 2026-11-22，上游 crates.io 0.2.0 停留在 2025-06-14），且包含与 git 对齐的后处理修复：在 `Myers + indent` 的一个重复空行/重复代码行 fixture 上，上游 0.2.0 输出 `@@ -1 +0,0 @@ / @@ -3,0 +3 @@ / @@ -5 +5 @@`，而 `gix-imara-diff` 与 `git diff --no-index --diff-algorithm=myers --indent-heuristic -U0` 一致，均为 `@@ -1 +1 @@ / @@ -5 +5 @@`。500 个随机小输入的 2000 次对比中：Histogram 0 差异，Myers 5 差异（均在 indent 组合下）。另外 `gix-imara-diff` 是 `gix-diff 0.71.0`（`gix 0.91.0` 的依赖）以及参考项目 Lenz 使用的版本。
2. **行内 diff 使用 `similar 3.3.0`（Apache-2.0）可行且快：** 427 个 modified 行对，Word 模式 `1.50 µs/row`（664,902 rows/s），Char `1.20 µs/row`，Grapheme `1.56 µs/row`（理想负载；并发编译时约 `3–5 µs/row`）。默认推荐 **Word = `diff_unicode_words`（UAX #29）**：CJK 单字、标点、英文标识符切分自然，CJK 单字修改能精确只高亮该字；**Char 模式会把英文单词切碎**（例：`process_items` → `process_totals` 在 char 模式下高亮 `i`/`em` 对 `otal`），建议仅作为“字符级”显式模式。阈值默认 `0.4`：完全不同行（word ratio 0.167–0.348）被抑制，常规改数字/改名（0.85–0.93）保留高亮。
3. **语法高亮使用 `syntect 5.3.0` + `fancy-regex`（纯 Rust，无 onig C 依赖）在 Windows 上编译/运行正常，但吞吐偏低：** 10k 行生成 Rust 文件（267.1 KiB，44,344 spans，4.43 spans/line）单遍 **约 0.81–1.7 s（6.1k–12.4k lines/s，80–165 µs/line）**；共享机器重负载时最慢观察到 2.6–2.7 s。内存（独立进程，加载 engine 并保留 10k 行 spans）：Default 语法集峰值 **19.7 MiB**，TwoFace 语法集峰值 **21.8 MiB**（基线进程 6.4 MiB）。语法集加载很快（1.2–5.3 ms）。**默认语法集缺少 TypeScript、TSX、TOML、Dockerfile；`two-face 0.5.3`（fancy）补齐 TypeScript、TypeScriptReact、TOML、Dockerfile，但 fancy 模式下仍无 JSX、PowerShell；`.h` 在默认集映射为 Objective-C。** 由于吞吐低，UI 必须做**可视区域高亮 + ParseState/HighlightState 检查点 + 异步/可取消**，或后续评估 tree-sitter。
4. **解码/编码（encoding_rs + chardetng）满足“decoded text + metadata 重新编码等于原始字节”的往返保证：** 所有非 binary 测试 fixture（UTF-8 无/有 BOM、UTF-16LE/BE BOM、GB18030、GBK、各类非法字节）均通过 round-trip 测试；本地测试还验证了 Apply 场景下“保留 BOM + GB18030 + CRLF，只改一行文本”的字节级正确性。UTF-8 解码约 **386–834 MiB/s**、UTF-16LE 约 **301–628 MiB/s**；GB18030/GBK 回退因对整文件做了严格反编码验证，约 **7.7–16.7 MiB/s**（1.47 MiB 88 ms，其中验证编码占大头）——换来了“不静默损坏字节”的保证，后续可优化验证策略。
5. **与 `git diff --no-index` 的 hunk header 一致性：148/148 全部匹配**（`tests/git_parity.rs`，覆盖 9 组人工 fixture（18 个文本）+ 20 个确定性随机文档；Histogram/Myers、`-U0/1/3`、`-w`、`--ignore-cr-at-eol`；仅比较 `@@ -a,b +c,d @@` range 部分）。已知差异：CR-only 文件（我们按 `\r` 切行，git 只按 `\n` 切行）、git 的 function heading（`@@ ... @@ fn foo`）不由本模型生成、binary 启发式阈值（我们 8 KiB + UTF-16 BOM 例外 vs git 8000 bytes）。
6. **行级 diff 性能（release，理想负载）：** 10k 行（~4.5% 修改）完整默认管线（split+intern+diff+postprocess+context+similarity pairing+Word inline+SHA-256 hunk id）**6.23 ms**；100k 行（~4.7% 修改）**65.20 ms**。纯核心 `gix-imara-diff Histogram + indent`：10k **1.05 ms**、100k **13.31 ms**。ignore-whitespace 归一化带来 **+43%（10k）/ +40%（100k）** 开销。共享机器并发编译时观察到 100k 完整管线 190 ms（约 3× 波动），真实验收需独占机器复测。
7. **稳定 Hunk ID 方案通过测试：** `SHA-256("review-workbench-hunk-v1\0" + path + "\0old\0" + deleted_lines + "\0new\0" + added_lines)` 取前 16 字节（32 hex）；同文件内容相同的 hunk 追加 `#1/#2` 序号。只哈希被修改行（Deleted/Added）与路径，不包含行号和 context；在文件前部插入不相关修改导致行号整体偏移时，原 hunk ID 不变。

---

## 1. 版本、许可证、维护状态

| Crate | 锁定版本 | 许可证（Cargo.toml） | crates.io 发布时间 | 上游仓库探测（2026-12-15） |
|---|---|---|---|---|
| `imara-diff` | 0.2.0 | Apache-2.0 | 2025-06-14 | `pascalkuthe/imara-diff` HEAD `f02e46a`（2026-06-21），master `Cargo.toml` 仍是 version 0.2.0，无新 crates 发布 |
| `gix-imara-diff` | 0.3.4 | Apache-2.0 | 2026-11-22 | 来自 gitoxide（0.3.1–0.3.4 于 2026-10/11 连续发布）；crate README 注明 modified copy，基于上游 commit `32d1e45..`（2026-03-23） |
| `similar` | 3.3.0 | Apache-2.0 | 2026-12-12 | `mitsuhiko/similar` HEAD `f30cd3d`（2026-12-12），活跃 |
| `syntect` | 5.3.0 | MIT | 2025-09-27 | `trishume/syntect` HEAD `8e5b9a7`（2026-12-04），活跃 |
| `two-face` | 0.5.3+bat-0.27.0 | MIT OR Apache-2.0 | 2026-11-28 | 随 bat 语法集打包（fancy 版本 dumps ~937 KiB，见 crate README） |
| `encoding_rs` | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause | — | Mozilla WHATWG encoding 实现；BSD-3-Clause 来自 WHATWG 索引数据 |
| `chardetng` | 1.0.0 | Apache-2.0 OR MIT | — | Mozilla 编码检测器，依赖 encoding_rs |
| `unicode-segmentation` | 1.14.0 | MIT OR Apache-2.0 | — | `similar` 的 `unicode` feature 也依赖它 |
| `sha2` | 0.11.3 | MIT OR Apache-2.0 | — | 仅用于 hunk ID（也可换 blake3；当前已在本机 registry） |
| `fancy-regex` | 0.16.2 | MIT | — | syntect `regex-fancy` 的纯 Rust 正则引擎（间接依赖） |

依赖链核对：`gix 0.91.0` 的 `Cargo.toml` 依赖 `gix-diff = "^0.71.0"`；`gix-diff 0.71.0` 中 `imara-diff` 依赖实际为 `{ package = "gix-imara-diff", version = "^0.3.4", optional = true }`。因此产品启用 gix-diff 相关 feature 时，选用 `gix-imara-diff` 可直接版本统一，避免同时拉入两套 diff 引擎。

参考项目探测（只读）：
- **Lenz**（`e:\codex_ws\_upstream\lenz`）：`crates/engine/Cargo.toml` `license = "Apache-2.0"`，依赖 `gix-imara-diff = "0.3"`，把 IntelliJ IDEA 的 ByLine/ByWord/ByChar 算法移植为 Rust（文件头注明 JetBrains Apache-2.0 版权）；根仓库其它 crate 为 MIT（`LICENSE-MIT`）。`crates/content` 使用 `encoding_rs 0.8.42` + `chardetng 1.0.0` + `tree-sitter 0.27`（约 27 种语言 grammar，MIT），不使用 syntect；highlighter 为 tree-sitter 查询。
- **diffie-rs**（`e:\codex_ws\_upstream\diffie-rs`）：MIT。`crates/core/src/git_cli.rs` 目前通过调用 `git` CLI 获取 patch（注释明确“meant to be replaced by a `gix` + `imara-diff` backend”）；前端 `gpui-kit = "=0.9.1"` 开启 `syntect` feature；`crates/symbols` 使用 `tree-sitter 0.26.13` / `tree-sitter-rust 0.24.0`。
- **gpui-kit**（`e:\codex_ws\_upstream\gpui-kit`，Apache-2.0）：`crates/component` 的 `syntect` feature 使用 `syntect 5.3.0`（`default-features = false, features = ["parsing","default-syntaxes","regex-fancy"]`）+ `two-face`（^0.4.5，`syntect-fancy`）；`syntect_backend.rs` 把 TextMate scope 映射成语义高亮名（`keyword`/`string`/`comment` 等）交给应用主题着色，而不是直接使用 syntect 主题色。另有可选 `tree-sitter` feature。另核对 registry：`gpui-component 1.0.0` 仍依赖 `two-face ^0.4.5`。

---

## 2. `imara-diff 0.2.0` vs `gix-imara-diff 0.3.4`

### 2.1 关系与源码差异（直接对比本机 registry 源码）

用 `diff -rq ~/.cargo/registry/src/rsproxy.cn-*/imara-diff-0.2.0/src .../gix-imara-diff-0.3.4/src` 与逐文件 diff 核对：

| 维度 | `imara-diff 0.2.0` | `gix-imara-diff 0.3.4` |
|---|---|---|
| 许可证 | Apache-2.0 | Apache-2.0（相同） |
| 关系 | 上游原版 | gitoxide 从上游 commit `32d1e45..` fork 的修改副本（README 明示） |
| edition / MSRV | 2021 / 1.71 | 2024 / 1.88 |
| 依赖 | `hashbrown 0.15`、`memchr` | `bstr 1.12+`、`hashbrown >=0.15,<=0.17`（因此也间接依赖 `bstr`） |
| 算法枚举 | `Histogram`, `Myers`, `MyersMinimal` | 相同 |
| 核心 API | `Diff::compute` / `compute_with`、`postprocess_with` / `postprocess_no_heuristic` / `postprocess_lines`、`hunks()`、`is_removed` / `is_added`、`IndentHeuristic`、`NoSliderHeuristic`、`SliderHeuristic` | 同名同签名（已在本 spike 同时编译并通过测试） |
| 后处理 | 先处理 added 侧，再 removed 侧 | `src/postprocess.rs` 注释：**“Compact removals first so ambiguous additions align with them, as in Git.”** 先处理 removed 侧 |
| `sqrt` 近似 | 位数除法向下取整 | `div_ceil(2)` + `checked_shl` 防溢出（对 git `xdl_bogosqrt` 的修正） |
| `IndentLevel` | `tab_width=0` 可能异常/无饱和 | `tab_width.max(1)`、饱和加法、EOF 处理 |
| Myers 预处理 | 简单实现 | 增加公共前后缀剥离、`TokenCounts` 预处理 |
| 额外 API | `sink` 模块（未在 gix 中出现） | `sources::words(&str)`、`sources::bstr_lines(&BStr)`、`impl TokenSource for &BStr`、`Diff::latin_word_diff(...)`、根级再导出 `EndsWithNewline`；`unified_diff` feature 两版都有 |
| 发布节奏 | 0.2.0 为最新（2025-06） | 0.3.1–0.3.4 于 2026-10/11 连续发布 |

### 2.2 行为差异验证（真实测试）

`src/compat.rs::documented_myers_divergence_matches_git_on_gix_side`（通过）：
- old：`"b\n\n\n    x;\n    x;\n    y;\n    y;\n"`，new：`"\n\n\n    x;\nb\n    y;\n    y;\n"`，`Myers + indent`、`-U0`：
  - 实际运行 `git -c core.autocrlf=false diff --no-index --no-color --diff-algorithm=myers --indent-heuristic -U0` 输出：`@@ -1 +1 @@`、`@@ -5 +5 @@`；
  - `gix-imara-diff` raw hunks → headers：`["@@ -1 +1 @@", "@@ -5 +5 @@"]`（与 git 一致）；
  - `imara-diff 0.2.0` raw hunks → headers：`["@@ -1 +0,0 @@", "@@ -3,0 +3 @@", "@@ -5 +5 @@"]`（与 git 不一致）；
  - 同一输入 Histogram 两者一致。
- `src/compat.rs::deterministic_random_agreement_mostly_holds`（通过，500 个随机小输入 × 2 算法 × 2 indent 设置 = 2000 次比较）：输出 `imara vs gix divergence over 2000 comparisons: histogram=0, myers=5`。
- 在 148 项 git 对比中（见 §3.1），`gix-imara-diff` 驱动的引擎全部匹配。

### 2.3 推荐

**采用 `gix-imara-diff 0.3.4`**（crate 根由 `use gix_imara_diff::{...}` 引入）。理由：与 git 行为更一致、维护活跃、与 gix-diff 依赖统一、API 兼容上游且多出 `words`/`latin_word_diff` 等工具。若必须保留“上游同名 `imara-diff`”字面依赖，只需把 `src/lines.rs` 的 `use gix_imara_diff` 改回 `use imara_diff`，其余代码不改即可编译（spike 的 `compat.rs` 同时编译并测试了两者）；但会接受上述 Myers 差异与较旧维护状态。

### 2.4 核心 API 用法（compile-verified）

`src/compat.rs`（直接调用两版原生命令式 API，编译通过）：

```rust
// gix-imara-diff 0.3.4
use gix_imara_diff::{Algorithm, Diff, InternedInput};
let input = InternedInput::new(before, after); // &str -> 行 token（包含 \n 终止符）
let mut diff = Diff::compute(Algorithm::Histogram, &input);
diff.postprocess_lines(&input); // 使用内置 IndentHeuristic + 8 空格 tab 宽度
for h in diff.hunks() {
    let _ = (h.before, h.after); // std::ops::Range<u32>
}
```

```rust
// imara-diff 0.2.0（同样的调用集合）
use imara_diff::{Algorithm, Diff, InternedInput};
let input = InternedInput::new(before, after);
let mut diff = Diff::compute(Algorithm::Histogram, &input);
diff.postprocess_lines(&input);
```

`src/lines.rs`（我们自己的 interned token 管线 + 自定义 token->IndentLevel；编译/测试通过）：

```rust
use gix_imara_diff::{Algorithm as ImaraAlgorithm, Diff, IndentHeuristic, IndentLevel, NoSliderHeuristic, Token};

let mut diff = Diff::default();
diff.compute_with(ImaraAlgorithm::Histogram, &before_tokens, &after_tokens, num_tokens);

if options.indent_heuristic {
    let heuristic = IndentHeuristic::new(|token: Token| token_indents[token.0 as usize]);
    diff.postprocess_with(&before_tokens, &after_tokens, heuristic);
} else {
    diff.postprocess_with(&before_tokens, &after_tokens, NoSliderHeuristic);
}

let changes: Vec<(std::ops::Range<u32>, std::ops::Range<u32>)> =
    diff.hunks().map(|h| (h.before, h.after)).collect();
// 后续用 diff.is_removed(oi) / diff.is_added(ni) 展开为行模型
```

注意：两版 `Diff::compute_with` 都是**实例方法**（`&mut self`），不是关联函数（`Diff::compute` 才是关联函数）。

---

## 3. 逐项实现与验证（a–h）

### 模块布局（spike 结构 = 建议的 `crates/diff-engine` 结构）

```text
crates/diff-engine/src/
  lib.rs        // re-exports; 公共入口
  model.rs      // DiffFile / DiffHunk / DiffLine / InlineChange / SideBySideRow / UnifiedRow / DiffOptions
  text.rs       // 编码检测/解码/编码, BOM, EOL 检测, 行切分, binary 检测
  lines.rs      // gix-imara-diff 封装: intern -> compute -> postprocess -> context hunks -> 模型
  align.rs      // side-by-side pairing (Positional / Similarity DP) + inline 填充
  inline.rs     // similar 封装: Word/Char/Grapheme byte ranges + threshold
  hunk_id.rs    // 稳定 hunk ID (SHA-256)
  syntax.rs     // syntect + two-face: 语法集加载、增量高亮、自定义 .sublime-syntax
  testgen.rs    // 确定性测试/benchmark 输入生成（生产可移除或放 dev）
  compat.rs     // 仅 spike: imara-diff vs gix-imara-diff 对比 + bench 用
```

`Cargo.toml`（实际使用，已编译）：

```toml
[workspace]

[package]
name = "diff-libs"
version = "0.1.0"
edition = "2024"
publish = false

[dependencies]
imara-diff = "0.2.0"
gix-imara-diff = "0.3.4"
similar = { version = "3.3.0", features = ["inline", "unicode"] }
syntect = { version = "5.3.0", default-features = false, features = [
  "default-syntaxes", "default-themes", "regex-fancy", "yaml-load",
] }
encoding_rs = "0.8.44"
chardetng = "1.0.0"
unicode-segmentation = "1.14.0"
sha2 = "0.11.3"
two-face = { version = "0.5.3", default-features = false, features = ["syntect-fancy"] }
```

（产品化时建议移除 `imara-diff` 直接依赖与 `compat.rs`；`unicode` feature 必需（UAX #29 word/grapheme 切分）；`inline` feature 当前未使用（未单独验证移除）。）

### 3.1 (a) 行级 diff、context、与 git 对比

实现（`src/lines.rs`）：
- 用 `split_lines` 把文本切成 `LineSlice { content, eol, raw }`，支持 `\r\n` / `\n` / 单独 `\r`；尾部终止符不产生额外空行；空文本 0 行。`content` 为无终止符的显示文本，`eol` 为原始终止符。
- 比较 key（`compare_key`）：
  - 默认（exact）：`raw`（content+eol），因此 **CRLF vs LF 算变化**、**缺少末尾换行也算变化**（与 git 默认一致）。
  - `ignore_whitespace`：删除全部 ASCII 空白（space、`\t`、`\n`、`\r`、`\x0b`、`\x0c`）后比较，等价 git `-w`（包括忽略缺少末尾换行与 CRLF/LF）；显示仍用原始 `content`。
  - `ignore_eol`：只比较 `content`，忽略终止符（CRLF/LF/CR/缺失末尾换行全部视为相等）；在 LF/CRLF fixture 上与 git `--ignore-cr-at-eol` 一致。
- 两侧行统一 intern 到 `HashMap<Cow<str>, Token>`，同时记录每个 token 首次出现行的 `IndentLevel`（`for_line(chars, 8)`，tab 宽 8 与 imara 内置一致），传给 `IndentHeuristic`。
- 算法：`Histogram`（默认）或 `Myers`；总是执行 postprocess（`IndentHeuristic` 或 `NoSliderHeuristic`）。
- Context 合并：变更块之间未变更行数 `gap <= 2 * context` 时合并为同一 hunk（实测 git：U2 gap4 合并、gap5 不合并；U3 gap6 合并、gap7 不合并，与公式一致）。
- 展开为行：每个 hunk 中按 unified 顺序输出 context / deleted / added（修改块内先所有 deleted 再所有 added）；`old_line` / `new_line` 为 1-based；`old_start/new_start/old_count/new_count` 采用 git 约定（count==0 时 start 为该范围之前的行号，文件开头为 0）。
- `DiffHunk::header()` 格式化为 `@@ -a,b +c,d @@`；`count == 1` 时省略 `,1`（如 `@@ -2 +1,0 @@`、`@@ -0,0 +1 @@`），与 git 一致。

验证：
- 单元测试 `src/lines.rs` 覆盖：单行修改与 context、U0 头格式（空文件插入 `@@ -0,0 +1 @@`、整文件删除 `@@ -1,3 +0,0 @@`、首行删除 `@@ -1 +0,0 @@`、行中插入 `@@ -2,0 +3 @@`）、gap 合并规则、缺失末尾换行、CRLF vs LF 及 ignore_eol、ignore_whitespace 显示原文、Myers、空/纯增删、hunk ID。
- **git 对比**：`tests/git_parity.rs` 调用 `git diff --no-index --no-color --diff-algorithm=histogram|myers --indent-heuristic -U{0,1,3}`、`-w`、`--ignore-cr-at-eol`，对每个 fixture 比较 range header 部分。最终输出：

```text
git parity: 148/148 comparisons matched (0 mismatches; random mismatches: 0)
random comparisons: 40
test hunk_headers_match_git_no_index ... ok
```

  （9 组 curated fixture × 3 context × {hist, myers, hist -w, hist ignore-eol} = 108 项 + 20 个随机文档 × 2 算法 = 40 项；随机文档由固定种子 LCG 生成，含插入/删除/修改与重复空行/模板行。）

- **已知差异（文档化）**：
  1. **CR-only 文件**：我们的 `split_lines` 把单独 `\r` 视为行终止符（为支持 EOL=CR 检测与保留）；git xdiff 只按 `\n` 切行。实测 `a\rX\rb\r` vs `a\rY\rb\r` 时 git 把整文件当一行（`@@ -1 +1 @@`，内容含 CR），我们视为 3 行并产生多行 hunk。产品内显示 CR-only 文件按行显示合理，但若要和 git patch 完全对齐需注意。
  2. `DiffHunk::header()` 不附带 git 的 function heading（`@@ ... @@ fn foo`）；需 UI 侧根据语言/符号表补足。
  3. 二进制启发式：我们检查前 8 KiB 的 NUL，但 **BOM 标记的 UTF-16 视为文本**（UTF-16 内容天然含 NUL），并且 UTF-32 BOM 判为 binary；git `buffer_is_binary` 检查 8000 字节且把 UTF-16 当 binary。
  4. `ignore_eol` 比 git `--ignore-cr-at-eol` 更显式地定义；在 LF/CRLF/缺失换行 fixture 上两者结果一致（148 项中包含 `--ignore-cr-at-eol` 对比）。
  5. `context` 行在忽略空白/忽略 EOL 后显示旧侧原文（`src/lines.rs` 中 context 取 `old_lines[oi].content`）；如果连续行中同时有真实修改和空白差异，空白差异行在 context 中显示旧文本，不提供 faded 标记（Lenz 有 ignored-change 显示方案，可作为后续增强）。
  6. 上游 `imara-diff 0.2.0` 的 Myers 偏差（见 §2.2）——我们采用 gix 后不在差异中。

### 3.2 (b) Ignore-whitespace 与 Ignore-EOL

- 测试 `ignore_whitespace_compares_normalized_but_displays_original`：旧 `let x = 1;  \nlet y = 2;\nfn f() {\n` 新 `let x = 1;\nlet  y = 2;\nfn g() {\n`，`ignore_whitespace = true` 仅 1 个 hunk，deleted=`fn f() {`，added=`fn g() {`，context 保留旧原文 `let x = 1;  `；`git -w` 对比通过（148 项内）；空白-only 压力测试（每行加尾随空格）在 10k/100k fixture 上：exact hunks=1（所有行合并），ignore_whitespace hunks=0。
- 测试 `crlf_vs_lf_is_a_change_unless_ignore_eol`：严格模式 3 行全变更（内容显示相同，无 inline 高亮）；`ignore_eol = true` 0 hunks；缺失末尾换行在 `ignore_eol` 下也忽略（与 git `--ignore-cr-at-eol` 实测一致）。
- 性能：10k 上 engine 无 inline：exact 5.32 ms → ignore_whitespace 7.61 ms（**+42.9%**）；100k：57.67 → 80.68 ms（**+39.9%**）。开销主要来自归一化 `Cow::Owned(String)` 分配与哈希；优化方向是复用线程局部缓冲、避免每行分配、或使用 hashbrown/uxhash 风格 interner。

### 3.3 (c) 并排行对齐（Side-by-side）

模型：
- `DiffHunk` 保存 `lines: Vec<DiffLine>`（unified 顺序，含 context/deleted/added 与每行 highlights）和 `alignment: Vec<RowAlignment>`（本 spike 相对 spec 13 最小结构**额外增加的字段**，让并排/统一两个视图共享一次对齐结果；如不想暴露可设为内部/在构建时丢弃后重算）。
- `RowAlignment { kind: Context|Modified|Deleted|Added, left: Option<usize>, right: Option<usize>, similarity: Option<f32> }`，左右索引指向 `hunk.lines`。
- `SideBySideRow { kind, old_line, new_line, left: Option<SideBySideCell>, right: Option<SideBySideCell>, similarity }`；`SideBySideCell { line_no, line_index }`。`kind == Deleted` 时 `right == None`（右侧 filler），`Added` 时 `left == None`（左侧 filler）；`Modified` 两侧都有。行号按 side 取 `DiffLine.old_line/new_line`。
- Pairing 两种策略（`align.rs`）：
  - `Positional`：第 i 个 deleted 配第 i 个 added，`min(m,n)` 对 Modified，其余按 Deleted/Added filler 行。
  - `Similarity { min_similarity: 0.4 }`：先算 `m × n` 相似度矩阵（`text_similarity` = `similar` Unicode word `TextDiff::ratio()`，0..=1），再做带阈值、无 gap 惩罚的加权 LCS/Needleman-Wunsch DP：`dp[i][j] = max(dp[i-1][j], dp[i][j-1], dp[i-1][j-1] + sim if sim >= threshold)`；回溯优先对角线（达到阈值的配对优先成为 Modified 行），未匹配行按顺序先输出 Deleted 行、再 Added 行；**`m*n > MAX_PAIR_CELLS (10_000)` 时回退 Positional**（防止大块 O(mn) 卡 UI）。
- 每个 Modified 对计算 inline 高亮并回写到两侧 `DiffLine.highlights`（与 pairing 同时完成，保证 highlights 与行对一致）；增/删 filler 行无 highlights。

质量评估 fixture（`align.rs::positional_vs_similarity_pairing_quality` + 端到端 `lines.rs::end_to_end_similarity_pairing_beats_positional_on_inserted_line_block`）：

端到端 fixture：旧文件有 `fn old_one/two/three`，新文件在中间插入 `// inserted note` 并把三行改成 `fn new_one/two/three`。结果：
- **Similarity pairing** rows：`Context(1,1) → Added(None,2) → Modified(2,3) → Modified(3,4) → Modified(4,5) → Context(5,6)`；3 个 Modified 全部正确配对（old_one↔new_one 等），similarity > 0.5，每对都有 inline 高亮；`// inserted note` 作为单独右侧 filler。
- **Positional pairing** rows：`Context(1,1) → Modified(2,2) → Modified(3,3) → Modified(4,4) → Added(None,5) → Context(5,6)`；第一对变成 `fn old_one...` ↔ `// inserted note`（错误配对），全部错位。
- 在 block 级对照 fixture（6 old vs 7 new）：similarity 抓住 6/6 逻辑配对，positional 0/6；similarity 配对总相似度显著更高。统一视图 `unified_rows()` 两种 pairing 下完全一致（均来自同一 `hunk.lines`）。
- 测试 `side_by_side_alignment_and_unified_rows_end_to_end` 还验证了每个 row 的 `old_line/new_line` 与 cell `line_no` 一致、不同 kind 的 filler 约束、`unified_rows` 与 `hunk.lines` 一一对应、paired 行获得 inline highlights。

### 3.4 (d) 行内高亮（`similar 3.3.0`）

API 用法（`src/inline.rs`，已编译）：
```rust
use similar::{DiffOp, TextDiff};
let diff = match mode {
    InlineMode::Word     => TextDiff::configure().diff_unicode_words(old, new),
    InlineMode::Char     => TextDiff::configure().diff_chars(old, new),
    InlineMode::Grapheme => TextDiff::configure().diff_graphemes(old, new),
};
let similarity = diff.ratio(); // 0..=1
for op in diff.ops() {
    match op {
        DiffOp::Equal { old_index, new_index, len } => { /* 按 diff.old_slice(i)/new_slice(i) 字节长度推进偏移 */ }
        DiffOp::Delete { old_index, old_len, .. } => { /* 记录 old 字节区间 */ }
        DiffOp::Insert { new_index, new_len, .. } => { /* 记录 new 字节区间 */ }
        DiffOp::Replace { old_index, old_len, new_index, new_len } => { /* 两侧各记区间 */ }
    }
}
// token 字节长度：diff.old_slice(index).map(str::len) / diff.new_slice(index)
```
- 所有区间为 original `&str` 的 **UTF-8 byte range**，单调、不重叠、合并相邻区间；用 `debug_assert!(is_char_boundary)` 校验，测试进一步断言切片可安全索引。
- `similar` feature：`unicode` 提供 UAX #29 `split_word_bounds` 与 grapheme 切分；`inline` 提供 `iter_inline_changes`（本 spike 用底层 `diff_*` + ops 直接计算 ranges，未使用 `iter_inline_changes`）。
- 阈值：`InlineOptions { enabled, mode, min_similarity: 0.4 }`。`similarity < min_similarity` → `InlinePair { old_ranges: [], new_ranges: [], suppressed: true }`；disabled → suppressed 且空。`text_similarity` 同样使用 Unicode word ratio，供 pairing 使用。

实测相似度（默认 Word 模式，`min_similarity=0` 探测）：

| old → new | word ratio | char ratio | Word 模式高亮 |
|---|---|---|---|
| `let total = 0;` → `let total = 1;` | 0.875 | 0.929 | old `["0"]`, new `["1"]` |
| `let value = compute_total(items);` → `...items, limit);` | 0.880 | 0.904 | old `[]`, new `[", limit"]` |
| `fn process_items(total: usize)` → `fn process_totals(...)` | 0.889 | 0.885 | old `["process_items"]`, new `["process_totals"]`（char 模式：`["i","em"]` vs `["otal"]`，单词被切碎） |
| `这是旧的中文变量名` → `这是新的中文变量名` | 0.889 | 0.889 | old `["旧"]`, new `["新"]`（Word 与 Char 均精确单字） |
| `fn a() { return 1; }` → `completely unrelated sentence about lunch` | 0.348 | 0.262 | 默认阈值 0.4 → suppressed |
| `return x;` → `println!("done");` | 0.167 | 0.308 | 默认阈值 0.4 → suppressed |

测试（均通过）：
- `word_level_ascii_insertion`、`word_level_ascii_rename_highlights_identifier_only`、`word_level_cjk_highlights_single_ideograph`；
- `char_level_cjk_and_emoji_ranges_are_utf8_boundaries`：CJK 3 字节、4 字节 emoji `🚀`→`🛰`、肤色修饰 emoji `a👍🏽b`→`a👍🏻b`（char 模式只高亮修饰符或组合，byte range 合法；grapheme 模式整体 `👍🏽`→`👍🏻`）；
- `grapheme_mode_keeps_zwj_family_together`：`👨‍👩‍👧`→`👨‍👩‍👦` 整个 ZWJ 序列作为一个范围；
- `threshold_suppresses_very_different_lines`（默认 0.4 抑制完全无关行；接近行保留；阈值=0 或 disabled 行为正确）；
- `identical_lines_produce_no_ranges`、`text_similarity_handles_edges`。

性能（427 个 modified 行对，release，理想负载）：Word 0.642 ms（**1.50 µs/row**，664,902 rows/s）；Char 0.510 ms（1.20 µs/row）；Grapheme 0.667 ms（1.56 µs/row）。并发编译下约 3.3–4.7 µs/row。完整 100k 管线中 inline 增量约 65.20 − 57.67 = 7.5 ms（4525 modified pairs，平均 ~1.7 µs/row）。

### 3.5 (e) Unified 视图行

- `UnifiedRow { kind: DiffLineKind, old_line, new_line, line_index }` 由 `DiffHunk::unified_rows()` 直接从同一 `lines` 生成（顺序即 git unified 顺序：context / deleted block / added block）；`line_index` 指向 `hunk.lines` 的 `content` 与 `highlights`。
- 测试 `side_by_side_alignment_and_unified_rows_end_to_end`、`end_to_end_similarity_pairing_beats_positional...` 验证 unified 与 side-by-side 共用同一模型、pairing 改变不影响 unified rows、行号一一对应。

### 3.6 (f) syntect 5.3.0 语法高亮

**依赖配置（无 onig）**：`default-features = false`（默认会启用 `default-onig` 并拉 `onig` C 库），显式启用 `default-syntaxes` + `default-themes` + `regex-fancy` + `yaml-load`；`two-face = { default-features = false, features = ["syntect-fancy"] }`。`yaml-load` 用于运行时加载 `.sublime-syntax`，`plist-load` 未启用（5.3.0 的 `Cargo.toml.orig` 中仍存在 `plist-load`，但 sparse index 列出的 5.3.0 features 里没有该项；本 spike 不需要 .tmTheme 加载）。`SyntaxSet` **不是 `Clone`**；运行时添加语法需 `set.into_builder()` 重建（本 spike 用 `Option<SyntaxSet>` 暂存后替换）。

**语言矩阵实测**（`syntax.rs::default_and_two_face_language_matrix` 输出）：

| 扩展名 | Default（75 个 syntax） | TwoFace（221 个 syntax） |
|---|---|---|
| `rs` | Rust | Rust |
| `c` | C | C |
| `h` | **Objective-C**（默认集如此） | **Objective-C** |
| `cpp` / `hpp` | C++ | C++ |
| `cs` | C# | C# |
| `go` | Go | Go |
| `py` | Python | Python |
| `js` | JavaScript | JavaScript |
| `jsx` | ❌ | ❌ |
| `ts` | ❌ | **TypeScript** |
| `tsx` | ❌ | **TypeScriptReact** |
| `json` | JSON | JSON |
| `toml` | ❌ | **TOML** |
| `yaml` / `yml` | YAML | YAML |
| `md` / `markdown` | Markdown | Markdown |
| `txt` | Plain Text | Plain Text |
| `Dockerfile` | ❌ | **Dockerfile** |
| `sql` | SQL | SQL |
| `sh` | Bourne Again Shell (bash) | 同左 |
| `ps1` | ❌ | ❌（fancy 模式被 two-face 排除） |
| `java` | Java | Java |
| `rb` | Ruby | Ruby |

结论：**必须使用 two-face（或自定义语法）才能覆盖 TypeScript/TSX/TOML/Dockerfile**。默认集的 `.h` 映射到 Objective-C，如产品希望 `.h` 用 C 可在 `syntax_for_path` 中做覆盖。fancy 模式下 two-face 仍缺 PowerShell（其渲染依赖 onig 不支持的 regex 特性），JSX 无扩展名映射（可手动映射到 JavaScript 或添加语法）。扩展方式（均已单元测试）：
- YAML 字符串：`engine.add_syntax_yaml(yaml)` → `SyntaxDefinition::load_from_str(yaml, true, None)` → `set.into_builder()` → `builder.add(def)` → `build()`；
- 目录：`engine.add_syntaxes_from_folder(dir)` → `SyntaxSetBuilder::add_from_folder(dir, true)`（`yaml-load` feature；测试在 temp 目录写入 `FolderLang.sublime-syntax` 并成功按 `.fld` 匹配）。
- 其他方案：`two_face` 还提供 `two_face::theme::extra()`（`EmbeddedThemeName` 枚举，Nord/Dracula 等），本 spike 仅用 syntect 内置主题 `base16-ocean.dark`（其他内置主题名见 `ThemeSet::load_defaults()`：`base16-ocean.dark`、`base16-eighties.dark`、`base16-mocha.dark`、`base16-ocean.light`、`InspiredGitHub`、`Solarized (dark)`、`Solarized (light)`；不存在的主题名会返回列出可用名字的错误）。

**增量高亮 API（compile-verified，`src/syntax.rs`）**：

```rust
use syntect::easy::HighlightLines;
use syntect::highlighting::{HighlightState, Style, ThemeSet};
use syntect::parsing::{ParseState, SyntaxDefinition, SyntaxReference, SyntaxSet};

let syntax_set = two_face::syntax::extra_newlines(); // 或 SyntaxSet::load_defaults_newlines()
let themes = ThemeSet::load_defaults();
let theme = &themes.themes["base16-ocean.dark"];
let syntax = syntax_set.find_syntax_by_extension("rs").unwrap();

let mut hl = HighlightLines::new(syntax, theme);
let regions: Vec<(Style, &str)> = hl.highlight_line("fn main() {\n", &syntax_set)?;
// 保存/恢复状态（ParseState 与 HighlightState 均 derive Clone，可做检查点快照）：
let (highlight_state, parse_state): (HighlightState, ParseState) = hl.state();
let mut resumed = HighlightLines::from_state(theme, highlight_state.clone(), parse_state.clone());

// 运行时追加 .sublime-syntax：
let def = SyntaxDefinition::load_from_str(yaml, true, None)?;
let mut builder = syntax_set.into_builder(); // 消费 StyleSet/SyntaxSet，无 Clone
builder.add(def);
let new_set = builder.build();
```

`SyntaxEngine` 封装：
- `new(kind: SyntaxSetKind::{Default, TwoFace}, theme_name)` 加载 syntax set + `ThemeSet::load_defaults()`（Default 1.2–5.3 ms，TwoFace 1.2–5.3 ms）；
- `find_syntax_for_path(path)`：依次 `file_name` extension（兼容 `Dockerfile`/`Makefile`）→ extension → token → `Plain Text`；不读磁盘；
- `highlighter_for_path(path) -> LineHighlighter<'_>`；`LineHighlighter::highlight_line(content)` 内部追加 `'\n'`（`*_newlines` 语法集要求行带换行），把 `Vec<(Style, &str)>` 转成 `Vec<HighlightSpan { start, end, style: SyntaxStyle { foreground: 0xRRGGBBAA, font_style bits } }>`，裁剪掉末尾 `\n` 对应区域，合并相邻同色 span；保证 spans 连续覆盖 `0..content.len()` 且位于 char boundary（测试覆盖 CJK/emoji/空行/多行注释/字符串）。
- `LineHighlighter::into_state(self) -> (HighlightState, ParseState)` 与 `from_state(...)` 已测试增量续算与一次性整文件结果完全一致（含跨行 block comment 状态）；两者 `Clone`，可做每 N 行 checkpoint 快照。

**10k 行生成 Rust 文件增量高亮测量**（`bench-syntect.log`，独立进程）：

| 指标 | Default | TwoFace |
|---|---|---|
| syntax 数量 | 75 | 221 |
| 加载时间 | 1.20 ms（多次 1.2–5.3 ms） | 2.21 ms（多次 1.2–5.3 ms） |
| 输入 | 10,000 行 / 267.1 KiB | 同左 |
| 顺序高亮（含 parse state 跨行） | 805.03 ms → **12,422 lines/s**，80.5 µs/line | 859.75 ms → **11,631 lines/s**，86.0 µs/line |
| spans | 44,344（4.43 spans/line） | 44,344（相同） |
| 峰值内存（加载 engine + 保留 10k 行 spans 的 Vec） | RSS/peak **19.7 MiB**（基线 6.4 MiB） | RSS/peak **21.8 MiB** |

重复进程测量在机器并发编译时范围为 0.85–2.60 s（3.8k–12.4k lines/s），典型 0.8–1.7 s；结论是**纯 Rust fancy-regex 的 syntect 吞吐大约 6k–12k lines/s（~80–165 µs/line）**，10k 行单遍需要约 1 秒量级，100k 行不可一次性同步高亮。首次使用还有 lazy regex 编译开销（探测：仅前 100 行约 125 ms vs 1000 行 235 ms，后续稳态 130–250 µs/line；本次 bench 的中位 80–86 µs/line 是 warmup 后）。缓解设计：只高亮可视区及邻近行；按行保存 spans 缓存；在后台任务中沿文件推进并周期性保存 `(HighlightState, ParseState)` 检查点（二者 `Clone`），滚动/跳转时从最近检查点恢复；可取消任务；主题方面建议参考 gpui-kit `syntect_backend.rs` 的语义 scope 映射（`semantic_name`）或为深色/浅色主题各配一套颜色，而不是把 syntect 主题色直接硬编码进业务模型。若后续需要更高吞吐或结构能力，可评估 tree-sitter（Lenz 已采用 27 种 MIT grammar；gpui-kit component 也提供可选 tree-sitter feature），本 spike 未测其性能（见未验证项）。

### 3.7 (g) 解码、EOL、Binary 与往返保证

实现（`src/text.rs`）：
1. **UTF-32 BOM 判 binary**（`FF FE 00 00` / `00 00 FE FF`）。
2. **BOM 优先于 NUL binary 检查**：`Encoding::for_bom(bytes)` 识别 UTF-8 BOM（`EF BB BF`）、UTF-16LE（`FF FE`）、UTF-16BE（`FE FF`）；对 UTF-16 用 `decode_without_bom_handling_and_without_replacement` 严格解码（UTF-16 内容天然含 NUL，必须避免被 binary 启发式误判）。
3. **Binary 启发式**：`is_binary` = 前 8 KiB（`BINARY_SNIFF_BYTES = 8192`）出现 NUL；无 BOM 时返回 `DecodeResult::Binary`（`DiffFile.status = FileStatus::Binary`，无 hunks）。
4. **严格 UTF-8**：`std::str::from_utf8`；纯 ASCII 也走此路径，`encoding = Utf8, had_bom = false`。
5. **legacy 回退**：`chardetng` 对前 64 KiB 采样（`DETECT_SAMPLE_BYTES = 65536`，`Iso2022JpDetection::Deny`, `Utf8Detection::Deny`）；若猜测为 GBK/GB18030 用 `GB18030`（GBK 超集），否则用猜到的 encoding；**只有严格解码成功、且重新编码（无 `had_errors`、输出编码等于自身）与原始字节逐字节相等时才接受**；GB18030/GBK 映射为 `TextEncoding::Gb18030`，其他常见单字节/双字节映射为 `TextEncoding::Legacy(canonical name)`（如 `windows-1254`、`IBM866`、`windows-1250`），并 `fallback_used = true`。
6. **GB18030 严格回退**：再次尝试 `GB18030` 严格解码 + 反编码逐字节核对。
7. **ByteFallback 无损兜底**：每个字节 `b as char` 映射 U+0000..U+00FF，编码时反向 `char as u8`（遇到 > U+00FF 返回 `EncodeError::ByteFallbackOutOfRange`）；保证任意非 binary 字节串 100% 可逆（实际测试中非法字节多数被第 5 步的单字节 legacy 猜测接住，ByteFallback 是理论兜底，已单独测试其编码/错误路径）。
8. **编码**：UTF-8 / UTF-16LE / UTF-16BE 的 BOM 与 UTF-16 字节序由我们自己处理（**encoding_rs 不提供 UTF-16 编码器**：`UTF_16LE.output_encoding() == UTF_8`，`encode` 会返回 UTF-8 而不是 UTF-16）。GB18030 / Legacy 用 `encoding_rs::Encoding::encode`，若 `had_errors`（unencodable 字符）或输出编码不是原 encoding，返回 `EncodeError::Unencodable` 而不是静默写 HTML 数字实体；`TextEncoding::Legacy(name)` 找不到标签返回 `UnknownEncoding`。所有编码函数返回 `Result<Vec<u8>, EncodeError>`。
9. **EOL**：`detect_eol` 统计 CRLF / LF / CR 数量，输出 `EolStyle::{None, Lf, CrLf, Cr, Mixed}`、`trailing_newline`、三类计数；`dominant()` 返回最高频终止符（无则 `\n`）。`split_lines` 保留每行 `content / eol / raw`，空文本 0 行，尾终止符不产生空行。
10. **Round-trip 保证**：`DecodedText { text, encoding, had_bom, eol, fallback_used }`，`encode()` = `encode_text(&text, &encoding, had_bom)`；`encode_with_text(new_text)` 用于 Apply 后写回（保留编码/BOM；调用方按原行终止符保留 EOL）。测试 `utf8_with_and_without_bom_roundtrips`、`utf16_bom_roundtrips_and_is_not_binary`、`gb18030_and_gbk_fallback_roundtrip`、`invalid_bytes_never_lose_data`、`invalid_utf8_with_bom_is_lossless`、`apply_edit_preserves_bom_encoding_and_eol` 全部断言 `encode() == original bytes`。
    - 非法字节实际结果（`probe` 运行）：`b"valid ascii\n\xff\xfe invalid\n"` → `Legacy("windows-1254")`，文本 `"valid ascii\nÿş invalid\n"`，round-trip 成功；`b"\x81\x8d\x8f\x90\x9d\n"` → `Legacy("IBM866")` → `"БНПРЭ\n"`；`b"prefix\xc3\x28suffix\r\n"` → `Legacy("windows-1250")` → `"prefixĂ(suffix\r\n"`；均 `fallback_used = true`、无损。这提醒 UI 必须展示“编码为猜测/回退”的提示，并允许用户覆盖编码（后续可支持类似 git `working-tree-encoding` 的声明标签）。
    - `apply_edit_preserves_bom_encoding_and_eol` 验证：UTF-8 BOM + CRLF 文件改一行后仍含 BOM 且所有行保持 CRLF；GB18030 + CRLF 文件改一行后编码结果与 `GB18030.encode(new_text)` 完全一致。

性能（`bench-decode.log`，release；括号内为并发负载下的另一轮结果）：
| 样本 | 编码/结果 | 解码吞吐 | 重新编码吞吐 |
|---|---|---|---|
| 8.03 MiB 混合 UTF-8（ASCII RUST + CJK + emoji） | Utf8, fallback=false | 9.62 ms, **834 MiB/s**（386 MiB/s） | 1.38 ms, 5831 MiB/s |
| 1.47 MiB 中文 GB18030 + CRLF | Gb18030, fallback=true | 88.04 ms, **16.7 MiB/s**（7.7 MiB/s）——包含检测 + 严格解码 + 整文件反编码验证 | 80.81 ms, 18.2 MiB/s |
| 2.00 MiB UTF-16LE with BOM | Utf16Le, fallback=false | 3.19 ms, **627.7 MiB/s**（301 MiB/s） | 1.84 ms, 1086 MiB/s |

GB18030 回退慢的主要原因是“严格反编码验证”（`re-encode` 本身约 80.8 ms/1.47 MiB ≈ 9.5–18 MiB/s，encoding_rs 的 GB18030 编码器是瓶颈）；若未来需要更高吞吐，可只对样本/抽样验证并在 Apply 前完整验证，或缓存编码状态；本 spike 选择始终完整验证来保证无损。

### 3.8 (h) 稳定 Hunk ID

方案（`src/hunk_id.rs`，文档头注明 `review-workbench-hunk-v1`）：

```text
fingerprint = hex(SHA-256(
    "review-workbench-hunk-v1\0" || path || "\0old\0" || deleted_lines || "\0new\0" || added_lines
))[..32]                        // 16 字节 / 32 hex 字符
id = fingerprint                // 同文件内该 fingerprint 唯一
   | fingerprint + "#" + ordinal // 同文件出现多个相同 fingerprint 时，按文件顺序 1-based 编号
```

- 只哈希**被修改行**（Deleted 行的 content 逐一 + `\n`，Added 行的 content 逐一 + `\n`；行内容不会包含 `\n`，分隔明确）和文件 `path`；不包含行号、context、hunk header；因此**不相关修改（导致行号偏移或邻近 context 变化）不会改变未受影响 hunk 的 ID**。
- 测试（均通过）：`id_survives_unrelated_edits_and_line_shift`、`duplicate_hunks_get_ordinals_and_stay_stable`、`content_or_path_change_changes_id`、`context_lines_do_not_affect_fingerprint`、`hunk_ids_stable_across_unrelated_edit`（端到端 `diff_text`：文件头插入无关修改后，line 5 与 line 30 两个 hunk 的 ID 与修改前完全一致）。
- 已知边界：文件重命名会改变 path 从而改变 ID（若要跨 rename 保持，可把 ID 基于稳定文件 ID 或旧路径，并在 move 检测层重映射）；在同文件内、某个相同 hunk 之前新插入一个内容完全相同的 hunk 会导致后续 `#ordinal` 顺延；hunk 内任一 changed line 被编辑会改变 ID（这是预期：批注锚点需要 relocation 层，而不是依赖 hunk ID 不变）。SHA-256 截断到 128-bit，碰撞概率可忽略。

---

## 4. Release 性能测量汇总（`cargo run --release --bin bench`）

机器为共享环境，期间其他 investigator 在并行编译 GPUI spike；同一命令多次运行波动约 2–3×（下面给出一轮较安静的完整结果，并在括号注明重负载观测范围）。

### 4.1 行级 diff（`bench-line.log`）

| 场景 | 10k 行（451 changed，~4.5%，276/279 KiB） | 100k 行（4727 changed，~4.7%，2798/2821 KiB） |
|---|---|---|
| raw `gix-imara-diff` Histogram + `postprocess_lines`（`&str` 行 token） | **1.05 ms**（435 hunks） | **13.31 ms**（4508 hunks；重负载 40.31 ms） |
| raw `gix-imara-diff` Myers + indent | 1.40 ms（435 hunks） | 16.00 ms（4508 hunks；重负载 44.52 ms） |
| raw `imara-diff 0.2.0` Histogram + indent | 1.38 ms（435 hunks） | 16.86 ms（4508 hunks；重负载 39.34 ms） |
| 我们的 engine，无 inline（split+intern+diff+postprocess+context+similarity pairing+hunk id）exact | **5.32 ms**（328 hunks，3212 lines） | **57.67 ms**（3352 hunks，33423 lines；重负载 194.26 ms） |
| 同上，`ignore_whitespace = true` | 7.61 ms（**+42.9%**，328 hunks） | 80.68 ms（**+39.9%**，3352 hunks；重负载 256.47 ms） |
| 完整默认 options（Word inline + similarity pairing） | **6.23 ms**（2785 sbs rows，427 modified rows，641 行有 inline 命中） | **65.20 ms**（28898 sbs rows，4525 modified rows，6942 行有 inline 命中；重负载 190.36 ms） |
| 空白-only 压力（每行加尾随空格） | exact hunks=1 / ignore_whitespace hunks=0 | 同左 |

说明：10k/100k 行 raw hunk 数（435 / 4508）多于扩展 context 后的 hunk 数（328 / 3352），因为相邻修改在 `gap <= 6` 时合并。bench 进程峰值 109.3 MiB 是因为 benchmark 同时保留了 `file_exact`、`file_ws`、`file_full` 及 `bench_fn` warmup 结果（非单个 DiffFile 常驻内存）。

### 4.2 行内 diff（`bench-inline.log`，427 个 modified 行对）

| 模式 | 总耗时 | µs/row | rows/s | 文本吞吐 | 高亮行 / 抑制 / ranges |
|---|---|---|---|---|---|
| Word（`diff_unicode_words`） | 0.642 ms | **1.50** | 664,902 | 40.0 MiB/s | 427 / 0 / 641 |
| Char（`diff_chars`） | 0.510 ms | **1.20** | 836,599 | 50.4 MiB/s | 427 / 0 / 626 |
| Grapheme（`diff_graphemes`） | 0.667 ms | **1.56** | 640,468 | 38.5 MiB/s | 427 / 0 / 626 |

重负载一轮：Word 4.72 µs/row、Char 3.28、Grapheme 3.90。

### 4.3 syntect（`bench-syntect.log`）

见 §3.6 表格：Default 10k 行 805.03 ms（12,422 lines/s，80.5 µs/line），TwoFace 859.75 ms（11,631 lines/s，86.0 µs/line），44,344 spans；内存峰值 19.7 / 21.8 MiB；加载 1.20 / 2.21 ms。并发负载下范围 0.85–2.60 s。

### 4.4 解码/编码（`bench-decode.log`）

见 §3.7 表格：UTF-8 834 MiB/s（386–834），GB18030+verify 16.7 MiB/s（7.7–16.7），UTF-16LE 627.7 MiB/s（301–628）。

### 4.5 构建指标

- 首次 `cargo test --lib --no-run`（含全部依赖 dev 配置编译）：**33.40 s**；
- `cargo build --release --bin bench`（增量/依赖已在 target）：**10.18–12.37 s**；
- release `target/release/bench.exe` 大小：**4,815,872 bytes（4.59 MiB）**（同时嵌入 syntect 默认语法集与 two-face fancy 语法集 + 全部库）；release target 目录总计 166 MiB（所有依赖 rlib/调试产物）；
- 测试：**52 个单元测试通过**（`cargo test`，0.4–0.5 s，含 0 failed）；**1 个集成测试** `tests/git_parity.rs` 通过（17.2 s，因启动 148 次 git 子进程）；无编译 warning（`cargo build --all-targets` 无警告输出）；
- 代码规模：spike 约 4362 行 Rust（`src/*.rs` + `src/bin/bench.rs` + `tests/git_parity.rs`）；lib `#![forbid(unsafe_code)]`，unsafe 仅出现在 bench 中查询进程内存的 Win32 FFI。

---

## 5. API Notes（compile-verified 代码与建议公共类型）

### 5.1 建议的 `diff-engine` 公开模型（对应 spec §13，完整实现在 `spikes/diff-libs/src/model.rs`）

GUI 不接触任何 `imara_diff` / `gix_imara_diff` / `similar` / `syntect` 类型；上述 crate 只在引擎内部使用。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileStatus { Added, Deleted, Modified, Renamed, Copied, Binary }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffLineKind { Context, Deleted, Added }

/// UTF-8 byte range in DiffLine::content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InlineChange { pub start: u32, pub end: u32 }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,      // 1-based
    pub new_line: Option<u32>,      // 1-based
    pub content: String,            // 不含 EOL
    pub highlights: Vec<InlineChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SideBySideRowKind { Context, Modified, Deleted, Added }

#[derive(Debug, Clone, PartialEq)]
pub struct RowAlignment {           // 存入 DiffHunk::alignment
    pub kind: SideBySideRowKind,
    pub left: Option<usize>,        // index into DiffHunk::lines
    pub right: Option<usize>,       // index into DiffHunk::lines
    pub similarity: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SideBySideRow {
    pub kind: SideBySideRowKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub left: Option<SideBySideCell>,   // None = filler
    pub right: Option<SideBySideCell>,  // None = filler
    pub similarity: Option<f32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SideBySideCell { pub line_no: u32, pub line_index: usize }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedRow {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub line_index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffHunk {
    pub id: String,
    pub old_start: u32, pub old_count: u32,
    pub new_start: u32, pub new_count: u32,
    pub lines: Vec<DiffLine>,
    pub alignment: Vec<RowAlignment>, // 相对 spec §13 的新增字段（可 serde skip / 内部化）
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub hunks: Vec<DiffHunk>,
}

impl DiffHunk {
    pub fn header(&self) -> String;                       // "@@ -a,b +c,d @@"
    pub fn side_by_side_rows(&self) -> Vec<SideBySideRow>;
    pub fn unified_rows(&self) -> Vec<UnifiedRow>;
    pub fn line(&self, index: usize) -> &DiffLine;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffAlgorithm { Histogram, Myers }

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PairingHeuristic {
    Positional,
    Similarity { min_similarity: f32 }, // default 0.4
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineMode { Word, Char, Grapheme }

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineOptions {
    pub enabled: bool,
    pub mode: InlineMode,            // default Word
    pub min_similarity: f32,         // default 0.4
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffOptions {
    pub algorithm: DiffAlgorithm,    // default Histogram
    pub context_lines: u32,          // default 3
    pub indent_heuristic: bool,      // default true
    pub ignore_whitespace: bool,     // default false (git -w semantics)
    pub ignore_eol: bool,            // default false
    pub pairing: PairingHeuristic,   // default Similarity { min_similarity: 0.4 }
    pub inline: InlineOptions,       // default enabled + Word + 0.4
}
```

入口函数：
```rust
pub fn diff_text(path: &str, old_text: &str, new_text: &str, options: &DiffOptions) -> DiffFile;
pub fn diff_text_with_status(
    path: &str, old_path: Option<&str>, status: FileStatus,
    old_text: &str, new_text: &str, options: &DiffOptions,
) -> DiffFile;
pub fn diff_bytes(path: &str, old_bytes: &[u8], new_bytes: &[u8], options: &DiffOptions) -> DiffFile;
```
（`diff_bytes` 内部先 `decode_bytes`；任一侧 Binary → `FileStatus::Binary` 且无 hunks。Apply 场景建议由调用方先 decode 并持有 `DecodedText`，再 `diff_text_with_status`，最后用 `DecodedText::encode_with_text` 写回，保留 BOM/编码/EOL。重命名识别由 git backend 负责，通过 `old_path` + `FileStatus::Renamed` 传入。）

### 5.2 `similar 3.3.0` API 要点

- 版本/feature：`similar = { version = "3.3.0", features = ["inline", "unicode"] }`；MSRV 1.85，edition 2024；Apache-2.0。
- 常用配置：`TextDiff::configure().algorithm(similar::Algorithm::Patience)`（枚举含 `Myers`（默认）、`RawMyers`、`Patience`、`Lcs`、`Hunt`、`Histogram`）；3.3.0 新增 `TextDiffConfig::indent_heuristic(bool)`、`anchor(prefix)`、`EditScript`（用于行级 diff 的 moved/copied 检测，本 spike 未用）。
- token 化：`from_lines/from_words/from_chars/from_unicode_words/from_graphemes` 与 `TextDiffConfig::diff_lines/diff_words/diff_chars/diff_unicode_words/diff_graphemes`；`unicode` feature 才提供 UAX#29 `diff_unicode_words`/`diff_graphemes`（本 spike 依赖该 feature）。
- 访问：`diff.ops() -> &[DiffOp]`（`Equal/Delete/Insert/Replace` 带 token 索引与长度）、`diff.old_slice(i) -> Option<&T>`、`diff.new_slice(i)`、`diff.old_lookup()/new_lookup()`、`diff.ratio() -> f32`；`iter_changes(op)` / `iter_all_inline_changes_with_options(...)`（`InlineChangeOptions` 默认 Patience + Auto + min_ratio 0.5 + semantic_cleanup off）。
- 注意：`diff_chars` 按 Unicode scalar 切分；emoji ZWJ 序列可能被切到码点级（但仍是合法 UTF-8 range）；需要整 grapheme 时用 `diff_graphemes`。

### 5.3 `syntect 5.3.0` + `two-face 0.5.3` API 要点

- features 必须 `default-features = false` 避免 `onig`（默认 `default-onig`）。本 spike：`["default-syntaxes", "default-themes", "regex-fancy", "yaml-load"]`；`parsing`/`dump-load`/`dump-create` 被传递启用；若要加载 `.tmTheme` 可加 `plist-load`，需要更多 .sublime-syntax 用 `two-face` 的 `syntect-fancy`。
- `SyntaxSet::load_defaults_newlines()` / `load_defaults_nonewlines()`（newlines 模式是推荐且更准；`HighlightLines::highlight_line` 要传含 `\n` 的行）；`TwoFace` 用 `two_face::syntax::extra_newlines()`（与两版 syntect 5.3.0 类型统一）。
- `ThemeSet::load_defaults()` → `themes: HashMap<String, Theme>`；`HighlightLines::new(syntax, &theme)`；`highlight_line(line, &syntax_set) -> Result<Vec<(Style, &str)>, Error>`；`HighlightLines::state(self) -> (HighlightState, ParseState)`；`HighlightLines::from_state(theme, highlight_state, parse_state)`；`ParseState`/`HighlightState` 均 `Clone`（可做 checkpoint）。
- `Style { foreground: Color{r,g,b,a}, background, font_style: FontStyle }`；`FontStyle::{BOLD, ITALIC, UNDERLINE}`（bitflags，`.contains`）；我们的 `SyntaxStyle` 把前景打包为 `0xRRGGBBAA` + 3 个 bool bit。
- `SyntaxSet` 无 `Clone`；`SyntaxSet::into_builder()` 消费后 `SyntaxSetBuilder::add(SyntaxDefinition)` / `add_from_folder(folder, true)` / `build()`；`SyntaxDefinition::load_from_str(yaml, true, None)`（`yaml-load` feature）。
- 查找：`find_syntax_by_extension`、`find_syntax_by_name`、`find_syntax_by_token`（先扩展名后名字）、`find_syntax_by_first_line`、`find_syntax_by_path`、`find_syntax_plain_text`；`SyntaxSet::syntaxes()` 数量 Default 75 / TwoFace 221。`find_syntax_for_file` 会打开文件读首行，本 spike 为避免 IO 不用于内存文本，改用文件名/扩展名 + Plain Text 回退。
- `two_face::theme::extra()` 提供 `EmbeddedThemeName` 额外的 bat 主题（本 spike 未使用，但可用）。
- 版本统一风险：`gpui-component 1.0.0` 依赖 `two-face ^0.4.5` 与 `syntect ^5.3.0`；本 spike 用 `two-face 0.5.3`（0.x 不兼容 0.4.x），若产品 UI 启用 gpui-kit 的 syntect feature，同时 diff-engine 直接依赖 two-face 0.5.x 会导致两套 two-face（两份 ~935 KiB 语法 dump）进入二进制。建议：**diff-engine 用 two-face `0.4.5`（与 gpui-kit 对齐）或把 two-face 语法集加载放在 UI/需要扩展语言的一侧**；syntect 5.3.0 两边版本一致会统一，features 是并集。

### 5.4 `encoding_rs 0.8.44` + `chardetng 1.0.0` API 要点

```rust
use encoding_rs::{Encoding, GB18030, GBK, UTF_16BE, UTF_16LE, UTF_8};

let bom: Option<(&'static Encoding, usize)> = Encoding::for_bom(bytes);
let strict: Option<std::borrow::Cow<'_, str>> = UTF_8
    .decode_without_bom_handling_and_without_replacement(rest);

let mut det = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
det.feed(sample, true);
let guess: &'static Encoding = det.guess(None, chardetng::Utf8Detection::Deny);

let decoded: Option<Cow<'_, str>> = guess.decode_without_bom_handling_and_without_replacement(bytes);
let (encoded, used, had_errors): (Cow<'_, [u8]>, &'static Encoding, bool) = GB18030.encode(text);
// UTF-16LE/BE: 没有编码器（output_encoding() == UTF_8），需手动 encode_utf16 + BOM
```
- `Encoding::for_label` / `for_label_no_replacement` 可按声明标签查找（后续支持 git `working-tree-encoding`）。
- `GBK` 是独立 encoding 常量，但按 WHATWG 规范其解码器与 GB18030 兼容；本 spike 统一用 `GB18030` 并在反编码验证失败时回退。
- `EncodingDetector::feed` 建议按 Lenz/gpui 经验只喂前 64 KiB（全文件喂会在大文件上耗时数秒，Lenz `encoding.rs` 注释）。
- `sha2 0.11.3`：`use sha2::{Digest, Sha256}; let mut h = Sha256::new(); h.update(...); let digest = h.finalize();`（`digest[..16]` 取 16 字节）。

---

## 6. 复用评估与许可证义务（reuse_assessment）

| 方式 | 对象 | 说明 / 义务 |
|---|---|---|
| **直接依赖** | `gix-imara-diff 0.3.4`（Apache-2.0） | 行级 diff 唯一依赖；静态链接分发需随附 Apache-2.0 许可证文本（crate 无 NOTICE 文件；如修改源码需声明改动）。不暴露其类型。 |
| **直接依赖** | `similar 3.3.0`（Apache-2.0） | 行内 diff；随附 Apache-2.0 文本。 |
| **直接依赖** | `syntect 5.3.0`（MIT） | 随附 MIT 版权与许可文本；禁用 onig 避免 C 依赖。 |
| **直接依赖（需对齐版本）** | `two-face`（MIT OR Apache-2.0） | 选 MIT 或 Apache 任一；建议用与 gpui-kit 相同的 0.4.5 或只在需要额外语言时启用，避免重复语法集。 |
| **直接依赖** | `encoding_rs 0.8.44`（(Apache-2.0 OR MIT) AND BSD-3-Clause）、`chardetng 1.0.0`（Apache-2.0 OR MIT）、`sha2`/`unicode-segmentation`（MIT OR Apache-2.0）、`fancy-regex`（MIT） | Apache/MIT/BSD 文本需进入 About/Third-Party Licenses；`encoding_rs` 的 BSD-3-Clause 针对 WHATWG 索引数据，需保留其版权声明。 |
| **迁移/复用代码** | 本 spike 的 `model.rs / text.rs / lines.rs / align.rs / inline.rs / hunk_id.rs / syntax.rs` | 可直接移入 `crates/diff-engine`；`compat.rs` 与 `testgen.rs` 留在 spike 或 dev-only；需补 Apply 写回/冲突检测与懒加载/大文件降级。 |
| **参考（不直接复制）** | Lenz `crates/engine`（Apache-2.0，移植自 IntelliJ IDEA；根仓库其他 crate MIT） | 其 ByLine/ByWord/ByChar、标点匹配、空白修正、3-way merge 质量高于本 spike 的 simple LCS 行内 diff；若移植/改写其代码，必须保留 Apache-2.0 与 JetBrains/Lenz 版权归属并附许可证；`crates/content` 的 encoding 策略（lossy U+FFFD、declared label、hides_ascii 警告、8000-byte binary）与 tree-sitter 高亮可作产品增强参考。 |
| **参考（不直接复制）** | diffie-rs（MIT） | 目前依赖 `git` CLI 产出 patch（非 imara）；其数据模型/评审流程可参考，不建议照搬 git CLI 后端。 |
| **参考 / UI 层复用** | gpui-kit（Apache-2.0） | component 的 syntect 后端为 `pub(crate)` 且与 GPUI 类型耦合；可参考其 `two-face::syntax::extra_newlines()` + 语义 scope→主题名映射（`semantic_name`）。diff-engine 自身保持无 GPUI 依赖；UI 层若启用 gpui-kit `syntect` feature 需注意 two-face 版本统一（0.4.5 vs 0.5.3）。 |
| **不依赖** | onig / oniguruma、tree-sitter（本阶段） | 纯 Rust 约束下不使用 onig；tree-sitter 作为后续性能/结构高亮备选，不在本 spike 依赖。 |

---

## 7. 风险、限制与未验证项

### 风险与缓解

| 风险 | 级别 | 缓解 |
|---|---|---|
| syntect + fancy-regex 纯 Rust 吞吐低（~80–165 µs/line；10k 行 0.8–1.7 s，共享负载 2.6 s+），100k 行全量高亮需 10s 级 | 高 | 只对可视区域及邻域高亮；按行缓存 spans；后台增量任务可取消；周期性保存 `(HighlightState, ParseState)` 检查点（均 Clone）；启动后预热（首次 regex 编译）；后续在独占机器上 benchmark tree-sitter 方案（Lenz/gpui-kit 已用） |
| `two-face` 0.5.3 与 `gpui-component 1.0.0` 所需 `^0.4.5` 不兼容，可能产生两份语法 dump / 二进制膨胀 | 中 | diff-engine 改用 `two-face 0.4.5`（先验证 TS/TOML 覆盖），或把 two-face 仅放在 UI 层；syntect 固定 5.3.0 统一 |
| GB18030 回退全量反编码验证导致解码仅 7.7–16.7 MiB/s；非法字节会被 chardetng 猜成 windows-1254/IBM866 等，显示为乱码但字节无损 | 中 | 保留无损保证；UI 显示 fallback/猜测编码徽标并允许手动覆盖；可改为抽样验证 + Apply 前全量验证、缓存编码或流式；后续支持声明编码标签/`hides_ascii` 警告（参考 Lenz） |
| 行内 Char 模式切碎英文单词；simple ops 没有 similar 的 semantic cleanup / Lenz 的标点/空白修正，极端重排不如 IntelliJ | 中 | 默认 Word（UAX #29）已覆盖 CJK 与标识符；阈值 0.4；后续可评估移植 Lenz 的 ByWord/ByChar（Apache-2.0 归属）或类似语义修正 |
| Pairing similarity DP 为 O(m·n) 且含 `text_similarity`，超过 10,000 cell 回退 positional；超大替换块可能错配 | 中 | 已设 `MAX_PAIR_CELLS = 10_000`；可改用 banded DP / 预计算 word hash / 对大块按行号启发式回退 |
| 100k 行引擎耗时受共享机器影响（实测 65 ms–194 ms）；当前 eager 计算所有 hunk inline 与 pairing | 中 | 独占机器复测；UI 可按 hunk 懒计算 inline；保留 raw core 13–40 ms 作为基线 |
| CR-only 文件行为与 git 不同；`ignore_eol` 忽略缺失末尾换行与 git `--ignore-cr-at-eol` 对齐但需在 UI 明示；context 行显示旧侧原文 | 低 | 文档化；UI 提供“显示空白/EOL 差异”选项；未来可增加 ignored-change 展示（参考 Lenz） |
| Hunk ID 在路径重命名、在相同 hunk 前插入相同内容、或 hunk 内容被编辑时变化 | 低 | 预期内；批注系统仍需独立 relocation（§5.5 锚点重定位），不要只依赖 hunk ID |
| 大文件极端 token 数：gix-imara-diff 内部断言 `< i32::MAX` tokens；未做大文件降级/分块上限 | 低 | 在 diff-engine 入口按文件大小/行数降级（如省略 inline、懒加载 hunk、虚拟化）；捕获/前置校验超大文件 |
| syntect 返回固定主题 RGB，与应用深色/浅色主题、字体/DPI 可能不一致 | 低-中 | 把 scope 映射为语义高亮名（gpui-kit `semantic_name` 模式）或为产品主题配置两套配色；UI 只消费 `SyntaxStyle`/主题 token |
| 机器并发编译导致 benchmark 数值波动 2–3× | 低 | 本报告给出多点范围；CI 性能门禁应在独占 runner 上运行 `bench` |

### 未验证 / 假设项（未当作已验证）

- 未在独占 CPU 上做 benchmark（所有时间为 wall-clock，期间其他 investigator 并行构建引起的波动已观察到）；未做 CPU profiling（`perf`/ETW）。
- 未测试 oniguruma 版本的 syntect 作为对比（任务要求纯 Rust 无 C 依赖，故未启用 `default-onig`；无法给出 onig vs fancy 的实测倍率）。
- 未测试 tree-sitter 高亮吞吐/内存；Lenz/gpui-kit 使用 tree-sitter 的事实来自源码阅读，不是本 spike 运行结果。
- 未验证 `two-face 0.4.5` 的语言矩阵与新 API 完全一致（本 spike 用 0.5.3+bat-0.27.0）；仅根据 registry 元数据确认 gpui-component 1.0.0 依赖 `^0.4.5`。
- 未在超大真实仓库/真实文件（含畸形 UTF-8、超长行、生成代码）上测；fixture 为合成 Rust-like 文件与随机文档。
- 未实现/测试完整 Apply 写入事务、外部修改冲突检测、原子替换；仅验证了编码/BOM/EOL 往返与内存中 replace-line 后的字节一致性。
- 未验证 `syntect` 在非英文/复杂嵌套语法（如 TypeScript 大型文件）下的吞吐；语言覆盖矩阵已验证，但吞吐只测了 Rust 10k 样例。
- `git` parity 测试依赖本机 git 2.56（Windows）；无 git 时会跳过并打印提示。
- 未实现“重命名识别”的算法（模型支持 `old_path` / `FileStatus::Renamed`，识别应由 gix backend 提供）。
- `LineHighlighter` 只提供 `into_state(self)` 消耗式取状态；检查点快照模式（`into_state` 后 clone 再 `from_state`）已在单元测试中验证状态可 Clone（源码 `#[derive(Clone)]`）并续算一致，但未封装成独立 API。

---

## 8. 产物（Artifacts）

- 报告：`e:\codex_ws\ai-diff-rs\docs\research\05-diff-highlight-libs.md`
- Spike 工程：`e:\codex_ws\ai-diff-rs\spikes\diff-libs`
  - `Cargo.toml`, `Cargo.lock`, `.gitignore`
  - `src/lib.rs`, `src/model.rs`, `src/text.rs`, `src/lines.rs`, `src/align.rs`, `src/inline.rs`, `src/hunk_id.rs`, `src/syntax.rs`, `src/compat.rs`, `src/testgen.rs`, `src/bin/bench.rs`
  - `tests/git_parity.rs`
  - 日志：`bench-line.log`, `bench-inline.log`, `bench-decode.log`, `bench-syntect.log`, `git-parity.log`, `compat-syntax-probe.log`
- 运行命令：
  - `cargo test`（52 unit + 1 integration；含 git parity）
  - `cargo run --release --bin bench`（或 `-- --phase line|inline|decode|syntect`）
  - `cargo test --lib -- --nocapture deterministic_random_agreement_mostly_holds documented_myers_divergence_matches_git_on_gix_side default_and_two_face_language_matrix`
  - `cargo test --test git_parity -- --nocapture`
