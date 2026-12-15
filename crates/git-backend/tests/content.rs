//! Integration tests for HEAD states, content reads and clean (CRLF) filters.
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
fn head_attached_detached_and_unborn() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "README.md", b"hello\n");
    write_file(&dir, "sub/inner.txt", b"inner\n");
    let commit = commit_all(&dir, "initial");

    let repo = GitRepo::open(&dir).unwrap();
    let head = repo.head().unwrap();
    assert_eq!(head.branch.as_deref(), Some("refs/heads/main"));
    assert_eq!(head.commit.as_deref(), Some(commit.as_str()));
    assert!(!head.detached && !head.unborn);
    assert_eq!(repo.git_dir(), plain_path(&dir.join(".git")).as_path());
    assert_eq!(repo.workdir(), Some(plain_path(&dir).as_path()));

    // discover upwards from a nested directory
    let discovered = GitRepo::discover(dir.join("sub")).unwrap();
    assert_eq!(discovered.git_dir(), repo.git_dir());
    assert_eq!(discovered.workdir(), repo.workdir());
    assert_eq!(discovered.head().unwrap(), head);

    // detached HEAD
    git(&dir, &["checkout", "-q", "--detach", "HEAD"]);
    let detached = GitRepo::open(&dir).unwrap();
    let head = detached.head().unwrap();
    assert!(head.detached && !head.unborn);
    assert_eq!(head.branch, None);
    assert_eq!(head.commit.as_deref(), Some(commit.as_str()));

    // unborn HEAD in a fresh repository
    let tmp2 = tempfile::tempdir().unwrap();
    let unborn_dir = repo_dir(&tmp2);
    init_repo(&unborn_dir);
    let unborn = GitRepo::open(&unborn_dir).unwrap();
    let head = unborn.head().unwrap();
    assert!(head.unborn && !head.detached);
    assert_eq!(head.branch.as_deref(), Some("refs/heads/main"));
    assert_eq!(head.commit, None);
    assert!(unborn.log(None, 10).unwrap().is_empty());
    assert!(unborn.file_history("a.txt", 10).unwrap().is_empty());
    assert_eq!(unborn.read_head_file("a.txt").unwrap(), None);
    assert_eq!(unborn.read_index_file("a.txt").unwrap(), None);
}

#[test]
fn content_reads_head_index_worktree_and_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    let binary = vec![0u8, 159, 146, 150, 10, 255];
    write_file(&dir, "f.txt", b"v1\n");
    write_file(&dir, "bin.dat", &binary);
    write_file(&dir, "sub/inner.txt", b"inner\n");
    let c1 = commit_all(&dir, "first");

    write_file(&dir, "f.txt", b"v2-staged\n");
    git(&dir, &["add", "f.txt"]);
    write_file(&dir, "f.txt", b"v3-worktree\n");

    let repo = GitRepo::open(&dir).unwrap();
    assert_eq!(
        repo.read_head_file("f.txt").unwrap().as_deref(),
        Some(&b"v1\n"[..])
    );
    assert_eq!(
        repo.read_index_file("f.txt").unwrap().as_deref(),
        Some(&b"v2-staged\n"[..])
    );
    assert_eq!(
        repo.read_worktree_file("f.txt").unwrap().as_deref(),
        Some(&b"v3-worktree\n"[..])
    );
    assert_eq!(
        repo.read_file_at(&c1, "f.txt").unwrap().as_deref(),
        Some(&b"v1\n"[..])
    );
    assert_eq!(
        repo.read_file_at("HEAD", "f.txt").unwrap().as_deref(),
        Some(&b"v1\n"[..])
    );
    assert_eq!(
        repo.read_head_file("bin.dat").unwrap().as_deref(),
        Some(binary.as_slice())
    );

    // directories, gitlinks and missing paths yield None
    assert_eq!(repo.read_head_file("sub").unwrap(), None);
    assert_eq!(repo.read_head_file("missing.txt").unwrap(), None);
    assert_eq!(repo.read_index_file("missing.txt").unwrap(), None);
    assert_eq!(repo.read_worktree_file("missing.txt").unwrap(), None);
    assert_eq!(repo.read_file_at(&c1, "missing.txt").unwrap(), None);
    assert_eq!(repo.worktree_file_in_git_form("missing.txt").unwrap(), None);
    assert_eq!(repo.read_worktree_file("sub").unwrap(), None);
}

fn verify_clean_filter(dir: &std::path::Path, rel: &str, lf: &[u8], crlf: &[u8]) {
    let repo = GitRepo::open(dir).unwrap();
    let status = repo.status(&AtomicBool::new(false)).unwrap();
    assert!(
        status.is_empty(),
        "CRLF worktree matching LF blob must be clean: {status:#?}"
    );
    assert_eq!(repo.read_worktree_file(rel).unwrap().as_deref(), Some(crlf));
    assert_eq!(repo.read_head_file(rel).unwrap().as_deref(), Some(lf));
    let git_form = repo.worktree_file_in_git_form(rel).unwrap().unwrap();
    assert_eq!(git_form, lf);
    let our_hash = hash_object_stdin(dir, &git_form);
    assert_eq!(our_hash, git(dir, &["hash-object", rel]));
    assert_eq!(our_hash, git(dir, &["rev-parse", &format!("HEAD:{rel}")]));

    // A CRLF edit in the worktree becomes LF in git form without touching the repo.
    let edited = b"line1\r\nchanged\r\n";
    write_file(dir, rel, edited);
    let cleaned = repo.worktree_file_in_git_form(rel).unwrap().unwrap();
    assert_eq!(cleaned, b"line1\nchanged\n");
    assert_eq!(
        hash_object_stdin(dir, &cleaned),
        git(dir, &["hash-object", rel])
    );
}

#[test]
fn clean_filter_honours_autocrlf_and_gitattributes() {
    let lf = b"line1\nline2\n";
    let crlf = b"line1\r\nline2\r\n";

    // Case 1: core.autocrlf=true
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    git(&dir, &["config", "core.autocrlf", "true"]);
    write_file(&dir, "f.txt", lf);
    git(&dir, &["add", "f.txt"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    std::fs::remove_file(dir.join("f.txt")).unwrap();
    git(&dir, &["checkout", "--", "f.txt"]);
    assert_eq!(read_file(&dir, "f.txt"), crlf);
    verify_clean_filter(&dir, "f.txt", lf, crlf);

    // Case 2: .gitattributes "* text=auto eol=crlf", core.autocrlf=false
    let tmp2 = tempfile::tempdir().unwrap();
    let dir2 = repo_dir(&tmp2);
    init_repo(&dir2);
    write_file(&dir2, ".gitattributes", b"* text=auto eol=crlf\n");
    write_file(&dir2, "f.txt", lf);
    git(&dir2, &["add", ".gitattributes", "f.txt"]);
    git(&dir2, &["commit", "-q", "-m", "init"]);
    std::fs::remove_file(dir2.join("f.txt")).unwrap();
    git(&dir2, &["checkout", "--", "f.txt"]);
    assert_eq!(read_file(&dir2, "f.txt"), crlf);
    verify_clean_filter(&dir2, "f.txt", lf, crlf);
}

#[test]
fn rc_08_worktree_bytes_in_git_form_matches_git_clean_filters() {
    // core.autocrlf=true：任意工作区形式字节按 clean 规则转成 LF，与磁盘当前内容无关。
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    git(&dir, &["config", "core.autocrlf", "true"]);
    write_file(&dir, "crlf.txt", b"line1\nline2\n");
    git(&dir, &["add", "crlf.txt"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    std::fs::remove_file(dir.join("crlf.txt")).unwrap();
    git(&dir, &["checkout", "--", "crlf.txt"]);
    let head_blob = repo_head_blob(&dir, "crlf.txt");
    let repo = GitRepo::open(&dir).unwrap();

    let original = b"line1\r\nline2\r\n";
    let cleaned = repo
        .worktree_bytes_in_git_form("crlf.txt", original)
        .unwrap();
    assert_eq!(cleaned, b"line1\nline2\n");
    assert_eq!(cleaned, repo.read_head_file("crlf.txt").unwrap().unwrap());
    assert_eq!(
        repo.read_head_file("crlf.txt").unwrap().unwrap(),
        read_file(&dir, "crlf.txt")
            .iter()
            .copied()
            .filter(|byte| *byte != b'\r')
            .collect::<Vec<u8>>()
    );
    assert_eq!(
        hash_object_stdin(&dir, &cleaned),
        head_blob,
        "clean form must hash to the HEAD blob"
    );
    assert_eq!(
        hash_object_path_stdin(&dir, "crlf.txt", original),
        hash_object_stdin(&dir, &cleaned)
    );
    // 传入的字节可以来自快照（与磁盘上的工作区文件内容不同）。
    let historical = b"old line\r\nsecond\r\n";
    assert_eq!(
        repo.worktree_bytes_in_git_form("crlf.txt", historical)
            .unwrap(),
        b"old line\nsecond\n"
    );
    assert_eq!(
        hash_object_stdin(
            &dir,
            &repo
                .worktree_bytes_in_git_form("crlf.txt", historical)
                .unwrap()
        ),
        hash_object_path_stdin(&dir, "crlf.txt", historical)
    );

    // .gitattributes 的 text/eol 规则对任意路径生效。
    let tmp2 = tempfile::tempdir().unwrap();
    let dir2 = repo_dir(&tmp2);
    init_repo(&dir2);
    write_file(
        &dir2,
        ".gitattributes",
        b"*.txt text eol=crlf\n*.raw -text\n",
    );
    write_file(&dir2, "sub/f.txt", b"alpha\nbeta\n");
    write_file(&dir2, "sub/data.raw", b"keep\r\nme\r\n");
    git(&dir2, &["add", "-A"]);
    git(&dir2, &["commit", "-q", "-m", "attrs"]);
    let repo2 = GitRepo::open(&dir2).unwrap();

    let arbitrary = b"alpha\r\nchanged\r\n";
    let cleaned2 = repo2
        .worktree_bytes_in_git_form("sub/f.txt", arbitrary)
        .unwrap();
    assert_eq!(cleaned2, b"alpha\nchanged\n");
    assert_eq!(
        hash_object_stdin(&dir2, &cleaned2),
        hash_object_path_stdin(&dir2, "sub/f.txt", arbitrary)
    );
    // `-text` 文件不做换行转换。
    let raw = b"keep\r\nme\r\n";
    assert_eq!(
        repo2
            .worktree_bytes_in_git_form("sub/data.raw", raw)
            .unwrap(),
        raw
    );
}

fn repo_head_blob(dir: &std::path::Path, path: &str) -> String {
    git(dir, &["rev-parse", &format!("HEAD:{path}")])
}

#[test]
fn worktree_bytes_in_git_form_rejects_invalid_paths_and_bare_repos() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "a.txt", b"a\n");
    commit_all(&dir, "base");
    let repo = GitRepo::open(&dir).unwrap();
    assert!(matches!(
        repo.worktree_bytes_in_git_form("../escape", b"x"),
        Err(GitError::InvalidPath { .. })
    ));

    let bare_dir = tmp.path().join("bare.git");
    git(
        tmp.path(),
        &["init", "-q", "--bare", bare_dir.to_str().unwrap()],
    );
    let bare = GitRepo::open(&bare_dir).unwrap();
    assert!(matches!(
        bare.worktree_bytes_in_git_form("a.txt", b"a"),
        Err(GitError::NoWorktree { .. })
    ));
}

#[test]
fn invalid_paths_and_revisions_return_context_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "a.txt", b"a\n");
    let c1 = commit_all(&dir, "base");
    let repo = GitRepo::open(&dir).unwrap();

    assert!(matches!(
        repo.read_head_file("../escape"),
        Err(GitError::InvalidPath { .. })
    ));
    assert!(matches!(
        repo.read_worktree_file("/abs"),
        Err(GitError::InvalidPath { .. })
    ));
    assert!(matches!(
        repo.read_file_at("HEAD", "a/../b"),
        Err(GitError::InvalidPath { .. })
    ));
    assert!(matches!(
        repo.read_index_file(""),
        Err(GitError::InvalidPath { .. })
    ));

    match repo.read_file_at("no-such-rev", "a.txt") {
        Err(GitError::InvalidRevision { revision, .. }) => assert_eq!(revision, "no-such-rev"),
        other => panic!("expected InvalidRevision, got {other:?}"),
    }
    assert!(matches!(
        repo.commit_changes("deadbeef"),
        Err(GitError::InvalidRevision { .. })
    ));
    assert!(matches!(
        repo.compare_commits(&c1, "bogus"),
        Err(GitError::InvalidRevision { .. })
    ));
    assert!(matches!(
        repo.log(Some("bogus"), 3),
        Err(GitError::InvalidRevision { .. })
    ));

    let missing = tmp.path().join("not-a-repo");
    assert!(matches!(GitRepo::open(&missing), Err(GitError::Io { .. })));
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(matches!(
        GitRepo::discover(&empty),
        Err(GitError::Discover { .. })
    ));
}
