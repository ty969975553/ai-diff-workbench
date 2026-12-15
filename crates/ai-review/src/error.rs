//! 评估文档（`rw.assessment/0.1`）解析与序列化错误。

use thiserror::Error;

use crate::schema::ASSESSMENT_SCHEMA_VERSION;

/// 评估文档解析 / 序列化错误（严格模式：未知字段、缺失字段、类型错误、非法枚举与不支持的
/// `schema` 版本均被拒绝）。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AssessmentError {
    /// JSON 语法错误、字段缺失、未知字段、类型错误或枚举值非法。
    #[error("invalid assessment JSON: {0}")]
    InvalidJson(String),

    /// `schema` 字段不是受支持的评估文档版本。
    #[error("unsupported assessment schema `{found}` (expected `{expected}`)")]
    UnsupportedSchema {
        /// 文档中声明的 `schema`。
        found: String,
        /// 当前受支持的 `schema`。
        expected: &'static str,
    },
}

impl AssessmentError {
    /// 构造 [`AssessmentError::InvalidJson`] 的便捷函数。
    pub(crate) fn invalid_json(message: impl Into<String>) -> Self {
        Self::InvalidJson(message.into())
    }

    /// 构造不支持 schema 错误。
    pub(crate) fn unsupported_schema(found: impl Into<String>) -> Self {
        Self::UnsupportedSchema {
            found: found.into(),
            expected: ASSESSMENT_SCHEMA_VERSION,
        }
    }
}
