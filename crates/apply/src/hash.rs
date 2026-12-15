//! SHA-256 哈希工具（Apply 记录、预检与 Undo 校验统一使用小写十六进制）。

use sha2::{Digest, Sha256};

/// 计算字节内容的 SHA-256，返回 64 位小写十六进制字符串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// 小写十六进制字母表。
const HEX: &[u8; 16] = b"0123456789abcdef";

/// 判断两个 SHA-256 十六进制字符串是否相等（忽略大小写）。
pub(crate) fn hash_eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 判断可选的哈希是否与可选的实际值相等（`None` 表示文件不存在）。
pub(crate) fn optional_hash_eq(expected: Option<&str>, actual: Option<&str>) -> bool {
    match (expected, actual) {
        (Some(a), Some(b)) => hash_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}
