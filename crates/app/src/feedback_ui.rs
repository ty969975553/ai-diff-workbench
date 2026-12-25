//! 反馈对话框：标题栏「反馈」按钮、默认截图、分类 + 描述、GitHub Issue 预填提交。
//!
//! 不内置 GitHub Token：默认把标题 / 正文预填到 GitHub 新建 Issue 页面，并把截图复制到
//! 剪贴板，用户在浏览器正文中 `Ctrl+V` 粘贴截图后提交。需要一键直接创建 Issue 时应使用
//! 服务端代理保存 Token，而不是把 Token 放进客户端可执行文件。

use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, InteractiveElement as _, IntoElement as _,
    ObjectFit, ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    div, img, px,
};
use gpui_kit::component::{h_flex, input::Textarea};

use crate::dialog_ui::{
    dialog_button, dialog_footer, dialog_header, dialog_panel, dialog_section_title, modal_overlay,
    text_line,
};
use crate::feedback::{
    CapturedScreenshot, FeedbackCategory, FeedbackEnv, build_issue_body, build_issue_title,
    copy_text, issue_url, issue_url_length_ok,
};
use crate::render::{UiPalette, toolbar_button};
use crate::workbench::Workbench;

impl Workbench {
    /// 标题栏「反馈」按钮：先截取当前窗口（不含反馈对话框），再打开反馈对话框。
    pub(crate) fn open_feedback(&mut self, cx: &mut Context<Self>) {
        if self.feedback_capture_pending {
            return;
        }
        // 关闭其它覆盖层，避免遮挡截图或与反馈对话框叠放。
        self.settings_open = false;
        self.about_open = false;
        self.help_open = false;
        self.blame_commit_menu = None;
        self.palette.open = false;
        self.export_dialog = None;
        self.import_result = None;
        self.apply_overlay = None;
        self.feedback_open = false;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.feedback_category = FeedbackCategory::Bug;
        self.feedback_notice = None;
        self.feedback_screenshot = None;
        self.feedback_screenshot_enabled = false;
        self.feedback_screenshot_error = None;
        tracing::info!(target: "workbench", "feedback dialog requested");
        // 先让被关闭的覆盖层重绘消失，再开始截图（避免截图包含旧覆盖层）。
        cx.notify();
        self.start_feedback_capture(true, cx);
    }

    /// 关闭反馈对话框。
    pub(crate) fn close_feedback(&mut self, cx: &mut Context<Self>) {
        if !self.feedback_open && !self.feedback_capture_pending {
            return;
        }
        self.feedback_open = false;
        self.feedback_capture_pending = false;
        self.feedback_generation = self.feedback_generation.wrapping_add(1);
        self.feedback_notice = None;
        self.feedback_screenshot = None;
        self.feedback_screenshot_error = None;
        tracing::info!(target: "workbench", "feedback dialog closed");
        cx.notify();
    }

    /// 切换反馈分类。
    pub(crate) fn set_feedback_category(
        &mut self,
        category: FeedbackCategory,
        cx: &mut Context<Self>,
    ) {
        if self.feedback_category != category {
            self.feedback_category = category;
            self.feedback_notice = None;
            cx.notify();
        }
    }

    /// 切换是否附带截图（仅已有截图时有效）。
    pub(crate) fn toggle_feedback_screenshot(&mut self, cx: &mut Context<Self>) {
        if self.feedback_screenshot.is_none() {
            return;
        }
        self.feedback_screenshot_enabled = !self.feedback_screenshot_enabled;
        self.feedback_notice = None;
        cx.notify();
    }

    /// 隐藏对话框并重新截取当前窗口（保留已填写的描述与分类）。
    pub(crate) fn retake_feedback_screenshot(&mut self, cx: &mut Context<Self>) {
        if self.feedback_capture_pending {
            return;
        }
        self.feedback_open = false;
        self.feedback_notice = None;
        self.feedback_screenshot = None;
        self.feedback_screenshot_enabled = false;
        self.feedback_screenshot_error = None;
        self.start_feedback_capture(false, cx);
        cx.notify();
    }

    /// 在后台截取当前窗口；完成后打开（或恢复）反馈对话框。
    fn start_feedback_capture(&mut self, reset_text: bool, cx: &mut Context<Self>) {
        self.feedback_capture_pending = true;
        if reset_text {
            self.feedback_reset_pending = true;
        }
        self.feedback_generation = self.feedback_generation.wrapping_add(1);
        let generation = self.feedback_generation;
        let data_dir = self.app.data_dir.clone();
        let pid = std::process::id();
        tracing::info!(
            target: "workbench",
            "feedback capture started: pid={pid} reset_text={reset_text}"
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { crate::feedback::capture_current_window(pid, &data_dir) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.feedback_generation != generation {
                    return;
                }
                this.on_feedback_captured(result, cx);
            });
        })
        .detach();
    }

    /// 截图完成：成功则默认附带，失败则打开无截图对话框并提示原因。
    fn on_feedback_captured(
        &mut self,
        result: Result<CapturedScreenshot, String>,
        cx: &mut Context<Self>,
    ) {
        self.feedback_capture_pending = false;
        match result {
            Ok(screenshot) => {
                tracing::info!(
                    target: "workbench",
                    "feedback screenshot captured: path={}",
                    screenshot.path.display()
                );
                self.feedback_screenshot = Some(screenshot);
                self.feedback_screenshot_enabled = true;
                self.feedback_screenshot_error = None;
            }
            Err(message) => {
                tracing::warn!(target: "workbench", "feedback screenshot failed: {message}");
                self.feedback_screenshot = None;
                self.feedback_screenshot_enabled = false;
                self.feedback_screenshot_error = Some(message);
            }
        }
        self.feedback_open = true;
        cx.notify();
    }

    /// 当前运行时环境（版本 / 平台 / 模式 / GPU），不包含仓库路径等隐私信息。
    pub(crate) fn feedback_env(&self) -> FeedbackEnv {
        let mode = match &self.workspace {
            crate::workbench::Workspace::Welcome => "欢迎页",
            crate::workbench::Workspace::Compare(_) => "比较模式",
            crate::workbench::Workspace::Repo(_) => "仓库模式",
            crate::workbench::Workspace::Session(_) => "会话模式",
        };
        let gpu = self
            .gpu_name
            .lock()
            .ok()
            .and_then(|name| name.clone())
            .unwrap_or_default();
        FeedbackEnv::current(mode, Some(gpu.as_str()))
    }

    /// 由当前输入构造 `(分类, 标题, 正文)`；描述为空返回 `None`。
    fn feedback_draft(&self, cx: &mut Context<Self>) -> Option<(FeedbackCategory, String, String)> {
        let description = self.feedback_body.read(cx).value().trim().to_string();
        if description.is_empty() {
            return None;
        }
        let category = self.feedback_category;
        let env = self.feedback_env();
        let title = build_issue_title(category, &description);
        let screenshot_file = if self.feedback_screenshot_enabled {
            self.feedback_screenshot
                .as_ref()
                .and_then(|screenshot| screenshot.path.file_name())
                .and_then(|name| name.to_str())
                .map(str::to_string)
        } else {
            None
        };
        let body = build_issue_body(category, &description, &env, screenshot_file.as_deref());
        Some((category, title, body))
    }

    /// 复制反馈内容（标题 + Markdown 正文）到剪贴板，作为浏览器打不开时的手动兜底。
    pub(crate) fn copy_feedback_content(&mut self, cx: &mut Context<Self>) {
        let Some((category, title, body)) = self.feedback_draft(cx) else {
            self.feedback_notice = Some(("请先填写问题描述".to_string(), true));
            cx.notify();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(copy_text(&title, &body)));
        tracing::info!(
            target: "workbench",
            "feedback content copied: category={}",
            category.label()
        );
        self.feedback_notice = Some((
            "已复制反馈内容（标题 + 正文）到剪贴板，可粘贴到 GitHub Issue。".to_string(),
            false,
        ));
        cx.notify();
    }

    /// 复制截图到剪贴板（Windows 位图格式，Chrome / Edge 可在 GitHub Issue 正文 Ctrl+V 粘贴）。
    pub(crate) fn copy_feedback_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .feedback_screenshot
            .as_ref()
            .map(|screenshot| screenshot.path.clone())
        else {
            self.feedback_notice = Some(("当前没有截图：请点「重新截图」".to_string(), true));
            cx.notify();
            return;
        };
        match crate::feedback::copy_image_to_clipboard(&path) {
            Ok(()) => {
                tracing::info!(
                    target: "workbench",
                    "feedback screenshot copied: path={}",
                    path.display()
                );
                self.feedback_notice = Some((
                    "已复制截图到剪贴板：请切到浏览器 Issue 正文按 Ctrl+V 粘贴。".to_string(),
                    false,
                ));
            }
            Err(error) => {
                tracing::warn!(
                    target: "workbench",
                    "feedback screenshot copy failed: path={} error={error}",
                    path.display()
                );
                self.feedback_notice = Some((format!("复制截图失败：{error}"), true));
            }
        }
        cx.notify();
    }

    /// 提交反馈：把截图复制到剪贴板，并在浏览器打开预填标题 / 正文的 GitHub 新建 Issue 页面。
    pub(crate) fn submit_feedback(&mut self, cx: &mut Context<Self>) {
        let Some((category, title, body)) = self.feedback_draft(cx) else {
            self.feedback_notice = Some(("请先填写问题描述".to_string(), true));
            cx.notify();
            return;
        };
        let url = issue_url(&title, &body);
        if !issue_url_length_ok(&url) {
            self.feedback_notice = Some((
                "描述过长，GitHub 链接可能被截断：请精简描述，或点「复制反馈内容」后手动创建 Issue。"
                    .to_string(),
                true,
            ));
            cx.notify();
            return;
        }

        let mut screenshot_copied = false;
        let mut screenshot_error: Option<String> = None;
        if self.feedback_screenshot_enabled
            && let Some(screenshot) = &self.feedback_screenshot
        {
            match crate::feedback::copy_image_to_clipboard(&screenshot.path) {
                Ok(()) => screenshot_copied = true,
                Err(error) => screenshot_error = Some(error),
            }
        }
        let screenshot_expected =
            self.feedback_screenshot_enabled && self.feedback_screenshot.is_some();

        match crate::feedback::open_url(&url) {
            Ok(()) => {
                tracing::info!(
                    target: "workbench",
                    "feedback issue opened: category={} screenshot_expected={screenshot_expected} screenshot_copied={screenshot_copied}",
                    category.label()
                );
                let message = if screenshot_copied {
                    "已在浏览器打开 GitHub 新建 Issue 页面（标题与描述已预填）。截图已复制到剪贴板：请切到浏览器，在 Issue 正文中按 Ctrl+V 粘贴截图，然后点击提交。".to_string()
                } else if let Some(error) = screenshot_error {
                    format!(
                        "已在浏览器打开 GitHub 新建 Issue 页面（标题与描述已预填），但截图复制到剪贴板失败：{error}。请把对话框里保存的 PNG 文件拖入 Issue 正文，或返回点「复制截图」重试。"
                    )
                } else {
                    "已在浏览器打开 GitHub 新建 Issue 页面（标题与描述已预填），请在浏览器中确认并提交。".to_string()
                };
                self.feedback_notice = Some((message, screenshot_expected && !screenshot_copied));
            }
            Err(error) => {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text(&title, &body)));
                tracing::warn!(target: "workbench", "feedback browser open failed: {error}");
                self.feedback_notice = Some((
                    format!("{error}；已将反馈正文复制到剪贴板，可手动粘贴到 GitHub Issue。"),
                    true,
                ));
            }
        }
        cx.notify();
    }

    /// 反馈对话框覆盖层（模态）；未打开时返回 `None`。
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_feedback_overlay(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.feedback_open {
            return None;
        }
        let panel = dialog_panel(660.0, 780.0, palette);
        let header = dialog_header(
            "反馈",
            "描述问题并发送到 GitHub Issue（Esc 关闭；默认附带当前窗口截图）",
            palette,
            cx,
            Workbench::close_feedback,
        );

        let mut content = div()
            .id("feedback-content")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .overflow_y_scroll();

        let mut categories = h_flex().w_full().gap(px(6.0)).items_center().child(
            div()
                .flex_none()
                .text_size(px(11.5))
                .text_color(palette.muted_foreground)
                .child("类型"),
        );
        for (index, category) in FeedbackCategory::ALL.into_iter().enumerate() {
            categories = categories.child(toolbar_button(
                ("feedback-category", index),
                category.label(),
                self.feedback_category == category,
                true,
                palette,
                cx,
                move |this, cx| this.set_feedback_category(category, cx),
            ));
        }
        content = content.child(categories);
        content = content.child(dialog_section_title("问题描述（必填）", palette));
        content = content.child(
            div().w_full().child(
                Textarea::new(&self.feedback_body)
                    .h(px(150.0))
                    .w_full()
                    .aria_label("反馈问题描述"),
            ),
        );
        content = content.child(text_line(
            "支持缺陷复现步骤、体验问题或改进建议；截图会先展示在这里，请确认不包含不想公开的内容。"
                .to_string(),
            palette.muted_foreground,
            10.5,
        ));

        // 截图区：默认附带；可关闭或重新截取。
        let screenshot_available = self.feedback_screenshot.is_some();
        let screenshot_enabled = self.feedback_screenshot_enabled && screenshot_available;
        let mut screenshot_row = h_flex()
            .w_full()
            .gap(px(6.0))
            .items_center()
            .child(dialog_section_title("截图", palette));
        screenshot_row = screenshot_row
            .child(toolbar_button(
                "feedback-shot-toggle",
                if screenshot_enabled {
                    "✓ 附带截图（默认）"
                } else if screenshot_available {
                    "不附带截图"
                } else {
                    "无截图"
                },
                screenshot_enabled,
                screenshot_available,
                palette,
                cx,
                |this, cx| this.toggle_feedback_screenshot(cx),
            ))
            .child(toolbar_button(
                "feedback-shot-retake",
                "重新截图",
                false,
                !self.feedback_capture_pending,
                palette,
                cx,
                |this, cx| this.retake_feedback_screenshot(cx),
            ))
            .child(toolbar_button(
                "feedback-shot-copy",
                "复制截图",
                false,
                screenshot_available,
                palette,
                cx,
                |this, cx| this.copy_feedback_screenshot(cx),
            ));
        if self.feedback_capture_pending {
            screenshot_row = screenshot_row.child(text_line(
                "正在截取当前窗口…".to_string(),
                palette.muted_foreground,
                10.5,
            ));
        }
        content = content.child(screenshot_row);
        if let Some(error) = &self.feedback_screenshot_error {
            content = content.child(text_line(
                format!("截图失败：{error}（仍可只提交文字反馈）"),
                palette.red,
                10.5,
            ));
        }
        if let Some(screenshot) = &self.feedback_screenshot {
            content = content.child(
                div()
                    .w_full()
                    .h(px(180.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.background)
                    .overflow_hidden()
                    .child(
                        img(screenshot.path.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            );
            content = content.child(text_line(
                format!(
                    "截图已保存：{}（仅本机，不包含仓库路径信息）",
                    screenshot.path.display()
                ),
                palette.muted_foreground,
                10.0,
            ));
        }
        if let Some((message, is_error)) = &self.feedback_notice {
            content = content.child(text_line(
                message.clone(),
                if *is_error {
                    palette.red
                } else {
                    palette.green
                },
                11.0,
            ));
        }

        let can_submit = !self.feedback_body.read(cx).value().trim().is_empty();
        let footer = dialog_footer(palette)
            .child(div().flex_1().min_w(px(0.0)).child(text_line(
                "无需内置 Token：打开 GitHub 新建 Issue 页面并预填标题与正文；提交时会自动复制截图（位图格式），在正文中 Ctrl+V 粘贴。"
                    .to_string(),
                palette.muted_foreground,
                10.0,
            )))
            .child(dialog_button(
                "feedback-copy",
                "复制反馈内容",
                false,
                can_submit,
                palette,
                cx,
                |this, _window, cx| this.copy_feedback_content(cx),
            ))
            .child(dialog_button(
                "feedback-cancel",
                "取消",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_feedback(cx),
            ))
            .child(dialog_button(
                "feedback-submit",
                "在 GitHub 创建 Issue",
                true,
                can_submit,
                palette,
                cx,
                |this, _window, cx| this.submit_feedback(cx),
            ));

        Some(modal_overlay(
            panel
                .child(header)
                .child(content)
                .child(footer)
                .into_any_element(),
        ))
    }
}
