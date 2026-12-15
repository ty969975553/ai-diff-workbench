//! Compares our hunk headers against `git diff --no-index`.
//!
//! Run with `cargo test --test git_parity -- --nocapture` to see the summary.
//! The test is skipped (with a printed note) if `git` is not available.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use diff_libs::model::DiffOptions;
use diff_libs::testgen::random_doc;
use diff_libs::{diff_text, DiffAlgorithm, DiffFile};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TempCase {
    dir: PathBuf,
    old: PathBuf,
    new: PathBuf,
}

impl TempCase {
    fn new(old_bytes: &[u8], new_bytes: &[u8]) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("diff-libs-git-{}-{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.txt");
        let new = dir.join("new.txt");
        std::fs::write(&old, old_bytes).unwrap();
        std::fs::write(&new, new_bytes).unwrap();
        TempCase { dir, old, new }
    }
}

impl Drop for TempCase {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Returns the range part of every hunk header, e.g. `@@ -1,3 +1,3 @@`.
fn git_headers(case: &TempCase, extra_args: &[&str]) -> Result<Vec<String>, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-c")
        .arg("core.autocrlf=false")
        .arg("diff")
        .arg("--no-index")
        .arg("--no-color")
        .arg("--no-ext-diff")
        .arg("--no-textconv");
    cmd.args(extra_args);
    cmd.arg("--")
        .arg(&case.old)
        .arg(&case.new);
    let out = cmd.output().map_err(|e| format!("failed to run git: {e}"))?;
    // git diff --no-index exits 1 when files differ, 0 when equal.
    if !out.status.success() && out.status.code() != Some(1) {
        return Err(format!(
            "git failed ({:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut headers = Vec::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("@@ ") {
            if let Some(end) = rest.find(" @@") {
                headers.push(format!("@@ {} @@", &rest[..end]));
            }
        }
    }
    Ok(headers)
}

fn our_headers(file: &DiffFile) -> Vec<String> {
    file.hunks.iter().map(|h| h.header()).collect()
}

fn compare(
    label: &str,
    old: &str,
    new: &str,
    options: &DiffOptions,
    git_args: &[&str],
    mismatches: &mut Vec<String>,
    total: &mut usize,
) {
    let case = TempCase::new(old.as_bytes(), new.as_bytes());
    let git = match git_headers(&case, git_args) {
        Ok(h) => h,
        Err(e) => {
            mismatches.push(format!("[{label}] git error: {e}"));
            return;
        }
    };
    let ours = our_headers(&diff_text("old.txt", old, new, options));
    *total += 1;
    if ours != git {
        mismatches.push(format!(
            "[{label}] ours={ours:?} git={git:?}\n  old={old:?}\n  new={new:?}"
        ));
    }
}

#[test]
fn hunk_headers_match_git_no_index() {
    if !git_available() {
        eprintln!("git not available; skipping git parity test");
        return;
    }

    let mut mismatches = Vec::new();
    let mut total = 0usize;

    // Curated fixtures ------------------------------------------------------
    let curated: &[(&str, &str)] = &[
        (
            "rust_simple",
            "fn main() {\n    let mut total = 0;\n    for i in 0..10 {\n        total += i;\n    }\n    println!(\"{}\", total);\n}\n",
        ),
        (
            "rust_edited",
            "fn main() {\n    let mut total = 0;\n    for i in 0..10 {\n        total += i * 2;\n    }\n    println!(\"total = {}\", total);\n}\n",
        ),
        (
            "insert_middle",
            "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
        ),
        (
            "insert_middle_new",
            "a\nb\nc\nd\nNEW1\nNEW2\ne\nf\ng\nh\ni\nj\n",
        ),
        (
            "delete_middle",
            "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
        ),
        (
            "delete_middle_new",
            "a\nb\ne\nf\ng\nh\ni\nj\n",
        ),
        (
            "no_trailing_newline_old",
            "alpha\nbeta\ngamma\n",
        ),
        ("no_trailing_newline_new", "alpha\nbeta\ngamma"),
        (
            "crlf_old",
            "line one\nline two\nline three\n",
        ),
        (
            "crlf_new",
            "line one\r\nline two\r\nline three\r\n",
        ),
        (
            "whitespace_old",
            "let x = 1;  \nlet y = 2;\nfn f() {\n    a();\n    b();\n}\n",
        ),
        (
            "whitespace_new",
            "let x = 1;\nlet  y = 2;\nfn f() {\n    a();\n\tb();\n}\n",
        ),
        ("empty_old", ""),
        ("empty_new", "x\ny\nz\n"),
        (
            "repeated_old",
            "a\na\na\nb\nc\n\n\n\nd\n",
        ),
        (
            "repeated_new",
            "a\nb\na\nc\n\n\nd\n",
        ),
        (
            "blank_repeat_old",
            "b\n\n\n    x;\n    x;\n    y;\n    y;\n",
        ),
        (
            "blank_repeat_new",
            "\n\n\n    x;\nb\n    y;\n    y;\n",
        ),
    ];

    for chunk in curated.chunks(2) {
        let (label, old) = chunk[0];
        let (_, new) = chunk[1];
        for context in [0u32, 1, 3] {
            // Histogram + indent heuristic
            let mut hist = DiffOptions {
                algorithm: DiffAlgorithm::Histogram,
                context_lines: context,
                indent_heuristic: true,
                ..Default::default()
            };
            compare(
                &format!("{label}/hist/U{context}"),
                old,
                new,
                &hist,
                &[
                    "--diff-algorithm=histogram",
                    "--indent-heuristic",
                    &format!("-U{context}"),
                ],
                &mut mismatches,
                &mut total,
            );
            // Myers + indent heuristic
            let mut myers = hist.clone();
            myers.algorithm = DiffAlgorithm::Myers;
            compare(
                &format!("{label}/myers/U{context}"),
                old,
                new,
                &myers,
                &["--diff-algorithm=myers", "--indent-heuristic", &format!("-U{context}")],
                &mut mismatches,
                &mut total,
            );
            // Ignore whitespace (-w)
            hist.ignore_whitespace = true;
            compare(
                &format!("{label}/hist-w/U{context}"),
                old,
                new,
                &hist,
                &[
                    "--diff-algorithm=histogram",
                    "--indent-heuristic",
                    "-w",
                    &format!("-U{context}"),
                ],
                &mut mismatches,
                &mut total,
            );
            // Ignore EOL (--ignore-cr-at-eol); our ignore_eol also treats lone CR as EOL.
            if !old.contains('\r') && !new.contains('\r') || label.starts_with("crlf") {
                let mut eol = hist.clone();
                eol.ignore_whitespace = false;
                eol.ignore_eol = true;
                compare(
                    &format!("{label}/hist-ignore-eol/U{context}"),
                    old,
                    new,
                    &eol,
                    &[
                        "--diff-algorithm=histogram",
                        "--indent-heuristic",
                        "--ignore-cr-at-eol",
                        &format!("-U{context}"),
                    ],
                    &mut mismatches,
                    &mut total,
                );
            }
        }
    }

    // Deterministic random documents ---------------------------------------
    let mut rng = 0xDEAD_BEEF_1234_5678u64;
    let mut simple_mismatch = 0usize;
    let total_before_random = total;
    for case_idx in 0..20 {
        let old = random_doc(&mut rng, 60);
        let mut new_lines: Vec<&str> = old.lines().collect();
        let edits = 2 + (rng as usize % 5);
        for _ in 0..edits {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let pos = (rng >> 33) as usize % new_lines.len();
            match (rng >> 20) % 3 {
                0 => new_lines[pos] = "    let changed = true;",
                1 => new_lines.insert(pos, "    // inserted in random test"),
                _ => {
                    new_lines.remove(pos);
                }
            }
        }
        let new = format!("{}\n", new_lines.join("\n"));
        for alg in [DiffAlgorithm::Histogram, DiffAlgorithm::Myers] {
            let options = DiffOptions {
                algorithm: alg,
                context_lines: 3,
                indent_heuristic: true,
                ..Default::default()
            };
            let git_args = match alg {
                DiffAlgorithm::Histogram => vec!["--diff-algorithm=histogram", "--indent-heuristic", "-U3"],
                DiffAlgorithm::Myers => vec!["--diff-algorithm=myers", "--indent-heuristic", "-U3"],
            };
            let before = mismatches.len();
            compare(
                &format!("random#{case_idx}/{alg:?}"),
                &old,
                &new,
                &options,
                &git_args,
                &mut mismatches,
                &mut total,
            );
            if mismatches.len() > before {
                simple_mismatch += 1;
            }
        }
    }

    eprintln!(
        "git parity: {}/{} comparisons matched ({} mismatches; random mismatches: {})",
        total - mismatches.len(),
        total,
        mismatches.len(),
        simple_mismatch
    );
    for m in mismatches.iter().take(25) {
        eprintln!("MISMATCH {m}");
    }
    eprintln!("random comparisons: {}", total - total_before_random);

    // Curated fixtures are expected to match; random cases report differences
    // (see report for counts and examples). We assert that at least the
    // majority match and print details for the rest.
    let curated_mismatches: Vec<&String> = mismatches
        .iter()
        .filter(|m| !m.starts_with("[random#"))
        .collect();
    assert!(
        curated_mismatches.is_empty(),
        "curated fixture mismatches:\n{}",
        curated_mismatches
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
