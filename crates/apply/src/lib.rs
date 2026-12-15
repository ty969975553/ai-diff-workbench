//! # rw-apply
//!
//! 把经过人工批准的 Version 安全落地到用户真实工作区（spec §11、§15 Phase 7；D-010、D-021）：
//! 预检（外部修改、大小写冲突、只读 / 被占用、非法路径、父路径为文件）→ 同目录临时文件 →
//! 备份 → JSON journal → 原子替换 → 失败回滚，支持 Apply Undo 与 Apply History 记录
//! （[`ApplyRecord`]）。这是全系统**唯一**写用户工作区的组件。
//!
//! 禁止自动 Commit / Push / Reset / Checkout：本 crate 不依赖 `gix`，从不触碰 `.git`。
//!
//! ## 主要入口
//!
//! - [`preflight`]：只读检查，返回逐文件 [`PreflightReport`]；[`execute`] 拒绝执行任何
//!   未全部通过预检的计划（禁止静默覆盖）。
//! - [`execute`]：在调用方提供的 `journal_dir` 写入 `journal.json` 与 `backups/`，事务性
//!   地写入 / 删除文件；任一步失败逆序回滚并返回错误。
//! - [`undo`]：校验每个文件仍等于 Apply 后的哈希（否则整体拒绝），再从备份恢复原状。
//! - [`recover_incomplete`]：对崩溃后残留的 journal 按哈希校验补完（`Committed`）或
//!   回滚（`RolledBack`）。
//! - [`compose_partial`]：把选中的 Hunk 行范围替换应用到基准
//!   [`TextDocument`](rw_diff_engine::text::TextDocument)，保留编码、BOM 与换行符。
//!
//! ## 元数据保留（Windows 实测结论，见 `docs/research/06-gix-sqlite-fs.md` 第 7 节）
//!
//! - **保留**：文件内容字节（编码 / BOM / 换行符由字节保证）；访问时间与修改时间
//!   （在重命名为临时文件前通过 `File::set_times` 复制到临时文件；Undo / 回滚再从记录
//!   恢复）；只读属性在回滚 / Undo 恢复备份时回写。
//! - **不保留**：显式 ACL / DACL（Windows 重命名后目标继承临时文件的 ACL，即父目录的
//!   继承 ACL）；NTFS 备用数据流（ADS）；创建时间（`std` 无法设置）。只读目标在预检
//!   阶段直接拒绝（[`FileVerdict::ReadOnly`]），不会被静默解除只读后覆盖。
//! - **仅记录**：[`FileChange::executable`] 记录在 [`ApplyRecord`] 中；Windows 没有通用的
//!   可执行位，不修改文件系统属性。
//!
//! ## 与 `rw-diff-engine` 的关系
//!
//! 仅依赖其 `text` 模块（[`TextDocument`](rw_diff_engine::text::TextDocument) 与
//! [`encode_text`](rw_diff_engine::text::encode_text)）
//! 实现 [`compose_partial`]；不暴露也不依赖 Diff / 语法高亮类型。

#![forbid(unsafe_code)]

mod compose;
mod error;
mod execute;
mod hash;
mod journal;
mod meta;
mod path;
mod plan;
mod preflight;
mod recover;
mod restore;
mod undo;

pub use compose::{LineEdit, compose_partial};
pub use error::ApplyError;
pub use execute::execute;
pub use hash::sha256_hex;
pub use journal::{
    AppliedFile, ApplyRecord, BACKUPS_DIR_NAME, JOURNAL_FILE_NAME, JournalState, load_record,
};
pub use meta::{FileTimesRecord, set_file_times};
pub use plan::{ApplyPlan, ExpectedState, FileAction, FileChange};
pub use preflight::{FilePreflight, FileVerdict, PreflightReport, preflight};
pub use recover::{RecoveryOutcome, recover_incomplete};
pub use undo::{UndoReport, undo};
