//! 状态栏：纯文本格式化函数（可单元测试）与 GPUI Kit `StatusBar` 渲染。
//!
//! 从左到右显示：当前文件、增删改统计与 Hunk 数量、左右两侧编码与 EOL、缩放比例、
//! GPU 适配器名称（GPUI 日志暴露时）、后台任务状态；右侧为最后一条消息（查找结果 /
//! 批注提示 / 错误等）。缩放比例每个渲染帧从 `window.scale_factor()` 读取。

use gpui::{ParentElement as _, Styled as _, div, px};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{StyledExt as _, Theme};
use rw_diff_engine::{DiffStats, EolStyle, TextDocument};
use rw_ui_diff::eol_label;

/// 一侧文档的编码与 EOL 文本（例如 `UTF-8 BOM CRLF`）；二进制文件返回 `二进制`。
pub(crate) fn side_meta_text(binary: bool, document: &TextDocument) -> String {
    if binary {
        return "二进制".to_string();
    }
    let encoding = if document.has_bom() {
        format!("{} BOM", document.encoding().label())
    } else {
        document.encoding().label().to_string()
    };
    format!("{encoding} {}", eol_style_text(document.eol().style))
}

/// EOL 枚举到显示文本。
pub(crate) fn eol_style_text(style: EolStyle) -> &'static str {
    if style == EolStyle::None {
        "无换行"
    } else {
        eol_label(style)
    }
}

/// 增删改与变更块统计文本，例如 `+3 -1 ~2 · 4 个变更块`。
pub(crate) fn stats_text(stats: &DiffStats) -> String {
    format!(
        "+{} -{} ~{} · {} 个变更块",
        stats.added, stats.deleted, stats.modified, stats.hunks
    )
}

/// 日志用统计文本，保持稳定的 `+3 -1 ~2 · 4 Hunk` 格式（供验收脚本与日志检索匹配）。
pub(crate) fn stats_log_text(stats: &DiffStats) -> String {
    format!(
        "+{} -{} ~{} · {} Hunk",
        stats.added, stats.deleted, stats.modified, stats.hunks
    )
}

/// 缩放比例文本，例如 `Scale 1.00`。
pub(crate) fn scale_text(scale: f32) -> String {
    format!("Scale {scale:.2}")
}

/// GPU 适配器名称文本。
pub(crate) fn gpu_text(gpu_name: Option<&str>) -> String {
    match gpu_name {
        Some(name) if !name.is_empty() => format!("GPU: {name}"),
        _ => "GPU: —".to_string(),
    }
}

/// 后台任务状态文本。
pub(crate) fn task_text(task: &str) -> String {
    format!("任务: {task}")
}

/// 查找成功定位时的状态消息：`查找 "query"：i/N`。
pub(crate) fn find_progress_text(query: &str, current: usize, total: usize) -> String {
    format!("查找 \"{query}\"：{current}/{total}")
}

/// 查找无结果时的状态消息。
pub(crate) fn find_missing_text(query: &str) -> String {
    if query.is_empty() {
        "请输入查找内容".to_string()
    } else {
        format!("未找到：\"{query}\"")
    }
}

/// 跳转行成功时的状态消息（行号为 1 开始）。
pub(crate) fn go_to_line_text(line: usize) -> String {
    format!("已跳转到第 {line} 行")
}

/// 状态栏渲染数据。
pub(crate) struct StatusBarData<'a> {
    /// 当前 Diff 文件（或占位 `—`）。
    pub file: &'a str,
    /// 增删改与 Hunk 统计文本（无 Diff 时为 `—`）。
    pub stats: &'a str,
    /// 左侧编码与 EOL 文本。
    pub left_meta: &'a str,
    /// 右侧编码与 EOL 文本。
    pub right_meta: &'a str,
    /// 当前窗口缩放比例。
    pub scale: f32,
    /// GPU 适配器名称。
    pub gpu_name: Option<&'a str>,
    /// 后台任务状态（如 `空闲` / `计算 Diff…`）。
    pub task: &'a str,
    /// 最后一条消息。
    pub message: &'a str,
    /// 最后一条消息是否为错误 / 警告。
    pub message_is_error: bool,
    /// 当前 Diff 是否启用了忽略 EOL（存在 `eol_note` 时显示）。
    pub eol_note: Option<&'a str>,
    /// 启动恢复徽标（确有 Apply 事务被恢复或恢复失败时显示）。
    pub recovery: Option<&'a str>,
}

/// 状态栏文件路径最大显示字符数（超出时从头部截断，保留末尾路径与文件名）。
const STATUS_FILE_MAX_CHARS: usize = 52;

/// 截断状态栏显示的文件路径：超过上限时从头部截断并加 `…`，保留文件名。
pub(crate) fn short_status_path(path: &str) -> String {
    let count = path.chars().count();
    if count <= STATUS_FILE_MAX_CHARS {
        return path.to_string();
    }
    let keep = STATUS_FILE_MAX_CHARS.saturating_sub(1);
    let tail: String = path.chars().skip(count - keep).collect();
    format!("…{tail}")
}

/// 构造状态栏元素。
pub(crate) fn render_status_bar(data: StatusBarData<'_>, theme: &Theme) -> StatusBar {
    let message_color = if data.message_is_error {
        theme.red
    } else {
        theme.foreground
    };
    let mut bar = StatusBar::new()
        .left(
            div()
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(theme.secondary)
                .text_color(theme.foreground)
                .font_semibold()
                .child(short_status_path(data.file)),
        )
        .left(div().text_color(theme.green).child(data.stats.to_string()))
        .left(format!("L: {}", data.left_meta))
        .left(format!("R: {}", data.right_meta));
    if let Some(note) = data.eol_note {
        bar = bar.left(
            div()
                .text_color(theme.yellow)
                .child(format!("{note}（两侧换行形式不同）")),
        );
    }
    bar = bar
        .left(scale_text(data.scale))
        .left(gpu_text(data.gpu_name))
        .left(task_text(data.task));
    if let Some(recovery) = data.recovery {
        bar = bar.left(
            div()
                .text_color(theme.yellow)
                .child(format!("启动恢复: {recovery}")),
        );
    }
    bar.right(
        div()
            .text_color(message_color)
            .child(data.message.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_status_path_keeps_file_name_and_truncates_from_front() {
        assert_eq!(short_status_path("src/lib.rs"), "src/lib.rs");
        let long = format!("{}/src/lib.rs", "very_long_directory_name/".repeat(4));
        let short = short_status_path(&long);
        assert!(short.starts_with('…'));
        assert!(short.ends_with("src/lib.rs"));
        assert_eq!(short.chars().count(), 52);
    }

    #[test]
    fn side_meta_reflects_encoding_eol_and_binary() {
        let doc = TextDocument::from_text("a\nb\n");
        assert_eq!(side_meta_text(false, &doc), "UTF-8 LF");
        let none = TextDocument::from_text("single line");
        assert_eq!(side_meta_text(false, &none), "UTF-8 无换行");
        let bom = TextDocument::from_bytes(&[0xEF, 0xBB, 0xBF, b'a', b'\r', b'\n']).unwrap();
        assert_eq!(side_meta_text(false, &bom), "UTF-8 BOM CRLF");
        assert_eq!(side_meta_text(true, &doc), "二进制");
    }

    #[test]
    fn eol_style_text_covers_style_none() {
        assert_eq!(eol_style_text(EolStyle::None), "无换行");
        assert_eq!(eol_style_text(EolStyle::Lf), "LF");
        assert_eq!(eol_style_text(EolStyle::CrLf), "CRLF");
        assert_eq!(eol_style_text(EolStyle::Cr), "CR");
        assert_eq!(eol_style_text(EolStyle::Mixed), "混合");
    }

    #[test]
    fn stats_and_status_texts() {
        let stats = DiffStats {
            added: 3,
            deleted: 1,
            modified: 2,
            hunks: 4,
        };
        assert_eq!(stats_text(&stats), "+3 -1 ~2 · 4 个变更块");
        assert_eq!(stats_log_text(&stats), "+3 -1 ~2 · 4 Hunk");
        assert_eq!(scale_text(1.0), "Scale 1.00");
        assert_eq!(scale_text(1.5), "Scale 1.50");
        assert_eq!(gpu_text(Some("RTX 2060")), "GPU: RTX 2060");
        assert_eq!(gpu_text(None), "GPU: —");
        assert_eq!(gpu_text(Some("")), "GPU: —");
        assert_eq!(task_text("空闲"), "任务: 空闲");
        assert_eq!(find_progress_text("中文", 2, 5), "查找 \"中文\"：2/5");
        assert!(find_missing_text("abc").contains("abc"));
        assert!(find_missing_text("").contains("查找"));
        assert_eq!(go_to_line_text(54321), "已跳转到第 54321 行");
    }
}
