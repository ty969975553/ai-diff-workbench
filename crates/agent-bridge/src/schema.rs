//! 协议 schema 标识、固定相对路径与包 ID 规则。

use rw_core::SessionId;

/// Review Package 清单（`manifest.json`）的 `schema` 取值。
pub const REVIEW_PACKAGE_SCHEMA: &str = "rw.review-package/v1";

/// 批注文档（`annotations.json`）的 `schema` 取值。
pub const ANNOTATIONS_SCHEMA: &str = "rw.annotations/v1";

/// Agent Result 文档（`results/agent-result.json`）的 `schema` 取值。
pub const AGENT_RESULT_SCHEMA: &str = "rw.agent-result/v1";

/// ModificationPlan 文档（`plan.json`）对应的版本标识（文档本身直接序列化
/// `rw_core::ModificationPlan`，不携带顶层 `schema` 字段，详见 `docs/AGENT-PROTOCOL.md` v0.2）。
pub const MODIFICATION_PLAN_SCHEMA: &str = "rw.modification-plan/v1";

/// 包内上下文目录名。
pub const CONTEXT_DIR: &str = "context";

/// 包内结果目录名。
pub const RESULTS_DIR: &str = "results";

/// 结构化结果的固定包内相对路径。
pub const RESULT_RELATIVE_PATH: &str = "results/agent-result.json";

/// 包清单文件名。
pub const MANIFEST_FILE: &str = "manifest.json";

/// 批注文档文件名。
pub const ANNOTATIONS_FILE: &str = "annotations.json";

/// 修改计划文件名。
pub const PLAN_FILE: &str = "plan.json";

/// Agent Prompt 文件名。
pub const PROMPT_FILE: &str = "prompt.md";

/// 人类可读 Markdown 摘要文件名。
pub const REVIEW_MARKDOWN_FILE: &str = "review.md";

/// 检查字符串是否为安全的 Review Package ID（用作目录名 slug）。
///
/// 规则：非空（≤128 字符）；首字符为 ASCII 字母或数字；其余为 ASCII 字母、数字或 `.`、`_`、`-`；
/// 禁止 `..`；且满足路径安全规则（不是 Windows 保留设备名）。
pub fn is_safe_package_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 128 || id.contains("..") {
        return false;
    }
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    let charset_ok = chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'));
    charset_ok && rw_ai_review::is_safe_relative_path(id)
}

/// 生成一个新的安全包 ID（`pkg-<uuid>`，基于 UUID v7）。
pub fn generate_package_id() -> String {
    format!("pkg-{}", SessionId::new())
}
