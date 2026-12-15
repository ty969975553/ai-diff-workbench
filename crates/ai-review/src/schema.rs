//! 评估文档的 JSON Schema 与示例（`rw.assessment/0.1`）。
//!
//! Schema 与示例随 crate 源码保存，Prompt 生成与导入校验共享同一份定义，避免文档与实现漂移。

/// 当前评估文档的 `schema` 版本标识。
pub const ASSESSMENT_SCHEMA_VERSION: &str = "rw.assessment/0.1";

/// 评估文档的 JSON Schema（JSON Schema 2020-12，`additionalProperties: false`）。
pub const ASSESSMENT_SCHEMA_JSON: &str = include_str!("../schema/assessment.schema.json");

/// 评估文档示例（合法且可通过 [`crate::validate_document`] 的示例，仅供格式参考）。
pub const ASSESSMENT_EXAMPLE_JSON: &str = include_str!("../schema/assessment.example.json");

/// 返回评估文档的 JSON Schema 文本。
pub fn assessment_schema_json() -> &'static str {
    ASSESSMENT_SCHEMA_JSON
}

/// 返回评估文档示例 JSON 文本。
pub fn assessment_example_json() -> &'static str {
    ASSESSMENT_EXAMPLE_JSON
}
