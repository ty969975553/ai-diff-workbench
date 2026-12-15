//! # rw-apply
//!
//! 把经过人工批准的 Version 安全落地到用户真实工作区（spec §11、§15 Phase 7）：
//! 预检（外部修改、冲突、只读 / 占用、非法路径）→ 同目录临时文件 → 备份 → journal → 原子替换 → 失败回滚，
//! 支持 Apply Undo 与 Apply History 记录。这是全系统**唯一**写用户工作区的组件（docs/DECISIONS.md D-021）。
//! 禁止自动 Commit / Push / Reset / Checkout。
//!
//! **状态：尚未实现**——见 `docs/ROADMAP.md`。
