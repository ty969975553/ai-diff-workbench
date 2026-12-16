//! 快照捕获辅助：只读列出 HEAD 树、Index stage-0 与工作区（含未跟踪、排除忽略）文件。
//!
//! 这些只读接口仅服务于 `rw-service` 创建 BaseSnapshot 与快照对比，不写用户仓库；
//! 工作区列表把「跟踪且存在于磁盘的文件」与「未跟踪且未被忽略的文件」合并，
//! 已删除的工作区跟踪文件不会出现。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use gix::objs::tree::EntryKind;

use crate::content::index_file_exists;
use crate::error::GitError;
use crate::repo::GitRepo;
use crate::status::collect_status;
use crate::types::{TreeFile, WorktreeFile, WorktreeListing};

impl GitRepo {
    /// 列出 HEAD 提交树中的全部文件（跳过目录、子模块与符号链接目标不可读项），按路径排序。
    ///
    /// 返回每个文件的 `/` 分隔路径、可执行位、blob 十六进制 ID 与原始字节；
    /// HEAD 为 unborn 时返回空列表。`cancel` 置位时返回 [`GitError::Cancelled`]。
    pub fn head_tree_files(&self, cancel: &AtomicBool) -> Result<Vec<TreeFile>, GitError> {
        check_cancel(cancel)?;
        let repo = self.local();
        let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
        if head.is_unborn() {
            return Ok(Vec::new());
        }
        let commit = repo
            .head_commit()
            .map_err(|e| GitError::git("读取 HEAD 提交", e))?;
        let tree = commit
            .tree()
            .map_err(|e| GitError::git("读取 HEAD 树", e))?;
        let mut entries = Vec::new();
        collect_tree_entries(&repo, tree.id().detach(), "", &mut entries, cancel)?;
        let mut out = Vec::with_capacity(entries.len());
        for (path, executable, oid) in entries {
            check_cancel(cancel)?;
            let blob = repo
                .find_blob(oid)
                .map_err(|e| GitError::git(format!("读取 HEAD blob `{path}`"), e))?;
            out.push(TreeFile {
                path,
                executable,
                blob_id: oid.to_hex().to_string(),
                bytes: blob.data.clone(),
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// 列出 HEAD 提交树中的全部文件路径（不含目录与子模块），按路径排序（轻量：不读取 blob）。
    ///
    /// HEAD 为 unborn 时返回空列表；`cancel` 置位时返回 [`GitError::Cancelled`]。
    pub fn head_tree_paths(&self, cancel: &AtomicBool) -> Result<Vec<String>, GitError> {
        check_cancel(cancel)?;
        let repo = self.local();
        let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
        if head.is_unborn() {
            return Ok(Vec::new());
        }
        let commit = repo
            .head_commit()
            .map_err(|e| GitError::git("读取 HEAD 提交", e))?;
        let tree = commit
            .tree()
            .map_err(|e| GitError::git("读取 HEAD 树", e))?;
        let mut entries = Vec::new();
        collect_tree_entries(&repo, tree.id().detach(), "", &mut entries, cancel)?;
        let mut paths: Vec<String> = entries.into_iter().map(|(path, _, _)| path).collect();
        paths.sort();
        Ok(paths)
    }

    /// 列出 Index 中 stage-0 的文件（冲突 stage 1/2/3 与子模块条目被跳过），按路径排序。
    pub fn index_files(&self, cancel: &AtomicBool) -> Result<Vec<TreeFile>, GitError> {
        check_cancel(cancel)?;
        let repo = self.local();
        let entries = index_stage0_entries(&repo, cancel)?;
        let mut out = Vec::with_capacity(entries.len());
        for (path, executable, oid) in entries {
            check_cancel(cancel)?;
            let blob = repo
                .find_blob(oid)
                .map_err(|e| GitError::git(format!("读取 Index blob `{path}`"), e))?;
            out.push(TreeFile {
                path,
                executable,
                blob_id: oid.to_hex().to_string(),
                bytes: blob.data.clone(),
            });
        }
        Ok(out)
    }

    /// 捕获工作区文件快照：跟踪文件（存在于磁盘）的原始字节 + 未跟踪且未被忽略的文件。
    ///
    /// 可执行位取 Index 模式（未跟踪文件为 `false`）；已删除的工作区跟踪文件不出现；
    /// 忽略文件（`.gitignore`）不出现。同时返回排序后的未跟踪路径列表。
    pub fn worktree_snapshot_files(
        &self,
        cancel: &AtomicBool,
    ) -> Result<WorktreeListing, GitError> {
        check_cancel(cancel)?;
        let Some(workdir) = self.workdir.clone() else {
            return Err(GitError::NoWorktree {
                path: self.git_dir.clone(),
            });
        };
        let repo = self.local();
        let status = collect_status(&repo, cancel)?;
        let mut paths: BTreeSet<String> = BTreeSet::new();
        let mut untracked_paths = Vec::new();
        for entry in &status {
            if entry.untracked {
                untracked_paths.push(entry.path.clone());
            }
            paths.insert(entry.path.clone());
        }
        let head = repo.head().map_err(|e| GitError::git("读取 HEAD", e))?;
        if !head.is_unborn() {
            let commit = repo
                .head_commit()
                .map_err(|e| GitError::git("读取 HEAD 提交", e))?;
            let tree = commit
                .tree()
                .map_err(|e| GitError::git("读取 HEAD 树", e))?;
            let mut entries = Vec::new();
            collect_tree_entries(&repo, tree.id().detach(), "", &mut entries, cancel)?;
            for (path, _, _) in entries {
                paths.insert(path);
            }
        }
        let index_entries = index_stage0_entries(&repo, cancel)?;
        let mut executable: BTreeMap<String, bool> = BTreeMap::new();
        for (path, exec, _) in index_entries {
            executable.insert(path.clone(), exec);
            paths.insert(path);
        }
        let mut files = Vec::new();
        for path in paths {
            check_cancel(cancel)?;
            let exec = executable.get(&path).copied().unwrap_or(false);
            let target = join_rel(&workdir, &path);
            if let Some(bytes) = read_regular_file(&target)? {
                files.push(WorktreeFile {
                    path,
                    executable: exec,
                    bytes,
                });
            }
        }
        untracked_paths.sort();
        untracked_paths.dedup();
        Ok(WorktreeListing {
            files,
            untracked_paths,
        })
    }
}

/// 取消标志置位时返回 [`GitError::Cancelled`]。
fn check_cancel(cancel: &AtomicBool) -> Result<(), GitError> {
    if cancel.load(Ordering::Relaxed) {
        Err(GitError::Cancelled)
    } else {
        Ok(())
    }
}

/// 递归收集 tree 下的文件条目（跳过 tree 与 gitlink 子模块）。
fn collect_tree_entries(
    repo: &gix::Repository,
    tree_id: gix::ObjectId,
    prefix: &str,
    out: &mut Vec<(String, bool, gix::ObjectId)>,
    cancel: &AtomicBool,
) -> Result<(), GitError> {
    check_cancel(cancel)?;
    let tree = repo
        .find_tree(tree_id)
        .map_err(|e| GitError::git("遍历 tree", e))?;
    for entry in tree.iter() {
        check_cancel(cancel)?;
        let entry = entry.map_err(|e| GitError::git("读取 tree 条目", e))?;
        let name = entry.filename().to_string();
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        match entry.kind() {
            EntryKind::Tree => {
                collect_tree_entries(repo, entry.oid().to_owned(), &path, out, cancel)?;
            }
            EntryKind::Commit => {}
            kind => {
                out.push((
                    path,
                    kind == EntryKind::BlobExecutable,
                    entry.oid().to_owned(),
                ));
            }
        }
    }
    Ok(())
}

/// 收集 Index 中 stage-0 文件条目（路径、可执行位、blob ID），按路径排序。
fn index_stage0_entries(
    repo: &gix::Repository,
    cancel: &AtomicBool,
) -> Result<Vec<(String, bool, gix::ObjectId)>, GitError> {
    if !index_file_exists(repo)? {
        return Ok(Vec::new());
    }
    let index = repo
        .open_index()
        .map_err(|e| GitError::git("读取 index", e))?;
    let mut out = Vec::new();
    for entry in index.entries() {
        check_cancel(cancel)?;
        if entry.stage_raw() != 0 {
            continue;
        }
        if entry.mode == gix::index::entry::Mode::COMMIT
            || entry.mode == gix::index::entry::Mode::DIR
        {
            continue;
        }
        let path = entry.path(&index).to_string();
        let executable = entry.mode == gix::index::entry::Mode::FILE_EXECUTABLE;
        out.push((path, executable, entry.id));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// 读取常规文件原始字节；不存在或不是普通文件返回 `Ok(None)`。
fn read_regular_file(path: &std::path::Path) -> Result<Option<Vec<u8>>, GitError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(GitError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    }
    let data = std::fs::read(path).map_err(|source| GitError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Some(data))
}

/// 把 `/` 分隔的相对路径安全拼接到工作区根目录。
fn join_rel(base: &std::path::Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for segment in rel.split('/') {
        out.push(segment);
    }
    out
}
