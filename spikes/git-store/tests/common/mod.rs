#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

static ENV_ONCE: Once = Once::new();

/// Isolate tests from the developer's global/system git config (and from gix reading them).
pub fn init_env() {
    ENV_ONCE.call_once(|| {
        std::env::set_var("GIT_CONFIG_GLOBAL", "NUL");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_TERMINAL_PROMPT", "0");
    });
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    init_env();
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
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
    init_env();
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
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

pub fn git_allow_fail(dir: &Path, args: &[&str]) -> std::process::Output {
    init_env();
    Command::new("git").current_dir(dir).args(args).output().expect("spawn git")
}

pub fn init_repo(dir: &Path) {
    init_env();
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

pub fn sha1_of(bytes: &[u8]) -> String {
    git_store::fs_tx::sha1_hex(bytes)
}
