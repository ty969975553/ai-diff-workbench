//! 服务层集成测试公共辅助：真实 git CLI 仓库、文件读写与仓库指纹。

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use tempfile::TempDir;

/// 运行 git 命令并在失败时带 stderr 抛出。
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to spawn git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// 初始化一个测试仓库（关闭自动换行转换，固定提交身份）。
pub fn init_repo(dir: &Path) {
    git(dir, &["init"]);
    git(dir, &["config", "user.name", "Tester"]);
    git(dir, &["config", "user.email", "tester@example.com"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    git(dir, &["config", "core.safecrlf", "false"]);
}

/// 写文件（自动创建父目录）。
pub fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, bytes).expect("write file");
}

/// 读取文件字节。
pub fn read_bytes(path: &Path) -> Vec<u8> {
    fs::read(path).expect("read file")
}

/// 提交当前工作区全部文件。
pub fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-m", message]);
}

/// 构造带初始提交的真实 Git 仓库。
pub fn repo_with_files(files: &[(&str, &[u8])]) -> TempDir {
    let temp = tempfile::tempdir().expect("tempdir");
    init_repo(temp.path());
    for (path, bytes) in files {
        write_bytes(&temp.path().join(path), bytes);
    }
    commit_all(temp.path(), "initial commit");
    temp
}

/// 仓库（含 `.git` 与工作区）的指纹：每个文件的相对路径、字节与修改时间。
pub fn fingerprint(root: &Path) -> Vec<(String, Vec<u8>, Option<SystemTime>)> {
    let mut out = Vec::new();
    collect_fingerprint(root, root, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn collect_fingerprint(
    root: &Path,
    current: &Path,
    out: &mut Vec<(String, Vec<u8>, Option<SystemTime>)>,
) {
    let mut entries: Vec<PathBuf> = fs::read_dir(current)
        .expect("read dir")
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        let metadata = fs::symlink_metadata(&path).expect("metadata");
        if metadata.is_dir() {
            collect_fingerprint(root, &path, out);
        } else {
            let rel = path
                .strip_prefix(root)
                .expect("strip prefix")
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&path).expect("read fingerprint file");
            out.push((rel, bytes, metadata.modified().ok()));
        }
    }
}

/// 当前仓库 HEAD 提交 ID。
pub fn head_commit(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"]).trim().to_owned()
}
