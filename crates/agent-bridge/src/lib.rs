//! # rw-agent-bridge
//!
//! Agent 无关的文件协议（spec §8.2、§9、§15 Phase 6；协议见 `docs/AGENT-PROTOCOL.md` v0.2）：
//!
//! - **导出**：把 Review Session 的批注、评估、人工决策、修改计划、代码上下文（`rw-ai-review`
//!   ReviewContext）与约束导出为 Review Package 目录：
//!   `manifest.json`（`rw.review-package/v1`）、`annotations.json`、`plan.json`、`context/*.md`、
//!   `prompt.md`、`review.md`；Copy Prompt 使用与 `prompt.md` 逐字节相同的文本
//!   （[`ReviewPackage::render_prompt`]）。另提供**评估请求包**变体（Agent 只评估批注、不修改代码）。
//! - **导入**：严格解析 `rw.agent-result/v1` Agent Result（schema、ID 匹配、批注引用唯一性、
//!   状态权限、路径安全、目标目录文件存在性、测试记录规范化、`rw-ai-review` 评估校验），
//!   输出供应用层执行的 [`ImportPlan`]（新版本描述、实现状态更新、评估、回复、测试记录与警告）。
//!   导入幂等键为 `(package_id, SHA-256(canonical_result_json))`。
//! - **Markdown 导出**：[`render_review_markdown`] / [`export_review_markdown`] 生成会话 Review 摘要。
//!
//! 本 crate 不访问数据库、不写用户仓库、不做任何状态提交：所有校验是全有或全无的纯规划；
//! 持久化（SQLite、快照库）与状态应用由应用服务层完成。Agent 永远不能设置 Resolved / Approved
//! 或人工决策（spec §8.3、§10、§20）。

#![forbid(unsafe_code)]

mod render_util;

pub mod canonical;
pub mod error;
pub mod export;
pub mod import;
pub mod manifest;
pub mod markdown;
pub mod prompt;
pub mod result;
pub mod schema;
pub mod source;

pub use canonical::{
    canonical_json, canonical_result_bytes, canonical_result_json, idempotency_key,
    result_hash_from_json, sha256_hex,
};
pub use error::{BridgeError, ErrorCode, ImportIssue};
pub use export::{
    AssessmentPackageRequest, ContextArtifact, ExportedPackage, ModificationPackageRequest,
    ReviewPackage, build_assessment_request_package, build_review_package,
    export_assessment_request_package, export_review_package, write_package,
};
pub use import::{
    AssessmentUpdate, ImplementationUpdate, ImportOptions, ImportPlan, LoadedPackage,
    NewVersionPlan, ReplyUpdate, import_agent_result, import_agent_result_with_options,
    load_package,
};
pub use manifest::{
    AnnotationsDocument, BaseSnapshotRef, PackageConstraints, PackageKind, PackageSessionRef,
    PackageVersionRef, ReviewPackageManifest, TargetVersionRef,
};
pub use markdown::{ReviewSummaryInput, export_review_markdown, render_review_markdown};
pub use prompt::{ASSESSMENT_RULES, MODIFICATION_RULES, SPEC_AGENT_PROMPT};
pub use result::{
    AgentChange, AgentInfo, AgentResult, ChangeStatus, TestRecord, TestStatus, UnresolvedItem,
    parse_agent_result,
};
pub use schema::{
    AGENT_RESULT_SCHEMA, ANNOTATIONS_FILE, ANNOTATIONS_SCHEMA, CONTEXT_DIR, MANIFEST_FILE,
    MODIFICATION_PLAN_SCHEMA, PLAN_FILE, PROMPT_FILE, RESULT_RELATIVE_PATH, RESULTS_DIR,
    REVIEW_MARKDOWN_FILE, REVIEW_PACKAGE_SCHEMA, generate_package_id, is_safe_package_id,
};
pub use source::DirectorySource;
