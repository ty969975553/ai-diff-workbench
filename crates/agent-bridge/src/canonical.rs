//! 规范化 JSON 与结果哈希（幂等键）。
//!
//! 规范化算法：对象键按 UTF-8 字节序升序排列，无多余空白，UTF-8 编码且无 BOM；
//! 数组保持顺序；字符串与数字使用 `serde_json` 的紧凑编码。同一份 Agent Result 无论
//! 空白或对象键顺序如何，规范化字节完全相同。

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{BridgeError, ErrorCode, reject_one};

/// 计算字节内容的 SHA-256，返回 64 位小写十六进制字符串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// 把 JSON 值规范化为确定性紧凑文本（对象键排序、无多余空白）。
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    push_canonical(value, &mut out);
    out
}

fn push_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                push_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                push_json_string(key, out);
                out.push(':');
                if let Some(item) = map.get(*key) {
                    push_canonical(item, out);
                }
            }
            out.push('}');
        }
        other => {
            let encoded = serde_json::to_string(other).unwrap_or_else(|_| "null".to_owned());
            out.push_str(&encoded);
        }
    }
}

fn push_json_string(text: &str, out: &mut String) {
    let encoded = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned());
    out.push_str(&encoded);
}

/// 返回 Agent Result 原始 JSON 文本的规范化字节。
pub fn canonical_result_bytes(result_json: &str) -> Result<Vec<u8>, BridgeError> {
    let value: Value = serde_json::from_str(result_json).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some("results/agent-result.json".to_owned()),
            format!("Agent Result 不是合法 JSON: {error}"),
        )
    })?;
    Ok(canonical_json(&value).into_bytes())
}

/// 返回 Agent Result 的规范化文本。
pub fn canonical_result_json(result_json: &str) -> Result<String, BridgeError> {
    let value: Value = serde_json::from_str(result_json).map_err(|error| {
        reject_one(
            ErrorCode::SchemaInvalid,
            Some("results/agent-result.json".to_owned()),
            format!("Agent Result 不是合法 JSON: {error}"),
        )
    })?;
    Ok(canonical_json(&value))
}

/// 计算 Agent Result 的 SHA-256 摘要（64 位小写十六进制），即 `result_hash`。
pub fn result_hash_from_json(result_json: &str) -> Result<String, BridgeError> {
    let bytes = canonical_result_bytes(result_json)?;
    Ok(sha256_hex(&bytes))
}

/// 组合幂等键 `<package_id>:<result_hash>`；持久层以 `(package_id, result_hash)` 为唯一键。
pub fn idempotency_key(package_id: &str, result_hash: &str) -> String {
    format!("{package_id}:{result_hash}")
}
