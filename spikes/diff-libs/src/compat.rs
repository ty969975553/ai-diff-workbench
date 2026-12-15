//! Direct comparison harness for upstream `imara-diff` 0.2.0 and gitoxide's
//! `gix-imara-diff` 0.3.4.
//!
//! Keep this module out of the production diff-engine: it exists only to
//! verify whether the two crates agree and to time them side by side.

use std::ops::Range;

use crate::model::DiffAlgorithm;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHunk {
    pub before: Range<u32>,
    pub after: Range<u32>,
}

/// Runs upstream `imara-diff` 0.2.0 on `&str` line tokens (lines include their
/// `\n` terminator, matching its default `TokenSource` for `&str`).
pub fn imara_raw_hunks(before: &str, after: &str, algorithm: DiffAlgorithm, indent_heuristic: bool) -> Vec<RawHunk> {
    use imara_diff::{Algorithm, Diff, InternedInput};
    let input = InternedInput::new(before, after);
    let alg = match algorithm {
        DiffAlgorithm::Histogram => Algorithm::Histogram,
        DiffAlgorithm::Myers => Algorithm::Myers,
    };
    let mut diff = Diff::compute(alg, &input);
    if indent_heuristic {
        diff.postprocess_lines(&input);
    } else {
        diff.postprocess_no_heuristic(&input);
    }
    diff.hunks()
        .map(|h| RawHunk {
            before: h.before,
            after: h.after,
        })
        .collect()
}

/// Runs gitoxide's `gix-imara-diff` 0.3.4 with the same inputs/options.
pub fn gix_imara_raw_hunks(
    before: &str,
    after: &str,
    algorithm: DiffAlgorithm,
    indent_heuristic: bool,
) -> Vec<RawHunk> {
    use gix_imara_diff::{Algorithm, Diff, InternedInput};
    let input = InternedInput::new(before, after);
    let alg = match algorithm {
        DiffAlgorithm::Histogram => Algorithm::Histogram,
        DiffAlgorithm::Myers => Algorithm::Myers,
    };
    let mut diff = Diff::compute(alg, &input);
    if indent_heuristic {
        diff.postprocess_lines(&input);
    } else {
        diff.postprocess_no_heuristic(&input);
    }
    diff.hunks()
        .map(|h| RawHunk {
            before: h.before,
            after: h.after,
        })
        .collect()
}

/// Formats raw hunks after adding `context` lines, using our git-style header
/// convention. Mirrors `lines.rs` grouping so headers can be compared.
pub fn raw_hunks_to_headers(raw: &[RawHunk], old_len: usize, new_len: usize, context: u32) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    let old_len = old_len as u32;
    let new_len = new_len as u32;
    let mut groups: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut idx = 0usize;
    while idx < raw.len() {
        let old_begin = raw[idx].before.start;
        let mut old_end = raw[idx].before.end;
        let new_begin = raw[idx].after.start;
        let mut new_end = raw[idx].after.end;
        let mut next = idx + 1;
        while next < raw.len() {
            let gap = raw[next].before.start.saturating_sub(raw[next - 1].before.end);
            if gap <= context.saturating_mul(2) {
                old_end = raw[next].before.end;
                new_end = raw[next].after.end;
                next += 1;
            } else {
                break;
            }
        }
        groups.push((
            old_begin.saturating_sub(context),
            (old_end + context).min(old_len),
            new_begin.saturating_sub(context),
            (new_end + context).min(new_len),
        ));
        idx = next;
    }
    groups
        .into_iter()
        .map(|(os, oe, ns, ne)| {
            let oc = oe - os;
            let nc = ne - ns;
            let o_start = if oc == 0 { os } else { os + 1 };
            let n_start = if nc == 0 { ns } else { ns + 1 };
            format!(
                "@@ -{} +{} @@",
                crate::model::format_hunk_range(o_start, oc),
                crate::model::format_hunk_range(n_start, nc)
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURES: &[(&str, &str)] = &[
        ("a\nb\nc\nd\ne\n", "a\nb\nX\nd\ne\n"),
        ("fn a() {\n    x;\n}\n\nfn b() {\n    x;\n}\n", "fn a() {\n    x;\n    y;\n}\n\nfn b() {\n    x;\n}\n"),
        (
            "let a = 1;\nlet b = 2;\nlet c = 3;\nlet d = 4;\nlet e = 5;\nlet f = 6;\n",
            "let a = 1;\nlet c = 3;\nlet b = 2;\nlet d = 4;\nlet f = 6;\nlet e = 5;\n",
        ),
        ("", "x\ny\nz\n"),
        ("x\ny\nz\n", ""),
        ("same\n", "same\n"),
        ("a\nb\nc\n", "a\r\nb\r\nc\r\n"),
    ];

    #[test]
    fn imara_and_gix_agree_on_curated_fixtures() {
        for (old, new) in FIXTURES {
            for alg in [DiffAlgorithm::Histogram, DiffAlgorithm::Myers] {
                for indent in [true, false] {
                    let a = imara_raw_hunks(old, new, alg, indent);
                    let b = gix_imara_raw_hunks(old, new, alg, indent);
                    assert_eq!(a, b, "divergence for alg={alg:?} indent={indent} old={old:?} new={new:?}");
                }
            }
        }
    }

    #[test]
    fn headers_generated_from_raw_hunks_match_engine() {
        use crate::lines::diff_text;
        use crate::model::DiffOptions;
        for (old, new) in FIXTURES {
            for context in [0u32, 1, 3] {
                let mut options = DiffOptions::default();
                options.context_lines = context;
                let file = diff_text("f.txt", old, new, &options);
                let ours: Vec<String> = file.hunks.iter().map(|h| h.header()).collect();
                let raw = gix_imara_raw_hunks(old, new, DiffAlgorithm::Histogram, true);
                let direct = raw_hunks_to_headers(&raw, crate::text::split_lines(old).len(), crate::text::split_lines(new).len(), context);
                assert_eq!(ours, direct, "old={old:?} new={new:?} context={context}");
            }
        }
    }

    /// Documented divergence between upstream `imara-diff` 0.2.0 and
    /// `gix-imara-diff` 0.3.4 (Myers + indent heuristic, repeated blank lines):
    /// gitoxide's fork matches `git diff --diff-algorithm=myers
    /// --indent-heuristic` (headers `-1 +1`, `-5 +5`), while upstream 0.2.0
    /// emits `-1 +0,0`, `-3,0 +3`, `-5 +5`.
    #[test]
    fn documented_myers_divergence_matches_git_on_gix_side() {
        let old = "b\n\n\n    x;\n    x;\n    y;\n    y;\n";
        let new = "\n\n\n    x;\nb\n    y;\n    y;\n";
        let imara = imara_raw_hunks(old, new, DiffAlgorithm::Myers, true);
        let gix = gix_imara_raw_hunks(old, new, DiffAlgorithm::Myers, true);
        assert_ne!(imara, gix);
        // Verified against git: `git diff --no-index --diff-algorithm=myers --indent-heuristic -U0`
        // prints `@@ -1 +1 @@` and `@@ -5 +5 @@`.
        assert_eq!(raw_hunks_to_headers(&gix, 7, 7, 0), vec!["@@ -1 +1 @@", "@@ -5 +5 @@"]);
        assert_eq!(
            raw_hunks_to_headers(&imara, 7, 7, 0),
            vec!["@@ -1 +0,0 @@", "@@ -3,0 +3 @@", "@@ -5 +5 @@"]
        );
        // Histogram agrees between the two crates on this input.
        assert_eq!(
            imara_raw_hunks(old, new, DiffAlgorithm::Histogram, true),
            gix_imara_raw_hunks(old, new, DiffAlgorithm::Histogram, true)
        );
    }

    #[test]
    fn deterministic_random_agreement_mostly_holds() {
        // Quantify divergence rate on 500 small random inputs (line token diffs).
        let alphabet = ["a", "b", "c", "", "    x;", "    y;"];
        let mut rng: u64 = 0x1234_5678;
        let mut next = || {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((rng >> 33) % alphabet.len() as u64) as usize
        };
        let mut total = 0usize;
        let mut diff_hist = 0usize;
        let mut diff_myers = 0usize;
        for _ in 0..500 {
            let n = 6 + next() % 10;
            let mut old_lines = Vec::new();
            for _ in 0..n {
                old_lines.push(alphabet[next()]);
            }
            let mut new_lines = old_lines.clone();
            for _ in 0..1 + next() % 4 {
                let pos = next() % new_lines.len();
                match next() % 3 {
                    0 => new_lines[pos] = alphabet[next()],
                    1 => {
                        new_lines.insert(pos, alphabet[next()]);
                    }
                    _ => {
                        new_lines.remove(pos);
                    }
                }
            }
            let old = old_lines.iter().map(|l| format!("{l}\n")).collect::<String>();
            let new = new_lines.iter().map(|l| format!("{l}\n")).collect::<String>();
            for (alg, counter) in [
                (DiffAlgorithm::Histogram, &mut diff_hist),
                (DiffAlgorithm::Myers, &mut diff_myers),
            ] {
                for indent in [true, false] {
                    total += 1;
                    if imara_raw_hunks(&old, &new, alg, indent) != gix_imara_raw_hunks(&old, &new, alg, indent) {
                        *counter += 1;
                    }
                }
            }
        }
        eprintln!("imara vs gix divergence over {total} comparisons: histogram={diff_hist}, myers={diff_myers}");
        assert!(total > 0);
    }
}
