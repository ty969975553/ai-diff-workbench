//! 「关于」覆盖层：应用名称、作者、当前 / 最新版本、commit 哈希与 GitHub 生成的版本差异文案。

use gpui::{AnyElement, Context, IntoElement as _, ParentElement as _, Styled as _, div, px};

use crate::dialog_ui::{
    dialog_button, dialog_footer, dialog_header, dialog_kv_row, dialog_panel, dialog_scroll_box,
    dialog_section_title, modal_overlay, text_line,
};
use crate::render::UiPalette;
use crate::update_actions::UpdateUiState;
use crate::updater::CURRENT_VERSION;
use crate::workbench::Workbench;

/// 应用作者（与 `review-workbench.rc` 的 CompanyName 保持一致）。
pub(crate) const APP_AUTHOR: &str = "kkteam-tengyang";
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
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(info)
            .child(text_line(status_text, status_color, 11.0))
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
