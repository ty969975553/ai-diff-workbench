# 开发进度（PROGRESS）

> 按时间倒序记录：完成内容、测试记录、证据位置、已知问题。阶段计划见 `docs/ROADMAP.md`，决策见 `docs/DECISIONS.md`。
> 开发节奏（D-020）：先完成全部框架功能，开发期间只做必要测试，详细测试统一放到最后。

## 2026-12-15

### 框架迭代（第 1 轮）启动

- 用户指示：先推进功能迭代，保留必要测试，完成后统一做详细测试（D-020）。已停止 Phase 0 的逐场景验收与对抗复核流程，相关工作并入最后的统一测试阶段。
- 新增 `crates/apply`（`rw-apply`，D-021）；各 crate 依赖一次性声明在根 `Cargo.toml`，避免并行开发时的清单冲突。
- 第 1 轮分两条并行轨道：
  - **界面轨道**：`rw-diff-engine` Diff 引擎（行级 / Word / Character Diff、Hunk、双栏对齐、语法高亮）→ `rw-ui-diff` 双栏 Diff Viewer；`rw-git-backend` 只读 Git 访问；`rw-apply` 事务写入；`rw-app` 仓库浏览与文件比较界面。
  - **领域轨道**：`rw-core` 领域模型与四条状态轴 → `rw-persistence`（SQLite + 独立快照库）、`rw-annotation`（锚点与重定位）→ `rw-ai-review`（评估校验、冲突检测、上下文与 Prompt）→ `rw-agent-bridge`（Review Package 导出、Agent Result 导入）。

### Phase 0 框架完成（提交 `11c9349`）

- **调研与 Windows 验证**：`docs/research/01`–`07`（GPUI 0.3.0 / GPUI Kit 1.0.0 在本机构建运行；Lenz、diffie-rs、Diff / 高亮库、gix / SQLite 调研与交叉复核）。
- **产品**：`review-workbench.exe`——原生深色窗口、左右两个独立虚拟化代码面板、键盘导航、查找（支持中文）、跳转行号、字号调整、后台加载、日志；release 构建 29.7 MB。
- **测试记录**（2026-12-15，本机 Windows 11）：
  - `cargo test --workspace`：73 个测试全部通过（rw-app 23、rw-diff-engine 单元 17 + 夹具集成 10、rw-ui-diff 23）。
  - `cargo fmt --all -- --check`：通过；`cargo clippy --workspace --all-targets -- -D warnings`：通过。
  - release 构建成功（`target/release/review-workbench.exe`）。
- **截图**：[启动界面](screenshots/phase0/startup/startup.png)（左右代码面板、中文注释、状态栏显示 GPU: NVIDIA GeForce RTX 2060 / Scale 1.00）。
- **推迟到统一测试阶段**：真实输入逐场景验收（`tools/phase0-acceptance.ps1` 已写好，部分场景已跑出截图，未完成核对）、高 DPI 125% / 150% / 200% 人工验收、Windows 11 技术验证报告定稿。
