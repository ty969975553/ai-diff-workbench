---
name: preferences
description: Personal and repository coding preferences. Use before making code changes, writing commit messages, or creating PRs in this repository — especially when committing (Conventional Commits: fix(scope)/feat/chore/docs/refactor/perf/test/build/ci/style/revert). Loads cross-repository personal preferences and this repository's specific preferences.
metadata:
  version: "1.0"
---

# Preferences（个人偏好 + 仓库偏好）

本 skill 保存两类偏好，执行任何代码修改或提交前读取对应内容：

| 文件 | 作用域 | 何时适用 |
|---|---|---|
| [personal.md](personal.md) | **个人偏好**（跨仓库，所有项目生效） | 所有会产出代码 / 文档 / 提交的工作 |
| [repo.md](repo.md) | **仓库偏好**（仅当前仓库生效） | 在 `e:\codex_ws\ai-diff-rs` 内工作时 |

## 使用规则

1. 开始任务或准备执行 `git commit` 前，读取 `personal.md` 与 `repo.md`（若存在）。
2. 两类偏好冲突时：仓库偏好优先（仅限本仓库）；若仓库偏好会违反个人强制项，先向用户确认。
3. 偏好是**执行约束**，不是建议：满足全部编号条目后再交付。
4. 用户新增偏好时：
   - 跨仓库的个人习惯/规则 → 追加到 `personal.md` 的下一条编号（保留已有编号与文本，不重排）；
   - 只针对当前仓库的约定 → 追加到 `repo.md` 的下一条编号。
5. 当前已登记的个人偏好第 1 条：**所有提交信息使用 Conventional Commits 规范风格**（`fix(scope): xxx`、`feat(scope): xxx`、`chore(scope): xxx` 等，详见 `personal.md`）。每次实际提交都必须遵守，除非用户当次明确要求不使用。
