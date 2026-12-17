//! Integration tests for log, file history, commit changes and commit comparison.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod common;

use common::*;
use rw_git_backend::{ChangeKind, GitError, GitRepo, TreeChange};

fn find_change<'a>(
    changes: &'a [TreeChange],
    path: &str,
    old_path: Option<&str>,
) -> &'a TreeChange {
    changes
        .iter()
        .find(|c| c.path == path && c.old_path.as_deref() == old_path)
        .unwrap_or_else(|| panic!("missing change {path} (old={old_path:?}) in {changes:#?}"))
}

#[test]
fn rc_10_commit_summary_preserves_backslashes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "a.txt", b"a\n");
    let message = r"fix C:\src\app.rs path";
    let commit = commit_all(&dir, message);

    let repo = GitRepo::open(&dir).unwrap();
    let log = repo.log(None, 1).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].id, commit);
    assert_eq!(log[0].summary, message);
    let history = repo.file_history("a.txt", 1).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].summary, message);
}

#[test]
fn log_commit_changes_compare_and_file_history() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "a.txt", b"a1\n");
    write_file(&dir, "b.txt", b"b1\n");
    let c1 = commit_all_at(&dir, "c1: add a and b", 1_700_000_100);

    write_file(&dir, "a.txt", b"a2\n");
    std::fs::remove_file(dir.join("b.txt")).unwrap();
    write_file(&dir, "c.txt", b"rename me line1\nline2\nline3\n");
    let c2 = commit_all_at(&dir, "c2: edit, delete, add", 1_700_000_200);

    git(&dir, &["mv", "c.txt", "d.txt"]);
    write_file(&dir, "a.txt", b"a3\n");
    let c3 = commit_all_at(&dir, "c3: rename c to d", 1_700_000_300);

    write_file(&dir, "d.txt", b"rename me line1\nline2\nline3 changed\n");
    let c4 = commit_all_at(&dir, "c4: update d", 1_700_000_400);

    let repo = GitRepo::open(&dir).unwrap();

    // --- log ---------------------------------------------------------------
    let log = repo.log(None, 10).unwrap();
    let ids: Vec<&str> = log.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![c4.as_str(), c3.as_str(), c2.as_str(), c1.as_str()]
    );
    assert_eq!(log[0].summary, "c4: update d");
    assert_eq!(log[1].summary, "c3: rename c to d");
    assert_eq!(log[2].summary, "c2: edit, delete, add");
    assert_eq!(log[3].summary, "c1: add a and b");
    assert_eq!(log[0].author_name, "Tester");
    assert_eq!(log[0].author_email, "tester@example.com");
    assert_eq!(log[3].time, 1_700_000_100);
    assert_eq!(log[0].time, 1_700_000_400);
    assert_eq!(log[0].parent_ids, vec![c3.clone()]);
    assert!(log[3].parent_ids.is_empty());
    for entry in &log {
        assert!(entry.id.starts_with(&entry.short_id));
        assert!(entry.short_id.len() >= 7);
    }
    let limited = repo.log(Some(&c2), 2).unwrap();
    let limited_ids: Vec<&str> = limited.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(limited_ids, vec![c2.as_str(), c1.as_str()]);
    assert!(repo.log(None, 0).unwrap().is_empty());
    assert_eq!(repo.log(Some(&c1), 10).unwrap().len(), 1);

    // --- commit_changes ----------------------------------------------------
    let root = repo.commit_changes(&c1).unwrap();
    let root_paths: Vec<&str> = root.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(root_paths, vec!["a.txt", "b.txt"]);
    let a_added = find_change(&root, "a.txt", None);
    assert_eq!(a_added.kind, ChangeKind::Added);
    assert_eq!(a_added.old_blob, None);
    assert_eq!(
        a_added.new_blob.as_deref(),
        Some(git(&dir, &["rev-parse", &format!("{c1}:a.txt")]).as_str())
    );

    let second = repo.commit_changes(&c2).unwrap();
    let second_paths: Vec<&str> = second.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(second_paths, vec!["a.txt", "b.txt", "c.txt"]);
    let a_mod = find_change(&second, "a.txt", None);
    assert_eq!(a_mod.kind, ChangeKind::Modified);
    assert_eq!(
        a_mod.old_blob.as_deref(),
        Some(git(&dir, &["rev-parse", &format!("{c1}:a.txt")]).as_str())
    );
    assert_eq!(
        a_mod.new_blob.as_deref(),
        Some(git(&dir, &["rev-parse", &format!("{c2}:a.txt")]).as_str())
    );
    let b_del = find_change(&second, "b.txt", None);
    assert_eq!(b_del.kind, ChangeKind::Deleted);
    assert_eq!(b_del.new_blob, None);
    assert_eq!(
        b_del.old_blob.as_deref(),
        Some(git(&dir, &["rev-parse", &format!("{c1}:b.txt")]).as_str())
    );

    let third = repo.commit_changes(&c3).unwrap();
    let third_paths: Vec<&str> = third.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        third_paths,
        vec!["a.txt", "d.txt"],
        "rename must be fused into one Rewrite"
    );
    let renamed = find_change(&third, "d.txt", Some("c.txt"));
    assert_eq!(renamed.kind, ChangeKind::Renamed);
    assert_eq!(
        renamed.old_blob.as_deref(),
        Some(git(&dir, &["rev-parse", &format!("{c2}:c.txt")]).as_str())
    );
    assert_eq!(
        renamed.new_blob.as_deref(),
        Some(git(&dir, &["rev-parse", &format!("{c3}:d.txt")]).as_str())
    );

    let fourth = repo.commit_changes(&c4).unwrap();
    assert_eq!(fourth.len(), 1);
    assert_eq!(fourth[0].path, "d.txt");
    assert_eq!(fourth[0].kind, ChangeKind::Modified);

    // --- commit_info -------------------------------------------------------
    let info = repo.commit_info(&c3).unwrap();
    assert_eq!(info.id, c3);
    assert_eq!(info.short_id, &c3[..info.short_id.len()]);
    assert_eq!(info.parent_ids, vec![c2.clone()]);
    assert!(!info.summary.is_empty());
    assert!(matches!(
        repo.commit_info("no-such-commit"),
        Err(GitError::InvalidRevision { .. })
    ));

    // --- compare_commits ---------------------------------------------------
    assert_eq!(repo.compare_commits(&c2, &c3).unwrap(), third);
    assert_eq!(repo.compare_commits(&c1, &c2).unwrap(), second);
    let range = repo.compare_commits(&c1, &c4).unwrap();
    let range_paths: Vec<&str> = range.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(range_paths, vec!["a.txt", "b.txt", "d.txt"]);
    assert_eq!(
        find_change(&range, "a.txt", None).kind,
        ChangeKind::Modified
    );
    assert_eq!(find_change(&range, "b.txt", None).kind, ChangeKind::Deleted);
    assert_eq!(find_change(&range, "d.txt", None).kind, ChangeKind::Added);
    let reverse = repo.compare_commits(&c3, &c2).unwrap();
    assert_eq!(
        find_change(&reverse, "a.txt", None).kind,
        ChangeKind::Modified
    );
    assert!(
        reverse
            .iter()
            .any(|c| c.path == "c.txt" || c.old_path.as_deref() == Some("c.txt"))
    );
    assert!(
        reverse
            .iter()
            .any(|c| c.path == "d.txt" || c.old_path.as_deref() == Some("d.txt"))
    );

    // --- file_history ------------------------------------------------------
    let hist = |path: &str, limit: usize| -> Vec<String> {
        repo.file_history(path, limit)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    assert_eq!(hist("a.txt", 10), vec![c3.clone(), c2.clone(), c1.clone()]);
    assert_eq!(hist("b.txt", 10), vec![c2.clone(), c1.clone()]);
    assert_eq!(hist("d.txt", 10), vec![c4.clone(), c3.clone()]);
    assert_eq!(hist("c.txt", 10), vec![c3.clone(), c2.clone()]);
    assert_eq!(hist("a.txt", 2), vec![c3.clone(), c2.clone()]);
    assert!(hist("never-existed.txt", 10).is_empty());
    assert!(matches!(
        repo.file_history("../escape", 10),
        Err(GitError::InvalidPath { .. })
    ));
}
