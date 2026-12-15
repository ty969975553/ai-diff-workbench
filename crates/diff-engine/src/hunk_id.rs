//! 稳定的 Hunk 标识（scheme `review-workbench-hunk-v1`）。
//!
//! ```text
//! fingerprint = hex(SHA-256(
//!     "review-workbench-hunk-v1\0" || path || "\0old\0" || deleted_lines || "\0new\0" || added_lines
//! ))[..32]
//! id = fingerprint                      （文件内唯一时）
//!    | fingerprint + "#" + ordinal      （同文件出现多个相同 fingerprint 时按 1-based 顺序编号）
//! ```
//!
//! 只哈希**被修改行**（Deleted / Added，绝不含上下文行）与文件路径；行号、
//! 上下文与 hunk 头都不参与计算，因此在文件其他位置插入不相关修改导致行号
//! 偏移时，未受影响 hunk 的 ID 保持不变。同文件内内容完全相同的 hunk 用
//! 1-based 序号区分。

use std::collections::HashMap;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::model::{DiffHunk, DiffLineKind};

/// 哈希域分隔前缀，用于版本化 ID 方案。
const DOMAIN: &[u8] = b"review-workbench-hunk-v1\0";

/// 计算 hunk 的内容指纹（32 个十六进制字符）。
///
/// 只包含 `path` 与 hunk 中的 Deleted / Added 行内容，与行号、上下文无关。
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
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// 按文件顺序为每个 hunk 填入 `id`；应在所有 hunk 构建完成后调用。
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

        let mut after = vec![
            hunk(1, 1, &["// new header"], &["// new header v2"]),
            hunk(40, 41, &["let a = 1;"], &["let a = 2;"]),
            hunk(90, 92, &["fn old() {}"], &["fn new() {}"]),
        ];
        assign_hunk_ids("src/demo.rs", &mut after);
        assert_eq!(before[0].id, after[1].id, "行号不应影响 hunk ID");
        assert_eq!(before[1].id, after[2].id, "行号不应影响 hunk ID");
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

        let mut ins = vec![hunk(1, 1, &[], &["same"])];
        let mut del = vec![hunk(1, 1, &["same"], &[])];
        assign_hunk_ids("src/a.rs", &mut ins);
        assign_hunk_ids("src/a.rs", &mut del);
        assert_ne!(ins[0].id, del[0].id);
    }

    #[test]
    fn context_lines_do_not_affect_fingerprint() {
        let base = hunk(5, 5, &["old"], &["new"]);
        let mut with_context = base.clone();
        with_context.lines.insert(
            0,
            DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(4),
                new_line: Some(4),
                content: "context before".into(),
                highlights: Vec::new(),
            },
        );
        with_context.lines.push(DiffLine {
            kind: DiffLineKind::Context,
            old_line: Some(6),
            new_line: Some(6),
            content: "other context".into(),
            highlights: Vec::new(),
        });
        assert_eq!(
            hunk_fingerprint("p.rs", &base),
            hunk_fingerprint("p.rs", &with_context)
        );
    }
}
