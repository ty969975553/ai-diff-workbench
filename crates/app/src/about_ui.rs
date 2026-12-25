//! 「关于」覆盖层：应用名称、作者、当前 / 最新版本、commit 哈希、GitHub 版本差异文案，
//! 以及点赞（Star 仓库 + 关注作者）。

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_kit::component::h_flex;

use crate::dialog_ui::{
    dialog_button, dialog_footer, dialog_header, dialog_kv_row, dialog_panel, dialog_scroll_box,
    dialog_section_title, modal_overlay, text_line,
};
use crate::github_like;
use crate::render::UiPalette;
use crate::update_actions::UpdateUiState;
use crate::updater::CURRENT_VERSION;
use crate::workbench::Workbench;

/// 应用作者（与 `review-workbench.rc` 的 CompanyName 保持一致）。
pub(crate) const APP_AUTHOR: &str = "tengyang";
/// 构建期写入的 Git commit 短哈希。
pub(crate) const GIT_COMMIT_HASH: &str = match option_env!("RW_GIT_COMMIT_HASH") {
    Some(hash) => hash,
    None => "unknown",
};

impl Workbench {
    /// 标题栏「关于」按钮：切换关于覆盖层。
    pub(crate) fn toggle_about(&mut self, cx: &mut Context<Self>) {
        if self.about_open {
            self.close_about(cx);
        } else {
            self.open_about(cx);
        }
    }

    /// 打开关于覆盖层（关闭其他覆盖层）。
    pub(crate) fn open_about(&mut self, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.settings_open = false;
        self.help_open = false;
        self.feedback_open = false;
        self.feedback_capture_pending = false;
        self.feedback_generation = self.feedback_generation.wrapping_add(1);
        self.blame_commit_menu = None;
        self.palette.open = false;
        self.export_dialog = None;
        self.import_result = None;
        self.apply_overlay = None;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.about_open = true;
        tracing::info!(target: "workbench", "about overlay opened");
        cx.notify();
    }

    /// 关闭关于覆盖层。
    pub(crate) fn close_about(&mut self, cx: &mut Context<Self>) {
        if !self.about_open {
            return;
        }
        self.about_open = false;
        self.github_like_notice = None;
        tracing::info!(target: "workbench", "about overlay closed");
        cx.notify();
    }

    /// 关于覆盖层（模态）。未打开时返回 `None`。
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_about_overlay(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.about_open {
            return None;
        }
        let panel = dialog_panel(620.0, 760.0, palette);
        let header = dialog_header(
            "关于",
            "应用信息、版本与更新说明（Esc 关闭）",
            palette,
            cx,
            Workbench::close_about,
        );

        let current_version = format!("v{CURRENT_VERSION}");
        let latest_version = self.latest_version_label();
        let commit = GIT_COMMIT_HASH.to_string();
        let info = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(dialog_kv_row(
                "应用名称",
                "AI Code Review Workbench".to_string(),
                palette,
            ))
            .child(dialog_kv_row("版本号", current_version.clone(), palette))
            .child(dialog_kv_row("作者", APP_AUTHOR.to_string(), palette))
            .child(dialog_kv_row("当前版本", current_version, palette))
            .child(dialog_kv_row("最新版本", latest_version, palette))
            .child(dialog_kv_row("Commit", commit, palette));

        let (status_text, status_color) = match &self.update_state {
            UpdateUiState::Idle => ("尚未检查更新".to_string(), palette.muted_foreground),
            UpdateUiState::Checking => ("正在检查更新…".to_string(), palette.blue),
            UpdateUiState::Downloading { version } => {
                (format!("正在下载新版本 v{version}…"), palette.blue)
            }
            UpdateUiState::UpToDate { version } => {
                (format!("当前已是最新版本 v{version}"), palette.green)
            }
            UpdateUiState::Ready { version, .. } => (
                format!("新版本 v{version} 已下载，点击「重启并更新」完成升级"),
                palette.green,
            ),
            UpdateUiState::Failed(message) => (format!("更新失败：{message}"), palette.red),
        };

        let notes_element = match self.update_release_notes.as_deref() {
            Some(notes) => dialog_scroll_box(
                "about-release-notes",
                200.0,
                vec![
                    div()
                        .w_full()
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .text_color(palette.foreground)
                        .child(notes.to_string())
                        .into_any_element(),
                ],
                palette,
            ),
            None => text_line(
                "尚未获取到 Release 说明：点击「检查更新」从 GitHub 获取（由 GitHub 自动生成版本差异文案）。".to_string(),
                palette.muted_foreground,
                10.5,
            ),
        };

        let body = div()
            .id("about-body")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(12.0))
            .overflow_y_scroll()
            .child(info)
            .child(text_line(status_text, status_color, 11.0))
            .child(self.render_about_like(palette, cx))
            .child(dialog_section_title(
                "版本差异（GitHub Release 说明）",
                palette,
            ))
            .child(notes_element);

        let busy = self.update_state.is_busy();
        let mut footer = dialog_footer(palette).child(dialog_button(
            "about-update-check",
            "检查更新",
            false,
            !busy,
            palette,
            cx,
            |this, _window, cx| this.start_update_check(false, cx),
        ));
        if let UpdateUiState::Ready { .. } = &self.update_state {
            footer = footer.child(dialog_button(
                "about-update-install",
                "重启并更新",
                true,
                true,
                palette,
                cx,
                |this, _window, cx| this.install_update_and_restart(cx),
            ));
        }
        footer = footer.child(div().flex_1()).child(dialog_button(
            "about-close",
            "关闭",
            true,
            true,
            palette,
            cx,
            |this, _window, cx| this.close_about(cx),
        ));

        Some(modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer.into_any_element())
                .into_any_element(),
        ))
    }

    /// 「关于」里的点赞区：Star 仓库 + 关注作者。自动执行需要用户自己的 GitHub Token
    /// （不内置、仅本次运行内存保存）；没有 Token 时仍可打开 GitHub 页面手动操作。
    #[allow(clippy::too_many_lines)]
    fn render_about_like(&self, palette: UiPalette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.github_like_busy;
        let mut column = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(dialog_section_title("支持作者", palette))
            .child(text_line(
                "如果这个工具对你有帮助，欢迎在 GitHub 给仓库点个 Star，并关注作者。".to_string(),
                palette.muted_foreground,
                10.5,
            ));
        let actions = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.0))
            .items_center()
            .child(dialog_button(
                "about-like",
                if busy {
                    "正在点赞…"
                } else {
                    "👍 点赞（Star + Follow）"
                },
                true,
                !busy,
                palette,
                cx,
                |this, _window, cx| this.click_about_like(cx),
            ))
            .child(dialog_button(
                "about-github-repo",
                "打开仓库",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.open_github_repo(cx),
            ))
            .child(dialog_button(
                "about-github-author",
                "作者主页",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.open_github_author(cx),
            ));
        column = column.child(actions);
        if let Some((message, is_error)) = &self.github_like_notice {
            column = column.child(text_line(
                message.clone(),
                if *is_error {
                    palette.red
                } else {
                    palette.green
                },
                10.5,
            ));
        }
        column.into_any_element()
    }

    /// 点击「点赞」：打开 GitHub 仓库页面；若已设置 `GH_TOKEN` / `GITHUB_TOKEN`
    /// 环境变量则同时自动 Star 仓库并关注作者，否则提示在页面手动 Star 并关注作者。
    pub(crate) fn click_about_like(&mut self, cx: &mut Context<Self>) {
        if self.github_like_busy {
            return;
        }
        let browser_ok = match crate::feedback::open_url(github_like::REPO_URL) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(target: "workbench", "open github repo failed: {error}");
                self.github_like_notice = Some((error, true));
                false
            }
        };
        if let Some(token) = github_like::env_token() {
            if browser_ok {
                self.github_like_notice = Some((
                    "已打开 GitHub 仓库页面，正在自动 Star 仓库并关注作者…".to_string(),
                    false,
                ));
            }
            self.start_github_like(token, cx);
        } else if browser_ok {
            self.github_like_notice = Some((
                "已打开 GitHub 仓库页面：请点击 Star，并打开「作者主页」关注作者。".to_string(),
                false,
            ));
        }
        cx.notify();
    }

    /// 在后台执行 GitHub Star + Follow（不阻塞 UI）。
    fn start_github_like(&mut self, token: String, cx: &mut Context<Self>) {
        self.github_like_busy = true;
        self.github_like_generation = self.github_like_generation.wrapping_add(1);
        let generation = self.github_like_generation;
        self.github_like_notice = Some((
            "正在通过 GitHub API 点赞（Star + Follow）…".to_string(),
            false,
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { github_like::like_repo_and_follow(&token) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.github_like_generation != generation {
                    return;
                }
                this.github_like_busy = false;
                match result {
                    Ok(outcome) => {
                        let (message, is_error) = outcome.summary();
                        tracing::info!(
                            target: "workbench",
                            "github like finished: login={} star_ok={} follow_ok={} skipped_self={} errors={:?}",
                            outcome.login,
                            outcome.star_ok,
                            outcome.follow_ok,
                            outcome.follow_skipped_self,
                            outcome.errors
                        );
                        this.github_like_notice = Some((message, is_error));
                    }
                    Err(message) => {
                        tracing::warn!(target: "workbench", "github like failed: {message}");
                        this.github_like_notice = Some((message, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开 GitHub 仓库主页。
    pub(crate) fn open_github_repo(&mut self, cx: &mut Context<Self>) {
        self.open_github_link(
            github_like::REPO_URL,
            "已在浏览器打开 GitHub 仓库页面，可点击 Star。",
            cx,
        );
    }

    /// 打开作者 GitHub 主页。
    pub(crate) fn open_github_author(&mut self, cx: &mut Context<Self>) {
        self.open_github_link(
            github_like::AUTHOR_URL,
            "已在浏览器打开作者主页，可点击 Follow 关注。",
            cx,
        );
    }

    fn open_github_link(&mut self, url: &str, success_message: &str, cx: &mut Context<Self>) {
        match crate::feedback::open_url(url) {
            Ok(()) => self.github_like_notice = Some((success_message.to_string(), false)),
            Err(error) => self.github_like_notice = Some((error, true)),
        }
        cx.notify();
    }

    /// 「最新版本」显示文本：优先使用最近一次检查结果。
    fn latest_version_label(&self) -> String {
        if let Some(version) = &self.update_latest_version {
            return format!("v{version}");
        }
        match &self.update_state {
            UpdateUiState::Checking => "正在检查…".to_string(),
            UpdateUiState::Downloading { version }
            | UpdateUiState::Ready { version, .. }
            | UpdateUiState::UpToDate { version } => format!("v{version}"),
            UpdateUiState::Failed(_) => "检查失败".to_string(),
            UpdateUiState::Idle => "尚未检查".to_string(),
        }
    }
}
