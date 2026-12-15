//! # rw-annotation
//!
//! 批注的代码锚点、重定位与 Stale 判定（spec §5.4、§5.5、§15 Phase 4），不依赖 GPUI 与
//! `rw-diff-engine`：算法只处理调用方提供的行文本（[`LineSource`]，例如 `&[&str]`）。
//!
//! - [`create_anchor`] / [`try_create_anchor`]：计算 `content_hash`（选中行规范化后的 SHA-256）、
//!   `context_hash`（前后各至多 3 行、边界截断）、截断后的 `selected_text` 与 `original_line`；
//!   规范化仅移除行尾空白与 EOL，因此 CRLF 与 LF 输入等价（规则见 [`hash`] 模块文档）。
//! - [`relocate`]：原位置精确校验 → 内容哈希匹配（唯一即 `Moved`）→ 上下文哈希消歧 →
//!   仍不唯一则 `Ambiguous`，无匹配则 `Stale` 并给可选模糊建议（需人工确认）。
//!   **绝不猜测，禁止自动将批注绑定到错误代码**（spec §5.5）。
//! - [`AnnotationIndex`]：供 UI 使用的内存索引（按版本 / 文件 / 行查询、重叠检测、gutter 标记）；
//!   文件级与全局批注没有锚点，也由索引管理。
//!
//! 批注本体、状态机、AI 评估与人工决策在 `rw-core`；本 crate 只负责锚定与重定位。
//!
//! 锚点字段（`rw_core::CodeAnchor`）的哈希约定：
//! - `content_hash`：选中行去行尾空白后以 `\n` 连接（无尾随换行）的 SHA-256 十六进制小写；
//! - `context_hash`：选中区间之外前后各至多 3 行的规范化文本按 [`hash`] 文档中的帧格式取 SHA-256；
//! - `blob_hash`：由调用方传入的文件 Blob 哈希，本 crate 不读取文件、不计算 Blob 哈希。

pub mod anchor;
pub mod error;
pub mod hash;
pub mod index;
pub mod lines;
pub mod relocate;

pub use anchor::{create_anchor, try_create_anchor};
pub use error::AnnotationError;
pub use hash::{
    CONTEXT_RADIUS, SELECTED_TEXT_MAX_CHARS, content_hash, context_hash, normalize_line,
    sha256_hex, text_similarity, truncate_chars,
};
pub use index::{AnnotationIndex, GutterMarker, IndexedAnnotation};
pub use lines::{LineSource, split_lines};
pub use relocate::{
    FUZZY_SUGGESTION_THRESHOLD, LineRange, Relocation, StaleReason, Suggestion, relocate,
};
