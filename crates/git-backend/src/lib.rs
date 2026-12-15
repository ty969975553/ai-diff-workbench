//! # rw-git-backend
//!
//! Git 安全服务层（基于 gix）：对用户仓库只读——仓库打开、文件状态、Staged/Unstaged/Commit Diff、
//! 文件历史、Commit 比较（spec §12、§15 Phase 2）。禁止自动 Commit / Push / Reset / Checkout（spec §11）。
//!
//! **状态：尚未实现**——Phase 2（Git 集成）实现，见 `docs/ROADMAP.md`。
//! Phase 0 中本 crate 只用于固定工作区结构与依赖方向，不包含任何功能代码。
