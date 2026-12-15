//! 协议错误类型与结构化导入问题。

use std::fmt;
use std::path::Path;

use rw_ai_review::AssessmentError;
use rw_core::DomainError;
use serde::{Deserialize, Serialize};

/// 导入 / 导出校验失败的稳定错误码（与 `docs/AGENT-PROTOCOL.md` v0.2 第 9.7 节一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// 未知的 `schema` 或协议版本。
    SchemaUnsupported,
    /// 字段缺失、类型错误、枚举/数值非法或存在未知字段。
    SchemaInvalid,
    /// ID 重复（批注、`changes`、未解决事项或评估）。
    DuplicateId,
    /// 引用了包中不存在的批注或其他对象。
    UnknownId,
    /// 结果中的 package / session / version ID 与包清单不一致。
    IdMismatch,
    /// 路径未通过路径安全规则（绝对路径、UNC、盘符、设备、ADS、`..`、保留名等）。
    UnsafePath,
    /// `plan.json` 与 `manifest.json` 不一致或缺失。
    PlanMismatch,
    /// 试图修改目标版本之外的内容（例如评估请求包中修改代码）。
    TargetViolation,
    /// `modified_files` / `deleted_files` 与目标目录实际状态不一致。
    ModifiedFilesMismatch,
    /// 试图设置 `Resolved`、`Approved`、人工决策或其他禁止 Agent 写入的状态。
    ForbiddenStateChange,
    /// 测试记录的状态与退出码矛盾。
    TestInvalid,
    /// 评估文档解析或 `rw-ai-review` 校验失败。
    AssessmentInvalid,
}

impl ErrorCode {
    /// 稳定的 `SCREAMING_SNAKE_CASE` 字符串（与 JSON 取值一致）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::SchemaUnsupported => "SCHEMA_UNSUPPORTED",
            Self::SchemaInvalid => "SCHEMA_INVALID",
            Self::DuplicateId => "DUPLICATE_ID",
            Self::UnknownId => "UNKNOWN_ID",
            Self::IdMismatch => "ID_MISMATCH",
            Self::UnsafePath => "UNSAFE_PATH",
            Self::PlanMismatch => "PLAN_MISMATCH",
            Self::TargetViolation => "TARGET_VIOLATION",
            Self::ModifiedFilesMismatch => "MODIFIED_FILES_MISMATCH",
            Self::ForbiddenStateChange => "FORBIDDEN_STATE_CHANGE",
            Self::TestInvalid => "TEST_INVALID",
            Self::AssessmentInvalid => "ASSESSMENT_INVALID",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条结构化的导入拒绝 / 校验问题。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportIssue {
    /// 稳定错误码。
    pub code: ErrorCode,
    /// 出错位置（包内相对路径、JSON 字段路径或批注 ID）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 人类可读的说明（不包含大段不可信内容）。
    pub message: String,
}

impl ImportIssue {
    /// 创建一条导入问题。
    pub fn new(code: ErrorCode, path: Option<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            path,
            message: message.into(),
        }
    }
}

impl fmt::Display for ImportIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{} at {path}: {}", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}

fn format_issues(issues: &[ImportIssue]) -> String {
    issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// `rw-agent-bridge` 的统一错误类型。
#[derive(Debug)]
pub enum BridgeError {
    /// 导入（或包加载）被整体拒绝，附带结构化问题列表（全有或全无）。
    Rejected(Vec<ImportIssue>),
    /// 领域模型错误（例如修改计划内容非法）。
    Domain(DomainError),
    /// `rw-ai-review` 评估文档解析错误。
    Assessment(AssessmentError),
    /// 文件系统读写失败。
    Io {
        /// 出错路径。
        path: String,
        /// 底层 IO 错误。
        source: std::io::Error,
    },
    /// 请求参数非法（例如导出的计划与版本不匹配）。
    InvalidInput(String),
    /// JSON 序列化 / 反序列化失败（非导入拒绝路径）。
    Json(String),
    /// 包 ID 不是安全 slug。
    InvalidPackageId(String),
}

impl BridgeError {
    /// 构造带路径的 IO 错误。
    pub fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            source,
        }
    }

    /// 若为导入拒绝，返回结构化问题列表。
    pub fn issues(&self) -> Option<&[ImportIssue]> {
        match self {
            Self::Rejected(issues) => Some(issues),
            _ => None,
        }
    }

    /// 错误是否包含指定错误码（仅对 [`BridgeError::Rejected`] 有意义）。
    pub fn has_code(&self, code: ErrorCode) -> bool {
        self.issues()
            .is_some_and(|issues| issues.iter().any(|issue| issue.code == code))
    }
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(issues) => write!(f, "rejected: {}", format_issues(issues)),
            Self::Domain(error) => write!(f, "domain error: {error}"),
            Self::Assessment(error) => write!(f, "assessment error: {error}"),
            Self::Io { path, source } => write!(f, "io error at {path}: {source}"),
            Self::InvalidInput(message) => write!(f, "invalid input: {message}"),
            Self::Json(message) => write!(f, "json error: {message}"),
            Self::InvalidPackageId(id) => write!(f, "invalid package id: {id}"),
        }
    }
}

impl std::error::Error for BridgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            Self::Assessment(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            Self::Rejected(_)
            | Self::InvalidInput(_)
            | Self::InvalidPackageId(_)
            | Self::Json(_) => None,
        }
    }
}

impl From<DomainError> for BridgeError {
    fn from(value: DomainError) -> Self {
        Self::Domain(value)
    }
}

impl From<AssessmentError> for BridgeError {
    fn from(value: AssessmentError) -> Self {
        Self::Assessment(value)
    }
}

/// 便捷构造单条拒绝错误的辅助函数（crate 内部使用）。
pub(crate) fn reject_one(
    code: ErrorCode,
    path: Option<String>,
    message: impl Into<String>,
) -> BridgeError {
    BridgeError::Rejected(vec![ImportIssue::new(code, path, message)])
}
