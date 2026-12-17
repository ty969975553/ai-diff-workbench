//! Integration tests for HEAD tree path listing and per-line blame.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod common;

use common::*;
use rw_git_backend::{GitError, GitRepo};
use std::sync::atomic::AtomicBool;

#[test]
fn head_tree_paths_lists_tracked_files_sorted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "b.txt", b"b\n");
    write_file(&dir, "a/z.txt", b"z\n");
    write_file(&dir, "a/b.txt", b"b\n");
    commit_all(&dir, "base");
    // 未跟踪文件不进入 HEAD 树列表。
    write_file(&dir, "untracked.txt", b"u\n");

    let repo = GitRepo::open(&dir).unwrap();
    let cancel = AtomicBool::new(false);
    assert_eq!(
        repo.head_tree_paths(&cancel).unwrap(),
        vec!["a/b.txt", "a/z.txt", "b.txt"]
    );
    assert!(matches!(
        repo.head_tree_paths(&AtomicBool::new(true)),
        Err(GitError::Cancelled)
    ));

    let tmp_unborn = tempfile::tempdir().unwrap();
    let dir_unborn = repo_dir(&tmp_unborn);
    init_repo(&dir_unborn);
    let unborn = GitRepo::open(&dir_unborn).unwrap();
    assert!(unborn.head_tree_paths(&cancel).unwrap().is_empty());
}

#[test]
fn blame_file_attributes_worktree_and_uncommitted_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "src/lib.rs", b"line1\nline2\nline3\n");
    let first = commit_all_at(&dir, "first commit", 1_700_000_000);

    git(&dir, &["config", "user.name", "Second"]);
    git(&dir, &["config", "user.email", "second@example.com"]);
    write_file(&dir, "src/lib.rs", b"line1\nline2 changed\nline3\n");
    let second = commit_all_at(&dir, "second commit", 1_700_000_100);

    // 未提交的工作区修改：改第 3 行、追加第 4 行。
    write_file(
        &dir,
        "src/lib.rs",
        b"line1\nline2 changed\nline3 local\nline4 local\n",
    );

    let repo = GitRepo::open(&dir).unwrap();
    let cancel = AtomicBool::new(false);
    let blame = repo.blame_file("src/lib.rs", &cancel).unwrap();
    assert_eq!(blame.path, "src/lib.rs");
    assert_eq!(blame.lines.len(), 4);
    assert_eq!(blame.lines[0].line, 1);
    assert_eq!(blame.lines[0].commit.as_deref(), Some(first.as_str()));
    assert_eq!(blame.lines[0].author, "Tester");
    assert_eq!(blame.lines[0].author_time, 1_700_000_000);
    assert_eq!(blame.lines[0].summary, "first commit");
    assert_eq!(blame.lines[0].short_commit, &first[..7]);
    assert!(first.starts_with(&blame.lines[0].short_commit));
    assert_eq!(blame.lines[1].line, 2);
    assert_eq!(blame.lines[1].commit.as_deref(), Some(second.as_str()));
    assert_eq!(blame.lines[1].author, "Second");
    assert_eq!(blame.lines[1].short_commit, &second[..7]);
    assert!(second.starts_with(&blame.lines[1].short_commit));
    assert_eq!(blame.lines[2].line, 3);
    assert_eq!(blame.lines[2].commit, None);
    assert_eq!(blame.lines[2].short_commit, "");
    assert_eq!(blame.lines[3].line, 4);
    assert_eq!(blame.lines[3].commit, None);

    // 工作区文件删除后回退到 HEAD 版本（3 行，全部来自已提交历史）。
    std::fs::remove_file(dir.join("src/lib.rs")).unwrap();
    let head_blame = repo.blame_file("src/lib.rs", &cancel).unwrap();
    assert_eq!(head_blame.lines.len(), 3);
    assert_eq!(head_blame.lines[1].commit.as_deref(), Some(second.as_str()));

    // 未跟踪文件没有 blame。
    write_file(&dir, "untracked.txt", b"x\n");
    assert!(matches!(
        repo.blame_file("untracked.txt", &cancel),
        Err(GitError::Blame { .. })
    ));
    // 非法路径与取消标志。
    assert!(matches!(
        repo.blame_file("../outside.txt", &cancel),
        Err(GitError::InvalidPath { .. })
    ));
    assert!(matches!(
        repo.blame_file("src/lib.rs", &AtomicBool::new(true)),
        Err(GitError::Cancelled)
    ));
}
