mod common;

use common::*;
use gix::bstr::ByteSlice;
use git_store::git_probe::*;
use git_store::snapshot_store::*;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

fn build_fixture(dir: &Path) -> std::collections::BTreeMap<String, String> {
    init_repo(dir);
    write_file(dir, ".gitignore", b"*.ignored\n");
    write_file(dir, "src/lib.rs", b"fn main() {}\n");
    write_file(dir, "keep.txt", b"keep-v1\n");
    write_file(dir, "tracked_modified_in_wt.txt", b"v1\n");
    write_file(dir, "tracked_deleted_in_wt.txt", b"tracked-deleted-v1\n");
    commit_all(dir, "base");

    // Staged changes (HEAD vs index)
    write_file(dir, "src/lib.rs", b"fn main() { println!(\"staged\"); }\n");
    write_file(dir, "staged_new.txt", b"staged new\n");
    git(dir, &["add", "src/lib.rs", "staged_new.txt"]);

    // Unstaged worktree changes (index vs worktree)
    write_file(dir, "tracked_modified_in_wt.txt", b"v2 worktree\n");
    std::fs::remove_file(dir.join("tracked_deleted_in_wt.txt")).unwrap();
    write_file(dir, "untracked.txt", b"hello untracked\n");
    write_file(dir, "secret.ignored", b"ignore me\n");

    let mut info = std::collections::BTreeMap::new();
    info.insert("head".into(), git(dir, &["rev-parse", "HEAD"]));
    info.insert("head_tree".into(), git(dir, &["rev-parse", "HEAD^{tree}"]));
    info
}

#[test]
fn base_snapshot_private_store_untouched_user_repo() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let repo_path = repo_dir(&tmp);
    let info = build_fixture(&repo_path);
    let app_data = tmp.path().join("appdata");

    // Baseline before ANY gix operation.
    let git_dir = repo_path.join(".git");
    let baseline = snapshot_dir(&git_dir).unwrap();
    assert!(baseline.files.len() > 5, "fixture .git should have files: {:?}", baseline.files.keys());

    let user_repo = gix::open(repo_path.clone()).unwrap();
    // 1) merely opening + reading HEAD/tree/index
    let _ = head_state(&user_repo).unwrap();
    let head_tree = user_repo.head_tree_id().unwrap().detach();
    let _ = walk_tree(&user_repo, head_tree).unwrap();
    let _ = read_index(&user_repo).unwrap();
    let after_open = snapshot_dir(&git_dir).unwrap();
    assert_eq!(baseline, after_open, "gix open + read touched user .git: {:?}", baseline.changed_paths(&after_open));

    // 2) status computation
    let status = status_report(&user_repo).unwrap();
    assert!(status.untracked.contains(&"untracked.txt".to_string()));
    let after_status = snapshot_dir(&git_dir).unwrap();
    assert_eq!(baseline, after_status, "gix status touched user .git: {:?}", baseline.changed_paths(&after_status));

    // 3) snapshot into private app-data store with alternates
    let store = SnapshotStore::create(&app_data, &user_repo).unwrap();
    let base = store.snapshot_base(&user_repo).unwrap();

    let after_snapshot = snapshot_dir(&git_dir).unwrap();
    assert_eq!(baseline, after_snapshot, "snapshot_base touched user .git: {:?}", baseline.changed_paths(&after_snapshot));

    // Alternates file points at the user's objects dir; private store can read user objects.
    let alt_text = std::fs::read_to_string(store.alternates_path()).unwrap();
    let user_objects = std::fs::canonicalize(repo_path.join(".git/objects")).unwrap();
    assert_eq!(
        alt_text.trim().replace('\\', "/"),
        user_objects.to_string_lossy().replace('\\', "/"),
        "alternates must point at user .git/objects"
    );
    assert!(store.repo.find_commit(base.head_commit.unwrap()).is_ok(), "private store reads HEAD commit through alternates");
    assert_eq!(base.head_commit.unwrap().to_string(), info["head"]);
    assert_eq!(base.head_tree.to_string(), info["head_tree"]);

    // Verified pitfall: repo.write_blob skips writing when oid exists in an alternate.
    let unique = b"tracked-deleted-v1\n";
    let unique_oid = gix::objs::compute_hash(store.repo.object_hash(), gix::objs::Kind::Blob, unique).unwrap();
    assert!(!store.owns_loose_object(unique_oid), "object starts in alternate only");
    let returned = store.repo.write_blob(unique).unwrap().detach();
    assert_eq!(returned, unique_oid);
    assert!(!store.owns_loose_object(unique_oid), "repo.write_blob skipped write because alternate has the object");
    let forced = write_blob_private(&store.repo, unique).unwrap();
    assert_eq!(forced, unique_oid);
    assert!(store.owns_loose_object(unique_oid), "write_blob_private/local forced write owns the object");

    // Layer separation inside BaseSnapshot
    let head_files = tree_map(&store.repo, base.head_tree).unwrap();
    assert_eq!(read_blob(&store.repo, head_files["src/lib.rs"].oid).unwrap(), b"fn main() {}\n");
    assert!(head_files.contains_key("tracked_deleted_in_wt.txt"));

    let index_files = tree_map(&store.repo, base.index_tree).unwrap();
    assert_eq!(
        read_blob(&store.repo, index_files["src/lib.rs"].oid).unwrap(),
        b"fn main() { println!(\"staged\"); }\n"
    );
    assert!(index_files.contains_key("staged_new.txt"));
    assert!(index_files.contains_key("tracked_deleted_in_wt.txt"), "index still lists deleted-in-worktree file");

    let wte_files = tree_map(&store.repo, base.worktree_tree).unwrap();
    assert_eq!(
        read_blob(&store.repo, wte_files["src/lib.rs"].oid).unwrap(),
        b"fn main() { println!(\"staged\"); }\n"
    );
    assert_eq!(read_blob(&store.repo, wte_files["tracked_modified_in_wt.txt"].oid).unwrap(), b"v2 worktree\n");
    assert!(!wte_files.contains_key("tracked_deleted_in_wt.txt"), "worktree layer omits deleted file");

    let untracked_files = tree_map(&store.repo, base.untracked_tree).unwrap();
    assert!(untracked_files.contains_key("untracked.txt"));
    assert!(!untracked_files.contains_key("secret.ignored"), "ignored file must not enter untracked tree");

    let base_files = tree_map(&store.repo, base.base_tree).unwrap();
    assert!(base_files.contains_key("untracked.txt"));
    assert!(!base_files.contains_key("tracked_deleted_in_wt.txt"));
    assert_eq!(base.head_commit, Some(gix::ObjectId::from_hex(info["head"].as_bytes()).unwrap()));

    let manifest = String::from_utf8(read_blob(&store.repo, base.manifest_blob).unwrap()).unwrap();
    assert!(manifest.contains("head_tree"));
    assert!(manifest.contains("worktree_tree"));
    assert!(manifest.contains("staged_new.txt"));
    // base commit parent is the user's HEAD commit
    let base_commit = store.repo.find_commit(base.base_commit).unwrap();
    assert_eq!(base_commit.parent_ids().map(|p| p.detach()).collect::<Vec<_>>(), vec![base.head_commit.unwrap()]);

    // Private store owns its new objects and wrote nothing to user .git
    assert!(store.owns_loose_object(base.base_commit));
    assert!(store.owns_loose_object(base.manifest_blob));
    assert!(!store.owns_loose_object(base.head_tree), "existing user tree is referenced via alternate, not copied");
    let final_fp = snapshot_dir(&git_dir).unwrap();
    assert_eq!(baseline, final_fp, "final fingerprint must match baseline: {:?}", baseline.changed_paths(&final_fp));
    eprintln!("user .git files: {} digest: {}", final_fp.files.len(), final_fp.digest);
}

#[test]
fn version_materialize_edit_commit() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let repo_path = repo_dir(&tmp);
    build_fixture(&repo_path);
    let app_data = tmp.path().join("appdata");
    let user_repo = gix::open(repo_path.clone()).unwrap();
    let store = SnapshotStore::create(&app_data, &user_repo).unwrap();
    let base = store.snapshot_base(&user_repo).unwrap();

    // Build Version A on top of the base tree: modify one file, add one, remove one.
    let mut entries: BTreeMap<String, (gix::objs::tree::EntryKind, gix::ObjectId)> = tree_map(&store.repo, base.base_tree)
        .unwrap()
        .into_iter()
        .map(|(p, e)| {
            let kind = match e.kind {
                TreeEntryKind::Blob => gix::objs::tree::EntryKind::Blob,
                TreeEntryKind::BlobExecutable => gix::objs::tree::EntryKind::BlobExecutable,
                TreeEntryKind::Link => gix::objs::tree::EntryKind::Link,
                TreeEntryKind::Commit => gix::objs::tree::EntryKind::Commit,
            };
            (p, (kind, e.oid))
        })
        .collect();
    let v_src = b"fn main() { println!(\"version A\"); }\n";
    let v_src_oid = write_blob_private(&store.repo, v_src).unwrap();
    entries.insert("src/lib.rs".into(), (gix::objs::tree::EntryKind::Blob, v_src_oid));
    let added_oid = write_blob_private(&store.repo, b"added in version A\n").unwrap();
    entries.insert("new_in_version.txt".into(), (gix::objs::tree::EntryKind::Blob, added_oid));
    entries.remove("tracked_modified_in_wt.txt");

    let v_tree = write_tree(&store.repo, &entries).unwrap();
    let v_commit = store.create_version_commit(base.base_commit, v_tree, "Version A").unwrap();
    let vc = store.repo.find_commit(v_commit).unwrap();
    assert_eq!(vc.parent_ids().map(|p| p.detach()).collect::<Vec<_>>(), vec![base.base_commit]);
    assert_eq!(vc.tree_id().unwrap().detach(), v_tree);

    // Materialize into a plain directory (no .git inside).
    let materialized = app_data.join("versions").join("A");
    let report = store.materialize(v_tree, &materialized).unwrap();
    assert!(!materialized.join(".git").exists(), "materialized dir must be a plain directory");
    assert_eq!(std::fs::read(materialized.join("src/lib.rs")).unwrap(), v_src);
    assert_eq!(std::fs::read(materialized.join("new_in_version.txt")).unwrap(), b"added in version A\n");
    assert!(!materialized.join("tracked_modified_in_wt.txt").exists());
    assert_eq!(std::fs::read(materialized.join("untracked.txt")).unwrap(), b"hello untracked\n");
    assert!(report.files_written.contains(&"src/lib.rs".to_string()));

    // External agent edits: change, add, delete
    std::fs::write(materialized.join("src/lib.rs"), b"fn main() { println!(\"version A2\"); }\n").unwrap();
    std::fs::write(materialized.join("agent_new.txt"), b"from agent\n").unwrap();
    std::fs::remove_file(materialized.join("keep.txt")).unwrap();

    let outcome = store
        .commit_dir_changes(v_commit, &materialized, "Version A2 (agent edits)", |_rel, bytes| {
            Ok(bytes.to_vec())
        })
        .unwrap();
    assert_eq!(outcome.changed, vec!["src/lib.rs".to_string()]);
    assert_eq!(outcome.added, vec!["agent_new.txt".to_string()]);
    assert_eq!(outcome.deleted, vec!["keep.txt".to_string()]);
    let c2 = store.repo.find_commit(outcome.commit).unwrap();
    assert_eq!(c2.parent_ids().map(|p| p.detach()).collect::<Vec<_>>(), vec![v_commit]);
    assert_eq!(c2.message_raw().unwrap().to_str_lossy(), "Version A2 (agent edits)");
    let files = tree_map(&store.repo, outcome.tree).unwrap();
    assert_eq!(
        read_blob(&store.repo, files["src/lib.rs"].oid).unwrap(),
        b"fn main() { println!(\"version A2\"); }\n"
    );
    assert_eq!(read_blob(&store.repo, files["agent_new.txt"].oid).unwrap(), b"from agent\n");
    assert!(!files.contains_key("keep.txt"));

    // git CLI can also read commits from the private store (through alternates).
    let private_git_dir = store.git_dir();
    let log = git(&tmp.path(), &["--git-dir", private_git_dir.to_str().unwrap(), "cat-file", "-p", &outcome.commit.to_string()]);
    assert!(log.contains("Version A2 (agent edits)"), "git cat-file output: {log}");
}

#[test]
fn alternates_gc_prune_danger_and_independent_store() {
    init_env();
    let tmp = tempfile::tempdir().unwrap();
    let repo_path = repo_dir(&tmp);
    init_repo(&repo_path);
    write_file(&repo_path, "a.txt", b"base a\n");
    commit_all(&repo_path, "c1");
    write_file(&repo_path, "ephemeral.txt", b"ephemeral-unique-content\n");
    let c2 = commit_all(&repo_path, "c2 with ephemeral");
    let ephemeral_oid = git(&repo_path, &["rev-parse", "HEAD:ephemeral.txt"]);
    // Keep the old HEAD blob out of the worktree snapshot: the worktree now differs from HEAD/index.
    write_file(&repo_path, "ephemeral.txt", b"worktree changed content\n");

    let alt_root = tmp.path().join("appdata-alt");
    let ind_root = tmp.path().join("appdata-independent");
    {
        let user_repo = gix::open(repo_path.clone()).unwrap();
        let alt = SnapshotStore::create(&alt_root, &user_repo).unwrap();
        let _alt_base = alt.snapshot_base(&user_repo).unwrap();
        assert!(alt.repo.find_commit(c2_obj(&c2)).is_ok());

        let ind = SnapshotStore::create(&ind_root, &user_repo).unwrap();
        let ind_base = ind.snapshot_base(&user_repo).unwrap();
        // Copy every object reachable from the base commit and the index tree into the private store.
        let copied = ind.copy_reachable_objects(&[ind_base.base_commit, ind_base.index_tree]).unwrap();
        assert!(copied > 3, "expected several objects copied, got {copied}");
        assert!(ind.owns_loose_object(c2_obj(&c2)), "head commit copied into private store");
        assert!(ind.owns_loose_object(ephemeral_blob_oid(&ephemeral_oid)), "head blob copied into private store");
        ind.remove_alternates().unwrap();

        // git CLI can resolve alternate object before prune
        let alt_git = git(
            &tmp.path(),
            &["--git-dir", alt.git_dir().to_str().unwrap(), "cat-file", "-t", &c2],
        );
        assert_eq!(alt_git.trim(), "commit");
        eprintln!("copied {copied} objects into independent store");
    }

    // Simulate the user's git gc/prune removing the old commit and its unique blob.
    git(&repo_path, &["reset", "--hard", "HEAD~1"]);
    git(&repo_path, &["reflog", "expire", "--expire=now", "--all"]);
    git(&repo_path, &["-c", "gc.cruftPacks=false", "gc", "--prune=now"]);
    let probe = git_allow_fail(&repo_path, &["cat-file", "-e", &c2]);
    assert!(!probe.status.success(), "precondition: gc --prune=now should have removed commit {c2}");
    let probe_blob = git_allow_fail(&repo_path, &["cat-file", "-e", &ephemeral_oid]);
    assert!(!probe_blob.status.success(), "precondition: gc --prune=now should have removed blob {ephemeral_oid}");

    // Alternates-based store is now broken for anything that lived in the user ODB.
    let alt = SnapshotStore::open(&alt_root).unwrap();
    let alt_err = alt.repo.find_commit(c2_obj(&c2)).err();
    assert!(alt_err.is_some(), "alternates store must fail to read pruned user commit");
    eprintln!("alt store after prune error: {}", alt_err.unwrap());
    let blob_err = read_blob_from_store(&alt, ephemeral_blob_oid(&ephemeral_oid)).err();
    assert!(blob_err.is_some(), "alternates store must fail to read pruned user blob");
    eprintln!("alt blob read error: {}", blob_err.unwrap());

    // Independent store still holds everything.
    let ind = SnapshotStore::open(&ind_root).unwrap();
    let commit = ind.repo.find_commit(c2_obj(&c2)).expect("independent store must still have HEAD commit");
    assert_eq!(commit.message_raw().unwrap().to_str_lossy().trim_end(), "c2 with ephemeral");
    let blob = read_blob_from_store(&ind, ephemeral_blob_oid(&ephemeral_oid)).unwrap();
    assert_eq!(blob, b"ephemeral-unique-content\n");

    // Alternate presence was optional for the independent store.
    let alt_after = ind.alternates_path();
    assert!(!alt_after.exists());
}

fn c2_obj(hex: &str) -> gix::ObjectId {
    gix::ObjectId::from_hex(hex.as_bytes()).unwrap()
}

fn ephemeral_blob_oid(hex: &str) -> gix::ObjectId {
    gix::ObjectId::from_hex(hex.as_bytes()).unwrap()
}

#[test]
fn worktree_add_cli_vs_gix_writes_into_user_git() {
    init_env();
    // --- git CLI ---
    let tmp = tempfile::tempdir().unwrap();
    let repo_path = repo_dir(&tmp);
    init_repo(&repo_path);
    write_file(&repo_path, "a.txt", b"a\n");
    let c1 = commit_all(&repo_path, "c1");
    let git_dir = repo_path.join(".git");
    let baseline = snapshot_dir(&git_dir).unwrap();
    let wt_cli = tmp.path().join("wt-cli");
    git(&repo_path, &["worktree", "add", "--detach", wt_cli.to_str().unwrap(), "HEAD"]);
    let after_cli = snapshot_dir(&git_dir).unwrap();
    let diff_cli = baseline.changed_paths(&after_cli);
    eprintln!("git worktree add changed .git: {:#?}", diff_cli);
    assert!(diff_cli.iter().any(|p| p.contains("worktrees")), "CLI must register under .git/worktrees: {diff_cli:?}");
    assert!(!diff_cli.iter().any(|p| p == "added: config" || p.starts_with("modified: config")),
        "config should not change for detached worktree add: {diff_cli:?}");
    assert!(wt_cli.join("a.txt").is_file());
    let list = git(&repo_path, &["worktree", "list", "--porcelain"]);
    eprintln!("git worktree list: {list}");
    let normp = |p: &str| p.replace('\\', "/").to_lowercase();
    assert!(normp(&list).contains(&normp(&wt_cli.to_string_lossy())), "git worktree list: {list}");

    // --- gix add_worktree (worktree-mutation feature) ---
    let tmp2 = tempfile::tempdir().unwrap();
    let repo_path2 = repo_dir(&tmp2);
    init_repo(&repo_path2);
    write_file(&repo_path2, "a.txt", b"a\n");
    let c1b = commit_all(&repo_path2, "c1");
    let git_dir2 = repo_path2.join(".git");
    let baseline2 = snapshot_dir(&git_dir2).unwrap();
    let wt_gix = tmp2.path().join("wt-gix");
    {
        let user_repo = gix::open(repo_path2.clone()).unwrap();
        let commit_id = gix::ObjectId::from_hex(c1b.as_bytes()).unwrap();
        let (_wt, outcome) = user_repo
            .add_worktree(
                &wt_gix,
                gix::worktree::add::Head::Detached(commit_id),
                gix::progress::Discard,
                &AtomicBool::new(false),
            )
            .expect("gix add_worktree");
        eprintln!("gix add_worktree checkout outcome: files_updated={} bytes_written={}", outcome.files_updated, outcome.bytes_written);
    }
    let after_gix = snapshot_dir(&git_dir2).unwrap();
    let diff_gix = baseline2.changed_paths(&after_gix);
    eprintln!("gix add_worktree changed .git: {:#?}", diff_gix);
    assert!(!diff_gix.is_empty(), "gix add_worktree registers state inside user .git");
    for p in &diff_gix {
        assert!(p.contains("worktrees"), "gix add_worktree wrote outside .git/worktrees: {p}");
    }
    assert!(git_dir2.join("worktrees").is_dir());
    let wt_names: Vec<String> = std::fs::read_dir(git_dir2.join("worktrees"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    eprintln!("gix worktree registration dirs: {wt_names:?}");
    let mut registered_files = Vec::new();
    for e in WalkDirShim::new(&git_dir2.join("worktrees")) {
        registered_files.push(e.strip_prefix(&repo_path2).unwrap().to_string_lossy().replace('\\', "/"));
    }
    registered_files.sort();
    eprintln!("gix files added under .git: {registered_files:#?}");
    assert!(registered_files.iter().any(|p| p.ends_with("/HEAD")));
    assert!(registered_files.iter().any(|p| p.ends_with("/gitdir")));
    assert!(registered_files.iter().any(|p| p.ends_with("/commondir")));
    assert!(registered_files.iter().any(|p| p.ends_with("/index")));
    assert!(wt_gix.join("a.txt").is_file());
    assert_eq!(std::fs::read_to_string(wt_gix.join(".git")).unwrap().trim(), format!("gitdir: {}", git_dir2.join("worktrees").join(&wt_names[0]).display()).replace('\\', "/"));
    // git CLI recognizes the linked worktree created by gix.
    let list2 = git(&repo_path2, &["worktree", "list", "--porcelain"]);
    eprintln!("git worktree list (gix-created): {list2}");
    let normp2 = |p: &str| p.replace('\\', "/").to_lowercase();
    assert!(normp2(&list2).contains(&normp2(&wt_gix.to_string_lossy())), "git worktree list: {list2}");
    // The main worktree's HEAD and index are unchanged.
    assert_eq!(std::fs::read(git_dir2.join("HEAD")).unwrap(), std::fs::read(git_dir.join("HEAD")).unwrap());
    let _ = (c1, wt_names);
}

struct WalkDirShim;
impl WalkDirShim {
    fn new(root: &Path) -> Vec<std::path::PathBuf> {
        fn rec(p: &Path, out: &mut Vec<std::path::PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path.is_dir() {
                        rec(&path, out);
                    } else {
                        out.push(path);
                    }
                }
            }
        }
        let mut out = Vec::new();
        rec(root, &mut out);
        out
    }
}
