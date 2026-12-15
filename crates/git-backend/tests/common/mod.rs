//! Shared helpers to build fixture repositories with the git CLI.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Build a `git` command isolated from the developer's global / system git config.
fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_command(dir, args)
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn git {args:?}: {e}"));
    if !out.status.success() {
        panic!(
            "git {:?} failed in {} with {:?}\nstdout:\n{}\nstderr:\n{}",
            args,
            dir.display(),
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

pub fn git_raw(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = git_command(dir, args)
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn git {args:?}: {e}"));
    assert!(
        out.status.success(),
        "git {:?} failed\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

pub fn git_allow_fail(dir: &Path, args: &[&str]) -> Output {
    git_command(dir, args).output().expect("spawn git")
}

pub fn git_with_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> String {
    let mut cmd = git_command(dir, args);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let out = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn git {args:?}: {e}"));
    if !out.status.success() {
        panic!(
            "git {:?} failed with {:?}\nstdout:\n{}\nstderr:\n{}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

fn git_with_stdin(dir: &Path, args: &[&str], bytes: &[u8]) -> String {
    let mut child = git_command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git with stdin");
    child
        .stdin
        .as_mut()
        .expect("stdin pipe")
        .write_all(bytes)
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait git");
    assert!(
        out.status.success(),
        "git {:?} failed\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

pub fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main", "."]);
    git(dir, &["config", "user.email", "tester@example.com"]);
    git(dir, &["config", "user.name", "Tester"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    git(dir, &["config", "core.safecrlf", "false"]);
    git(dir, &["config", "core.filemode", "false"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
}

pub fn write_file(root: &Path, rel: &str, bytes: &[u8]) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, bytes).unwrap();
}

pub fn read_file(root: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(root.join(rel)).unwrap()
}

pub fn repo_dir(temp: &tempfile::TempDir) -> PathBuf {
    temp.path().join("repo")
}

pub fn commit_all(dir: &Path, msg: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

/// Commit with fixed author/committer timestamp (unix seconds, UTC) for deterministic history order.
pub fn commit_all_at(dir: &Path, msg: &str, timestamp_secs: i64) -> String {
    git(dir, &["add", "-A"]);
    let date = format!("{timestamp_secs} +0000");
    git_with_env(
        dir,
        &["commit", "-q", "-m", msg],
        &[
            ("GIT_AUTHOR_DATE", date.as_str()),
            ("GIT_COMMITTER_DATE", date.as_str()),
        ],
    );
    git(dir, &["rev-parse", "HEAD"])
}

pub fn write_blob(dir: &Path, bytes: &[u8]) -> String {
    git_with_stdin(dir, &["hash-object", "-w", "--stdin"], bytes)
}

pub fn hash_object_stdin(dir: &Path, bytes: &[u8]) -> String {
    git_with_stdin(dir, &["hash-object", "--stdin"], bytes)
}

/// 按 `path` 的属性计算 stdin 字节在 clean 过滤后的 blob ID（等价于 git 存储形式哈希）。
pub fn hash_object_path_stdin(dir: &Path, path: &str, bytes: &[u8]) -> String {
    git_with_stdin(
        dir,
        &["hash-object", "--stdin", &format!("--path={path}")],
        bytes,
    )
}

/// Canonicalize a path and strip the Windows verbatim prefix, for comparing paths with the API output.
pub fn plain_path(path: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        canonical
    }
}
