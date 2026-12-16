//! 公共数据类型定义（不暴露 gix 内部类型，全部为纯数据）。

/// 单文件变更类型，用于工作区状态与提交间树差异。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    /// 新增文件。
    Added,
    /// 修改文件内容或可执行位。
    Modified,
    /// 删除文件。
    Deleted,
    /// 重命名（相似度检测），配合路径中的旧路径使用。
    Renamed,
    /// 类型变化（文件 ↔ 符号链接 / 子模块目录等）。
    TypeChange,
}

/// 当前 HEAD 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadInfo {
    /// 当前分支引用全名（例如 `refs/heads/main`）；detached HEAD 时为 `None`。
    pub branch: Option<String>,
    /// HEAD 指向的提交完整十六进制对象 ID；unborn HEAD 时为 `None`。
    pub commit: Option<String>,
    /// 是否为 detached HEAD。
    pub detached: bool,
    /// 是否为 unborn HEAD（当前分支尚无任何提交）。
    pub unborn: bool,
}

/// 工作区状态中的单个路径条目（暂存 / 未暂存 / 未跟踪 / 冲突合并后的视图）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// 仓库相对路径，始终使用 `/` 分隔。
    pub path: String,
    /// 暂存区变更（HEAD ↔ Index）；没有暂存变更时为 `None`。
    pub staged: Option<ChangeKind>,
    /// 工作区变更（Index ↔ Worktree）；没有未暂存变更时为 `None`。
    pub unstaged: Option<ChangeKind>,
    /// 是否为未跟踪文件（遵守 `.gitignore`，被忽略的文件不会出现）。
    pub untracked: bool,
    /// 是否存在未解决的合并冲突（index stage 1/2/3）；冲突条目的 `staged` / `unstaged` 为 `None`。
    pub conflicted: bool,
    /// 重命名来源路径（仅 `Renamed` 时有值；暂存重命名优先于未暂存重命名）。
    pub renamed_from: Option<String>,
}

/// 提交列表条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    /// 提交完整十六进制对象 ID。
    pub id: String,
    /// 缩写对象 ID（按仓库对象数量自动取长，至少 7 位，与 `git log --oneline` 类似）。
    pub short_id: String,
    /// 提交消息摘要（第一段折叠空白后的单行）。
    pub summary: String,
    /// 作者名。
    pub author_name: String,
    /// 作者邮箱。
    pub author_email: String,
    /// 作者时间，Unix 秒。
    pub time: i64,
    /// 父提交完整十六进制 ID 列表（根提交为空）。
    pub parent_ids: Vec<String>,
}

/// 一个 git 对象中的文件条目（HEAD 树或 Index）：原始字节与 blob 元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    /// 仓库相对路径（`/` 分隔）。
    pub path: String,
    /// 是否带可执行位。
    pub executable: bool,
    /// blob 对象 ID（完整十六进制）。
    pub blob_id: String,
    /// 原始 blob 字节（git 存储形式）。
    pub bytes: Vec<u8>,
}

/// 工作区中的一个文件（原始磁盘字节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeFile {
    /// 仓库相对路径（`/` 分隔）。
    pub path: String,
    /// 可执行位（取 Index 模式；未跟踪文件为 `false`）。
    pub executable: bool,
    /// 磁盘上的原始字节（保留 BOM / CRLF / 二进制内容）。
    pub bytes: Vec<u8>,
}

/// 工作区快照文件列表与未跟踪路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeListing {
    /// 跟踪且存在于磁盘的文件与未跟踪非忽略文件，按路径排序。
    pub files: Vec<WorktreeFile>,
    /// 未跟踪且未被忽略的路径（排序）。
    pub untracked_paths: Vec<String>,
}

/// 两个树（提交）之间的单个文件变化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeChange {
    /// 变更后的路径（仓库相对，`/` 分隔）；删除时为被删除的路径。
    pub path: String,
    /// 重命名时的旧路径；其余变更类型为 `None`。
    pub old_path: Option<String>,
    /// 变更类型。
    pub kind: ChangeKind,
    /// 旧版本 blob 对象 ID（十六进制）；新增时 `None`。
    pub old_blob: Option<String>,
    /// 新版本 blob 对象 ID（十六进制）；删除时 `None`。
    pub new_blob: Option<String>,
}

/// 单行 blame 归属（逐行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// 行号（1 开始，对应被 blame 的内容）。
    pub line: u32,
    /// 引入该行的提交完整十六进制 ID；未提交的本地改动为 `None`。
    pub commit: Option<String>,
    /// 缩写提交 ID（未提交为空字符串）。
    pub short_commit: String,
    /// 作者名。
    pub author: String,
    /// 作者时间（Unix 秒）。
    pub author_time: i64,
    /// 提交摘要（未提交时由界面忽略）。
    pub summary: String,
}

/// 一个文件的逐行 blame 结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileBlame {
    /// 仓库相对路径（`/` 分隔）。
    pub path: String,
    /// 逐行归属，按行号升序（1 开始）。
    pub lines: Vec<BlameLine>,
}
