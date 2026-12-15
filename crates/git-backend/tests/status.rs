//! Integration tests for workspace status against `git status --porcelain=v2`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod common;

use common::*;
use rw_git_backend::{ChangeKind, GitError, GitRepo, StatusEntry};
use std::sync::atomic::AtomicBool;

/// Canonical comparable tokens for our status model.
fn canonical_ours(entries: &[StatusEntry]) -> Vec<String> {
    let letter = |kind: ChangeKind| match kind {
        ChangeKind::Added => 'A',
        ChangeKind::Modified => 'M',
        ChangeKind::Deleted => 'D',
        ChangeKind::Renamed => 'R',
        ChangeKind::TypeChange => 'T',
    };
    let mut out = Vec::new();
    for entry in entries {
        if entry.conflicted {
            out.push(format!("C:{}", entry.path));
            continue;
        }
        if let Some(kind) = entry.staged {
            if kind == ChangeKind::Renamed {
                out.push(format!(
                    "S:R:{}:{}",
                    entry.renamed_from.as_deref().unwrap_or(""),
                    entry.path
                ));
            } else {
                out.push(format!("S:{}:{}", letter(kind), entry.path));
            }
        }
        if let Some(kind) = entry.unstaged {
            if kind == ChangeKind::Renamed {
                out.push(format!(
                    "W:R:{}:{}",
                    entry.renamed_from.as_deref().unwrap_or(""),
                    entry.path
                ));
            } else {
                out.push(format!("W:{}:{}", letter(kind), entry.path));
            }
        }
        if entry.untracked {
            out.push(format!("?:{}", entry.path));
        }
    }
    out.sort();
    out
}

/// Parse `git status --porcelain=v2 -z --untracked-files=all` into the same canonical tokens.
fn parse_porcelain_v2_z(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut parts = bytes.split(|b| *b == 0);
    while let Some(record) = parts.next() {
        if record.is_empty() {
            continue;
        }
        let record = String::from_utf8_lossy(record).into_owned();
        if let Some(rest) = record.strip_prefix("1 ") {
            let fields: Vec<&str> = rest.splitn(8, ' ').collect();
            let xy = fields.first().copied().unwrap_or("");
            let path = fields.get(7).copied().unwrap_or("");
            push_xy(&mut out, xy, path, None);
        } else if let Some(rest) = record.strip_prefix("2 ") {
            let orig = parts
                .next()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let fields: Vec<&str> = rest.splitn(9, ' ').collect();
            let xy = fields.first().copied().unwrap_or("");
            let path = fields.get(8).copied().unwrap_or("");
            push_xy(&mut out, xy, path, Some(orig.as_str()));
        } else if let Some(rest) = record.strip_prefix("? ") {
            out.push(format!("?:{rest}"));
        } else if let Some(rest) = record.strip_prefix("u ") {
            let fields: Vec<&str> = rest.splitn(10, ' ').collect();
            let path = fields.get(9).copied().unwrap_or("");
            out.push(format!("C:{path}"));
        }
    }
    out.sort();
    out
}

fn push_xy(out: &mut Vec<String>, xy: &str, path: &str, orig: Option<&str>) {
    let mut chars = xy.chars();
    let x = chars.next().unwrap_or('.');
    let y = chars.next().unwrap_or('.');
    if let Some(token) = status_token('S', x, path, orig) {
        out.push(token);
    }
    if let Some(token) = status_token('W', y, path, orig) {
        out.push(token);
    }
}

fn status_token(side: char, code: char, path: &str, orig: Option<&str>) -> Option<String> {
    match code {
        '.' => None,
        'A' | 'M' | 'D' | 'T' => Some(format!("{side}:{code}:{path}")),
        'R' => Some(format!("{side}:R:{}:{path}", orig.unwrap_or(""))),
        'C' => Some(format!("{side}:A:{path}")),
        _ => None,
    }
}

fn status_against_git(repo: &GitRepo, dir: &std::path::Path) -> Vec<StatusEntry> {
    let entries = repo.status(&AtomicBool::new(false)).unwrap();
    let git_out = git_raw(
        dir,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
    );
    let git_canon = porcelain_v2_canonical(&git_out);
    assert_eq!(
        canonical_ours(&entries),
        git_canon,
        "gix status vs git status mismatch"
    );
    entries
}

fn porcelain_v2_canonical(bytes: &[u8]) -> Vec<String> {
    parse_porcelain_v2_z(bytes)
}

fn find<'a>(entries: &'a [StatusEntry], path: &str) -> &'a StatusEntry {
    entries
        .iter()
        .find(|e| e.path == path)
        .unwrap_or_else(|| panic!("missing entry {path} in {entries:#?}"))
}

#[test]
fn status_matches_git_porcelain_v2() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    git(&dir, &["config", "core.symlinks", "true"]);
    write_file(&dir, ".gitignore", b"*.ignored\nignored_dir/\n");
    write_file(&dir, "mod_staged.txt", b"v1\n");
    write_file(&dir, "del_staged.txt", b"v1\n");
    write_file(&dir, "ren_src.txt", b"rename me\n");
    write_file(&dir, "mod_wt.txt", b"v1\n");
    write_file(&dir, "del_wt.txt", b"v1\n");
    write_file(&dir, "clean.txt", b"clean\n");
    write_file(&dir, "link.txt", b"target\n");
    write_file(&dir, "symlink_wt.txt", b"target\n");
    write_file(&dir, "wt_typechange.txt", b"was a file\n");
    commit_all(&dir, "base");

    // staged: modify, delete, rename, add, type changes
    write_file(&dir, "mod_staged.txt", b"v2\n");
    git(&dir, &["add", "mod_staged.txt"]);
    git(&dir, &["rm", "-q", "del_staged.txt"]);
    git(&dir, &["mv", "ren_src.txt", "ren_dst.txt"]);
    write_file(&dir, "staged_new.txt", b"new\n");
    git(&dir, &["add", "staged_new.txt"]);
    let target_blob = write_blob(&dir, b"target\n");
    let cacheinfo = format!("120000,{target_blob},link.txt");
    git(&dir, &["update-index", "--cacheinfo", &cacheinfo]);
    let cacheinfo2 = format!("120000,{target_blob},symlink_wt.txt");
    git(&dir, &["update-index", "--cacheinfo", &cacheinfo2]);

    // unstaged: modify, delete, type change (file -> directory), untracked, ignored
    write_file(&dir, "mod_wt.txt", b"changed\n");
    std::fs::remove_file(dir.join("del_wt.txt")).unwrap();
    std::fs::remove_file(dir.join("wt_typechange.txt")).unwrap();
    write_file(&dir, "wt_typechange.txt/child.txt", b"now a dir\n");
    write_file(&dir, "symlink_wt.txt", b"changed regular\n");
    write_file(&dir, "new_untracked.txt", b"untracked\n");
    write_file(&dir, "secret.ignored", b"ignored\n");
    write_file(&dir, "ignored_dir/x.txt", b"ignored dir\n");

    let repo = GitRepo::open(&dir).unwrap();
    let entries = status_against_git(&repo, &dir);

    let staged_rename = find(&entries, "ren_dst.txt");
    assert_eq!(staged_rename.staged, Some(ChangeKind::Renamed));
    assert_eq!(staged_rename.unstaged, None);
    assert_eq!(staged_rename.renamed_from.as_deref(), Some("ren_src.txt"));
    assert_eq!(
        find(&entries, "mod_staged.txt").staged,
        Some(ChangeKind::Modified)
    );
    assert_eq!(
        find(&entries, "del_staged.txt").staged,
        Some(ChangeKind::Deleted)
    );
    assert_eq!(
        find(&entries, "staged_new.txt").staged,
        Some(ChangeKind::Added)
    );
    assert_eq!(
        find(&entries, "mod_wt.txt").unstaged,
        Some(ChangeKind::Modified)
    );
    assert_eq!(
        find(&entries, "del_wt.txt").unstaged,
        Some(ChangeKind::Deleted)
    );
    assert_eq!(
        find(&entries, "wt_typechange.txt").unstaged,
        Some(ChangeKind::Deleted),
        "tracked file replaced by directory"
    );
    let link = find(&entries, "link.txt");
    assert_eq!(link.staged, Some(ChangeKind::TypeChange));
    assert_eq!(link.unstaged, Some(ChangeKind::TypeChange));
    let symlink_wt = find(&entries, "symlink_wt.txt");
    assert_eq!(symlink_wt.staged, Some(ChangeKind::TypeChange));
    assert_eq!(symlink_wt.unstaged, Some(ChangeKind::TypeChange));
    let untracked = find(&entries, "new_untracked.txt");
    assert!(untracked.untracked && untracked.staged.is_none() && untracked.unstaged.is_none());
    assert!(
        entries
            .iter()
            .any(|e| e.path == "wt_typechange.txt/child.txt" && e.untracked)
    );
    assert!(!entries.iter().any(|e| e.path == "secret.ignored"));
    assert!(!entries.iter().any(|e| e.path.starts_with("ignored_dir")));
    assert!(
        !entries.iter().any(|e| e.path == "clean.txt"),
        "clean files are not listed"
    );
    assert!(
        entries.windows(2).all(|pair| pair[0].path <= pair[1].path),
        "entries must be sorted"
    );
}

#[test]
fn status_reports_merge_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "c.txt", b"base\n");
    commit_all(&dir, "base");
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    write_file(&dir, "c.txt", b"feature\n");
    commit_all(&dir, "feature");
    git(&dir, &["checkout", "-q", "main"]);
    write_file(&dir, "c.txt", b"main\n");
    commit_all(&dir, "main");
    let merge = git_allow_fail(&dir, &["merge", "feature"]);
    assert!(!merge.status.success(), "merge should conflict");

    let repo = GitRepo::open(&dir).unwrap();
    let entries = status_against_git(&repo, &dir);
    let conflict = find(&entries, "c.txt");
    assert!(conflict.conflicted);
    assert_eq!(conflict.staged, None);
    assert_eq!(conflict.unstaged, None);
    assert_eq!(conflict.renamed_from, None);
}

#[test]
fn status_returns_cancelled_when_flag_is_set() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "a.txt", b"a\n");
    commit_all(&dir, "base");
    let repo = GitRepo::open(&dir).unwrap();
    let cancelled = repo.status(&AtomicBool::new(true));
    assert!(matches!(cancelled, Err(GitError::Cancelled)));
}

#[test]
fn status_handles_intent_to_add_and_unborn() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "a.txt", b"a\n");
    let repo = GitRepo::open(&dir).unwrap();
    let entries = status_against_git(&repo, &dir);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].untracked);

    commit_all(&dir, "base");
    write_file(&dir, "intent.txt", b"intent content\n");
    git(&dir, &["add", "-N", "intent.txt"]);
    let entries = status_against_git(&repo, &dir);
    let intent = find(&entries, "intent.txt");
    assert_eq!(intent.unstaged, Some(ChangeKind::Added));
}
