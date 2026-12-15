//! 状态栏：纯文本格式化函数（可单元测试）与 GPUI Kit `StatusBar` 渲染。
//!
//! 从左到右显示：焦点面板、光标行 / 总行数、编码（含 BOM 标记）、EOL、字号、缩放比例、
//! GPU 适配器名称（GPUI 日志暴露时）、最后一条消息（查找结果 / 错误）。
//! 缩放比例每个渲染帧从 `window.scale_factor()` 读取，因此跨显示器移动后会立即更新。

use gpui::{ParentElement as _, Styled as _, div, px};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{StyledExt as _, Theme};
use rw_diff_engine::EolStyle;
use rw_ui_diff::{PaneModel, PaneStatus, eol_label};

/// 光标行 / 总行数文本；没有文档时为 `Ln — / —`。
pub fn cursor_text(model: &PaneModel) -> String {
    match (model.has_document(), model.cursor_display_line()) {
        (true, Some(line)) => format!("Ln {line} / {}", model.line_count()),
        _ => "Ln — / —".to_string(),
    }
}

/// 编码文本（含 BOM 标记）；没有就绪文档时为 `—`。
pub fn encoding_text(model: &PaneModel) -> String {
    if !matches!(model.status(), PaneStatus::Ready) {
        return "—".to_string();
    }
    let Some(doc) = model.document() else {
        return "—".to_string();
    };
    let base = doc.encoding().label();
    if doc.has_bom() {
        format!("{base} BOM")
    } else {
        base.to_string()
    }
}

/// EOL 风格文本；没有就绪文档时为 `—`。
pub fn eol_text(model: &PaneModel) -> String {
    if !matches!(model.status(), PaneStatus::Ready) {
        return "—".to_string();
    }
    match model.document() {
        Some(doc) => eol_style_text(doc.eol().style).to_string(),
        None => "—".to_string(),
    }
}

/// EOL 枚举到状态栏文本。
pub fn eol_style_text(style: EolStyle) -> &'static str {
    if style == EolStyle::None {
        "无换行"
    } else {
        eol_label(style)
    }
}

/// 字号文本，例如 `13 px`。
pub fn font_text(font_size_px: f32) -> String {
    format!("{} px", font_size_px.round() as i32)
}

/// 缩放比例文本，例如 `Scale 1.00`。
pub fn scale_text(scale: f32) -> String {
    format!("Scale {scale:.2}")
}

/// GPU 适配器名称文本。
pub fn gpu_text(gpu_name: Option<&str>) -> String {
    match gpu_name {
        Some(name) if !name.is_empty() => format!("GPU: {name}"),
        _ => "GPU: —".to_string(),
    }
}

/// 查找成功定位时的状态消息：`查找 "query"：i/N`。
pub fn find_progress_text(query: &str, current: usize, total: usize) -> String {
    format!("查找 \"{query}\"：{current}/{total}")
}

/// 查找无结果时的状态消息。
pub fn find_missing_text(query: &str) -> String {
    if query.is_empty() {
        "请输入查找内容".to_string()
    } else {
        format!("未找到：\"{query}\"")
    }
}

/// 跳转行成功时的状态消息（行号为 1 开始）。
pub fn go_to_line_text(line: usize) -> String {
    format!("已跳转到第 {line} 行")
}

/// 构造状态栏元素。
///
/// `focused_name` 为 `"LEFT"` 或 `"RIGHT"`；`scale` 为当前渲染帧的 `window.scale_factor()`；
/// `gpu_name` 来自日志捕获；`message_is_error` 控制最后一条消息的颜色。
pub fn render_status_bar(
    model: &PaneModel,
    focused_name: &str,
    scale: f32,
    gpu_name: Option<&str>,
    message: &str,
    message_is_error: bool,
    theme: &Theme,
) -> StatusBar {
    let message_color = if message_is_error {
        theme.red
    } else {
        theme.foreground
    };
    StatusBar::new()
        .left(
            div()
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(3.0))
                .bg(theme.blue)
                .text_color(theme.primary_foreground)
                .text_size(px(10.5))
                .font_semibold()
                .child(focused_name.to_string()),
        )
        .left(div().text_color(theme.foreground).child(cursor_text(model)))
        .left(encoding_text(model))
        .left(eol_text(model))
        .left(font_text(model.font_size_px()))
        .left(scale_text(scale))
        .left(gpu_text(gpu_name))
        .right(div().text_color(message_color).child(message.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_diff_engine::TextDocument;

    #[test]
    fn cursor_encoding_eol_reflect_model_state() {
        let mut model = PaneModel::new();
        assert_eq!(cursor_text(&model), "Ln — / —");
        assert_eq!(encoding_text(&model), "—");
        assert_eq!(eol_text(&model), "—");

        model.set_document(TextDocument::from_text("a\nb\nc\n"), "x");
        assert_eq!(cursor_text(&model), "Ln 1 / 3");
        model.move_cursor_down();
        model.move_cursor_down();
        assert_eq!(cursor_text(&model), "Ln 3 / 3");
        assert_eq!(encoding_text(&model), "UTF-8");
        assert_eq!(eol_text(&model), "LF");

        let mut empty = PaneModel::new();
        empty.set_document(TextDocument::from_text(""), "empty");
        assert_eq!(cursor_text(&empty), "Ln 0 / 0");
        assert_eq!(eol_text(&empty), "无换行");
    }

    #[test]
    fn encoding_text_marks_bom_and_guessed_encoding() {
        let mut bom_doc = PaneModel::new();
        bom_doc.set_document(
            TextDocument::from_bytes(&[0xEF, 0xBB, 0xBF, b'a', b'\r', b'\n']).unwrap(),
            "bom.txt",
        );
        assert_eq!(encoding_text(&bom_doc), "UTF-8 BOM");
        assert_eq!(eol_text(&bom_doc), "CRLF");

        let mut gbk = PaneModel::new();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("diff-engine")
            .join("tests")
            .join("fixtures")
            .join("gbk_chinese.txt");
        gbk.set_document(TextDocument::load_file(&path).unwrap(), "gbk.txt");
        assert_eq!(encoding_text(&gbk), "GB18030/GBK");
    }

    #[test]
    fn text_formatters() {
        assert_eq!(font_text(13.0), "13 px");
        assert_eq!(font_text(14.6), "15 px");
        assert_eq!(scale_text(1.0), "Scale 1.00");
        assert_eq!(scale_text(1.5), "Scale 1.50");
        assert_eq!(gpu_text(Some("RTX 2060")), "GPU: RTX 2060");
        assert_eq!(gpu_text(None), "GPU: —");
        assert_eq!(gpu_text(Some("")), "GPU: —");
        assert_eq!(find_progress_text("中文", 2, 5), "查找 \"中文\"：2/5");
        assert!(find_missing_text("abc").contains("abc"));
        assert!(find_missing_text("").contains("查找"));
        assert_eq!(go_to_line_text(54321), "已跳转到第 54321 行");
    }

    #[test]
    fn eol_style_text_covers_style_none() {
        assert_eq!(eol_style_text(EolStyle::None), "无换行");
        assert_eq!(eol_style_text(EolStyle::Lf), "LF");
        assert_eq!(eol_style_text(EolStyle::CrLf), "CRLF");
        assert_eq!(eol_style_text(EolStyle::Cr), "CR");
        assert_eq!(eol_style_text(EolStyle::Mixed), "混合");
    }
}
