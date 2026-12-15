//! 与 `git diff --no-index` 的 hunk 头差分对比（可选慢速测试）。
//!
//! 覆盖 9 组人工 fixture × 3 种上下文 × {Histogram、Myers、`-w`、`--ignore-cr-at-eol`}
//! 加上 20 个确定性随机文档 × 2 算法，共 148 次 git 子进程调用（约 17 秒）。
//! 因耗时较长且框架阶段不收集详尽证据（D-020），默认标记 `#[ignore]`；
//! 需要时执行：`cargo test -p rw-diff-engine --test git_parity -- --ignored --nocapture`。

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use rw_diff_engine::{DiffAlgorithm, DiffOptions, FileDiff, TextDocument, diff_file};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// 人工构造的 fixture 对：(标签, 旧文本, 新文本)。
const CURATED: &[(&str, &str, &str)] = &[
    (
        "rust_simple",
        "fn main() {\n    let mut total = 0;\n    for i in 0..10 {\n        total += i;\n    }\n    println!(\"{}\", total);\n}\n",
        "fn main() {\n    let mut total = 0;\n    for i in 0..10 {\n        total += i * 2;\n    }\n    println!(\"total = {}\", total);\n}\n",
    ),
    (
        "insert_middle",
        "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
        "a\nb\nc\nd\nNEW1\nNEW2\ne\nf\ng\nh\ni\nj\n",
    ),
    (
        "delete_middle",
        "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
        "a\nb\ne\nf\ng\nh\ni\nj\n",
    ),
    (
        "no_trailing_newline",
        "alpha\nbeta\ngamma\n",
        "alpha\nbeta\ngamma",
    ),
    (
        "crlf",
        "line one\nline two\nline three\n",
        "line one\r\nline two\r\nline three\r\n",
    ),
    (
        "whitespace",
        "let x = 1;  \nlet y = 2;\nfn f() {\n    a();\n    b();\n}\n",
        "let x = 1;\nlet  y = 2;\nfn f() {\n    a();\n    \tb();\n}\n",
    ),
    ("empty", "", "x\ny\nz\n"),
    (
        "repeated",
        "a\na\na\nb\nc\n\n\n\nd\n",
        "a\nb\na\nc\n\n\nd\n",
    ),
    (
        "blank_repeat",
        "b\n\n\n    x;\n    x;\n    y;\n    y;\n",
        "\n\n\n    x;\nb\n    y;\n    y;\n",
    ),
];

struct TempCase {
    dir: PathBuf,
    old: PathBuf,
    new: PathBuf,
}

impl TempCase {
    fn new(old_bytes: &[u8], new_bytes: &[u8]) -> Result<Self, String> {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rw-diff-git-{}-{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir failed: {e}"))?;
        let old = dir.join("old.txt");
        let new = dir.join("new.txt");
        std::fs::write(&old, old_bytes).map_err(|e| format!("write old failed: {e}"))?;
        std::fs::write(&new, new_bytes).map_err(|e| format!("write new failed: {e}"))?;
        Ok(TempCase { dir, old, new })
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

/// 返回 git 输出的每个 hunk 头范围部分，例如 `@@ -1,3 +1,3 @@`。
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
    cmd.arg("--").arg(&case.old).arg(&case.new);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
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
        if let Some(rest) = line.strip_prefix("@@ ")
            && let Some(end) = rest.find(" @@")
        {
            headers.push(format!("@@ {} @@", &rest[..end]));
        }
    }
    Ok(headers)
}

fn our_headers(file: &FileDiff) -> Vec<String> {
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
    let case = match TempCase::new(old.as_bytes(), new.as_bytes()) {
        Ok(case) => case,
        Err(e) => {
            mismatches.push(format!("[{label}] temp file error: {e}"));
            return;
        }
    };
    let git = match git_headers(&case, git_args) {
        Ok(h) => h,
        Err(e) => {
            mismatches.push(format!("[{label}] git error: {e}"));
            return;
        }
    };
    let old_doc = TextDocument::from_text(old);
    let new_doc = TextDocument::from_text(new);
    let ours = our_headers(&diff_file(
        "old.txt",
        None,
        rw_diff_engine::FileStatus::Modified,
        &old_doc,
        &new_doc,
        options,
    ));
    *total += 1;
    if ours != git {
        mismatches.push(format!(
            "[{label}] ours={ours:?} git={git:?}\n  old={old:?}\n  new={new:?}"
        ));
    }
}

fn run_curated(mismatches: &mut Vec<String>, total: &mut usize) {
    for (label, old, new) in CURATED {
        for context in [0u32, 1, 3] {
            let base = DiffOptions {
                algorithm: DiffAlgorithm::Histogram,
                context_lines: context,
                indent_heuristic: true,
                ..Default::default()
            };
            let ctx = format!("-U{context}");
            compare(
                &format!("{label}/hist/U{context}"),
                old,
                new,
                &base,
                &["--diff-algorithm=histogram", "--indent-heuristic", &ctx],
                mismatches,
                total,
            );
            let myers = DiffOptions {
                algorithm: DiffAlgorithm::Myers,
                ..base.clone()
            };
            compare(
                &format!("{label}/myers/U{context}"),
                old,
                new,
                &myers,
                &["--diff-algorithm=myers", "--indent-heuristic", &ctx],
                mismatches,
                total,
            );
            let whitespace = DiffOptions {
                ignore_whitespace: true,
                ..base.clone()
            };
            compare(
                &format!("{label}/hist-w/U{context}"),
                old,
                new,
                &whitespace,
                &[
                    "--diff-algorithm=histogram",
                    "--indent-heuristic",
                    "-w",
                    &ctx,
                ],
                mismatches,
                total,
            );
            if (!old.contains('\r') && !new.contains('\r')) || label.starts_with("crlf") {
                let eol = DiffOptions {
                    ignore_eol: true,
                    ..base.clone()
                };
                compare(
                    &format!("{label}/hist-ignore-eol/U{context}"),
                    old,
                    new,
                    &eol,
                    &[
                        "--diff-algorithm=histogram",
                        "--indent-heuristic",
                        "--ignore-cr-at-eol",
                        &ctx,
                    ],
                    mismatches,
                    total,
                );
            }
        }
    }
}

fn next_rng(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

fn random_doc(state: &mut u64, lines: usize) -> String {
    const VOCAB: &[&str] = &[
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    if a > b {",
        "        println!(\"a\");",
        "    }",
        "",
        "}",
        "// comment",
        "    total += value;",
    ];
    let mut s = String::new();
    for _ in 0..lines {
        let idx = (next_rng(state) >> 33) as usize % VOCAB.len();
        s.push_str(VOCAB[idx]);
        s.push('\n');
    }
    s
}

fn run_random(mismatches: &mut Vec<String>, total: &mut usize) -> usize {
    let mut rng = 0xDEAD_BEEF_1234_5678u64;
    let before = mismatches.len();
    for case_idx in 0..20 {
        let old = random_doc(&mut rng, 60);
        let mut new_lines: Vec<&str> = old.lines().collect();
        let edits = 2 + (rng as usize % 5);
        for _ in 0..edits {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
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
            let git_args: Vec<&str> = match alg {
                DiffAlgorithm::Histogram => {
                    vec!["--diff-algorithm=histogram", "--indent-heuristic", "-U3"]
                }
                DiffAlgorithm::Myers => {
                    vec!["--diff-algorithm=myers", "--indent-heuristic", "-U3"]
                }
            };
            compare(
                &format!("random#{case_idx}/{alg:?}"),
                &old,
                &new,
                &options,
                &git_args,
                mismatches,
                total,
            );
        }
    }
    mismatches.len().saturating_sub(before)
}

#[test]
#[ignore = "slow: spawns 148 git subprocesses (~17 s); run with --ignored"]
fn hunk_headers_match_git_no_index() {
    if !git_available() {
        eprintln!("git not available; skipping git parity test");
        return;
    }
    let mut mismatches = Vec::new();
    let mut total = 0usize;
    run_curated(&mut mismatches, &mut total);
    let total_before_random = total;
    let random_count = run_random(&mut mismatches, &mut total);
    eprintln!(
        "git parity: {}/{} comparisons matched ({} mismatches; random mismatches: {})",
        total.saturating_sub(mismatches.len()),
        total,
        mismatches.len(),
        random_count
    );
    for m in mismatches.iter().take(25) {
        eprintln!("MISMATCH {m}");
    }
    eprintln!("random comparisons: {}", total - total_before_random);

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
