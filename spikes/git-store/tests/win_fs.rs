//! Windows NTFS semantics that govern Apply (spec section 11).

use std::fs::{self, FileTimes, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

fn set_times(path: &Path, secs: u64) {
    let f = OpenOptions::new().write(true).open(path).unwrap();
    let t = UNIX_EPOCH + Duration::from_secs(secs);
    f.set_times(FileTimes::new().set_accessed(t).set_modified(t)).unwrap();
}

fn icacls(path: &Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new("icacls");
    cmd.arg(path);
    cmd.args(extra);
    cmd.output().expect("spawn icacls")
}

fn acl_text(path: &Path) -> String {
    let out = icacls(path, &[]);
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    // Normalize the path away, keep every ACE line including the first one.
    let p = path.to_string_lossy();
    let normalized = s.replace(p.as_ref(), "<PATH>");
    normalized.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

fn verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    if s.starts_with(r"\\?\") {
        PathBuf::from(s)
    } else if let Some(rest) = s.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{rest}"))
    } else {
        PathBuf::from(format!(r"\\?\{s}"))
    }
}

#[test]
fn rename_replaces_existing_preserves_source_attrs_and_timestamps() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src.txt");
    let dst = tmp.path().join("dst.txt");
    fs::write(&src, b"NEW-CONTENT").unwrap();
    fs::write(&dst, b"OLD-CONTENT").unwrap();
    let old_time = 1_577_934_245u64; // 2020-01-02T03:04:05Z
    let new_time = 1_704_067_200u64; // 2024-01-01T00:00:00Z
    set_times(&src, old_time);
    set_times(&dst, new_time);
    let mut perms = fs::metadata(&src).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&src, perms).unwrap();

    fs::rename(&src, &dst).expect("std::fs::rename should replace existing target on NTFS");
    assert!(!src.exists());
    assert_eq!(fs::read(&dst).unwrap(), b"NEW-CONTENT");
    let md = fs::metadata(&dst).unwrap();
    assert!(md.permissions().readonly(), "source readonly attribute must survive rename");
    let got_time = md.modified().unwrap();
    let expect_time = UNIX_EPOCH + Duration::from_secs(old_time);
    assert_eq!(got_time, expect_time, "rename must preserve source mtime, not inherit target mtime");
    assert_ne!(got_time, UNIX_EPOCH + Duration::from_secs(new_time));

    // Clear readonly for cleanup.
    let mut perms = md.permissions();
    perms.set_readonly(false);
    fs::set_permissions(&dst, perms).unwrap();

    // Replacing a read-only target fails on Windows.
    let src2 = tmp.path().join("src2.txt");
    let dst2 = tmp.path().join("dst2.txt");
    fs::write(&src2, b"S2").unwrap();
    fs::write(&dst2, b"D2").unwrap();
    let mut p = fs::metadata(&dst2).unwrap().permissions();
    p.set_readonly(true);
    fs::set_permissions(&dst2, p).unwrap();
    let err = fs::rename(&src2, &dst2).expect_err("replacing a read-only target must fail");
    eprintln!("rename over read-only target error: kind={:?} raw_os_error={:?} msg={err}", err.kind(), err.raw_os_error());
    assert_eq!(fs::read(&dst2).unwrap(), b"D2");
    assert_eq!(fs::read(&src2).unwrap(), b"S2");
    let mut p = fs::metadata(&dst2).unwrap().permissions();
    p.set_readonly(false);
    fs::set_permissions(&dst2, p).unwrap();
    fs::rename(&src2, &dst2).unwrap();
    assert_eq!(fs::read(&dst2).unwrap(), b"S2");
}

#[test]
fn acl_preserved_across_rename() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("acl_src.txt");
    let dst = tmp.path().join("acl_dst.txt");
    fs::write(&src, b"x").unwrap();
    let baseline = acl_text(&src);
    // Add an explicit ACE for Everyone (SID S-1-1-0) read access.
    let out = icacls(&src, &["/grant", "*S-1-1-0:(R)"]);
    assert!(
        out.status.success(),
        "icacls grant failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let before = acl_text(&src);
    eprintln!("ACL baseline:\n{baseline}\nACL after grant:\n{before}");
    assert_ne!(before, baseline, "explicit ACE should change icacls output");
    // The explicit Everyone SID must appear in the DACL listing (icacls prints *S-1-1-0 or Everyone).
    assert!(
        before.contains("S-1-1-0") || before.to_lowercase().contains("everyone"),
        "explicit Everyone ACE not visible in icacls output: {before}"
    );
    fs::rename(&src, &dst).unwrap();
    let after = acl_text(&dst);
    eprintln!("ACL after rename:\n{after}");
    assert_eq!(before, after, "ACL/DACL of the source file must survive rename");
    let _ = fs::remove_file(&dst);
}

#[test]
fn rename_fails_when_target_open_without_share_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src.txt");
    let dst = tmp.path().join("dst.txt");
    fs::write(&src, b"NEW").unwrap();
    fs::write(&dst, b"OLD").unwrap();

    // FILE_SHARE_READ | FILE_SHARE_WRITE but NOT FILE_SHARE_DELETE (0x4)
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0x1 | 0x2)
        .open(&dst)
        .unwrap();
    let err = fs::rename(&src, &dst).expect_err("rename must fail while target lacks FILE_SHARE_DELETE");
    eprintln!(
        "rename with target open (share R|W, no delete): kind={:?} raw_os_error={:?} msg={err}",
        err.kind(),
        err.raw_os_error()
    );
    assert_eq!(fs::read(&dst).unwrap(), b"OLD");
    assert_eq!(fs::read(&src).unwrap(), b"NEW");
    drop(handle);
    fs::rename(&src, &dst).expect("rename succeeds once handle with no delete sharing closes");
    assert_eq!(fs::read(&dst).unwrap(), b"NEW");
    assert!(!src.exists());
}

#[test]
fn long_paths_plain_vs_verbatim() {
    let tmp = tempfile::tempdir().unwrap();
    let mut rel = PathBuf::new();
    for i in 0..16 {
        rel.push(format!("segment_{i:02}_abcdefghij"));
    }
    rel.push("deep.txt");
    let plain = tmp.path().join(&rel);
    assert!(plain.to_string_lossy().len() > 300, "path too short: {}", plain.to_string_lossy().len());

    let plain_res: Result<(), std::io::Error> = (|| {
        fs::create_dir_all(plain.parent().unwrap())?;
        fs::write(&plain, b"plain")?;
        let read = fs::read(&plain)?;
        assert_eq!(read, b"plain");
        fs::rename(&plain, plain.with_extension("renamed"))?;
        Ok(())
    })();
    eprintln!(
        "plain long path (len {}): {:?}",
        plain.to_string_lossy().len(),
        plain_res.as_ref().map_err(|e| (e.kind(), e.raw_os_error(), e.to_string()))
    );

    // Verbatim \\?\ form must always work.
    let vdir = tmp.path().join("verbatim");
    fs::create_dir_all(&vdir).unwrap();
    let mut vrel = PathBuf::new();
    for i in 0..16 {
        vrel.push(format!("segment_{i:02}_abcdefghij"));
    }
    let vfile_plain = vdir.join(&vrel).join("deep.txt");
    let vfile = verbatim(&vfile_plain);
    fs::create_dir_all(vfile.parent().unwrap()).expect("verbatim create_dir_all");
    let src = vfile.with_file_name("src.txt");
    let dst = vfile.with_file_name("dst.txt");
    fs::write(&src, b"verbatim-src").expect("verbatim write");
    fs::write(&dst, b"verbatim-dst").expect("verbatim write dst");
    assert_eq!(fs::read(&src).unwrap(), b"verbatim-src");
    fs::rename(&src, &dst).expect("verbatim rename replace");
    assert_eq!(fs::read(&dst).unwrap(), b"verbatim-src");
    eprintln!("verbatim long path OK (len {})", dst.to_string_lossy().len());
}

#[test]
fn case_insensitive_collisions_and_case_only_rename() {
    let tmp = tempfile::tempdir().unwrap();
    let upper = tmp.path().join("CaseFile.txt");
    fs::write(&upper, b"one").unwrap();
    assert!(tmp.path().join("casefile.txt").exists(), "NTFS is case-insensitive by default");

    // Case-only rename of the same file.
    let lower = tmp.path().join("casefile.txt");
    let res = fs::rename(&upper, &lower);
    eprintln!("case-only rename result: {res:?}");
    let names: Vec<String> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    eprintln!("dir entries after case-only rename: {names:?}");

    // Rename another file onto a case-different existing name: silently replaces the existing file.
    let other = tmp.path().join("other.txt");
    fs::write(&other, b"two").unwrap();
    let colliding_target = tmp.path().join("CASEFILE.TXT");
    fs::rename(&other, &colliding_target).expect("rename onto case-differing existing name");
    let matching: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.eq_ignore_ascii_case("casefile.txt"))
        .collect();
    assert_eq!(matching.len(), 1, "case-differing names are one directory entry on NTFS: {matching:?}");
    assert_eq!(fs::read(tmp.path().join(&matching[0])).unwrap(), b"two");
    eprintln!("collision replaced target; remaining entry: {matching:?}");
}
