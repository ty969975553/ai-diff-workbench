# Topic F：gix 0.91、Snapshot Store、SQLite、C 工具链与 Windows 文件语义

- 日期：2026-12-15
- 机器：Windows 11 Enterprise，i7-10700（16 线程），32 GB RAM
- 工具链：`rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1 (3acc79c0c 2026-11-05)`，host `x86_64-pc-windows-msvc`；git 2.56.1.windows.1；Python 3.11.9
- Spike：`E:\codex_ws\ai-diff-rs\spikes\git-store`（独立 Cargo 工程，`[workspace]` 为空）
- C 工具链探针：`E:\codex_ws\ai-diff-rs\spikes\git-store\toolchain-probe`
- 证据日志：`env-info.txt`、`test-run-detail.log`、`build-clean-*.log` 均位于 spike 根目录

## 0. 结论摘要

1. **C 工具链可用，无需 vcvars**。在普通 shell（`VCINSTALLDIR`、`VCToolsVersion`、`WindowsSdkDir`、`LIB`、`INCLUDE` 全为空）中，`cargo build` 成功编译并链接了 `rusqlite 0.44.0`（`bundled`，运行时 SQLite **3.55.0**）以及 `tree-sitter 0.27.3`、`tree-sitter-rust 0.24.2`、`tree-sitter-c 0.24.2`。`cc 1.14.0` / `find-msvc-tools 0.1.18` 自动发现 VS 2026；本机有两个 VS 2026 实例（Insiders 18.13.12412.241 与 Community 18.12.12430.235），默认选中了版本号更高的 **Insiders**，并使用其唯一注册的 v142 工具集 **MSVC 14.29.30133 → cl.exe 19.29.30159** + Windows SDK **10.0.18362.0**。通过环境变量 `VCToolsVersion=14.52.37025` 可显式切换到 Community 的 **MSVC 14.52.37025 → cl.exe 19.52.37029**（编译器探测已验证，未做整包重建）。tree-sitter 语法 crate 的 C 代码编译与解析均通过，**tree-sitter 路线可行**。
2. **gix 0.91.0 极简特性集可用**：`default-features = false, features = ["sha1", "worktree-mutation"]` 即可覆盖本 spike 的全部需求（`worktree-mutation` 传递启用 `status`、`dirwalk`、`attributes`、`excludes`、`gix-filter`、`index`；如产品不使用 `add_worktree`，可去掉 `worktree-mutation`，改显式启用 `status`/`attributes`）。2a–2e 全部实现并通过集成测试：
   - HEAD（attached / detached / unborn）、递归 tree walk（blob / executable / symlink / submodule 四种 mode，与 `git ls-tree -r -z` 逐项一致）。
   - index stage 0–3 与 intent-to-add / skip-worktree / assume-unchanged flag。
   - status（staged / unstaged / type change / rename / untracked / `.gitignore`）与 `git status --porcelain=v2 -z -uall` 规范化后**逐项完全一致**（13 条记录）。
   - `core.autocrlf=true` 与 `.gitattributes "* text=auto eol=crlf"` 两种换行策略下，blob→worktree、worktree→git 转换结果与 git checkout 文件字节一致；worktree 文件的 blob id 与 `git hash-object`、`HEAD:path` 完全相等。
3. **Snapshot Store**：在 app data 目录创建私有 bare 仓库、`objects/info/alternates` 指向用户 `.git/objects` 的方案可行；在 gix 打开/读取/计算 status/创建 BaseSnapshot 全过程中，用户 `.git` **零改动**（33 个文件的路径、内容 SHA-1、大小、mtime 全部一致）。但实测发现两个陷阱并以测试证明：
   - `repo.write_blob()` / `write_object()` 在对象已存在于 alternate 时会**跳过写入**（`exists_without_refresh()` 包含 alternate）；必须用 `repo.objects.write_buf(kind, bytes)` 强制写入私有 objects，否则私有仓库并不真正拥有对象。
   - 用户执行 `git reset --hard` + `git reflog expire --all` + `git gc --prune=now` 后，alternates 方案读取被清理的 commit/blob 全部失败（`An object with id ... could not be found`）；独立复制对象（测试中复制 9 个对象，移除 alternates）后即使删除/清理用户对象也完全可读。**建议产品采用完全独立的私有对象库（无 alternates）**，见第 4、10 节。
4. **Version materialization**：将 Version tree 手工展开为普通目录（无 `.git`），外部 AI 修改后扫描目录、对比 tree、写入新 blob/tree/commit 的闭环通过；生成的 commit 可被 git CLI 读取（有 alternates 时）。symlink/submodule 的物化只是最小兼容实现，生产需专门设计（见风险）。
5. **`git worktree add`**：gix 0.91 在 `worktree-mutation` 下**确实提供** `Repository::add_worktree(destination, Head::Detached(oid), progress, &AtomicBool)`。但它会在用户 `.git/worktrees/<name>/` 写入 `HEAD`、`commondir`、`gitdir`、`index`、`logs/HEAD`（git CLI 还写 `ORIG_HEAD`），且共享用户对象库。虽然未修改主工作区文件与 `.git/config`，但属于对用户仓库管理目录的写入，**不建议用用户仓库的 linked worktree 承载 Version**；应使用私有 SnapshotStore + 普通目录（或私有仓库自己的 linked worktree）。
6. **Windows 文件语义**：`std::fs::rename`（Windows 上为替换式重命名，行为与 `MoveFileExW` + `MOVEFILE_REPLACE_EXISTING` 一致）可原子替换已存在目标；**保留源文件的只读属性、ACL、时间戳**，不继承目标属性。替换只读目标、或目标被其他进程以“无 `FILE_SHARE_DELETE`”方式打开时，均返回 `PermissionDenied (os error 5)`。408 字符长路径在本机（`LongPathsEnabled=1`）普通路径直接成功，`\\?\` 前缀也成功。NTFS 不区分大小写：仅大小写不同的重命名成功并更新目录项大小写；将文件重命名为与现有文件仅大小写不同的名字会**静默替换**原文件。基于 `temp 同目录 → flush/fsync → backup → journal → rename` 的多文件 Apply 事务（含 undo、冲突检查、大小写冲突检查、中途失败回滚）已实现并通过测试；注意 rename 替换会让目标文件获得临时文件继承的 ACL/时间戳，生产必须在 rename 前复制目标 ACL/属性/时间戳（或使用 `ReplaceFileW` 并单独验证）。
7. **SQLite**：`rusqlite 0.44.0` + `libsqlite3-sys 0.41.0`（bundled SQLite 3.55.0）工作正常；WAL、`busy_timeout=5000`、`foreign_keys=ON`、`PRAGMA user_version` 迁移、事务提交/回滚/外键级联全部验证通过。
8. **干净编译耗时**（默认 dev profile，含 debuginfo；测量时其他 spike 也在并行编译，存在 CPU 争用）：
   - gix 0.91 仅特性 `["sha1","worktree-mutation"]`：wall **60 s**（cargo `Finished in 1m 00s`），118 个 crate，target 525 MB。
   - rusqlite 0.44 bundled 仅 sqlite：wall **26 s**（25.49 s），15 个 crate，target 52 MB。
   - 两者 + fs_tx 全量：wall **83 s**（1m 22s），128 个 crate，target 590 MB（早先一次显式含 `basic,status,attributes` 的测量为 49.12 s）。
   - toolchain-probe 干净构建（rusqlite bundled + tree-sitter core + rust/c grammar，`opt-level=1`）：**42.34 s**，32 个包；`libsqlite3-sys` 单独重建 30 s。
9. 19 个集成测试全部通过（`cargo test`，详见 `test-run-detail.log`）。

---

## 1. 环境与验证方法

```text
$ rustc --version
rustc 1.100.1 (20ddd0171 2026-11-25)
$ cargo --version
cargo 1.100.1 (3acc79c0c 2026-11-05)
$ git --version
git version 2.56.1.windows.1
```

Vitual Studio 安装（`vswhere -all -prerelease -products * -format json`）：

| 实例 | 版本 | MSVC toolsets |
|---|---|---|
| `C:\Program Files\Microsoft Visual Studio\18\Insiders` | 18.13.12412.241 | 14.29.30133、14.52.37025；**缺少** `VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt`，只有 `.v142.default.txt = 14.29.30133` |
| `C:\Program Files\Microsoft Visual Studio\18\Community` | 18.12.12430.235 | 14.29.30133、14.52.37025；`Microsoft.VCToolsVersion.default.txt = 14.52.37025` |

Windows SDK：仅 `10.0.18362.0` 等旧版（`C:\Program Files (x86)\Windows Kits\10\bin\10.0.18362.0\x64`）。`LongPathsEnabled=1`。

测试夹具采用 `git` CLI 创建，但通过 `GIT_CONFIG_GLOBAL=NUL`、`GIT_CONFIG_NOSYSTEM=1` 隔离开发者全局配置（gix 也会读取这两个环境变量，已在 `tests/common/mod.rs` 验证）。所有测试命令：

```powershell
cd E:\codex_ws\ai-diff-rs\spikes\git-store
cargo test -- --nocapture --test-threads=1
```

---

## 2. C 工具链与 tree-sitter（任务 1）

### 2.1 干净构建结果（普通 shell，无 vcvars）

`toolchain-probe/Cargo.toml`：

```toml
[workspace]

[dependencies]
rusqlite = { version = "=0.44.0", features = ["bundled"] }
tree-sitter = "0.27.3"
tree-sitter-rust = "0.24.2"
tree-sitter-c = "0.24.2"
cc = "1.14"   # 仅用于 find_cc 探测实际选中的编译器

[profile.dev]
opt-level = 1
```

命令与结果（`toolchain-probe/build-plain.log`）：

```text
$ cd E:\codex_ws\ai-diff-rs\spikes\git-store\toolchain-probe
$ cargo build
...
   Compiling libsqlite3-sys v0.41.0
   Compiling tree-sitter-rust v0.24.2
   Compiling tree-sitter-c v0.24.2
   Compiling tree-sitter v0.27.3
   Compiling rusqlite v0.44.0
   Compiling toolchain-probe v0.1.0
    Finished `dev` profile [optimized + debuginfo] target(s) in 42.34s
EXIT=0 ELAPSED_SECONDS=43
```

构建脚本日志（`target/debug/build/libsqlite3-sys/*/run/stdout`）显示所有 MSVC 相关环境变量均为 `None`：

```text
VCINSTALLDIR = None
VCToolsVersion = None
WindowsSdkDir = None
WindowsSDKVersion = None
LIB = None
INCLUDE = None (后续 rerun-if-env-changed 记录)
```

`cargo clean -p libsqlite3-sys && cargo build -vv` 重建 `libsqlite3-sys` 单独耗时 **30 s**（EXIT=0）。

运行探针（`toolchain-probe/target/debug/toolchain-probe.exe`）：

```text
sqlite_version=3.55.0 value=hi
rust root=source_file children=1
c root=translation_unit children=1
```

### 2.2 cc-rs 实际发现了哪个 MSVC

`cc::Build::new().try_get_compiler()` 在普通 shell 下输出（`toolchain-probe/src/bin/find_cc.rs`，`env-info.txt`）：

```text
cc_path=C:\Program Files\Microsoft Visual Studio\18\Insiders\VC\Tools\MSVC\14.29.30133\bin\HostX64\x64\cl.exe
env INCLUDE=C:\Program Files\Microsoft Visual Studio\18\Insiders\VC\Tools\MSVC\14.29.30133\include;
  C:\Program Files (x86)\Windows Kits\10\include\10.0.18362.0\ucrt;
  ...\10.0.18362.0\um;...\cppwinrt;...\winrt;...\shared;
env LIB=C:\Program Files\Microsoft Visual Studio\18\Insiders\VC\Tools\MSVC\14.29.30133\lib\x64;
  C:\Program Files (x86)\Windows Kits\10\lib\10.0.18362.0\ucrt\x64;
  ...\10.0.18362.0\um\x64;
```

- `cl.exe` 版本：`用于 x64 的 Microsoft (R) C/C++ 优化编译器 19.29.30159 版`。
- 选择原因：`cc 1.14.0` 使用 `find-msvc-tools 0.1.18`。`find_tools.rs` 在未设置 `VCToolsVersion` 时优先读 `VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt`；Insiders 实例缺少该文件，于是按字典序扫描 `Microsoft.VCToolsVersion.v*.default.txt`，只有 v142（14.29）可选。VS 实例按安装版本排序取最高（18.13 > 18.12），因此选中 Insiders。
- 显式指定工具集（已验证仅编译器选择，未重编全部）：

```text
$ VCToolsVersion=14.52.37025 cargo run --quiet --bin find_cc
cc_path=C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC\14.52.37025\bin\HostX64\x64\cl.exe
```

对应 `cl.exe` 版本：`Microsoft (R) C/C++ Optimizing Compiler Version 19.52.37029 for x64`。

### 2.3 结论与失败时的修复手段

- 本机普通 shell 直接 `cargo build` 即成功，**不需要任何 vcvars / 额外配置**（rusqlite bundled、tree-sitter 语法 crate 均通过）。
- 若在别的机器/CI 上 cc-rs 找不到 MSVC，按优先级可用的修复（本机未触发，仅作为预案）：
  1. 安装 VS 2022/2026 Build Tools，勾选 “使用 C++ 的桌面开发”（MSVC x64/x86 + Windows SDK），`vswhere.exe` 可发现即可。
  2. 从 “x64 Native Tools Command Prompt for VS” 启动（设置 `VCINSTALLDIR`、`INCLUDE`、`LIB`，`find-msvc-tools` 会优先使用 PATH/VCINSTALLDIR 中的 cl.exe）。
  3. 设置 `VCToolsVersion=<version>` 指定工具集；或设置 `CC=<cl.exe 完整路径>` / `AR=lib.exe`。
  4. 注意本机有两个安装实例时，`find-msvc-tools` 选版本号最高者，可能不是你以为的 Community/14.52；若需要 14.52，显式 `VCToolsVersion=14.52.37025` 已实测可行。
- tree-sitter 版本与兼容：`tree-sitter 0.27.3`（MIT，MSRV 1.90），`tree-sitter-rust 0.24.2`、`tree-sitter-c 0.24.2`（均 MIT，依赖 `tree-sitter-language 0.1.9` 的 `LanguageFn`，因此不要求语法 crate 与 core 小版本完全一致）。`parser.set_language(&tree_sitter_rust::LANGUAGE.into())` 与 C 语法均成功解析，输出 `source_file` / `translation_unit`。**结论：tree-sitter 路线可行**；其 C 编译成本已包含在上述 42 s 全量构建内。后续若使用更多语法（TS/JSON/TOML 等），每个语法 crate 都会编译一份 `parser.c`（大语法如 TypeScript 会显著增加编译时间与体积），应在后续阶段单独评估。

---

## 3. gix 0.91 能力验证（任务 2a–2e）

### 3.1 特性集

最终 `spikes/git-store/Cargo.toml`：

```toml
[dependencies]
gix = { version = "=0.91.0", default-features = false, features = [
    "sha1",
    "worktree-mutation",
], optional = true }
rusqlite = { version = "=0.44.0", features = ["bundled"], optional = true }
```

`cargo tree --no-default-features --features gix -e features --depth 1` 确认只启用了 `gix feature "sha1"` 与 `gix feature "worktree-mutation"`。根据 `gix-0.91.0/Cargo.toml`：

- `worktree-mutation = ["status", "dep:gix-worktree-state", "gix-worktree/add", "gix-worktree/remove"]`
- `status = ["gix-status", "dirwalk", "index", "blob-diff", "gix-diff/index"]`
- `dirwalk = ["dep:gix-dir", "attributes", "excludes"]`
- `attributes = ["excludes", "dep:gix-filter", "dep:gix-pathspec", "dep:gix-attributes", "dep:gix-submodule", "gix-worktree?/attributes", "command"]`

因此本 spike 需要的 `filter_pipeline`、`status`、tree/index/odb 都包含在内；**没有启用** `parallel`、`revision`、网络/credentials 等。若产品不用 linked worktree，可改为 `features = ["sha1", "status", "attributes"]`（本报告未单独测量该组合的耗时；`worktree-mutation` 只额外引入 `gix-worktree-state` 等少量 crate）。

### 3.2 2a：打开/发现/HEAD

测试：`tests/gix_basics.rs:12 head_attached_detached_unborn`（通过）。

已验证事实：

- `gix::open(canonical_path)` 打开工作区根目录或 `.git` 均可；`gix::discover(sub_dir)` 向上查找。
- **路径前缀差异（注意）**：用 `std::fs::canonicalize` 后的路径调用 `gix::open`，`repo.git_dir()` 返回带 `\\?\` 前缀的 verbatim 路径；`gix::discover(canonical_subdir)` 返回不带该前缀的路径。比较/持久化路径时应统一规范化（测试中归一化后相等）。
- attached：`repo.head()?.referent_name()` 得到 `refs/heads/main`；`repo.head_commit()?.id()` 等于 `git rev-parse HEAD`；`commit.tree_id()` 等于 `git rev-parse HEAD^{tree}`。
- detached（`git checkout --detach HEAD`）：`head.is_detached() == true`，`referent_name() == None`，`head_commit()` 正常返回。
- unborn（新建仓库）：`repo.head()?.is_unborn() == true`，`referent_name()` 为 `refs/heads/main`；`repo.head_commit()` 返回 `Err`；`repo.head_tree_id_or_empty()?` 返回空 tree `4b825dc642cb6eb9a060e54bf8d69288fbee4904`（`ObjectId::empty_tree(repo.object_hash())`）。

编译通过的片段：

```rust
let head = repo.head()?;
if head.is_unborn() {
    let branch = head.referent_name().map(|n| n.to_string());
    // 空 tree = repo.head_tree_id_or_empty()?.detach()
} else {
    let commit = repo.head_commit()?;
    let commit_id = commit.id().detach();
    let tree_id = commit.tree_id()?.detach();
    let detached = head.is_detached();
    let branch = head.referent_name().map(|n| n.to_string());
}
```

### 3.3 2b：递归 tree walk 与 blob 读取

测试：`tests/gix_basics.rs:70 tree_walk_modes_and_blobs`（通过）。

夹具通过 `git update-index --add --cacheinfo <mode>,<oid>,<path>` 注入 100755、120000、160000 条目后提交，`walk_tree` 遍历 `tree.iter()` 并按 `entry.mode().value()` / `entry.kind()` / `entry.oid()` 输出：

| path | mode（十进制/八进制） | `entry.kind()` | 说明 |
|---|---|---|---|
| `plain.txt` | 33188 / 0100644 | `Blob` | 普通文件 |
| `dir/nested.txt` | 33188 / 0100644 | `Blob` | 递归子目录 |
| `script.sh` | 33261 / 0100755 | `BlobExecutable` | 可执行 |
| `link.txt` | 40960 / 0120000 | `Link` | symlink（blob 内容为 link target 字节） |
| `submod` | 57344 / 0160000 | `Commit` | gitlink / submodule |

- 输出集合与 `git ls-tree -r -z HEAD` 逐条比较完全一致（mode 6 位八进制、`blob`/`commit`、oid、path）。
- `read_blob`：`repo.find_blob(oid)?.data.clone()` 返回原始 blob 字节（symlink 为 target 字节，可执行文件为脚本字节）。
- 遍历 `tree.iter()` 得到 `EntryRef`，`kind() == EntryKind::Tree` 时用 `entry.oid().to_owned()` 递归；注意 `EntryRef::mode()` 返回 `EntryMode`，`value()` 为 `u16`。

```rust
let tree = repo.find_tree(tree_id)?;
for entry in tree.iter() {
    let entry = entry?;
    match entry.kind() {
        gix::objs::tree::EntryKind::Tree => { /* recurse entry.oid().to_owned() */ }
        k => {
            let mode = u32::from(entry.mode().value());
            let oid = entry.oid().to_owned();
            let name = entry.filename().to_string();
        }
    }
}
let blob = repo.find_blob(oid)?.data;
```

### 3.4 2c：index stage 0–3 与 flags

测试：`tests/gix_basics.rs:158 index_stages_and_flags`（通过）。

- `repo.open_index()?` 返回 `gix_index::File`（`Deref<Target = gix_index::State>`）；`index.entries()` 为 `&[Entry]`。
- 读取路径：`entry.path(&index)`（传入 `&State` / `&File`）；`entry.mode.bits()`；`entry.id`；`entry.stage_raw()`（0/1/2/3）。
- flags（bitflags，字段 `entry.flags`）：
  - `Flags::INTENT_TO_ADD`（`git add -N`）——实测为 true，index 中 oid 是空 blob `e69de29bb2d1d6434b8b29ae775ad8c2e48c5391`。
  - `Flags::SKIP_WORKTREE`（`git update-index --skip-worktree`）。
  - `Flags::ASSUME_VALID`（`git update-index --assume-unchanged` 对应 assume-unchanged）。
- 冲突夹具（`feature` 与 `main` 修改同一文件后 `git merge feature` 失败）：`read_index` 返回同一路径 3 个条目，stage 依次为 `1, 2, 3`，oid 分别等于 `git rev-parse :1:c.txt` / `:2:` / `:3:`，无 stage 0；`status_report` 的 `conflicts` 含 `c.txt`，`EntryStatus::Conflict` 也带 3 个 `ConflictIndexEntry`（stage 1..3 的 `id/mode/flags`）。

```rust
let index = repo.open_index()?;
for e in index.entries() {
    let path = e.path(&index).to_string(); // BStr
    let stage = e.stage_raw();              // 0..3
    let mode = e.mode.bits();
    let oid = e.id;
    let f = e.flags;
    let intent = f.contains(gix::index::entry::Flags::INTENT_TO_ADD);
    let skip = f.contains(gix::index::entry::Flags::SKIP_WORKTREE);
    let assume = f.contains(gix::index::entry::Flags::ASSUME_VALID);
}
```

### 3.5 2d：Status 与 `git status --porcelain=v2` 交叉验证

测试：`tests/gix_basics.rs:224 status_cross_check_against_git`（通过）；`worktree_rename_tracking_is_opt_in`（通过）。

使用方式：

```rust
let platform = repo
    .status(gix::progress::Discard)?
    .untracked_files(gix::status::UntrackedFiles::Files); // 默认是 Collapsed
let iter = platform.into_iter(Vec::<gix::bstr::BString>::new())?;
for item in iter {
    match item? {
        gix::status::Item::TreeIndex(change) => { /* gix::diff::index::ChangeRef */ }
        gix::status::Item::IndexWorktree(iw) => { /* gix::status::index_worktree::Item */ }
    }
}
```

映射关系（已编译并在测试中验证）：

| gix 输出 | 我们的模型 | 与 git porc v2 对应 |
|---|---|---|
| `TreeIndex(ChangeRef::Addition)` | `StagedStatus::Added` | X=`A` |
| `TreeIndex(ChangeRef::Deletion)` | `StagedStatus::Deleted` | X=`D` |
| `TreeIndex(ChangeRef::Modification)`（mode 类别变化：blob/exec ↔ link/commit） | `StagedStatus::TypeChange` | X=`T` |
| `TreeIndex(ChangeRef::Modification)`（其余） | `StagedStatus::Modified` | X=`M`（含可执行位变化） |
| `TreeIndex(ChangeRef::Rewrite { copy, source_location, location })` | `Renamed` / `Copied { from }` | `2 R...` / `2 C...` |
| `IndexWorktree(IW::Modification { status: EntryStatus::Change(Change::Modification{..}) })` | `WorktreeStatus::Modified` | Y=`M` |
| `... Change::Removed` | `Deleted` | Y=`D` |
| `... Change::Type { worktree_mode }` | `TypeChange` | Y=`T` |
| `... EntryStatus::Conflict { .. }` | `Conflict` + `conflicts` | `u` 行 |
| `... EntryStatus::IntentToAdd` | `IntentToAdd` | （git 为 `1 .A`，语义不同见下） |
| `IW::DirectoryContents { entry.status: Untracked }` | `untracked` | `? path` |
| `IW::DirectoryContents { entry.status: Ignored }` | `ignored`（默认不会出现） | `! path`（仅 `--ignored`） |
| `IW::Rewrite`（需 opt-in） | `Renamed` / `Copied` | git status 通常不报 worktree rename |

**交叉验证结果**（同一夹具，13 条记录，规范化后 gix 与 git 完全一致）：

```text
gix canonical == git canonical:
  "? :new_untracked.txt"
  "? :wt_typechange.txt/child.txt"
  "S:A:staged_new.txt"
  "S:D:del_staged.txt"
  "S:M:mod_staged.txt"
  "S:R:ren_src.txt:ren_dst.txt"
  "S:T:link.txt"
  "S:T:symlink_wt.txt"
  "W:D:del_wt.txt"
  "W:D:wt_typechange.txt"
  "W:M:mod_wt.txt"
  "W:T:link.txt"
  "W:T:symlink_wt.txt"
```

关键细节与坑：

- **`core.symlinks` 影响 type-change 判定**：夹具需显式 `git config core.symlinks true` 才能让“index symlink 条目 vs 工作区普通文件”在 git 和 gix 中都报 `T`。在 Windows 默认 `core.symlinks=false` 下，git 与 gix 都把 symlink index 条目与普通文件视为兼容类型；内容相同视为不变，内容不同报 `M`（两边一致）。对于“已跟踪文件被目录替换”，git 与 gix 都报 `W:D` + `? dir/child`，而非 `T`。
- **`untracked_files(UntrackedFiles::Files)`** 才能拿到逐个未跟踪文件路径；默认 `Collapsed` 会折叠目录，且会读取 `status.showUntrackedFiles`。`UntrackedFiles::None` 会禁用 dirwalk。
- **`.gitignore` 生效**：`secret.ignored`、`ignored_dir/x.txt` 不出现在 `untracked` 中；`ignored` 列表默认为空（dirwalk 不输出 ignored）。
- **不要调用 `Outcome::write_changes()`**（如果迭代完成后拿 outcome）：它会把 stat cache 写回用户 `.git/index`，违反“用户仓库只读”。本 spike 未调用。
- 未启用 `parallel` feature 时，iterator 是“先全量算完再逐个吐出”；启用 `parallel` 后 `Item` 的顺序未定义（源码注释明确说明），需要调用方自行排序。生产如需大仓库性能可评估 `parallel`，但要注意顺序与取消语义。
- `TreeIndex` 的 rename 检测默认遵循 `status.renames` / `diff.renames`（默认开启）；`IndexWorktree` 的 rename 检测默认关闭，需要 `.index_worktree_rewrites(Some(gix::diff::Rewrites::default()))`。实测：工作区把 `old_name.txt` 改名为 `new_name.txt`，默认报告 `W:D old` + `? new`；opt-in 后收到 `Item::IndexWorktree(IW::Rewrite { source.rela_path="old_name.txt", dirwalk_entry.rela_path="new_name.txt", copy=false })`。
- intent-to-add：gix 报 `EntryStatus::IntentToAdd`（我们映射为 `W:I`），而 git porcelain v2 对同一状态输出 `1 .A N... 000000 000000 100644 ...`（X=`.`、Y=`A`）。比较 canonical 时需按产品语义单独归一化。

### 3.6 2e：换行符/过滤器与 `git hash-object` 等价性

测试：`tests/gix_basics.rs:304 filters_autocrlf_and_gitattributes`（通过）。

两种夹具均验证：
1. `core.autocrlf=true`（无 `.gitattributes`），初始 blob 为 `line1\nline2\n`；
2. `core.autocrlf=false` + `.gitattributes` 内容 `* text=auto eol=crlf\n`。

步骤与结果：`git checkout -- f.txt` 后工作区字节为 `line1\r\nline2\r\n`；`blob_to_worktree(blob, "f.txt")` 输出完全相同；`worktree_to_git(worktree_bytes, "f.txt")` 输出 LF 且在两种配置下都等于原始 blob；`hash_worktree_file` 的结果同时等于 `git hash-object f.txt` 与 `git rev-parse HEAD:f.txt`（本机 git 在仓库内对工作区文件执行 `hash-object` 会应用 filters，实测输出 LF blob oid `c0d0fb45c382919737f8d0c20aaf57cf89b74af8`）。

编译通过的片段：

```rust
use gix::filter::plumbing::driver::apply::Delay;
use gix::filter::plumbing::pipeline::convert::to_worktree::{Options, UnknownEncoding};

let (mut pipeline, index) = repo.filter_pipeline(None)?;

// blob -> worktree
let path = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(Path::new(rela))?);
let outcome = pipeline.convert_to_worktree(
    blob_bytes,
    &path,
    Options { can_delay: Delay::Forbid, unknown_encoding: UnknownEncoding::Fail },
)?;
let wt_bytes: Vec<u8> = match outcome {
    gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Unchanged(b)
    | gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Buffer(b) => b.to_vec(),
    gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(
        gix::filter::plumbing::driver::apply::MaybeDelayed::Immediate(mut r),
    ) => { let mut out = Vec::new(); r.read_to_end(&mut out)?; out }
    _ => return Err("delayed filter".into()),
};

// worktree -> git
let index_state: &gix::index::State = &index;
let mut outcome = pipeline.convert_to_git(std::io::Cursor::new(&wt_bytes), Path::new(rela), index_state)?;
let mut git_bytes = Vec::new();
outcome.read_to_end(&mut git_bytes)?;

let oid = gix::objs::compute_hash(repo.object_hash(), gix::objs::Kind::Blob, &git_bytes)?;
```

坑：

- `repo.filter_pipeline(None)` 在非 bare 仓库读取工作区 `.gitattributes` 与 index；返回的 `IndexPersistedOrInMemory` 可 `Deref` 到 `gix_index::File`/`State`（`&index` 可直接传给 `convert_to_git`）。
- `gix::filter::Pipeline::worktree_file_to_object()` 会把 blob 写入该 repo 的 ODB（`repo.write_blob`），**绝不能在用户 repo 上调用**；应像上面一样先 `convert_to_git` 再 `compute_hash` / 写私有库。
- `ToWorktreeOutcome::Process` 在 `Delay::Forbid` 下应只会是 `Immediate`；`UnknownEncoding::Fail` 在本夹具无编码转换时无影响。生产若允许外部 filter driver，需要注意 `Process` 流的读取和超时/取消。

---

## 4. Snapshot Store（任务 2f）

### 4.1 私有仓库 + alternates 结构

- 在 app data 目录创建 bare 仓库：`gix::init_bare(root.join("snapshot.git"))`（测试中 `SnapshotStore::create`，`src/snapshot_store.rs:262`）。
- 写 `objects/info/alternates`，内容为用户仓库 `common_dir()/objects` 的绝对路径，使用正斜杠（如 `C:/.../repo/.git/objects`），git CLI 与 gix 都能解析（测试中用 `git --git-dir=<private> cat-file -t <user commit>` 验证成功）。
- 写入 alternates 后必须重新 `gix::open(git_dir)`，否则已打开的 ODB 快照没有加载 alternates。
- gix 把 alternates 视为只读；写入只会落到主（私有）objects。

编译通过的核心片段：

```rust
let git_dir = root.join("snapshot.git");
gix::init_bare(&git_dir)?;
let user_objects = std::fs::canonicalize(user_repo.common_dir().join("objects"))?;
let alternates = git_dir.join("objects").join("info").join("alternates");
std::fs::write(&alternates, format!("{}\n", user_objects.to_string_lossy().replace('\\', "/")))?;
let repo = gix::open(std::fs::canonicalize(&git_dir)?)?; // reopen to load alternates
```

### 4.2 BaseSnapshot 的数据分层

`BaseSnapshot`（`src/snapshot_store.rs:226`）保存了 spec 4.2 要求的四层区分，全部以私有对象库中的 tree/commit/manifest 表达：

| 字段 | 内容 |
|---|---|
| `head_commit: Option<ObjectId>` | 用户 HEAD commit（unborn 时为 `None`）；未复制时通过 alternate 引用 |
| `head_tree` | 用户 HEAD tree（可通过 alternate 读取，未写入私有） |
| `index_tree` | 由 index 全部 **stage-0 且非 intent-to-add** 条目的 `(mode, oid)` 构造的 tree（写入私有） |
| `worktree_tree` | 已跟踪 index 条目（跳过 skip-worktree 与 gitlink）在工作区当前存在的文件：读取工作区字节 → clean 过滤为 git 形式 → 强制写入私有 blob → tree |
| `untracked_tree` | `status_report.untracked` 中各文件（已遵守 `.gitignore`）：同上写入私有 blob → tree |
| `base_tree` | `worktree_tree` + `untracked_tree` 合并，即 “Original/工作区” 起始内容 |
| `base_commit` | tree = `base_tree`，parent = 用户 `head_commit`（若存在），message `BaseSnapshot: ...`，作者 `AI Review Workbench <workbench@local>` |
| `manifest_blob` | 文本/JSON-like 清单 blob（写入私有）：head/tree ids、index 每条的 mode/stage/flags、status canonical 列表。生产建议改为严格 JSON + serde。 |

测试 `base_snapshot_private_store_untouched_user_repo`（`tests/snapshot_store.rs:38`）验证：
- 夹具：HEAD 有 `src/lib.rs` 旧内容、`tracked_deleted_in_wt.txt` 等；index 中 `src/lib.rs` 为 staged 新内容且新增 `staged_new.txt`；工作区修改 `tracked_modified_in_wt.txt`、删除 `tracked_deleted_in_wt.txt`、新增未跟踪 `untracked.txt` 与忽略文件 `secret.ignored`。
- `head_files` 读 `src/lib.rs` 得旧内容；`index_files` 得 staged 新内容且含 `staged_new.txt`、仍含 `tracked_deleted_in_wt.txt`；`wte_files` 得工作区 v2 内容且不含被删文件；`untracked_files` 含 `untracked.txt` 不含 `secret.ignored`；`base_tree` 含 `untracked.txt`；`base_commit` 的 parent 为用户 HEAD；manifest 包含关键字段。

### 4.3 用户 `.git` 零改动证明（含“仅打开是否触碰文件”）

`snapshot_dir(root)` 递归列出所有文件，记录相对路径、大小、内容 SHA-1、**mtime（纳秒）**，并生成组合 digest；`DirSnapshot` 的 `PartialEq` 包含全部字段。测试 `base_snapshot_private_store_untouched_user_repo` 在 fixture 完成、任何 gix 调用之前取 baseline，然后逐步比较：

| 操作 | `.git` 文件数 | 与 baseline 比较（路径/大小/SHA-1/mtime） |
|---|---|---|
| baseline | 33 | — |
| `gix::open` + `head_state` + `walk_tree(head_tree)` + `read_index` | 33 | **完全相等** |
| 再执行 `status_report`（遍历 status iterator，不调用 `write_changes`） | 33 | **完全相等** |
| 再执行 `SnapshotStore::create` + `snapshot_base` | 33 | **完全相等** |

测试输出示例：`user .git files: 33 digest: c891aeeccf91452d20f181087cac631097fbcab1`。结论：**仅用 gix 打开、读 HEAD/tree/index、算 status、写私有库，不会在用户 `.git` 中创建/修改任何文件，也不改 mtime**。前提是不要调用 `Outcome::write_changes()`，也不要调用会写 ODB 的 `worktree_file_to_object()` 等 API。

### 4.4 陷阱一：`repo.write_blob` 在 alternate 命中时跳过写入

测试中取用户 HEAD 已有、但工作区快照未包含的 blob `tracked-deleted-v1\n`：

```text
!store.owns_loose_object(oid)                          // 初始只存在于 alternate
let returned = store.repo.write_blob(unique)?.detach(); // == oid
!store.owns_loose_object(oid)                          // 仍不在私有 objects！（exists_without_refresh() 为 true 直接返回）
let forced = write_blob_private(&store.repo, unique)?; // == oid
store.owns_loose_object(oid)                           // true，write_buf 写入私有 loose object
```

原因：`Repository::write_object / write_blob`（`gix-0.91.0/src/repository/object.rs:267`）先算 oid，再 `if self.objects.exists_without_refresh(&oid) { return Ok(oid); }`；该检查包含 alternates。`gix::objs::Write::write_buf` 的默认实现调用 `Proxy::write_stream` → `gix_odb::dynamic::write_stream`，写入 `loose_dbs.first()`（主私有库），不检查 alternate。因此 **私有库“写入”必须走 `repo.objects.write_buf(kind, data)`**，并自建 tree writer 或确保 tree 也走此路径；`repo.edit_tree(...).write()` 内部走 `repo.write_object`，同样可能跳过已存在于 alternate 的 tree。

编译通过的自写 tree/commit 片段（`src/snapshot_store.rs:134/143/187`）：

```rust
use gix::objs::{Kind, Write as _};

pub fn write_object_private(repo: &gix::Repository, kind: Kind, data: &[u8]) -> gix::Result<gix::ObjectId> {
    Ok(repo.objects.write_buf(kind, data)?)
}

pub fn write_commit_private(
    repo: &gix::Repository, tree: gix::ObjectId, parents: &[gix::ObjectId],
    message: &str, timestamp_secs: i64,
) -> gix::Result<gix::ObjectId> {
    use gix::objs::WriteTo as _;
    let sig = gix::actor::Signature {
        name: "AI Review Workbench".into(),
        email: "workbench@local".into(),
        time: gix::date::Time { seconds: timestamp_secs, offset: 0 },
    };
    let commit = gix::objs::Commit {
        tree,
        parents: parents.iter().copied().collect(),
        author: sig.clone(),
        committer: sig,
        encoding: None,
        message: message.into(),
        extra_headers: Vec::new(),
    };
    let mut buf = Vec::new();
    commit.write_to(&mut buf)?;
    write_object_private(repo, Kind::Commit, &buf)
}
// write_tree: 按 git tree 规范（mode ASCII + ' ' + name + 0 + 20-byte oid，
// 用 gix::objs::tree::name_order 排序），自底向上对子树调用 write_object_private(Kind::Tree, ...)
```

### 4.5 陷阱二：用户 `git gc --prune` 会让 alternates 方案失效（已实测）

测试 `alternates_gc_prune_danger_and_independent_store`（`tests/snapshot_store.rs:221`）：

1. 用户仓库提交 c1（`a.txt`）、c2（`ephemeral.txt` 含唯一内容），随后把工作区 `ephemeral.txt` 改为不同内容（使 HEAD 中旧 blob 不会进入 worktree_tree，只被 `index_tree`/`head_tree` 引用）。
2. 分别创建两个私有 store：`appdata-alt`（保留 alternates）与 `appdata-independent`（随后调用 `copy_reachable_objects(&[base_commit, index_tree])`，复制了 **9 个对象**，并删除 alternates 文件）。
3. 用户仓库执行：
   ```text
   git reset --hard HEAD~1
   git reflog expire --expire=now --all
   git gc --prune=now     (带 -c gc.cruftPacks=false)
   ```
   前置断言：`git cat-file -e <c2>` 与 `git cat-file -e <ephemeral blob>` 均失败（对象确实被清除）。
4. 重新打开两个私有 store：
   - alternates 版本：
     ```text
     alt store after prune error: An object with id 9ea722fde4b35d7a980493a0370617758cb683f5 could not be found   // find_commit(c2)
     alt blob read error:        An object with id 83b69b2485b0bd0558345f2e66b8d1b5411f7271 could not be found   // read_blob(old blob)
     ```
   - 独立版本：`find_commit(c2)` 成功（message `c2 with ephemeral`），`ephemeral` 旧 blob 读取成功且内容为 `ephemeral-unique-content\n`；即使 alternates 文件不存在也能工作。

### 4.6 方案对比与建议

| 方案 | 优点 | 致命问题 / 成本 | 结论 |
|---|---|---|---|
| A. 私有仓库 + alternates（只存新对象） | 初始化快、零拷贝、天然复用用户已有 blob | 用户 gc/prune（以及 `git gc --aggressive`、reflog 过期、对象损坏、仓库移动/删除）会让私有 commit/tree/index 悬空；`write_blob` 可能静默不落盘；alternates 路径需在用户仓库移动后修正；依赖用户 ODB 权限/锁 | **不推荐作为产品存储主方案**；最多作为只读加速缓存，且必须能检测缺失并回退 |
| B. 完全独立对象库（无 alternates） | 自包含、可备份/迁移、不受用户 gc 影响；对象按 oid 去重；与 gix 写入路径一致 | BaseSnapshot 首次需复制 HEAD/index/worktree/untracked 可达对象（或只复制展示/对比所需 blob+各层 tree）；占用额外磁盘；需要自己的保留/回收策略 | **推荐**。实现时用“强制私有写”复制所有引用对象，并在快照元数据里记录依赖闭包 |

建议实现要点：
- 私有仓库放在 `%LOCALAPPDATA%/<app>/stores/<repo-id>/snapshot.git`，不写用户仓库；仓库 ID 用用户仓库规范化路径 + 根 commit/设备哈希，避免同一仓库移动后误认。
- BaseSnapshot 时把所有层引用到/需要的对象复制进私有库：`head_commit` 全量可达（commit/tree/blob；submodule gitlink 跳过）、`index_tree` 的 blob、`worktree_tree`、`untracked_tree`、manifest。可按“只复制与用户 ODB 不共享的缺失对象”优化（但必须确认私有库自身拥有，不能仅看 `exists_without_refresh`——要检查主库 loose/pack 或调用 `write_buf` 强制落盘）。
- 私有库的 GC：对象按 oid 去重，可用引用（每个 session 的 base/version commit 写到 `refs/workbench/<session>/<version>` 或仅靠 SQLite 记录 roots 并在应用层 mark-sweep）保留；不要依赖 git 默认 2 周 prune。
- 如果未来确实需要 linked worktree 给外部 git 工具用，应基于**私有仓库**创建，而不是用户仓库；用户仓库永远只读。

---

## 5. Version 物化与外部 AI 编辑闭环（任务 2g）

测试 `version_materialize_edit_commit`（`tests/snapshot_store.rs:143`）通过：

1. 基于 `base_tree` 构造 Version A tree：修改 `src/lib.rs`、新增 `new_in_version.txt`、删除 `tracked_modified_in_wt.txt`；`write_blob_private` + `write_tree` + `create_version_commit(base.base_commit, v_tree, "Version A")`。验证新 commit 的 parent 为 `base_commit`、tree 为 `v_tree`。
2. `store.materialize(v_tree, appdata/versions/A)`：
   - 生成普通目录（**无 `.git`**）；文件字节与 blob 一致；已删除文件不存在；untracked 文件随 base tree 进入 Version。
   - 实现方式：`walk_tree` 后逐条 `repo.find_blob(oid)?.data` 写文件；`Link` 条目在 Windows 无 symlink 权限时按 git 的 `core.symlinks=false` 惯例写成包含 link target 字节的普通文件；`Commit`（submodule）条目创建空占位目录。返回 `MaterializeReport { files_written, dirs_created }`。
3. 模拟外部 AI 编辑：修改 `src/lib.rs`、新增 `agent_new.txt`、删除 `keep.txt`。
4. `store.commit_dir_changes(v_commit, &materialized, "Version A2 (agent edits)", |_rel, bytes| Ok(bytes.to_vec()))`：
   - 返回 `changed=["src/lib.rs"]`, `added=["agent_new.txt"]`, `deleted=["keep.txt"]`。
   - 新 commit parent 为 Version A commit，message 正确；新 tree 中 `src/lib.rs` 为新内容、`agent_new.txt` 存在、`keep.txt` 消失。
   - `git --git-dir=<private>/snapshot.git cat-file -p <new commit>` 能看到 `Version A2 (agent edits)`（有 alternates 时）。
5. 实现要点与限制：
   - 扫描目录时忽略 `.git` 与 `.rwb-*` 临时文件；路径统一为 `/` 分隔。
   - 未变化判定按 `(blob oid)`：`clean` 回调把工作区字节转成 git 形式再哈希；本测试用恒等 clean（LF 内容）。生产必须用“Version tree 中的 `.gitattributes` + 用户仓库 eol/encoding 配置”构建 smudge/clean（注意不能直接用用户 repo 的 `filter_pipeline` 读取用户工作区 `.gitattributes` 来物化 Version，因为 Version 自身可能修改了 `.gitattributes`；应以 Version tree 的 attributes stack 为准，或在物化/提交时显式记录 eol/BOM/encoding 元数据）。这一点本 spike 未覆盖，属后续验证项。
   - `commit_dir_changes` 保留原 `BlobExecutable`/`Link` 类型（内容变更时保持原 kind），保留 gitlink（`Commit`）占位条目；若外部在 submodule 占位目录下创建文件会触发路径冲突错误而非静默破坏 gitlink。真实 submodule 内容分析不在范围内。
   - `materialize` 目前只做普通文件拷贝，未应用 worktree 过滤（CRLF/encoding）；若 Version 需要以 CRLF 形式给 AI 编辑，需接入 smudge 转换并在回收时 clean；建议在 Version 元数据中记录换行/编码策略并在测试中覆盖（后续阶段）。
   - 外部编辑后检测变更仅基于目录扫描，不依赖 `.git`，适合 AI agent 直接改文件；与 Apply 事务类似，建议在物化目录放 `.workbench-version.json`（版本/commit 信息）且不放入 Version tree。

---

## 6. `git worktree add` 的 gix 支持与评估（任务 2h）

测试 `worktree_add_cli_vs_gix_writes_into_user_git`（`tests/snapshot_store.rs:299`）通过。

### 6.1 git CLI 行为

`git worktree add --detach <dest> HEAD` 在用户 `.git` 中新增（其余文件、`.git/config`、`.git/HEAD`、`.git/index`、objects 不变）：

```text
added: worktrees/wt-cli/HEAD
added: worktrees/wt-cli/ORIG_HEAD
added: worktrees/wt-cli/commondir
added: worktrees/wt-cli/gitdir
added: worktrees/wt-cli/index
added: worktrees/wt-cli/logs/HEAD
```

`<dest>` 下生成 `.git` 文件指向 `gitdir: <user>/.git/worktrees/<name>`；`git worktree list --porcelain` 包含目标路径。若用 `-b` 还会写 `refs/heads/<new-branch>`（本测试未用）。

### 6.2 gix add_worktree 行为

API 存在且可用（需要 `worktree-mutation` feature）：

```rust
use std::sync::atomic::AtomicBool;
let (_wt_repo, outcome) = user_repo.add_worktree(
    &wt_gix, // 不存在的目录或空目录
    gix::worktree::add::Head::Detached(commit_id),
    gix::progress::Discard,
    &AtomicBool::new(false),
)?;
// outcome.files_updated / outcome.bytes_written （实测 files_updated=1 bytes_written=2）
```

实测（对同一干净的 1 文件仓库）：

```text
gix add_worktree changed .git:
  added: worktrees/wt-gix/HEAD
  added: worktrees/wt-gix/commondir
  added: worktrees/wt-gix/gitdir
  added: worktrees/wt-gix/index
  added: worktrees/wt-gix/logs/HEAD
```

- 与 CLI 相比少 `ORIG_HEAD`；同样不修改 `.git/config`、主 `.git/HEAD`、主 `.git/index`。
- 目标目录含 `.git` 文件 `gitdir: <.../worktrees/wt-gix>`（gix 写入时使用正斜杠形式；测试断言一致）及 checkout 的工作区文件。
- `git worktree list --porcelain` 能识别 gix 创建的 linked worktree（`detached`，HEAD 正确）。
- 源码还提供 `prepare_add_worktree`（Drop 时回滚注册）、`Head::Attached(FullName)`（要求本地分支已存在且未被任何 worktree 占用，**不会创建新分支**；gix 没有 `git worktree add -b` 的直接等价 API，需自己先写 ref）、`Worktree::checkout`、`remove` 等；`Error` 区分 `NotLocalBranch` / `CheckedOut` / `DestinationRegistered` / `Interrupted`。本 spike 只实测了 Detached 路径。
- 关键点：linked worktree **共享用户仓库的对象库**。若把 Version commit 写在这个 linked worktree（即用户 common objects）里，会直接向用户对象库写入对象，且注册信息落在用户 `.git/worktrees/`。

### 6.3 对 spec 规则“不得因创建版本而污染用户真实工作区”的评估与建议

- 严格来看，`git worktree add`（CLI 或 gix）都不修改用户当前工作区文件，也不改 `.git/config`；但会向用户 `.git/worktrees/<name>/` 写入一组管理文件（含 index、HEAD、logs），gix 版本还会写 reflog。对于“用户真实工作区”是否包括 `.git` 管理目录，存在解释空间；保守实现不应在用户 `.git` 中留下任何版本创建痕迹。
- 结合 4.5 的 alternates/gc 风险，**推荐：Version 全部存于应用私有 SnapshotStore（独立对象库），物化为 app data 下的普通目录供 AI 编辑；不使用用户仓库的 linked worktree**。若后续确实需要让外部工具以 git 仓库方式编辑 Version（例如需要 `git diff` 工作区），可在**私有 SnapshotStore 仓库**上创建 linked worktree（对用户 `.git` 零写入），但要单独处理 EOL/attributes 与私有仓库 GC。
- 如果产品最终需要“Apply Selected Hunks / 检查工作区外部修改”，gix 读取用户工作区 + 自管 index/tree 已足够；不要为用户仓库创建 worktree 或自动 commit。

---

## 7. Windows 文件系统语义与 Apply 写事务（任务 3）

### 7.1 实测语义（`tests/win_fs.rs`，5 个测试全部通过）

| 场景 | 实测结果 | 证据 |
|---|---|---|
| `std::fs::rename(src, dst)` 替换已存在文件 | 成功；`src` 消失，`dst` 为新内容 | `rename_replaces_existing_preserves_source_attrs_and_timestamps` |
| 源文件属性/时间戳 | 保留**源文件**的只读属性与 mtime（2020-01-02），不继承目标 mtime（2024-01-01） | 同上 |
| 源文件 ACL | 用 `icacls src /grant *S-1-1-0:(R)` 添加显式 `Everyone:(R)` ACE，rename 后 `icacls dst` 输出与 rename 前完全一致（包含显式 ACE 与继承 ACE） | `acl_preserved_across_rename`；ACL 输出见 `test-run-detail.log` |
| 目标为只读文件 | rename 失败：`PermissionDenied`, `raw_os_error=Some(5)`, `拒绝访问。 (os error 5)`；`src` 与 `dst` 均保持原状；清除只读后成功 | 同上 |
| 目标被其他句柄打开（`FILE_SHARE_READ | FILE_SHARE_WRITE`，无 `FILE_SHARE_DELETE`） | rename 失败：`PermissionDenied`, `raw_os_error=Some(5)`，目标内容仍为旧值、源文件仍在；关闭句柄后成功 | `rename_fails_when_target_open_without_share_delete` |
| 长路径（>260） | 408 字符普通路径：`create_dir_all`/write/read/rename 全部 `Ok(())`（本机 `LongPathsEnabled=1`）；`\\?\` verbatim 路径（420 字符）同样全部成功 | `long_paths_plain_vs_verbatim` |
| 仅大小写重命名（同一文件） | `rename("CaseFile.txt", "casefile.txt")` 成功，目录项变为 `casefile.txt` | `case_insensitive_collisions_and_case_only_rename` |
| 大小写冲突目标 | `rename("other.txt", "CASEFILE.TXT")` 成功并**替换**已存在的 `casefile.txt`；目录中只剩一项 `CASEFILE.TXT`，内容为 `other.txt` 的内容 | 同上 |
| 注意：rename 替换后的目标元数据 | 由于 rename 保留的是**源**（即临时文件）的属性/ACL/时间戳，目标原有的显式 ACL/时间戳/ADS 不会自动保留 | 由上述“保留源属性”测试推得；生产需在 rename 前将目标元数据应用到临时文件，或改用/验证 `ReplaceFileW`（未在 spike 中验证） |

### 7.2 写事务策略（已实现并测试：`src/fs_tx.rs`）

对 spec 11 的要求，实现为“预检 → 同目录暂存 → 备份 → 持久化 journal → 逐个原子替换 → 失败回滚 / 事后 Undo”：

1. **预检（不产生任何工作区修改）**：
   - 路径必须是相对路径、无 `..`/绝对路径/驱动器前缀，且不得包含 `.git` 组件；
   - 操作之间做大小写不敏感去重（`path.to_lowercase()`）并检查文件/目录前缀冲突（如 `dir` 与 `dir/file` 冲突）；
   - 目标不得为目录；目标为只读时返回 `ReadOnlyTarget`；
   - 如提供 `expected_old_sha1`，读取当前文件 SHA-1 对比（不存在或不同 → `Conflict`，即检测外部修改，满足 spec 11.2/11.3/11.4）。
2. **暂存与备份**：
   - `Write` 操作：先创建必要父目录（记录 `created_dirs`，按父→子顺序，回滚/undo 时按逆序删除空目录）；在**目标同目录**写 `.rwb-tmp-<txid>-<idx>`，`write_all` + `sync_all()`（FlushFileBuffers，即 fdatasync/fsync）；
   - 已存在的目标：原内容复制到 `tx_dir/backups/<idx>.bin` 并 `sync_all()`；记录是否原本存在、只读属性；
   - 任何暂存/备份失败：清理已生成 temp 与新建空目录，不触碰目标。
3. **Journal**：`tx_dir/journal.txt` 文本格式（路径等字段 hex 编码，避免分隔符/非法 UTF-8 问题），写入时 `journal.txt.tmp` + `sync_all()` + rename 原子替换。状态机：`prepared → committing → committed`；失败/恢复为 `rolled_back`；撤销后 `undone`。每条 op 记录 `action/path/original_existed/temp_name/backup_file/original_readonly/done`；另有 `created_dirs`。生产建议改 JSON（serde）并记录目标 ACL/时间戳/编码元数据与版本 ID、Apply 选择（entire/files/hunks）。
4. **提交**：逐条执行 `rename(temp, target)`（Write）或 `remove_file_force(target)`（Delete，先清只读位）；每完成一条即 `done=true` 并原子重写 journal（保证崩溃后知道哪些已生效）。
5. **失败回滚**：任一步失败 → 对已完成的操作逆序恢复备份（`restore_file`: 同目录 temp + flush + rename，恢复原只读属性），删除所有尚未使用的 temp，删除本次新建空目录，journal 置 `rolled_back`，返回原始错误；若回滚自身失败返回 `RollbackFailed`（含细节）。
6. **Undo**：读取 journal，按同样逆序恢复所有已存在文件、删除本次新建文件与空目录，置 `undone`；`cleanup()` 删除 tx 目录（保留备份直到显式 cleanup，避免用户误删后无法撤销）。
7. **崩溃恢复**：`recover_transaction(workspace_root, tx_dir)` 在启动时调用；若 journal 处于 `prepared`/`committing`，执行与回滚相同的恢复并置 `rolled_back`；`committed`/`undone`/`rolled_back` 原样返回。

编译通过的调用接口（`src/fs_tx.rs:426` 等）：

```rust
let ops = vec![
    FileOp::write("a.txt", b"a1".to_vec()).expect_old_sha1(Some(sha1_hex(b"a0"))),
    FileOp::write("nested/deep/new.txt", b"n1".to_vec()),
    FileOp::delete("b.txt").expect_old_sha1(Some(sha1_hex(b"b0"))),
];
let tx = apply_transaction(&workspace_root, &tx_dir, "tx-id", &ops)?;
assert_eq!(tx.state()?, TxState::Committed);
tx.undo()?;           // 恢复全部内容、删除新建文件/空目录
tx.cleanup()?;        // 删除 journal 与 backups
// 崩溃恢复：
let state = recover_transaction(&workspace_root, &tx_dir)?;
```

测试结果（`tests/fs_tx.rs`）：
- `apply_modify_add_delete_undo_roundtrip`：修改/新建嵌套/删除/带 BOM+CRLF 的字节内容在 apply 后精确保持；无 `.rwb-*` 残留；undo 恢复 3 个原文件并删除新建文件与空目录；`recover_transaction` 对 committed 返回 `Committed`。
- `preflight_rejects_conflict_case_collision_and_readonly`：期望旧哈希不匹配 → `Conflict` 且未创建 tx 目录；`Foo.txt`/`foo.txt` → `CaseCollision`；`dir` 与 `dir/file` → `InvalidPath`；`../outside.txt` → `InvalidPath`；只读目标 → `ReadOnlyTarget`；均无工作区变化。
- `failure_mid_commit_rolls_back_completed_ops`：第二个目标被无 delete-share 句柄锁住时，第一个文件已 rename 完成后第二步失败，输出 `io error during rename temp over target: 拒绝访问。 (os error 5)`；回滚恢复第一个文件原内容，第二个未变，无 temp 残留，journal 为 `RolledBack`；释放锁后重试成功。

### 7.3 生产 Apply 设计补充与未覆盖项

- **元数据保留**：编码/BOM/换行符由字节内容保证（建议 Apply 内容直接来自 Version 的 blob 经过正确 smudge 转换后的字节，而不是重新拼接文本）；目标 ACL/只读/时间戳/ADS/重解析点需额外处理：在提交前把目标的安全描述符与时间戳复制到暂存 temp，或使用 `ReplaceFileW`（需验证其对 ACL/时间戳/ADS 的保留语义以及目标被占用时的行为），并在 Undo 备份中保存这些元数据。
- **多文件原子性**：NTFS 没有跨文件原子事务；只能做到“单文件 rename 原子 + journal 可恢复 + 失败回滚”。崩溃窗口存在于两次 journal 写入之间：`recover_transaction` 依赖 journal 的 done 标记；建议在 commit 前把 temp 内容也写入 journal 引用/校验和，崩溃恢复时对 `done=false` 但目标已含新内容的边缘情况做校验（可比较目标 SHA-1 与预期新内容）。
- **文件名合法性**：除大小写冲突外，Windows 还禁止 `CON`/`NUL`/`AUX`/`COM1` 等设备名、结尾空格/点、`:`（ADS）、`<>|"?*` 等；本机测试未覆盖，生产预检须拒绝或转义。
- **只读文件策略**：当前实现对只读目标直接拒绝；产品可提供明确 UI 选项“解除只读并备份原属性”，但不得静默覆盖。
- **外部编辑器/杀软占用**：被占用且无 delete-share 时按实测返回 os error 5；应提示用户关闭占用程序（或提供重试），不可静默跳过。
- **长路径**：虽然本机普通路径 408 字符成功（`LongPathsEnabled=1`），仍建议所有工作区/私有库文件 I/O 统一使用 `\\?\` verbatim 规范路径（保留 UNC 的 `\\?\UNC\`），并在入口处做规范化与越界检查（verbatim 路径不做 `.`/`..` 规范化）。本机未验证 `LongPathsEnabled=0` 时的失败行为；预计普通路径会失败，`\\?\` 仍可用。
- **Apply 流程映射 spec 11**：预检（目标内容 SHA/expect 检查）→ 生成 Patch/预览（上层 diff-engine）→ `FileOp` 列表（仅 Selected Files/Hunks）→ `apply_transaction` → 写入 SQLite `apply_history`（tx_id、journal_path、version_id、mode、selection）→ 失败 rollback / 成功可 undo；不执行 commit/push/reset/checkout。

---

## 8. SQLite 持久化（rusqlite 0.44 bundled）

测试：`tests/sqlite.rs:4 open_migrate_transaction_and_wal`（通过）。

实现要点（`src/db.rs`）：

- `Connection::open(path)` 后执行：
  - `PRAGMA journal_mode=WAL`（注意它返回一行，用 `query_row` 读取，不能用 `pragma_update`）；实际读回 `wal`；
  - `conn.busy_timeout(Duration::from_millis(5000))`，实测 `PRAGMA busy_timeout` 返回 5000；
  - `PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;`；实测 `PRAGMA foreign_keys` 返回 1。
- 迁移：`PRAGMA user_version` 为 0 时依次执行 `MIGRATIONS[0..]`（当前 2 个版本），每个迁移在独立事务内 `execute_batch` + `PRAGMA user_version = n` + `commit`；重复调用 `migrate` 幂等返回 2。
- 当前迁移 schema 覆盖 spec 4/11：`projects`、`review_sessions`、`snapshots`（分层 oid 字段）、`versions`、`annotations`、`ai_assessments`、`human_decisions`、`apply_history`（含 tx_id/journal_path/state）+ 索引。
- 事务：`create_session_with_version` 在一个事务内 upsert project、插入 session/snapshot/version 并回填 `base_snapshot_id`；`add_annotation` 在事务内先校验 version 属于 session，不存在则返回错误并回滚（实测 `expected rollback error: version not found in session`，annotation 计数保持 1）；显式 `conn.transaction()` 未 commit 直接 drop → 回滚（project 计数保持 1）；`DELETE FROM review_sessions` 触发外键级联清空 versions（实测 0）。
- WAL 并发：`conn2` 提交后，另一个 `conn3` 立即读到新行；重新打开 DB 后 `user_version=2`。SQLite 版本 `3.55.0`。
- 注意：`rusqlite::Connection` 是 `Send` 但不是 `Sync`；GUI/服务层应使用单写者模型（专用 DB 线程或 `Mutex<Connection>`），或使用连接池（每个线程独立连接 + WAL + busy_timeout）。不要把 `Connection` 跨线程共享引用。

编译通过的片段：

```rust
use std::time::Duration;
use rusqlite::{params, Connection};

let mut conn = Connection::open(&db_path)?;
conn.busy_timeout(Duration::from_millis(5000))?;
let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
assert!(mode.eq_ignore_ascii_case("wal"));
conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;")?;

let mut current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
while (current as usize) < MIGRATIONS.len() {
    let next = current + 1;
    let tx = conn.transaction()?;
    tx.execute_batch(MIGRATIONS[current as usize])?;
    tx.pragma_update(None, "user_version", next)?;
    tx.commit()?;
    current = next;
}

let tx = conn.transaction()?;
tx.execute(
    "INSERT INTO projects(root_path, name, created_at_ms) VALUES(?1, ?2, ?3)",
    params!["E:/repo", "repo", 1],
)?;
let id = tx.last_insert_rowid();
tx.commit()?;
```

---

## 9. 干净编译耗时记录（任务 4）

测量均为默认 dev profile（`debuginfo`，opt-level=0；toolchain-probe 为 `opt-level=1`），`CARGO_TARGET_DIR=target-clean-*` 全新目录，网络/registry 已预热（不含下载时间）。测量时其他 investigator 的 spike 也在编译，存在 CPU 竞争，数值为实测 wall time：

| 构建 | 命令 | cargo 输出 | wall | 编译 crate 数 | target 大小 | 日志 |
|---|---|---|---|---|---|---|
| gix-only（最终极简特性 `sha1,worktree-mutation`） | `cargo build --lib --no-default-features --features gix` | `Finished dev ... in 1m 00s` | 60 s | 118（`grep -c Compiling`） | 525 MB | `build-clean-gix-only.log` |
| gix-only（第一次测量，显式含 `basic,status,attributes,worktree-mutation`） | 同上 | `Finished ... 1m 33s` | 94 s | 118 | 537 MB | 日志被第二次覆盖；数据记录于此 |
| sqlite-only（`rusqlite 0.44 bundled`） | `cargo build --lib --no-default-features --features sqlite` | `Finished ... in 25.49s` | 26 s | 15 | 52 MB | `build-clean-sqlite-only.log` |
| 全量（gix + sqlite + fs_tx） | `cargo build --lib` | `Finished ... in 1m 22s` | 83 s | 128 | 590 MB | `build-clean-full.log` |
| 全量（较早一次，含 `basic,status,attributes`） | 同上 | `Finished ... in 49.12s` | 49 s | 128 | — | 早期日志已清理；数据记录于此 |
| toolchain-probe（rusqlite bundled + tree-sitter 0.27.3 + rust/c grammar + cc，opt-level=1） | `cargo build` | `Finished ... in 42.34s` | 43 s | 32 packages locked | — | `toolchain-probe/build-plain.log` |
| `libsqlite3-sys` 单独重建 | `cargo clean -p libsqlite3-sys && cargo build -vv` | — | 30 s | 1 | — | `toolchain-probe/build-rusqlite-vv.log` |

备注：gix-only 与 full 的 crate 数差异（118 vs 128）恰好是 rusqlite bundled 引入的 10 个 crate：`cc`、`shlex`、`find-msvc-tools`、`pkg-config`、`vcpkg`、`libsqlite3-sys`、`rusqlite`、`hashlink`、`fallible-iterator`、`fallible-streaming-iterator`（对齐两份 `Compiling` 列表得到）。两次 gix-only 时间差异（60 s vs 94 s）主要来自并行构建的 CPU 争用与首次依赖组合差异（第一次显式启用了 `basic,status,attributes`）；建议在独占机器上重测基准。增量测试编译（修改后 `cargo test`）约 2–4 s。

---

## 10. 推荐工程设计与模块布局（git-backend + persistence）

以下为设计建议（其中被 spike 验证的 API 已在上面给出编译通过片段；下列类型/接口是设计草案，部分尚未整体编译，标注为提案）。

### 10.1 `crates/git-backend`（只读用户仓库；无 UI/SQLite 依赖）

职责：发现/打开用户仓库，读取 HEAD/tree/index/status/filter，计算快照所需数据；**不提供任何写入用户仓库的 API**。

```rust
// 提案（设计稿）
pub struct Repository { inner: gix::Repository, root: PathBuf, git_dir: PathBuf, common_dir: PathBuf }
impl Repository {
    pub fn open(path: &Path) -> Result<Self>;           // gix::open, 规范化路径
    pub fn discover(path: &Path) -> Result<Self>;       // gix::discover
    pub fn head(&self) -> Result<HeadInfo>;             // Unborn/Attached/Detached + commit/tree Oid
    pub fn workdir(&self) -> Option<&Path>;
    pub fn index(&self) -> Result<IndexSnapshot>;       // entries: path/mode/oid/stage/flags
    pub fn status(&self) -> Result<StatusReport>;       // staged/unstaged/untracked/conflicts
    pub fn read_blob(&self, oid: Oid) -> Result<Vec<u8>>;
    pub fn walk_tree(&self, tree: Oid) -> Result<Vec<TreeEntry>>;
}

pub struct TreeEntry { pub path: String, pub mode: FileMode, pub oid: Oid }
pub enum FileMode { Blob, BlobExecutable, Symlink, Submodule, Tree }

pub struct HeadInfo { pub state: HeadState, pub commit: Option<Oid>, pub tree: Oid }
pub enum HeadState { Unborn { branch: String }, Attached { branch: String }, Detached }

pub struct IndexEntry { pub path: String, pub mode: u32, pub oid: Oid, pub stage: u8,
                        pub intent_to_add: bool, pub skip_worktree: bool, pub assume_unchanged: bool }
pub struct StatusReport { pub staged: Vec<StagedChange>, pub unstaged: Vec<WorktreeChange>,
                          pub untracked: Vec<String>, pub ignored: Vec<String>, pub conflicts: Vec<String> }

pub struct FilterEngine<'r> { repo: &'r gix::Repository } // clean/smudge per path; core.autocrlf/.gitattributes
impl FilterEngine<'_> {
    pub fn to_git(&mut self, path: &str, worktree_bytes: &[u8]) -> Result<Vec<u8>>;
    pub fn to_worktree(&mut self, path: &str, blob: &[u8]) -> Result<Vec<u8>>;
    pub fn blob_oid(&self, git_bytes: &[u8]) -> Result<Oid>; // compute_hash(Kind::Blob, ..)
}
```

模块布局建议：`repo.rs`、`head.rs`、`tree.rs`、`index.rs`、`status.rs`（含与 git 语义对照的映射函数）、`filter.rs`、`error.rs`。所有 gix 调用是阻塞的；由上层 `services` 用 `spawn_blocking`/后台线程执行，并支持取消（status 可传 `should_interrupt`；大目录遍历分页/流式上报进度）。

### 10.2 `crates/persistence`（SQLite + SnapshotStore）

```rust
// 提案（设计稿）
pub struct Persistence { db: rusqlite::Connection, store: SnapshotStore /* 独立对象库，无 alternates */ }

pub struct BaseSnapshot { pub id: i64, pub head_commit: Option<Oid>, pub head_tree: Oid,
    pub index_tree: Oid, pub worktree_tree: Oid, pub untracked_tree: Oid, pub base_tree: Oid,
    pub base_commit: Oid, pub manifest_oid: Oid, pub captured_at_ms: i64 }
pub struct VersionRecord { pub id: i64, pub session_id: i64, pub label: String, pub commit: Oid,
    pub tree: Oid, pub parent: Option<i64>, pub created_by: CreatedBy, pub message: String }

pub trait SnapshotBackend {
    fn capture_base(&self, src: &git_backend::Repository) -> Result<BaseSnapshot>;
    fn create_version(&self, base_commit: Oid, parent: Oid, edits: &[FileEdit], message: &str) -> Result<Oid>;
    fn materialize(&self, commit: Oid, dest: &Path) -> Result<()>;
    fn commit_dir(&self, parent: Oid, dir: &Path, message: &str) -> Result<VersionCommit>;
    fn diff_trees(&self, a: Oid, b: Oid) -> Result<Vec<FileDelta>>; // 供 diff-engine 使用
}

pub struct SnapshotStore { /* app_data/stores/<repo-id>/snapshot.git; 独立 objects，无 alternates */ }
// 目标：所有写入经 repo.objects.write_buf(kind, &bytes) 强制落主库；
// 禁止依赖 exist_without_refresh；提供 owns_local(oid) 检查。
```

模块布局：`db/mod.rs`（连接/PRAGMA/事务封装）、`db/migrations.rs`（`MIGRATIONS` + `user_version`）、`db/repositories.rs`（sessions/versions/annotations/apply_history）、`snapshot/mod.rs`（SnapshotStore + tree/commit writer）、`snapshot/materialize.rs`、`snapshot/independence.rs`（copy-reachable / verify closure）、`apply_journal.rs`（Apply 事务与 undo）。SQLite 单写者（专用线程或 `Mutex<Connection>`）；长耗时 snapshot/commit/materialize 在阻塞线程池执行；数据库事务只包 SQL，不包长文件 I/O；`apply_history` 记录 tx_id + journal 路径 + 版本/选择范围以便撤销与审计。根对象通过 SQLite roots 表 + 私有库 mark-sweep 做应用级 GC；不要依赖用户仓库的对象生命周期。

### 10.3 与 spec 架构要求的对应

- UI 不直接操作 Git/SQLite：UI 只调用 service 层异步命令；`git-backend` 只读且无 GPUI 依赖；`persistence` 无 GUI 依赖；Diff engine 使用 `diff_trees`/blob 内容，不暴露 gix 内部结构。
- 创建版本不污染用户真实工作区：所有写入发生 app data 下的私有对象库与物化目录；已用测试证明 gix 读取路径对用户 `.git` 零改动。
- Apply：预检（版本内容 vs 当前工作区 + 外部修改检测）→ 事务 journal/backup → 写入 → SQLite 记录；不自动 commit/push/reset/checkout；Undo 通过 journal。

---

## 11. 复用评估与许可证

| 依赖 | 版本 | 许可证 | MSRV / 来源 | 复用决策 |
|---|---|---|---|---|
| `gix` 及 `gix-*` | 0.91.0 | MIT OR Apache-2.0 | rust-version 1.95（本机 1.100.1 满足） | **直接依赖**（crates.io 镜像），固定 `=0.91.0` 并保留集成测试；0.x API 变动大（0.91 已新增 `add_worktree` 等），不要直接抄旧文档。无需 vendor/fork。 |
| `gix-worktree-state` | 0.38.0 | 随 gix 生态 | 由 `worktree-mutation` 引入；0.91 的 `Repository::add_worktree` 依赖它 | 仅在需要 gix 创建 linked worktree 时启用；产品若遵守建议（不用用户 worktree）可去掉 |
| `rusqlite` | 0.44.0 | MIT | rust-version 1.89.0 | **直接依赖**，`future = ["bundled"]`，自带 SQLite 3.55.0，无系统库依赖 |
| `libsqlite3-sys` | 0.41.0 | MIT | rust-version 1.88.0；SQLite 本体 Public Domain | 由 rusqlite bundled 间接引入；构建需 C 编译器（已确认 MSVC 可用） |
| `tree-sitter` | 0.27.3 | MIT | rust-version 1.90 | 语法高亮/解析后续可直接评估；当前 spike 只验证可行性 |
| `tree-sitter-rust` / `tree-sitter-c` | 0.24.2 / 0.24.2 | MIT | 通过 `tree-sitter-language` 0.1.9（MIT）兼容 | 同上；注意每个语法 crate 的 C 编译成本 |
| `cc` / `find-msvc-tools` | 1.14.0 / 0.1.18 | 构建期依赖 | 随依赖引入 | 仅构建期，无需产品层处理 |

未复用/复制上游 `lenz`、`diffie-rs`、`gpui-kit` 的任何代码；本 topic 未涉及这些上游。gix 本身依赖 `gix-diff`/`gix-imara-diff`/`gix-status` 等，与 spec 指定的 imara-diff 方向一致（但 UI diff-engine 仍建议直接依赖 imara-diff 0.2.0，避免暴露 gix 结构，由 topic 其他 investigator 验证）。

---

## 12. 风险与未验证项

1. **alternates + gc**：已实测会失效；若产品仍想使用 alternates 必须自行验证对象闭包并对缺失做恢复，否则一律用独立对象库。
2. **私有对象所有权检查**：`repo.write_object/write_blob` 在 alternate 命中时不写主库；gix 没有公开的“仅检查主库”便捷 API（`exists_without_refresh` 包含 alternate）。生产须封装强制写入并自检主 loose/pack 存在性（例如按 loose 路径或私有 store index 检查），或永不启用 alternates。
3. **gix 0.91 较新/API 变化**：`add_worktree`、`Filter` 等 API 与旧版 gix 文档不同；升级需重跑集成测试。gix 0.91 尚未验证大仓库性能、`parallel` 特性、pack 对象、submodule 真仓库、SHA-256 仓库、packed-refs/alternates 链。
4. **gix discover/open 路径前缀**：`\\?\` 差异需统一规范化；不要在 UI/DB 中原样保存混合形式路径。
5. **长路径**：本机 `LongPathsEnabled=1`，408 字符普通路径成功；未验证禁用该策略的机器。建议所有路径使用 `\\?\` 并做越界校验。
6. **rename 替换的元数据**：目标原 ACL/时间戳/ADS/只读位不会由 temp→target rename 继承；产品若要求“保留目标 ACL/时间戳”必须额外复制元数据或验证 `ReplaceFileW`。当前 fs_tx 预检拒绝只读目标，undo 只保留内容+只读标记，不含 ACL/时间戳/ADS。
7. **fs_tx 崩溃恢复**：实现了 `recover_transaction`，但只在“已提交”“回滚完成”状态上测试，未做真实 kill/断电注入；`done=false` 但目标已被替换的极小窗口需要按内容哈希进一步校对。
8. **Windows 文件名规则**：设备名、尾随点/空格、ADS、8.3 短名别名、重解析点、符号链接/硬链接未在预检中处理；生产需补充。
9. **EOL/编码**：gix filter 已验证 autocrlf 与 `.gitattributes`，但未覆盖 `working-tree-encoding`（UTF-16/GBK 等）、`ident`、外部 clean/smudge driver、BOM 检测与保留；Apply 与 Version 物化必须显式设计这些。
10. **materialize/commit_dir_changes 的 symlink/submodule**：仅最小占位处理；Windows 无 symlink 权限时 Link 作为普通文本文件处理；submodule 不做仓库递归分析。
11. **SQLite**：WAL 在网络盘/同步盘（OneDrive/Dropbox）可能不可靠，应把 app data 放在本地目录并考虑 `journal_mode=DELETE` 回退；大迁移/备份/加密 SQLCipher 未评估；`Connection` 不能跨线程共享 `&`。
12. **tree-sitter**：已验证两个语法可编译解析，但尚未评估与 syntect 的取舍、更多语法编译时间/二进制体积、增量解析与错误恢复性能。
13. **编译耗时波动**：measured 并发构建环境下差异较大（gix-only 60–94 s）；需在独占机器上复测基线。
14. **MSVC 版本选择**：默认可能选中 Insiders v18.13 的 14.29 而非 Community 14.52；虽然当前编译成功，CI/其他机器应显式固定 `VCToolsVersion` 或在构建文档中要求可复现的工具集。

---

## 13. 复现命令与产物

```powershell
# 1) C 工具链探针（普通 shell，无 vcvars）
cd E:\codex_ws\ai-diff-rs\spikes\git-store\toolchain-probe
cargo build
.\target\debug\toolchain-probe.exe
cargo run --quiet --bin find_cc   # 需设置 OPT_LEVEL/TARGET/HOST/DEBUG/CARGO_CFG_TARGET_*，见 env-info.txt

# 2) 主 spike 测试（默认启用 gix + sqlite + fs-tx）
cd E:\codex_ws\ai-diff-rs\spikes\git-store
cargo test -- --nocapture --test-threads=1

# 3) 干净编译耗时（独立 target 目录）
$env:CARGO_TARGET_DIR = 'target-clean-gix'
cargo build --lib --no-default-features --features gix
$env:CARGO_TARGET_DIR = 'target-clean-sqlite'
cargo build --lib --no-default-features --features sqlite
$env:CARGO_TARGET_DIR = 'target-clean-full'
cargo build --lib
```

产物清单（均在 `E:\codex_ws\ai-diff-rs` 下）：

- 报告：`docs\research\06-gix-sqlite-fs.md`
- Spike：`spikes\git-store\Cargo.toml`、`spikes\git-store\src\{lib,git_probe,snapshot_store,fs_tx,db}.rs`
- 测试：`spikes\git-store\tests\{gix_basics,snapshot_store,win_fs,fs_tx,sqlite}.rs`、`tests\common\mod.rs`
- 工具链探针：`spikes\git-store\toolchain-probe\Cargo.toml`、`src\main.rs`、`src\bin\find_cc.rs`
- 日志：`spikes\git-store\env-info.txt`、`test-run.log`、`test-run-detail.log`、`build-clean-gix-only.log`、`build-clean-sqlite-only.log`、`build-clean-full.log`、`toolchain-probe\build-plain.log`、`toolchain-probe\build-rusqlite-vv.log`

---

## 附录：编译验证过的关键 API 片段汇总

> 下列片段均在本 spike 中编译并通过测试；完整实现见 `spikes/git-store/src/*.rs` 与 `tests/*.rs`。

```rust
// 1) gix 最小特性（Cargo.toml）
gix = { version = "=0.91.0", default-features = false, features = ["sha1", "worktree-mutation"] }

// 2) 打开/发现/HEAD
let repo = gix::open(std::fs::canonicalize(&path)?)?;
let head = repo.head()?;
let unborn = head.is_unborn();
let detached = head.is_detached();
let branch = head.referent_name().map(|n| n.to_string());
let commit_id = repo.head_commit()?.id().detach();
let tree_id = repo.head_commit()?.tree_id()?.detach();
let tree_or_empty = repo.head_tree_id_or_empty()?.detach();

// 3) tree walk / blob
let tree = repo.find_tree(tree_id)?;
for e in tree.iter() {
    let e = e?;
    let mode = u32::from(e.mode().value());
    let kind = e.kind(); // Blob | BlobExecutable | Link | Commit | Tree
    let oid = e.oid().to_owned();
    let name = e.filename().to_string();
}
let data = repo.find_blob(oid)?.data.clone();

// 4) index
let index = repo.open_index()?;
for e in index.entries() {
    let path = e.path(&index).to_string();
    let stage = e.stage_raw();
    let _ = e.mode.bits();
    let _ = e.id;
    let intent = e.flags.contains(gix::index::entry::Flags::INTENT_TO_ADD);
    let skip = e.flags.contains(gix::index::entry::Flags::SKIP_WORKTREE);
    let assume = e.flags.contains(gix::index::entry::Flags::ASSUME_VALID);
}

// 5) status 迭代
let platform = repo.status(gix::progress::Discard)?
    .untracked_files(gix::status::UntrackedFiles::Files);
let iter = platform.into_iter(Vec::<gix::bstr::BString>::new())?;
for item in iter {
    match item? {
        gix::status::Item::TreeIndex(change) => {
            use gix::diff::index::ChangeRef as C;
            match change {
                C::Addition { location, id, .. } => {}
                C::Deletion { location, id, .. } => {}
                C::Modification { location, previous_entry_mode, previous_id, entry_mode, id, .. } => {}
                C::Rewrite { source_location, location, copy, .. } => {}
            }
        }
        gix::status::Item::IndexWorktree(iw) => match iw {
            gix::status::index_worktree::Item::Modification { rela_path, status, .. } => {}
            gix::status::index_worktree::Item::DirectoryContents { entry, .. } => {}
            gix::status::index_worktree::Item::Rewrite { source, dirwalk_entry, copy, .. } => {}
        },
    }
}
// 工作区 rename 检测（opt-in）：
let platform = repo.status(gix::progress::Discard)?
    .untracked_files(gix::status::UntrackedFiles::Files)
    .index_worktree_rewrites(Some(gix::diff::Rewrites::default()));
let iter = platform.into_iter(Vec::<gix::bstr::BString>::new())?;

// 6) 过滤器
let (mut pipeline, index) = repo.filter_pipeline(None)?;
let path = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(Path::new("f.txt"))?);
let outcome = pipeline.convert_to_worktree(
    blob,
    &path,
    gix::filter::plumbing::pipeline::convert::to_worktree::Options {
        can_delay: gix::filter::plumbing::driver::apply::Delay::Forbid,
        unknown_encoding: gix::filter::plumbing::pipeline::convert::to_worktree::UnknownEncoding::Fail,
    },
)?;
let mut outcome = pipeline.convert_to_git(std::io::Cursor::new(&wt_bytes), Path::new("f.txt"), &index)?;
let mut git_bytes = Vec::new();
outcome.read_to_end(&mut git_bytes)?;
let oid = gix::objs::compute_hash(repo.object_hash(), gix::objs::Kind::Blob, &git_bytes)?;

// 7) 私有 snapshot store
gix::init_bare(&git_dir)?;
// 写 objects/info/alternates；重新 gix::open 加载
use gix::objs::Write as _;
let oid = repo.objects.write_buf(gix::objs::Kind::Blob, &bytes)?;      // 强制写主库
let mut buf = Vec::new();
commit.write_to(&mut buf)?; // gix::objs::WriteTo
let commit_oid = repo.objects.write_buf(gix::objs::Kind::Commit, &buf)?;

// 8) worktree add
let (_repo, outcome) = user_repo.add_worktree(
    &dest,
    gix::worktree::add::Head::Detached(commit_id),
    gix::progress::Discard,
    &std::sync::atomic::AtomicBool::new(false),
)?;

// 9) rusqlite
let conn = rusqlite::Connection::open(&db_path)?;
conn.busy_timeout(std::time::Duration::from_millis(5000))?;
let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
```
