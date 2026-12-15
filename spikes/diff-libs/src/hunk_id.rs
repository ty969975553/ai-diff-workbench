//! Stable hunk identifiers.
//!
//! Scheme (`review-workbench-hunk-v1`):
//!
//! ```text
//! fingerprint = hex(SHA-256(
//!     "review-workbench-hunk-v1\0" || path || "\0old\0" || deleted_lines || "\0new\0" || added_lines
//! ))[..32]
//! id = fingerprint                      (unique within the file)
//!    | fingerprint + "#" + ordinal      (only when multiple hunks in the same file share a fingerprint)
//! ```
//!
//! Only the *changed* lines (deleted / added, never context) and the file path
//! are hashed. Line numbers and context are deliberately excluded so that an
//! unrelated edit elsewhere in the file (which shifts line numbers or changes
//! neighbouring context) does not change the id of an untouched hunk. Identical
//! hunks (e.g. repeated boilerplate edits) are disambiguated by their 1-based
//! ordinal in file order.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::model::{DiffHunk, DiffLineKind};

const DOMAIN: &[u8] = b"review-workbench-hunk-v1\0";

/// Computes the content fingerprint (32 hex characters) of a hunk.
pub fn hunk_fingerprint(path: &str, hunk: &DiffHunk) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    hasher.update(path.as_bytes());
    hasher.update(b"\0old\0");
    for line in &hunk.lines {
        if line.kind == DiffLineKind::Deleted {
            hasher.update(line.content.as_bytes());
            hasher.update(b"\n");
        }
    }
    hasher.update(b"\0new\0");
    for line in &hunk.lines {
        if line.kind == DiffLineKind::Added {
            hasher.update(line.content.as_bytes());
            hasher.update(b"\n");
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Assigns `id` on every hunk in file order. Call after hunks are built.
pub fn assign_hunk_ids(path: &str, hunks: &mut [DiffHunk]) {
    let fingerprints: Vec<String> = hunks.iter().map(|h| hunk_fingerprint(path, h)).collect();
    let mut totals: HashMap<&str, u32> = HashMap::with_capacity(fingerprints.len());
    for fp in &fingerprints {
        *totals.entry(fp.as_str()).or_default() += 1;
    }
    let mut seen: HashMap<&str, u32> = HashMap::with_capacity(fingerprints.len());
    for (hunk, fp) in hunks.iter_mut().zip(fingerprints.iter()) {
        let total = totals.get(fp.as_str()).copied().unwrap_or(1);
        if total > 1 {
            let ordinal = seen.entry(fp.as_str()).or_default();
            *ordinal += 1;
            hunk.id = format!("{fp}#{ordinal}");
        } else {
            hunk.id = fp.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DiffHunk, DiffLine, DiffLineKind};

    // Small helper to keep the test bodies readable.
    fn hunk(old_num: u32, new_num: u32, deleted: &[&str], added: &[&str]) -> DiffHunk {
        let mut lines = Vec::new();
        for (i, s) in deleted.iter().enumerate() {
            lines.push(DiffLine {
                kind: DiffLineKind::Deleted,
                old_line: Some(old_num + i as u32),
                new_line: None,
                content: s.to_string(),
                highlights: Vec::new(),
            });
        }
        for (i, s) in added.iter().enumerate() {
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(new_num + i as u32),
                content: s.to_string(),
                highlights: Vec::new(),
            });
        }
        DiffHunk {
            id: String::new(),
            old_start: old_num,
            old_count: deleted.len() as u32,
            new_start: new_num,
            new_count: added.len() as u32,
            lines,
            alignment: Vec::new(),
        }
    }

    #[test]
    fn id_survives_unrelated_edits_and_line_shift() {
        let mut before = vec![
            hunk(10, 10, &["let a = 1;"], &["let a = 2;"]),
            hunk(50, 50, &["fn old() {}"], &["fn new() {}"]),
        ];
        assign_hunk_ids("src/demo.rs", &mut before);
        assert_eq!(before[0].id.len(), 32);
        assert!(before[0].id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(before[0].id, before[1].id);

        // Add an unrelated hunk at the top, shifting both existing hunks'
        // line numbers, and change context around the second hunk.
        let mut after = vec![
            hunk(1, 1, &["// new header"], &["// new header v2"]),
            hunk(40, 41, &["let a = 1;"], &["let a = 2;"]),
            hunk(90, 92, &["fn old() {}"], &["fn new() {}"]),
        ];
        assign_hunk_ids("src/demo.rs", &mut after);
        assert_eq!(before[0].id, after[1].id, "hunk id must ignore line numbers");
        assert_eq!(before[1].id, after[2].id, "hunk id must ignore line numbers");
        assert_ne!(after[0].id, after[1].id);
    }

    #[test]
    fn duplicate_hunks_get_ordinals_and_stay_stable() {
        let mut first = vec![
            hunk(5, 5, &["let x = 1;"], &["let x = 2;"]),
            hunk(20, 20, &["println!(\"hi\");"], &["println!(\"hello\");"]),
            hunk(40, 40, &["let x = 1;"], &["let x = 2;"]),
        ];
        assign_hunk_ids("a.rs", &mut first);
        assert!(first[0].id.ends_with("#1"));
        assert!(first[2].id.ends_with("#2"));
        assert_eq!(first[0].id.split('#').next(), first[2].id.split('#').next());
        assert_ne!(first[0].id, first[2].id);

        // Insert an unrelated hunk before both duplicates: ordinals unchanged.
        let mut second = vec![
            hunk(1, 1, &["use std::fmt;"], &["use std::io;"]),
            hunk(20, 21, &["let x = 1;"], &["let x = 2;"]),
            hunk(50, 51, &["println!(\"hi\");"], &["println!(\"hello\");"]),
            hunk(80, 81, &["let x = 1;"], &["let x = 2;"]),
        ];
        assign_hunk_ids("a.rs", &mut second);
        assert_eq!(first[0].id, second[1].id);
        assert_eq!(first[1].id, second[2].id);
        assert_eq!(first[2].id, second[3].id);
    }

    #[test]
    fn content_or_path_change_changes_id() {
        let mut a = vec![hunk(1, 1, &["let a = 1;"], &["let a = 2;"])];
        let mut b = vec![hunk(1, 1, &["let a = 1;"], &["let a = 3;"])];
        let mut c = vec![hunk(1, 1, &["let a = 1;"], &["let a = 2;"])];
        assign_hunk_ids("src/a.rs", &mut a);
        assign_hunk_ids("src/a.rs", &mut b);
        assign_hunk_ids("src/b.rs", &mut c);
        assert_ne!(a[0].id, b[0].id);
        assert_ne!(a[0].id, c[0].id);

        // Pure insertion vs pure deletion of the same text differ too.
        let mut ins = vec![hunk(1, 1, &[], &["same"])];
        let mut del = vec![hunk(1, 1, &["same"], &[])];
        assign_hunk_ids("src/a.rs", &mut ins);
        assign_hunk_ids("src/a.rs", &mut del);
        assert_ne!(ins[0].id, del[0].id);
    }

    #[test]
    fn context_lines_do_not_affect_fingerprint() {
        let mut base = hunk(5, 5, &["old"], &["new"]);
        base.lines.insert(
            0,
            DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(4),
                new_line: Some(4),
                content: "context before".into(),
                highlights: Vec::new(),
            },
        );
        let with_context = {
            let mut h = base.clone();
            h.lines[0].content = "other context".into();
            h
        };
        assert_eq!(
            hunk_fingerprint("p.rs", &base),
            hunk_fingerprint("p.rs", &with_context)
        );
    }
}
