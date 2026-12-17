# 个人偏好（跨仓库，适用于所有项目）

> 由用户维护；新条目按编号追加在末尾，不删除或重排已有编号。仓库特定规则放在 [repo.md](repo.md)。

## 1. Git 提交信息使用 Conventional Commits 规范风格

所有 `git commit` 提交信息都采用规范化的类型 + 可选 scope + 主题格式：

```text
<type>(<scope>): <subject>
```

- **type（必填，小写）**：
  - `feat`：新功能 / 新能力
  - `fix`：修复缺陷
  - `chore`：构建、依赖、版本元数据、脚本、杂项维护（不改变产品行为）
  - `docs`：仅文档
  - `refactor`：重构（不改变外部行为）
  - `perf`：性能优化
  - `test`：测试补充或修正
  - `build`：构建系统 / 依赖配置
  - `ci`：CI / 门禁配置
  - `style`：仅格式（不影响逻辑）
  - `revert`：回滚提交
- **scope（建议填写，小写英文/模块名）**：表示影响范围，例如 `blame`、`files`、`reader`、`diff`、`git-backend`、`ui-diff`、`app`、`settings`、`docs`、`skills`、`release`；跨多模块可用范围词或省略括号。
- **subject（必填）**：简洁、使用祈使语气描述做了什么，不加句号；一行内说清核心改动，不写「update code」「fix bug」这类空泛描述。
- **正文 / footer（可选）**：说明原因与影响；破坏性变更用 `!`（如 `feat(api)!: ...`）或在 footer 写 `BREAKING CHANGE: ...`。
- 若运行环境要求署名 footer（如 `Co-Authored-By: ...`），保留在提交信息末尾。
- 示例：
  - `fix(blame): avoid per-commit gix lookups on large repos`
  - `feat(files): ranked quick-open with fuzzy path matching`
  - `chore(release): embed version 0.1.0 and publisher metadata`
  - `docs(tech-stack): explain dependencies for C++ developers`
  - `refactor(app): split background job generations from UI state`

## 待补充

（后续个人偏好按编号继续追加。）
