//! 文件内容读取：HEAD / Index / 工作区 / 任意提交，以及 worktree→git 的 clean 过滤。

use std::io::Read;
use std::path::Path;

use gix::bstr::ByteSlice;

use crate::error::GitError;
use crate::repo::{GitRepo, resolve_commit};
use crate::util::validate_rel_path;

impl GitRepo {
    /// 读取 HEAD 提交中指定路径的 blob 原始字节。
    ///
    /// 路径不存在、指向目录/子模块条目，或 HEAD 为 unborn 时返回 `Ok(None)`。
    pub fn read_head_file(&self, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let rel = validate_rel_path(path)?;
        let repo = self.local();
        let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
        if head.is_unborn() {
            return Ok(None);
        }
        let commit = repo
            .head_commit()
            .map_err(|e| GitError::git("读取 HEAD 提交", e))?;
        let tree = commit
            .tree()
            .map_err(|e| GitError::git(format!("读取 HEAD 树 `{rel}`"), e))?;
        read_blob_at_path(&repo, &tree, &rel)
    }

    /// 读取任意提交中指定路径的 blob 原始字节。
    ///
    /// `commit` 接受完整/缩写十六进制 ID、分支名或 `HEAD~n` 等修订版本语法；
    /// 路径不存在或不是普通/可执行/符号链接条目时返回 `Ok(None)`。
    pub fn read_file_at(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let rel = validate_rel_path(path)?;
        let repo = self.local();
        let commit_obj = resolve_commit(&repo, commit)?;
        let tree = commit_obj
            .tree()
            .map_err(|e| GitError::git(format!("读取提交 `{commit}` 的树"), e))?;
        read_blob_at_path(&repo, &tree, &rel)
    }

    /// 读取 index stage 0 中指定路径的 blob 原始字节（即暂存后的内容）。
    ///
    /// 路径不在 index 中、只有冲突 stage 1/2/3 条目，或仓库尚无 index 文件时返回 `Ok(None)`。
    pub fn read_index_file(&self, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let rel = validate_rel_path(path)?;
        let repo = self.local();
        if !index_file_exists(&repo)? {
            return Ok(None);
        }
        let index = repo
            .open_index()
            .map_err(|e| GitError::git("读取 index", e))?;
        for entry in index.entries() {
            if entry.stage_raw() != 0 || entry.path(&index).as_bytes() != rel.as_bytes() {
                continue;
            }
            // 子模块（gitlink）与目录条目没有本仓库内的 blob，视为不可读（与 HEAD 树读取一致）。
            if entry.mode == gix::index::entry::Mode::COMMIT
                || entry.mode == gix::index::entry::Mode::DIR
            {
                return Ok(None);
            }
            let blob = repo
                .find_blob(entry.id)
                .map_err(|e| GitError::git(format!("读取 index blob `{rel}`"), e))?;
            return Ok(Some(blob.data.clone()));
        }
        Ok(None)
    }

    /// 从磁盘读取工作区中指定路径的原始字节（不经过任何过滤器 / 编码转换）。
    ///
    /// 文件不存在、路径是目录，或仓库为 bare 时返回 `Ok(None)`；bare 仓库请用
    /// [`GitRepo::workdir`] 区分。其他 IO 错误返回 [`GitError::Io`]。
    pub fn read_worktree_file(&self, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let rel = validate_rel_path(path)?;
        let Some(workdir) = self.workdir.as_ref() else {
            return Ok(None);
        };
        let file = workdir.join(&rel);
        match std::fs::metadata(&file) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(GitError::Io { path: file, source }),
        }
        let data = std::fs::read(&file).map_err(|source| GitError::Io { path: file, source })?;
        Ok(Some(data))
    }

    /// 读取工作区文件并应用 clean 过滤器（`core.autocrlf`、`.gitattributes` 的 `text` / `eol` 等），
    /// 返回 git 内部存储形式（git form）的字节。
    ///
    /// 这样得到的内容可直接与 HEAD / index 中的 blob 比较，避免 CRLF↔LF 转换污染 Diff；
    /// 文件不存在、为目录或仓库为 bare 时返回 `Ok(None)`。该操作只读，不写对象库与 index。
    pub fn worktree_file_in_git_form(&self, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let rel = validate_rel_path(path)?;
        let Some(raw) = self.read_worktree_file(&rel)? else {
            return Ok(None);
        };
        Ok(Some(self.worktree_bytes_in_git_form(&rel, &raw)?))
    }

    /// 把任意「工作区形式」（worktree form）字节按仓库 clean 过滤器转换为 Git 存储形式字节。
    ///
    /// 结果与 `git hash-object --stdin --path=<path>` 的过滤结果一致，可用于把快照中的
    /// Original（工作区原始字节）与 HEAD / Index（Git 存储形式）按 Git 规则比较，而不必
    /// 读取磁盘上的当前文件。`path` 用于匹配 `core.autocrlf` 配置与 `.gitattributes` 规则。
    ///
    /// 仓库为 bare（没有工作区）时返回 [`GitError::NoWorktree`]；该操作只读，不写对象库与 index。
    pub fn worktree_bytes_in_git_form(
        &self,
        path: &str,
        worktree_bytes: &[u8],
    ) -> Result<Vec<u8>, GitError> {
        let rel = validate_rel_path(path)?;
        if self.workdir.is_none() {
            return Err(GitError::NoWorktree {
                path: self.git_dir.clone(),
            });
        }
        let repo = self.local();
        let (mut pipeline, index) = repo
            .filter_pipeline(None)
            .map_err(|e| GitError::git(format!("初始化 clean 过滤器 `{rel}`"), e))?;
        let index_state: &gix::index::State = &index;
        let mut outcome = pipeline
            .convert_to_git(
                std::io::Cursor::new(worktree_bytes),
                Path::new(&rel),
                index_state,
            )
            .map_err(|e| GitError::git(format!("clean 过滤 `{rel}`"), e))?;
        let mut git_bytes = Vec::new();
        outcome
            .read_to_end(&mut git_bytes)
            .map_err(|e| GitError::git(format!("读取 clean 过滤结果 `{rel}`"), e))?;
        Ok(git_bytes)
    }
}

/// 判断 index 文件是否存在；不存在视为空 index（不触发任何写入）。
pub(crate) fn index_file_exists(repo: &gix::Repository) -> Result<bool, GitError> {
    let index_path = repo.index_path();
    match std::fs::metadata(&index_path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(GitError::Io {
            path: index_path,
            source,
        }),
    }
}

/// 在给定 tree 中查找路径并返回其 blob 原始字节；不存在或不是 blob 类条目时返回 `Ok(None)`。
fn read_blob_at_path(
    repo: &gix::Repository,
    tree: &gix::Tree<'_>,
    rel: &str,
) -> Result<Option<Vec<u8>>, GitError> {
    let entry = tree
        .lookup_entry_by_path(rel)
        .map_err(|e| GitError::git(format!("查找路径 `{rel}`"), e))?;
    let Some(entry) = entry else {
        return Ok(None);
    };
    if !entry.mode().is_blob_or_symlink() {
        return Ok(None);
    }
    let blob = repo
        .find_blob(entry.id().detach())
        .map_err(|e| GitError::git(format!("读取 blob `{rel}`"), e))?;
    Ok(Some(blob.data.clone()))
}
