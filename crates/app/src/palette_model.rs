//! 命令面板（spec 3.1）的 GPUI 无关模型：命令注册表、模糊过滤、键位提示与帮助内容。
//!
//! - [`build_palette_entries`]：根据当前上下文（是否在会话、版本与对比预设）生成全部应用动作；
//! - [`filter_palette`]：多 token 模糊过滤（子串优先、子序列兜底，中英文关键词均可匹配）；
//! - [`HELP_SECTIONS`] / [`WORKFLOW_STEPS`]：帮助覆盖层展示的真实快捷键表与完整工作流程。
//!
//! 本模块不依赖 GPUI，也不调用服务层，可在普通单元测试中验证。

use rw_service::{Side, VersionId};

use crate::session_model::{ComparisonPreset, VersionInfo, comparison_presets};

/// 命令面板中的一条可执行命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PaletteCommand {
    /// 打开仓库（Ctrl+Shift+O）。
    OpenRepository,
    /// 比较两个文件（Ctrl+O）。
    OpenCompare,
    /// 打开内置示例。
    OpenSamples,
    /// 刷新（F5）。
    Refresh,
    /// 退出（Ctrl+Q）。
    Quit,
    /// 打开会话选择器。
    ToggleSessionPicker,
    /// 新建会话。
    NewSession,
    /// 关闭当前会话。
    CloseSession,
    /// 基于 Original 新建版本。
    NewVersionFromOriginal,
    /// 基于选中版本新建版本。
    NewVersionFromSelected,
    /// 复制选中版本。
    CopyVersion,
    /// 编辑选中版本说明。
    EditVersionDescription,
    /// 删除选中版本。
    DeleteVersion,
    /// 回收选中版本物化目录修改为新轮次。
    IngestVersionRound,
    /// 打开选中版本物化目录。
    OpenVersionDirectory,
    /// 应用一个版本对比预设。
    ApplyPreset {
        /// 左侧对比端。
        left: Side,
        /// 右侧对比端。
        right: Side,
        /// 预设标签。
        label: String,
    },
    /// 交换左右对比端。
    SwapComparison,
    /// 选择 Original 芯片（Original ↔ 当前工作区）。
    SelectOriginal,
    /// 选择版本芯片（Original ↔ 该版本）。
    SelectVersion(VersionId),
    /// 折叠 / 展开左侧面板（Ctrl+B）。
    ToggleLeftPanel,
    /// 收起 / 展开 Review 面板（Ctrl+Alt+R）。
    ToggleReviewPanel,
    /// 聚焦左侧面板（Ctrl+1）。
    FocusLeftPanel,
    /// 聚焦 Diff 视图（Ctrl+2）。
    FocusDiff,
    /// 切换双栏 / Unified 视图（Ctrl+Alt+U）。
    ToggleUnified,
    /// 切换同步 / 独立滚动（Ctrl+Alt+S）。
    ToggleSyncMode,
    /// 切换空白字符显示（Ctrl+Alt+W）。
    ToggleWhitespace,
    /// 循环行内高亮模式（Ctrl+Alt+I）。
    CycleInlineMode,
    /// 切换忽略空白（Ctrl+Alt+E）。
    ToggleIgnoreWhitespace,
    /// 下一个 Hunk（Alt+Down / F7）。
    NextHunk,
    /// 上一个 Hunk（Alt+Up / Shift+F7）。
    PreviousHunk,
    /// 撤销 Hunk 决策（Ctrl+Z）。
    UndoHunkDecision,
    /// 重做 Hunk 决策（Ctrl+Y）。
    RedoHunkDecision,
    /// 增大 Diff 字号（Ctrl+=）。
    IncreaseFont,
    /// 减小 Diff 字号（Ctrl+-）。
    DecreaseFont,
    /// 重置 Diff 字号（Ctrl+0）。
    ResetFont,
    /// 打开查找输入栏（Ctrl+F）。
    OpenFind,
    /// 下一个查找命中（F3）。
    FindNext,
    /// 上一个查找命中（Shift+F3）。
    FindPrevious,
    /// 打开跳转到行输入栏（Ctrl+G）。
    OpenGoToLine,
    /// 导出 Review 包。
    ExportPackage,
    /// 导入 Agent 结果。
    ImportResult,
    /// 应用到工作区。
    ApplyToWorkspace,
    /// 打开 Apply 历史。
    ApplyHistory,
    /// 导入 AI 技术评估 JSON。
    ImportAssessment,
    /// 新建文件级批注。
    NewFileAnnotation,
    /// 新建全局批注。
    NewGlobalAnnotation,
    /// 打开命令面板（Ctrl+Shift+P）。
    OpenPalette,
    /// 打开设置（Ctrl+,）。
    OpenSettings,
    /// 切换到仓库「文件」标签页（文件树）。
    OpenFilesTab,
    /// 打开当前分支提交日志（历史标签页的日志列表）。
    OpenCommitLog,
    /// 快速打开文件（Ctrl+P；仓库模式切到文件标签页并聚焦筛选框）。
    QuickOpenFiles,
    /// 以阅读视图打开当前仓库文件（Diff 对应的文件）。
    OpenReaderForCurrent,
    /// 切换当前阅读文件的 Blame 显示。
    ToggleBlameView,
    /// 复制当前阅读文件的仓库相对路径。
    CopyReaderPath,
    /// 打开帮助（F1）。
    OpenHelp,
}

/// 命令面板条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PaletteEntry {
    /// 分类标签（显示在行首与搜索匹配中）。
    pub(crate) category: &'static str,
    /// 显示名称。
    pub(crate) label: String,
    /// 键位提示（空字符串表示无直接快捷键）。
    pub(crate) key: &'static str,
    /// 额外搜索关键词（英文 / 同义词）。
    pub(crate) keywords: &'static str,
    /// 执行命令。
    pub(crate) command: PaletteCommand,
}

/// 生成命令面板条目所需的上下文。
#[derive(Clone, Default)]
pub(crate) struct PaletteContext {
    /// 是否处于会话模式。
    pub(crate) in_session: bool,
    /// 当前版本摘要（用于对比预设与版本芯片命令）。
    pub(crate) infos: Vec<VersionInfo>,
}

/// 全部命令条目（顺序即默认顺序；过滤后按匹配得分排序）。
pub(crate) fn build_palette_entries(context: &PaletteContext) -> Vec<PaletteEntry> {
    let mut entries = static_entries();
    if context.in_session {
        for preset in comparison_presets(&context.infos) {
            entries.push(preset_entry(&preset));
        }
        for info in &context.infos {
            entries.push(PaletteEntry {
                category: "对比",
                label: format!("版本芯片：版本 {}", info.label),
                key: "",
                keywords: "version chip select 版本 芯片 选择",
                command: PaletteCommand::SelectVersion(info.id),
            });
        }
        entries.push(PaletteEntry {
            category: "对比",
            label: "版本芯片：Original".to_string(),
            key: "",
            keywords: "version chip original 版本 芯片 original",
            command: PaletteCommand::SelectOriginal,
        });
    }
    entries
}

/// 不依赖会话上下文的静态命令条目。
fn static_entries() -> Vec<PaletteEntry> {
    let mut entries = repo_entries();
    entries.extend(session_entries());
    entries.extend(compare_view_entries());
    entries.extend(diff_entries());
    entries.extend(font_entries());
    entries.extend(navigation_entries());
    entries.extend(workflow_entries());
    entries.extend(files_entries());
    entries.extend(help_entries());
    entries
}

fn files_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "文件 / 阅读",
            "文件树（文件标签页）",
            "",
            "files tree explorer repo 文件 树 标签页 列表 浏览",
            PaletteCommand::OpenFilesTab,
        ),
        entry(
            "文件 / 阅读",
            "快速打开文件",
            "Ctrl+P",
            "quick open file goto 快速 打开 文件 筛选 搜索 自动补齐",
            PaletteCommand::QuickOpenFiles,
        ),
        entry(
            "文件 / 阅读",
            "以阅读视图查看当前文件",
            "",
            "read view file current reader 阅读 查看 当前 文件",
            PaletteCommand::OpenReaderForCurrent,
        ),
        entry(
            "文件 / 阅读",
            "切换 Blame 显示（阅读视图）",
            "",
            "blame annotate author commit 责任 作者 提交 归属 行",
            PaletteCommand::ToggleBlameView,
        ),
        entry(
            "文件 / 阅读",
            "复制当前阅读文件路径",
            "",
            "copy path clipboard reader 复制 路径 剪贴板 文件",
            PaletteCommand::CopyReaderPath,
        ),
    ]
}

fn repo_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "仓库 / 文件",
            "打开仓库",
            "Ctrl+Shift+O",
            "open repository repo git folder 仓库",
            PaletteCommand::OpenRepository,
        ),
        entry(
            "仓库 / 文件",
            "比较文件",
            "Ctrl+O",
            "compare files diff 比较 文件",
            PaletteCommand::OpenCompare,
        ),
        entry(
            "仓库 / 文件",
            "打开内置示例",
            "",
            "samples demo example 示例",
            PaletteCommand::OpenSamples,
        ),
        entry(
            "仓库 / 文件",
            "刷新",
            "F5",
            "refresh reload 刷新",
            PaletteCommand::Refresh,
        ),
        entry(
            "仓库 / 文件",
            "退出应用",
            "Ctrl+Q",
            "quit exit 退出",
            PaletteCommand::Quit,
        ),
        entry(
            "仓库 / 历史",
            "查看当前分支提交日志",
            "",
            "commit log history branch review 提交 日志 历史 当前分支 本地 审核 审阅",
            PaletteCommand::OpenCommitLog,
        ),
    ]
}

fn session_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "会话 / 版本",
            "打开或收起会话选择器",
            "",
            "session picker list 会话 选择器 列表",
            PaletteCommand::ToggleSessionPicker,
        ),
        entry(
            "会话 / 版本",
            "新建会话",
            "",
            "new session create 新建 会话 创建",
            PaletteCommand::NewSession,
        ),
        entry(
            "会话 / 版本",
            "关闭当前会话",
            "",
            "close session 关闭 会话",
            PaletteCommand::CloseSession,
        ),
        entry(
            "会话 / 版本",
            "基于 Original 新建版本",
            "",
            "new version original 新建 版本",
            PaletteCommand::NewVersionFromOriginal,
        ),
        entry(
            "会话 / 版本",
            "基于选中版本新建版本",
            "",
            "new version selected 新建 版本 选中",
            PaletteCommand::NewVersionFromSelected,
        ),
        entry(
            "会话 / 版本",
            "复制选中版本",
            "",
            "copy version 复制 版本",
            PaletteCommand::CopyVersion,
        ),
        entry(
            "会话 / 版本",
            "编辑选中版本说明",
            "",
            "describe version description 说明 编辑 版本",
            PaletteCommand::EditVersionDescription,
        ),
        entry(
            "会话 / 版本",
            "删除选中版本",
            "",
            "delete version 删除 版本",
            PaletteCommand::DeleteVersion,
        ),
        entry(
            "会话 / 版本",
            "回收选中版本目录修改为新轮次",
            "",
            "ingest round directory 回收 轮次 目录",
            PaletteCommand::IngestVersionRound,
        ),
        entry(
            "会话 / 版本",
            "打开选中版本目录",
            "",
            "open version directory explorer 打开 目录 版本",
            PaletteCommand::OpenVersionDirectory,
        ),
    ]
}

fn compare_view_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "对比",
            "交换左右对比端",
            "",
            "swap compare sides 交换 对比 左右",
            PaletteCommand::SwapComparison,
        ),
        entry(
            "视图",
            "折叠 / 展开左侧面板",
            "Ctrl+B",
            "toggle left panel sidebar 左侧 面板 折叠 展开",
            PaletteCommand::ToggleLeftPanel,
        ),
        entry(
            "视图",
            "收起 / 展开 Review 面板",
            "Ctrl+Alt+R",
            "toggle review panel 审阅 面板 收起 展开",
            PaletteCommand::ToggleReviewPanel,
        ),
        entry(
            "视图",
            "聚焦左侧面板",
            "Ctrl+1",
            "focus left panel 聚焦 左侧 面板",
            PaletteCommand::FocusLeftPanel,
        ),
        entry(
            "视图",
            "聚焦 Diff 视图",
            "Ctrl+2",
            "focus diff 聚焦 diff",
            PaletteCommand::FocusDiff,
        ),
    ]
}

fn diff_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "Diff 视图",
            "切换双栏 / Unified 视图",
            "Ctrl+Alt+U",
            "unified side by side layout mode 双栏 统一 视图 模式",
            PaletteCommand::ToggleUnified,
        ),
        entry(
            "Diff 视图",
            "切换同步 / 独立滚动",
            "Ctrl+Alt+S",
            "sync scroll independent 同步 独立 滚动",
            PaletteCommand::ToggleSyncMode,
        ),
        entry(
            "Diff 视图",
            "切换空白字符显示",
            "Ctrl+Alt+W",
            "whitespace show space tab 空白 字符 显示",
            PaletteCommand::ToggleWhitespace,
        ),
        entry(
            "Diff 视图",
            "循环行内高亮模式 Word / Char / Off",
            "Ctrl+Alt+I",
            "inline word char highlight 行内 高亮 word char",
            PaletteCommand::CycleInlineMode,
        ),
        entry(
            "Diff 视图",
            "切换忽略空白差异",
            "Ctrl+Alt+E",
            "ignore whitespace 忽略 空白",
            PaletteCommand::ToggleIgnoreWhitespace,
        ),
        entry(
            "Diff 视图",
            "下一个变更块",
            "Alt+Down / F7",
            "next hunk 下一个 hunk 下一个变更块 变更块",
            PaletteCommand::NextHunk,
        ),
        entry(
            "Diff 视图",
            "上一个变更块",
            "Alt+Up / Shift+F7",
            "previous hunk 上一个 hunk 上一个变更块 变更块",
            PaletteCommand::PreviousHunk,
        ),
        entry(
            "Diff 视图",
            "撤销变更块决策",
            "Ctrl+Z",
            "undo hunk decision 撤销 hunk 决策 撤销变更块决策 变更块",
            PaletteCommand::UndoHunkDecision,
        ),
        entry(
            "Diff 视图",
            "重做变更块决策",
            "Ctrl+Y",
            "redo hunk decision 重做 hunk 决策 重做变更块决策 变更块",
            PaletteCommand::RedoHunkDecision,
        ),
    ]
}

fn font_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "字号",
            "增大 Diff 字号",
            "Ctrl+=",
            "font size increase bigger 字号 增大",
            PaletteCommand::IncreaseFont,
        ),
        entry(
            "字号",
            "减小 Diff 字号",
            "Ctrl+-",
            "font size decrease smaller 字号 减小",
            PaletteCommand::DecreaseFont,
        ),
        entry(
            "字号",
            "重置 Diff 字号",
            "Ctrl+0",
            "font size reset default 字号 重置",
            PaletteCommand::ResetFont,
        ),
    ]
}

fn navigation_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "查找 / 导航",
            "查找",
            "Ctrl+F",
            "find search 查找 搜索",
            PaletteCommand::OpenFind,
        ),
        entry(
            "查找 / 导航",
            "下一个查找匹配",
            "F3",
            "find next match 下一个 查找 匹配",
            PaletteCommand::FindNext,
        ),
        entry(
            "查找 / 导航",
            "上一个查找匹配",
            "Shift+F3",
            "find previous match 上一个 查找 匹配",
            PaletteCommand::FindPrevious,
        ),
        entry(
            "查找 / 导航",
            "跳转到行",
            "Ctrl+G",
            "go to line goto 跳转 行",
            PaletteCommand::OpenGoToLine,
        ),
    ]
}

fn workflow_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "Agent 协作",
            "导出 Review 包",
            "",
            "export package prompt agent 导出 包 prompt",
            PaletteCommand::ExportPackage,
        ),
        entry(
            "Agent 协作",
            "导入 Agent 结果",
            "",
            "import result agent result.json 导入 结果",
            PaletteCommand::ImportResult,
        ),
        entry(
            "Agent 协作",
            "导入 AI 技术评估",
            "",
            "import assessment ai review json 导入 评估",
            PaletteCommand::ImportAssessment,
        ),
        entry(
            "批注",
            "新建文件级批注",
            "",
            "new file annotation 新建 文件 批注",
            PaletteCommand::NewFileAnnotation,
        ),
        entry(
            "批注",
            "新建全局批注",
            "",
            "new global annotation 新建 全局 批注",
            PaletteCommand::NewGlobalAnnotation,
        ),
        entry(
            "Apply",
            "应用到工作区",
            "",
            "apply workspace preview patch 应用 工作区 预览",
            PaletteCommand::ApplyToWorkspace,
        ),
        entry(
            "Apply",
            "Apply 历史与撤销",
            "",
            "apply history undo revert 历史 撤销",
            PaletteCommand::ApplyHistory,
        ),
    ]
}

fn help_entries() -> Vec<PaletteEntry> {
    vec![
        entry(
            "帮助",
            "打开设置（主题 / 字体 / 颜色）",
            "Ctrl+,",
            "settings preferences theme font color accent 设置 偏好 主题 字体 颜色 字号 强调色",
            PaletteCommand::OpenSettings,
        ),
        entry(
            "帮助",
            "命令面板",
            "Ctrl+Shift+P",
            "command palette 命令 面板 搜索",
            PaletteCommand::OpenPalette,
        ),
        entry(
            "帮助",
            "帮助：键位与工作流程",
            "F1",
            "help keybindings workflow 帮助 键位 快捷键 流程",
            PaletteCommand::OpenHelp,
        ),
    ]
}

/// 构造一条命令面板条目。
fn entry(
    category: &'static str,
    label: &str,
    key: &'static str,
    keywords: &'static str,
    command: PaletteCommand,
) -> PaletteEntry {
    PaletteEntry {
        category,
        label: label.to_string(),
        key,
        keywords,
        command,
    }
}

/// 把一个对比预设转换为命令条目。
fn preset_entry(preset: &ComparisonPreset) -> PaletteEntry {
    PaletteEntry {
        category: "对比",
        label: format!("对比：{}", preset.label),
        key: "",
        keywords: "compare preset comparison 对比 预设",
        command: PaletteCommand::ApplyPreset {
            left: preset.left,
            right: preset.right,
            label: preset.label.clone(),
        },
    }
}

/// 按查询过滤命令条目（空查询返回全部原顺序；否则按得分降序、原顺序稳定）。
pub(crate) fn filter_palette(entries: &[PaletteEntry], query: &str) -> Vec<PaletteEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    if tokens.is_empty() {
        return entries.to_vec();
    }
    let mut scored: Vec<(i32, usize, PaletteEntry)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let haystack = format!(
            "{} {} {} {}",
            entry.label, entry.category, entry.keywords, entry.key
        )
        .to_lowercase();
        let mut total = 0i32;
        let mut matched = true;
        for token in &tokens {
            match token_score(token, &haystack) {
                Some(score) => total += score,
                None => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            scored.push((total, index, entry.clone()));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, entry)| entry).collect()
}

/// 单个 token 的匹配得分：子串命中优先于子序列命中。
fn token_score(token: &str, haystack: &str) -> Option<i32> {
    if let Some(byte_pos) = haystack.find(token) {
        let chars_before = haystack[..byte_pos].chars().count() as i32;
        let length_bonus = token.chars().count() as i32 * 8;
        return Some(1000 + length_bonus - chars_before.min(400));
    }
    let hay_chars: Vec<char> = haystack.chars().collect();
    let token_chars: Vec<char> = token.chars().collect();
    if token_chars.is_empty() {
        return Some(0);
    }
    let mut cursor = 0usize;
    let mut gaps = 0i32;
    let mut first = None;
    let mut last = None;
    for token_char in token_chars {
        let mut found = None;
        while cursor < hay_chars.len() {
            if hay_chars[cursor] == token_char {
                found = Some(cursor);
                cursor += 1;
                break;
            }
            cursor += 1;
        }
        let index = found?;
        if first.is_none() {
            first = Some(index);
        }
        if let Some(previous) = last
            && index != previous + 1
        {
            gaps += (index - previous - 1) as i32;
        }
        last = Some(index);
    }
    let start_penalty = first.unwrap_or(0) as i32 / 2;
    Some(500 - gaps.min(300) - start_penalty.min(200))
}

/// 帮助覆盖层中的一组快捷键。
pub(crate) struct HelpSection {
    /// 小节标题。
    pub(crate) title: &'static str,
    /// `(按键, 说明)` 列表。
    pub(crate) rows: &'static [(&'static str, &'static str)],
}

/// 真实生效的快捷键表（与 `bind_keys` / `rw_ui_diff::bind_keys` / 对话框按键一致）。
pub(crate) const HELP_SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "工作台（上下文 Workbench）",
        rows: &[
            ("Ctrl+Shift+P", "打开命令面板（搜索全部应用动作）"),
            (
                "Ctrl+P",
                "快速打开文件（仓库模式：切到文件标签页并聚焦筛选框）",
            ),
            ("Ctrl+,", "打开设置（主题 / 强调色 / 代码字体 / 字号）"),
            (
                "反馈（标题栏按钮）",
                "默认截取当前窗口 + 描述问题（缺陷 / 体验 / 建议），打开预填标题与正文的 GitHub 新建 Issue 页面并把截图复制到剪贴板（无需内置 Token）",
            ),
            ("F1", "打开帮助（键位与工作流程）"),
            ("Ctrl+Q", "退出应用"),
            ("Ctrl+O", "选择两个文件进行比较"),
            ("Ctrl+Shift+O", "选择 Git 仓库目录并打开"),
            ("F5", "刷新当前仓库 / 会话 / 比较来源"),
            ("Ctrl+B", "折叠 / 展开左侧面板"),
            ("Ctrl+Alt+R", "收起 / 展开右侧 Review 面板（会话模式）"),
            ("Ctrl+1 / Ctrl+2", "聚焦左侧面板 / Diff 视图"),
            ("Ctrl+F", "查找（Enter 跳到下一个命中）"),
            ("F3 / Shift+F3", "下一个 / 上一个查找命中"),
            ("Ctrl+G", "跳转到行（Enter 确认）"),
            ("Ctrl+= / Ctrl++", "增大 Diff 字号（9..=32 px）"),
            ("Ctrl+-", "减小 Diff 字号"),
            ("Ctrl+0", "重置 Diff 字号（13 px）"),
            ("Esc", "关闭输入栏 / 当前对话框 / 命令面板"),
        ],
    },
    HelpSection {
        title: "文件树与阅读视图（仓库模式「文件」标签页）",
        rows: &[
            (
                "Ctrl+P",
                "快速打开：文件名优先 + 路径模糊匹配，Enter 打开首个匹配并回到文件树，Esc 清空",
            ),
            ("↑ / ↓", "文件树或阅读视图：移动游标 / 滚动一行"),
            ("Home / End", "跳到首尾（文件树或阅读视图）"),
            (
                "PageUp / PageDown",
                "文件树翻 10 行；阅读视图翻一页（Space / Shift+Space 同效）",
            ),
            ("→ / ←", "文件树：展开 / 折叠目录"),
            (
                "Enter",
                "文件树：展开目录或打开文件；快速打开：打开首个匹配",
            ),
            ("Ctrl+C", "阅读视图：复制选中的行"),
            (
                "Blame 列右键",
                "打开提交菜单：查看提交记录与变更（历史）/ 查看本文件在该提交中的 Diff / 复制完整提交 ID",
            ),
            (
                "Esc",
                "阅读视图：关闭回到 Diff；筛选框聚焦或提交菜单打开时先关闭它们",
            ),
            (
                "Ctrl+F / F3",
                "阅读视图：实时查找 / 下一个命中（输入即高亮并跳到首个命中）",
            ),
        ],
    },
    HelpSection {
        title: "Diff 视图（上下文 DiffView，Ctrl+2 或点击代码行聚焦）",
        rows: &[
            (
                "Alt+Down / F7",
                "下一个变更块（已是最后一个时循环回到第一个，并弹出 Toast 提示）",
            ),
            (
                "Alt+Up / Shift+F7",
                "上一个变更块（已是第一个时循环回到最后一个，并弹出 Toast 提示）",
            ),
            ("Ctrl+Alt+U", "切换双栏 / 独立 / Unified 视图"),
            ("Ctrl+Alt+S", "切换同步滚动 / 独立滚动"),
            ("Ctrl+Alt+W", "切换空白字符显示（空格 · / 制表符 →）"),
            ("Ctrl+Alt+I", "循环行内高亮 Word → Char → Off"),
            ("Ctrl+Alt+E", "切换忽略空白差异"),
            ("Ctrl+Z / Ctrl+Y", "撤销 / 重做变更块决策（仅内存标记）"),
            (
                "点击 / 拖动 / Shift+点击",
                "选择单行或连续多行代码块；Shift+↑ / Shift+↓ 也可扩展选区",
            ),
            ("Ctrl+A / Esc", "选中当前侧全部行 / 清除选区"),
            ("Ctrl+C", "复制选区（多行以换行连接）"),
            ("Ctrl+Shift+C", "复制选区或当前行的位置标记 path:line"),
            (
                "行右键",
                "复制代码 / 复制位置 / 复制 Markdown 链接 / 在 VS Code 中打开 / 接受或拒绝变更块",
            ),
        ],
    },
    HelpSection {
        title: "Diff 术语",
        rows: &[
            (
                "变更块（Hunk）",
                "Diff 中一段连续的修改，即 git diff 中 @@ -a,b +c,d @@ 开头的一个区块；本工作台用「变更块」作为导航与接受 / 拒绝的单位",
            ),
            (
                "接受 / 拒绝变更块",
                "只标记该变更块是否纳入「应用到工作区」，不会立即修改文件；撤销 / 重做只影响标记",
            ),
            (
                "位置标记 path:line",
                "VS Code 终端与编辑器可点击跳转的文件位置格式；多行时为 path:start-end；Markdown 可点击链接为 [文件名:行](path#L行)",
            ),
        ],
    },
    HelpSection {
        title: "仓库提交日志与本地审核",
        rows: &[
            (
                "历史标签页 / 命令面板",
                "「提交日志 · 当前分支」列出当前分支提交；也可用命令面板「查看当前分支提交日志」进入",
            ),
            (
                "当前分支 / 全部",
                "当前分支 = 从 HEAD 沿第一父提交链（git log --first-parent），合并提交作为单个节点；全部 = HEAD 可达的全部提交（含合并进来的分支）",
            ),
            (
                "点击提交",
                "打开提交详情（提交说明、作者、父提交、变更文件列表），自动打开第一个文件开始本地审阅",
            ),
            (
                "审阅条 上一文件 / 下一文件",
                "在提交的变更文件间切换；已打开文件会打 ✓，数量在「已打开 i/N」中统计",
            ),
            (
                "标记已审阅",
                "本地审核记录（已审阅 + 已打开文件）保存在 <data-dir>/commit_reviews.json，只读 Git 仓库、不写仓库",
            ),
        ],
    },
    HelpSection {
        title: "命令面板与对话框",
        rows: &[
            ("↑ / ↓", "命令面板中选择上一个 / 下一个命令"),
            ("Enter", "命令面板中执行选中命令；导出对话框中执行主操作"),
            (
                "Esc",
                "关闭命令面板 / 设置 / 帮助 / 导出对话框 / 导入摘要 / Apply 预览或历史",
            ),
        ],
    },
];

/// 完整 Review 循环的步骤说明（帮助覆盖层与 README 共用表述）。
pub(crate) const WORKFLOW_STEPS: &[&str] = &[
    "打开 Git 仓库（Ctrl+Shift+O）或携带仓库目录启动，在「会话」选择器中新建 Review Session。",
    "创建 Version A（可多轮 A2/A3 或方案 B），在 Original ↔ 版本 对比中人工添加批注、导入 AI 评估并作出人工决策。",
    "导出 Review 包（修改任务）：自动创建下一轮占位版本，人工确认修改计划后得到包含 prompt.md / plan.json / context/ 的包目录，可复制 Prompt 或打开目录交给外部 Agent。",
    "外部 Agent 只修改占位版本的物化目录，并在结果 JSON 中报告变更、评估与测试记录；在工作台「导入 Agent 结果」得到新版本轮次、实现状态更新、测试记录与警告摘要。",
    "切到新轮次重新 Diff Review：批注释别为精确 / 移动 / 模糊 / 失效，继续在 Review 面板决策与回复。",
    "在 Review 面板将审批推进到「人工审查中」并由人工批准指定版本（绝不自动批准）。",
    "打开「应用到工作区」：选择整个版本 / 左侧勾选文件 / 已接受的变更块，生成 Apply 预览查看逐文件预检结论与写入摘要；只有已批准该版本且预检全部通过才可执行。",
    "执行后可在「Apply 历史」查看事务记录并撤销（校验哈希，冲突时拒绝撤销）；工作台绝不自动 Commit / Push / Reset / Checkout。",
];

#[cfg(test)]
mod tests {
    use super::*;
    use rw_service::{VersionParent, VersionSource, VersionStatus};

    fn info(label: &str, parent: VersionParent) -> VersionInfo {
        VersionInfo {
            id: VersionId::new(),
            label: label.to_string(),
            description: String::new(),
            source: VersionSource::Human,
            parent,
            status: VersionStatus::Active,
        }
    }

    fn find_entry<'a>(entries: &'a [PaletteEntry], label: &str) -> &'a PaletteEntry {
        entries
            .iter()
            .find(|entry| entry.label == label)
            .unwrap_or_else(|| panic!("missing entry: {label}"))
    }

    #[test]
    fn registry_covers_required_actions_with_real_key_bindings() {
        let entries = build_palette_entries(&PaletteContext::default());
        let expected_keys = [
            ("打开仓库", "Ctrl+Shift+O"),
            ("比较文件", "Ctrl+O"),
            ("刷新", "F5"),
            ("退出应用", "Ctrl+Q"),
            ("折叠 / 展开左侧面板", "Ctrl+B"),
            ("收起 / 展开 Review 面板", "Ctrl+Alt+R"),
            ("切换双栏 / Unified 视图", "Ctrl+Alt+U"),
            ("切换同步 / 独立滚动", "Ctrl+Alt+S"),
            ("切换空白字符显示", "Ctrl+Alt+W"),
            ("循环行内高亮模式 Word / Char / Off", "Ctrl+Alt+I"),
            ("切换忽略空白差异", "Ctrl+Alt+E"),
            ("下一个变更块", "Alt+Down / F7"),
            ("上一个变更块", "Alt+Up / Shift+F7"),
            ("撤销变更块决策", "Ctrl+Z"),
            ("重做变更块决策", "Ctrl+Y"),
            ("增大 Diff 字号", "Ctrl+="),
            ("减小 Diff 字号", "Ctrl+-"),
            ("重置 Diff 字号", "Ctrl+0"),
            ("查找", "Ctrl+F"),
            ("下一个查找匹配", "F3"),
            ("上一个查找匹配", "Shift+F3"),
            ("跳转到行", "Ctrl+G"),
            ("命令面板", "Ctrl+Shift+P"),
            ("快速打开文件", "Ctrl+P"),
            ("打开设置（主题 / 字体 / 颜色）", "Ctrl+,"),
            ("帮助：键位与工作流程", "F1"),
        ];
        for (label, key) in expected_keys {
            let entry = find_entry(&entries, label);
            assert_eq!(entry.key, key, "unexpected key hint for {label}");
        }
        for label in [
            "新建会话",
            "基于 Original 新建版本",
            "基于选中版本新建版本",
            "导出 Review 包",
            "导入 Agent 结果",
            "应用到工作区",
            "Apply 历史与撤销",
            "新建文件级批注",
            "新建全局批注",
            "导入 AI 技术评估",
        ] {
            find_entry(&entries, label);
        }
        // 注入上下文后出现对比预设与版本芯片命令。
        let a = info("A", VersionParent::Base);
        let a2 = info("A2", VersionParent::Version { version_id: a.id });
        let context = PaletteContext {
            in_session: true,
            infos: vec![a.clone(), a2.clone()],
        };
        let session_entries = build_palette_entries(&context);
        assert!(session_entries.iter().any(|entry| {
            entry.label == "对比：Original ↔ A"
                && matches!(entry.command, PaletteCommand::ApplyPreset { .. })
        }));
        assert!(
            session_entries
                .iter()
                .any(|entry| { entry.label == "对比：A ↔ A2" })
        );
        assert!(session_entries.iter().any(|entry| {
            entry.label == "版本芯片：版本 A2"
                && entry.command == PaletteCommand::SelectVersion(a2.id)
        }));
        assert!(session_entries.iter().any(|entry| {
            entry.label == "版本芯片：Original" && entry.command == PaletteCommand::SelectOriginal
        }));
        assert!(
            HELP_SECTIONS
                .iter()
                .any(|section| { section.rows.iter().any(|(key, _)| *key == "Ctrl+Shift+P") })
        );
        assert!(WORKFLOW_STEPS.len() >= 6);
    }

    #[test]
    fn fuzzy_filter_ranks_substring_matches_and_handles_chinese() {
        let entries = build_palette_entries(&PaletteContext::default());
        assert_eq!(filter_palette(&entries, "   ").len(), entries.len());

        let by_english = filter_palette(&entries, "apply");
        assert!(!by_english.is_empty());
        assert!(by_english.iter().any(|entry| entry.label == "应用到工作区"));
        assert!(
            by_english
                .iter()
                .any(|entry| entry.label.contains("Apply 历史"))
        );

        let by_chinese = filter_palette(&entries, "导出");
        assert!(!by_chinese.is_empty());
        assert_eq!(by_chinese[0].label, "导出 Review 包");

        let subsequence = filter_palette(&entries, "导出包");
        assert!(
            subsequence
                .iter()
                .any(|entry| entry.label == "导出 Review 包")
        );

        let multi = filter_palette(&entries, "apply 历史");
        assert!(!multi.is_empty());
        assert!(multi.iter().all(|entry| entry.label.contains("Apply")
            || entry.label.contains("历史")
            || entry.keywords.contains("apply")));
        assert!(multi.iter().any(|entry| entry.label.contains("Apply 历史")));

        assert!(filter_palette(&entries, "zzzz-not-found").is_empty());
    }
}
