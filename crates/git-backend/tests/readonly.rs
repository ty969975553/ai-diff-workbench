//! Integration test proving every API leaves the user repository untouched.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod common;

use common::*;
use rw_git_backend::GitRepo;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

/// File fingerprint: relative path, size, exact content and mtime.
#[derive(Debug, PartialEq, Eq)]
struct FilePrint {
    path: String,
    len: u64,
    content: Vec<u8>,
    modified: Option<SystemTime>,
}

fn fingerprint(root: &Path, skip_top_git: bool) -> Vec<FilePrint> {
    let mut out = Vec::new();
    collect_files(root, "", skip_top_git, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn collect_files(root: &Path, rel_prefix: &str, skip_top_git: bool, out: &mut Vec<FilePrint>) {
    let mut entries: Vec<_> = std::fs::read_dir(root.join(rel_prefix))
        .expect("read_dir")
        .map(|e| e.expect("dir entry"))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if skip_top_git && rel_prefix.is_empty() && name == ".git" {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name.into_owned()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let path = root.join(&rel);
        let meta = std::fs::metadata(&path).expect("metadata");
        if meta.is_dir() {
            collect_files(root, &rel, skip_top_git, out);
        } else {
            out.push(FilePrint {
                path: rel,
                len: meta.len(),
                content: std::fs::read(&path).expect("read file"),
                modified: meta.modified().ok(),
            });
        }
    }
}

#[test]
fn every_api_is_read_only_towards_user_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    git(&dir, &["config", "core.autocrlf", "true"]);
    write_file(&dir, ".gitignore", b"*.ignored\n");
    write_file(&dir, "a.txt", b"a1\n");
    write_file(&dir, "b.txt", b"b1\n");
    write_file(&dir, "gate.txt", b"gate\n");
    write_file(&dir, "crlf.txt", b"line1\nline2\n");
    write_file(&dir, "bin.dat", &[0u8, 1, 2, 255, 10]);
    let c1 = commit_all(&dir, "c1: base");
    std::fs::remove_file(dir.join("crlf.txt")).unwrap();
    git(&dir, &["checkout", "--", "crlf.txt"]);
    assert_eq!(read_file(&dir, "crlf.txt"), b"line1\r\nline2\r\n");

    write_file(&dir, "a.txt", b"a2\n");
    write_file(&dir, "history.txt", b"history\n");
    let c2 = commit_all(&dir, "c2: edit a, add history");

    // Working tree / index state: staged add + staged rename, unstaged edit + delete, untracked + ignored.
    write_file(&dir, "c.txt", b"staged new\n");
    git(&dir, &["add", "c.txt"]);
    git(&dir, &["mv", "b.txt", "renamed.txt"]);
    write_file(&dir, "a.txt", b"a3\n");
    std::fs::remove_file(dir.join("gate.txt")).unwrap();
    write_file(&dir, "new.txt", b"untracked\n");
    write_file(&dir, "sub/untracked.txt", b"nested untracked\n");
    write_file(&dir, "secret.ignored", b"ignored\n");

    let git_before = fingerprint(&dir.join(".git"), false);
    let worktree_before = fingerprint(&dir, true);
    assert!(git_before.len() > 10);

    {
        let repo = GitRepo::open(&dir).unwrap();
        let discovered = GitRepo::discover(dir.join("sub")).unwrap();
        assert_eq!(discovered.git_dir(), repo.git_dir());
        assert!(repo.workdir().is_some());
        assert!(repo.git_dir().is_dir());

        let head = repo.head().unwrap();
        assert_eq!(head.commit.as_deref(), Some(c2.as_str()));

        let status = repo.status(&AtomicBool::new(false)).unwrap();
        assert!(status.iter().any(|e| e.path == "new.txt" && e.untracked));
        assert!(
            status
                .iter()
                .any(|e| e.path == "renamed.txt" && e.renamed_from.as_deref() == Some("b.txt"))
        );

        assert_eq!(
            repo.read_head_file("a.txt").unwrap().as_deref(),
            Some(&b"a2\n"[..])
        );
        assert_eq!(
            repo.read_index_file("c.txt").unwrap().as_deref(),
            Some(&b"staged new\n"[..])
        );
        assert_eq!(
            repo.read_worktree_file("a.txt").unwrap().as_deref(),
            Some(&b"a3\n"[..])
        );
        assert_eq!(
            repo.read_worktree_file("crlf.txt").unwrap().as_deref(),
            Some(&b"line1\r\nline2\r\n"[..])
        );
        assert_eq!(
            repo.read_head_file("crlf.txt").unwrap().as_deref(),
            Some(&b"line1\nline2\n"[..])
        );
        assert_eq!(
            repo.worktree_file_in_git_form("crlf.txt")
                .unwrap()
                .as_deref(),
            Some(&b"line1\nline2\n"[..])
        );
        assert_eq!(
            repo.worktree_file_in_git_form("a.txt").unwrap().as_deref(),
            Some(&b"a3\n"[..])
        );
        assert_eq!(
            repo.read_worktree_file("bin.dat").unwrap(),
            Some(vec![0u8, 1, 2, 255, 10])
        );

        assert_eq!(
            repo.read_file_at(&c1, "a.txt").unwrap().as_deref(),
            Some(&b"a1\n"[..])
        );
        assert_eq!(
            repo.read_file_at(&c2, "a.txt").unwrap().as_deref(),
            Some(&b"a2\n"[..])
        );
        assert_eq!(repo.log(None, 10).unwrap().len(), 2);
        assert_eq!(repo.commit_info(&c2).unwrap().id, c2);
        assert_eq!(repo.file_history("a.txt", 10).unwrap().len(), 2);
        assert!(!repo.commit_changes(&c2).unwrap().is_empty());
        assert!(!repo.commit_changes(&c1).unwrap().is_empty());
        assert_eq!(
            repo.compare_commits(&c1, &c2).unwrap(),
            repo.commit_changes(&c2).unwrap()
        );
        let tree_paths = repo.head_tree_paths(&AtomicBool::new(false)).unwrap();
        assert!(tree_paths.contains(&"a.txt".to_string()));
        assert!(!tree_paths.contains(&"new.txt".to_string()));
        let blame = repo.blame_file("a.txt", &AtomicBool::new(false)).unwrap();
        assert_eq!(blame.lines.len(), 1);
        assert_eq!(blame.lines[0].commit, None);
    }

    let git_after = fingerprint(&dir.join(".git"), false);
    let worktree_after = fingerprint(&dir, true);
    assert_eq!(
        git_after, git_before,
        ".git directory changed after read-only API calls"
    );
    assert_eq!(
        worktree_after, worktree_before,
        "worktree changed after read-only API calls"
    );
}
