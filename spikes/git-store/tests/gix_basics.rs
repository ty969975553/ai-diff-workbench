mod common;

use common::*;
use git_store::git_probe::*;
use std::path::Path;

// ---------------------------------------------------------------------------
// 2a. open / discover / HEAD: attached, detached, unborn
// ---------------------------------------------------------------------------

#[test]
fn head_attached_detached_unborn() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "README.md", b"hello\n");
    write_file(&dir, "sub/inner.txt", b"inner\n");
    let commit = commit_all(&dir, "initial");

    let repo = open_repo(&dir).unwrap();
    let head = head_state(&repo).unwrap();
    match &head {
        HeadState::Attached { branch, commit: c, tree } => {
            assert_eq!(branch, "refs/heads/main");
            assert_eq!(c, &commit);
            assert_eq!(tree, &git(&dir, &["rev-parse", "HEAD^{tree}"]));
        }
        other => panic!("unexpected head: {other:?}"),
    }

    // discover upwards from a nested directory
    let discovered = discover_repo(&dir.join("sub")).unwrap();
    // Note: gix::open (from a std::fs::canonicalize'd path) keeps the \\?\ prefix, while gix::discover
    // returns the non-verbatim path. Compare normalized strings.
    let norm = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").replace('/', "\\").to_lowercase();
    assert_eq!(norm(discovered.git_dir()), norm(repo.git_dir()));
    assert_eq!(head_state(&discovered).unwrap(), head);

    // detached HEAD
    git(&dir, &["checkout", "-q", "--detach", "HEAD"]);
    let repo = open_repo(&dir).unwrap();
    match head_state(&repo).unwrap() {
        HeadState::Detached { commit: c, tree } => {
            assert_eq!(c, commit);
            assert_eq!(tree, git(&dir, &["rev-parse", "HEAD^{tree}"]));
        }
        other => panic!("expected detached, got {other:?}"),
    }

    // unborn HEAD in a fresh repo
    let tmp2 = tempfile::tempdir().unwrap();
    let unborn_dir = repo_dir(&tmp2);
    init_repo(&unborn_dir);
    let repo = open_repo(&unborn_dir).unwrap();
    match head_state(&repo).unwrap() {
        HeadState::Unborn { branch } => assert_eq!(branch, "refs/heads/main"),
        other => panic!("expected unborn, got {other:?}"),
    }
    assert!(repo.head_commit().is_err(), "head_commit must fail on unborn HEAD");
    let tree_id = repo.head_tree_id_or_empty().unwrap().detach();
    assert_eq!(tree_id, gix::ObjectId::empty_tree(repo.object_hash()));
}

// ---------------------------------------------------------------------------
// 2b. recursive tree walk: modes (blob / executable / symlink / submodule) + blob read
// ---------------------------------------------------------------------------

#[test]
fn tree_walk_modes_and_blobs() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "plain.txt", b"hello\n");
    write_file(&dir, "dir/nested.txt", b"nested\n");
    commit_all(&dir, "base");
    let head_commit = git(&dir, &["rev-parse", "HEAD"]);

    // Inject executable, symlink and gitlink entries through the index/plumbing.
    let link_blob = git(&dir, &["hash-object", "-w", "--stdin"]); // placeholder overwritten below
    let _ = link_blob;
    let link_bytes = b"target.txt";
    let link_oid = write_stdin_blob(&dir, link_bytes);
    git(&dir, &["update-index", "--add", "--cacheinfo", &format!("120000,{link_oid},link.txt")]);
    let exec_bytes = b"#!/bin/sh\necho hi\n";
    let exec_oid = write_stdin_blob(&dir, exec_bytes);
    git(&dir, &["update-index", "--add", "--cacheinfo", &format!("100755,{exec_oid},script.sh")]);
    git(&dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{head_commit},submod")]);
    git(&dir, &["commit", "-q", "-m", "modes"]);

    let repo = open_repo(&dir).unwrap();
    let tree_id = repo.head_tree_id().unwrap().detach();
    let entries = walk_tree(&repo, tree_id).unwrap();
    let by_path: std::collections::BTreeMap<_, _> = entries.iter().map(|e| (e.path.as_str(), e)).collect();

    assert_eq!(by_path["plain.txt"].mode, 0o100644);
    assert_eq!(by_path["plain.txt"].kind, TreeEntryKind::Blob);
    assert_eq!(by_path["dir/nested.txt"].mode, 0o100644);
    assert_eq!(by_path["script.sh"].mode, 0o100755);
    assert_eq!(by_path["script.sh"].kind, TreeEntryKind::BlobExecutable);
    assert_eq!(by_path["link.txt"].mode, 0o120000);
    assert_eq!(by_path["link.txt"].kind, TreeEntryKind::Link);
    assert_eq!(by_path["link.txt"].oid.to_string(), link_oid);
    assert_eq!(by_path["submod"].mode, 0o160000);
    assert_eq!(by_path["submod"].kind, TreeEntryKind::Commit);
    assert_eq!(by_path["submod"].oid.to_string(), head_commit);

    assert_eq!(read_blob(&repo, by_path["plain.txt"].oid).unwrap(), b"hello\n");
    assert_eq!(read_blob(&repo, by_path["dir/nested.txt"].oid).unwrap(), b"nested\n");
    assert_eq!(read_blob(&repo, by_path["link.txt"].oid).unwrap(), link_bytes);
    assert_eq!(read_blob(&repo, by_path["script.sh"].oid).unwrap(), exec_bytes);

    // Cross-check the full recursive listing against git ls-tree -r.
    let ls = git(&dir, &["ls-tree", "-r", "-z", "HEAD"]);
    let mut git_set = Vec::new();
    for rec in ls.split('\0').filter(|r| !r.is_empty()) {
        let (meta, path) = rec.split_once('\t').unwrap();
        let fields: Vec<&str> = meta.split(' ').collect();
        git_set.push(format!("{} {} {} {}", fields[0], fields[1], fields[2], path));
    }
    let mut ours: Vec<String> = entries
        .iter()
        .map(|e| {
            let ty = match e.kind {
                TreeEntryKind::Commit => "commit",
                _ => "blob",
            };
            format!("{:06o} {} {} {}", e.mode, ty, e.oid, e.path)
        })
        .collect();
    git_set.sort();
    ours.sort();
    assert_eq!(ours, git_set);
}

fn write_stdin_blob(dir: &Path, bytes: &[u8]) -> String {
    use std::io::Write;
    init_env();
    let mut child = std::process::Command::new("git")
        .current_dir(dir)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

// ---------------------------------------------------------------------------
// 2c. index: stages 0-3 + intent-to-add / skip-worktree / assume-unchanged flags
// ---------------------------------------------------------------------------

#[test]
fn index_stages_and_flags() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "normal.txt", b"normal\n");
    write_file(&dir, "skip.txt", b"skip\n");
    write_file(&dir, "assume.txt", b"assume\n");
    commit_all(&dir, "base");
    write_file(&dir, "intent.txt", b"intent content\n");
    git(&dir, &["add", "-N", "intent.txt"]);
    git(&dir, &["update-index", "--skip-worktree", "skip.txt"]);
    git(&dir, &["update-index", "--assume-unchanged", "assume.txt"]);

    let repo = open_repo(&dir).unwrap();
    let idx = read_index(&repo).unwrap();
    let find = |p: &str| idx.iter().find(|e| e.path == p).unwrap_or_else(|| panic!("missing {p} in {idx:?}"));
    let normal = find("normal.txt");
    assert_eq!(normal.stage, 0);
    assert!(!normal.intent_to_add && !normal.skip_worktree && !normal.assume_unchanged);
    let intent = find("intent.txt");
    assert!(intent.intent_to_add, "intent-to-add flag missing: {intent:?}");
    assert_eq!(intent.oid, "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
    let skip = find("skip.txt");
    assert!(skip.skip_worktree, "skip-worktree flag missing: {skip:?}");
    let assume = find("assume.txt");
    assert!(assume.assume_unchanged, "assume-unchanged flag missing: {assume:?}");

    // Merge conflict fixture -> stages 1 (base), 2 (ours), 3 (theirs)
    let tmp2 = tempfile::tempdir().unwrap();
    let cdir = repo_dir(&tmp2);
    init_repo(&cdir);
    write_file(&cdir, "c.txt", b"base\n");
    commit_all(&cdir, "base");
    git(&cdir, &["checkout", "-q", "-b", "feature"]);
    write_file(&cdir, "c.txt", b"feature\n");
    commit_all(&cdir, "feature");
    git(&cdir, &["checkout", "-q", "main"]);
    write_file(&cdir, "c.txt", b"main\n");
    commit_all(&cdir, "main");
    let merge = git_allow_fail(&cdir, &["merge", "feature"]);
    assert!(!merge.status.success(), "merge should conflict");

    let repo = open_repo(&cdir).unwrap();
    let idx = read_index(&repo).unwrap();
    let c_entries: Vec<_> = idx.iter().filter(|e| e.path == "c.txt").collect();
    let stages: Vec<u8> = c_entries.iter().map(|e| e.stage).collect();
    assert_eq!(stages, vec![1, 2, 3], "conflict stages: {c_entries:?}");
    assert!(c_entries.iter().all(|e| e.stage != 0));
    let base_oid = git(&cdir, &["rev-parse", ":1:c.txt"]);
    let ours_oid = git(&cdir, &["rev-parse", ":2:c.txt"]);
    let theirs_oid = git(&cdir, &["rev-parse", ":3:c.txt"]);
    assert_eq!(c_entries[0].oid, base_oid);
    assert_eq!(c_entries[1].oid, ours_oid);
    assert_eq!(c_entries[2].oid, theirs_oid);

    // gix status reports the conflict too
    let status = status_report(&repo).unwrap();
    assert_eq!(status.conflicts, vec!["c.txt".to_string()]);
}

// ---------------------------------------------------------------------------
// 2d. status cross-checked against `git status --porcelain=v2 -z -uall`
// ---------------------------------------------------------------------------

#[test]
fn status_cross_check_against_git() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    // With core.symlinks=true, a symlink index entry vs a regular worktree file is a real type change
    // for both git and gix (Windows default core.symlinks=false treats them as compatible).
    git(&dir, &["config", "core.symlinks", "true"]);
    write_file(&dir, ".gitignore", b"*.ignored\nignored_dir/\n");
    write_file(&dir, "mod_staged.txt", b"v1\n");
    write_file(&dir, "del_staged.txt", b"v1\n");
    write_file(&dir, "ren_src.txt", b"rename me\n");
    write_file(&dir, "mod_wt.txt", b"v1\n");
    write_file(&dir, "del_wt.txt", b"v1\n");
    write_file(&dir, "clean.txt", b"clean\n");
    write_file(&dir, "link.txt", b"target\n");
    write_file(&dir, "wt_typechange.txt", b"was a file\n");
    write_file(&dir, "symlink_wt.txt", b"target\n");
    commit_all(&dir, "base");

    // staged: modify, delete, rename, add, mode change file -> symlink (type change)
    write_file(&dir, "mod_staged.txt", b"v2\n");
    git(&dir, &["add", "mod_staged.txt"]);
    git(&dir, &["rm", "-q", "del_staged.txt"]);
    git(&dir, &["mv", "ren_src.txt", "ren_dst.txt"]);
    write_file(&dir, "staged_new.txt", b"new\n");
    git(&dir, &["add", "staged_new.txt"]);
    let link_blob = write_stdin_blob(&dir, b"target\n");
    git(&dir, &["update-index", "--cacheinfo", &format!("120000,{link_blob},link.txt")]);
    git(&dir, &["update-index", "--cacheinfo", &format!("120000,{link_blob},symlink_wt.txt")]);

    // unstaged: modify, delete, type change (tracked file replaced by directory), untracked, ignored
    write_file(&dir, "mod_wt.txt", b"changed\n");
    std::fs::remove_file(dir.join("del_wt.txt")).unwrap();
    std::fs::remove_file(dir.join("wt_typechange.txt")).unwrap();
    write_file(&dir, "wt_typechange.txt/child.txt", b"now a dir\n");
    write_file(&dir, "symlink_wt.txt", b"changed regular\n");
    write_file(&dir, "new_untracked.txt", b"untracked\n");
    write_file(&dir, "secret.ignored", b"ignored\n");
    write_file(&dir, "ignored_dir/x.txt", b"ignored dir\n");

    let repo = open_repo(&dir).unwrap();
    let report = status_report(&repo).unwrap();
    eprintln!("gix canonical: {:#?}", report.canonical());

    // Cross-check against git
    let git_out = git_raw(&dir, &["status", "--porcelain=v2", "-z", "--untracked-files=all"]);
    let git_canon = parse_porcelain_v2_z(&git_out);
    eprintln!("git canonical: {:#?}", git_canon);

    // Expectations for our own model
    assert!(report.untracked.contains(&"new_untracked.txt".to_string()));
    assert!(!report.untracked.iter().any(|p| p.ends_with("secret.ignored")), "ignored file leaked: {:?}", report.untracked);
    assert!(!report.untracked.iter().any(|p| p.starts_with("ignored_dir")), "ignored dir leaked: {:?}", report.untracked);
    assert!(report.staged.iter().any(|c| c.path == "ren_dst.txt" && matches!(c.status, StagedStatus::Renamed { ref from } if from == "ren_src.txt")));
    assert!(report.staged.iter().any(|c| c.path == "mod_staged.txt" && c.status == StagedStatus::Modified));
    assert!(report.staged.iter().any(|c| c.path == "del_staged.txt" && c.status == StagedStatus::Deleted));
    assert!(report.staged.iter().any(|c| c.path == "staged_new.txt" && c.status == StagedStatus::Added));
    assert!(report.unstaged.iter().any(|c| c.path == "mod_wt.txt" && c.status == WorktreeStatus::Modified));
    assert!(report.unstaged.iter().any(|c| c.path == "del_wt.txt" && c.status == WorktreeStatus::Deleted));
    assert!(report.unstaged.iter().any(|c| c.path == "symlink_wt.txt" && c.status == WorktreeStatus::TypeChange),
        "gix should report index symlink vs worktree regular file as TypeChange: {:?}", report.unstaged);
    assert!(report.untracked.contains(&"wt_typechange.txt/child.txt".to_string()));

    // Compare canonical sets directly (no normalization needed with core.symlinks=true).
    let mut git_normalized = git_canon.clone();
    let mut ours = report.canonical();
    // gix reports intent-to-add as W:I; no intent-to-add files exist in this fixture.
    ours.sort();
    git_normalized.sort();
    // The tracked file replaced by a directory: git reports ".D" + untracked child; gix may report
    // either Deleted/TypeChange. Compare after printing if mismatched.
    assert_eq!(ours, git_normalized, "gix vs git status mismatch");
}

// ---------------------------------------------------------------------------
// 2e. filters: core.autocrlf=true and .gitattributes "* text=auto eol=crlf"
// ---------------------------------------------------------------------------

#[test]
fn filters_autocrlf_and_gitattributes() {
    init_env();
    // Case 1: core.autocrlf=true
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    git(&dir, &["config", "core.autocrlf", "true"]);
    let lf = b"line1\nline2\n";
    let crlf = b"line1\r\nline2\r\n";
    write_file(&dir, "f.txt", lf);
    git(&dir, &["add", "f.txt"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    std::fs::remove_file(dir.join("f.txt")).unwrap();
    git(&dir, &["checkout", "--", "f.txt"]);
    assert_eq!(read_file(&dir, "f.txt"), crlf, "git checkout should write CRLF with autocrlf=true");
    verify_filter_case(&dir, "f.txt", lf, crlf);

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
    assert_eq!(read_file(&dir2, "f.txt"), crlf, "git checkout should write CRLF from attributes");
    verify_filter_case(&dir2, "f.txt", lf, crlf);
}

fn verify_filter_case(dir: &Path, rel: &str, lf: &[u8], crlf: &[u8]) {
    let repo = open_repo(dir).unwrap();
    let commit = repo.head_commit().unwrap();
    let tree = commit.tree().unwrap();
    let entry = tree.lookup_entry_by_path(rel).unwrap().unwrap();
    let blob = read_blob(&repo, entry.id().detach()).unwrap();
    assert_eq!(blob, lf, "blob in ODB must be LF form");

    // blob -> worktree form (CRLF)
    let to_wt = blob_to_worktree(&repo, &blob, rel).unwrap();
    assert_eq!(to_wt, read_file(dir, rel));
    assert_eq!(to_wt, crlf);

    // worktree form (CRLF) -> git form (LF)
    let to_git = worktree_to_git(&repo, &read_file(dir, rel), rel).unwrap();
    assert_eq!(to_git, lf);

    // Hash of the worktree file must equal want git hash-object gives and the index/HEAD oid.
    let ours = hash_worktree_file(&repo, rel, &dir.join(rel)).unwrap();
    let git_hash = git(dir, &["hash-object", rel]);
    let git_index = git(dir, &["rev-parse", &format!("HEAD:{rel}")]);
    assert_eq!(ours.to_string(), git_hash, "hash mismatch vs git hash-object");
    assert_eq!(ours.to_string(), git_index, "hash mismatch vs HEAD blob oid");
    assert_eq!(ours.to_string(), entry.id().detach().to_string());
}

// ---------------------------------------------------------------------------
// 2d (supplementary). Worktree rename detection is opt-in via index_worktree_rewrites.
// ---------------------------------------------------------------------------

#[test]
fn worktree_rename_tracking_is_opt_in() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let dir = repo_dir(&tmp);
    init_repo(&dir);
    write_file(&dir, "old_name.txt", b"unique rename content 1234567890\nline2\nline3\n");
    commit_all(&dir, "base");
    std::fs::rename(dir.join("old_name.txt"), dir.join("new_name.txt")).unwrap();

    let repo = open_repo(&dir).unwrap();
    // Default status_report (rewrites disabled) reports Deleted + untracked.
    let report = status_report(&repo).unwrap();
    assert!(report.unstaged.iter().any(|c| c.path == "old_name.txt" && c.status == WorktreeStatus::Deleted));
    assert!(report.untracked.contains(&"new_name.txt".to_string()));

    // Enable worktree rewrite tracking explicitly.
    let platform = repo
        .status(gix::progress::Discard)
        .unwrap()
        .untracked_files(gix::status::UntrackedFiles::Files)
        .index_worktree_rewrites(Some(gix::diff::Rewrites::default()));
    let iter = platform.into_iter(Vec::<gix::bstr::BString>::new()).unwrap();
    let mut found = Vec::new();
    for item in iter {
        if let gix::status::Item::IndexWorktree(gix::status::index_worktree::Item::Rewrite {
            source,
            dirwalk_entry,
            copy,
            ..
        }) = item.unwrap()
        {
            found.push((
                source.rela_path().to_string(),
                dirwalk_entry.rela_path.to_string(),
                copy,
            ));
        }
    }
    eprintln!("worktree renames detected: {found:?}");
    assert_eq!(found, vec![("old_name.txt".into(), "new_name.txt".into(), false)]);
}
