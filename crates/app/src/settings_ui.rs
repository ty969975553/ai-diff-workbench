//! 设置覆盖层与偏好应用：主题 / 强调色 / 代码字体与字号。
//!
//! - [`apply_theme_preferences`] 把设置应用到 GPUI Kit 主题（`Theme::change` + 强调色覆盖）；
//! - 设置改动立即生效、立即保存到 `<data-dir>/settings.json`；
//! - 覆盖层由标题栏「设置」按钮、`Ctrl+,` 与命令面板打开，`Esc` / 「关闭」关闭。

use gpui::{
    AnyElement, App, ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use gpui_kit::component::{Theme, ThemeMode, h_flex};

use crate::dialog_ui::{
    dialog_button, dialog_footer, dialog_header, dialog_panel, dialog_section_title, modal_overlay,
    text_line,
};
use crate::render::UiPalette;
use crate::settings::{
    AccentPreference, DEFAULT_FONT_SIZE_PX, FONT_FAMILY_OPTIONS, Settings, ThemePreference,
};
use crate::update_actions::UpdateUiState;
use crate::updater::CURRENT_VERSION;
use crate::workbench::{OpenSettings, Workbench, Workspace};

/// 设置覆盖层左侧导航页签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    /// 外观（主题 / 强调色）。
    #[default]
    Appearance,
    /// 代码字体（字体族 / 字号）。
    Font,
    /// 更新（自动更新开关 / 检查更新）。
    Update,
    /// 系统集成（资源管理器右键菜单）。
    Integration,
    /// 快捷键（只读查看）。
    Shortcuts,
}

impl SettingsTab {
    /// 导航顺序。
    const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Font,
        Self::Update,
        Self::Integration,
        Self::Shortcuts,
    ];

    /// 导航按钮显示文本。
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::Font => "代码字体",
            Self::Update => "更新",
            Self::Integration => "系统集成",
            Self::Shortcuts => "快捷键",
        }
    }

    /// 导航按钮元素 id。
    fn id(self) -> &'static str {
        match self {
            Self::Appearance => "settings-tab-appearance",
            Self::Font => "settings-tab-font",
            Self::Update => "settings-tab-update",
            Self::Integration => "settings-tab-integration",
            Self::Shortcuts => "settings-tab-shortcuts",
        }
    }
}

/// 把设置应用到 GPUI Kit 主题：切换深色 / 浅色，并按需覆盖强调色（`blue`）。
pub(crate) fn apply_theme_preferences(
    settings: &Settings,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    let mode = match settings.theme {
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    };
    Theme::change(mode, window, cx);
    if let Some(hex) = settings.accent.rgb_hex() {
        let accent: gpui::Hsla = rgb(hex).into();
        Theme::update(cx, |theme| {
            theme.colors.blue = accent;
        });
    }
}

impl Workbench {
    /// `Ctrl+,`：打开设置（已打开时关闭）。
    pub(crate) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_settings(cx);
    }

    /// 切换设置覆盖层。
    pub(crate) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_open {
            self.close_settings(cx);
        } else {
            self.open_settings(cx);
        }
    }

    /// 打开设置覆盖层（关闭其他模态覆盖层）。
    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_open {
            return;
        }
        self.blame_commit_menu = None;
        self.palette.open = false;
        self.about_open = false;
        self.help_open = false;
        self.export_dialog = None;
        self.import_result = None;
        self.apply_overlay = None;
        self.session_jobs.export_generation = self.session_jobs.export_generation.wrapping_add(1);
        self.session_jobs.import_generation = self.session_jobs.import_generation.wrapping_add(1);
        self.session_jobs.apply_generation = self.session_jobs.apply_generation.wrapping_add(1);
        self.session_jobs.history_generation = self.session_jobs.history_generation.wrapping_add(1);
        self.shell_integration_installed = crate::shell_integration::is_installed();
        self.settings_open = true;
        tracing::info!(target: "workbench", "settings overlay opened");
        cx.notify();
    }

    /// 关闭设置覆盖层。
    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if !self.settings_open {
            return;
        }
        self.settings_open = false;
        tracing::info!(target: "workbench", "settings overlay closed");
        cx.notify();
    }

    /// 注册 Windows 资源管理器右键菜单与「打开方式」应用项（仅当前用户 HKCU）。
    pub(crate) fn install_shell_integration(&mut self, cx: &mut Context<Self>) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                self.set_status(format!("无法获取可执行文件路径：{error}"), true, cx);
                return;
            }
        };
        match crate::shell_integration::install(&exe) {
            Ok(()) => {
                self.shell_integration_installed = true;
                tracing::info!(
                    target: "workbench",
                    "explorer integration installed: exe={}",
                    exe.display()
                );
                self.set_status(
                    "已注册资源管理器右键菜单（文件：阅读 / 查看 Blame；目录：打开仓库）",
                    false,
                    cx,
                );
            }
            Err(message) => {
                tracing::warn!(target: "workbench", "explorer integration install failed: {}", message);
                self.set_status(format!("注册资源管理器集成失败：{message}"), true, cx);
            }
        }
        cx.notify();
    }

    /// 移除 Windows 资源管理器右键菜单与「打开方式」应用项。
    pub(crate) fn remove_shell_integration(&mut self, cx: &mut Context<Self>) {
        match crate::shell_integration::remove() {
            Ok(()) => {
                self.shell_integration_installed = false;
                tracing::info!(target: "workbench", "explorer integration removed");
                self.set_status("已移除资源管理器右键菜单", false, cx);
            }
            Err(message) => {
                tracing::warn!(target: "workbench", "explorer integration remove failed: {}", message);
                self.set_status(format!("移除资源管理器集成失败：{message}"), true, cx);
            }
        }
        cx.notify();
    }

    // ---- 偏好修改（立即生效并保存） -----------------------------------------

    /// 切换深色 / 浅色主题；切换后按当前对比重新高亮（语法配色随主题变化）。
    pub(crate) fn set_theme_preference(
        &mut self,
        theme: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.theme == theme {
            return;
        }
        self.settings.theme = theme;
        apply_theme_preferences(&self.settings, Some(window), cx);
        self.persist_settings(cx);
        // 语法高亮主题随深浅色切换：重新加载当前 Diff（若已打开）。
        if !matches!(self.workspace, Workspace::Welcome) {
            self.refresh(cx);
        }
        tracing::info!(target: "workbench", "theme preference changed: {}", theme.as_str());
        self.set_status(
            format!("设置已保存：主题 {}（深色 / 浅色）", theme.label()),
            false,
            cx,
        );
    }

    /// 切换强调色。
    pub(crate) fn set_accent_preference(
        &mut self,
        accent: AccentPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.accent == accent {
            return;
        }
        self.settings.accent = accent;
        apply_theme_preferences(&self.settings, Some(window), cx);
        self.persist_settings(cx);
        tracing::info!(target: "workbench", "accent preference changed: {}", accent.as_str());
        self.set_status(format!("设置已保存：强调色 {}", accent.label()), false, cx);
    }

    /// 设置代码字体族。
    pub(crate) fn set_editor_font_family(&mut self, family: &str, cx: &mut Context<Self>) {
        let applied = self
            .diff_view
            .update(cx, |view, cx| view.set_font_family(family, cx));
        self.file_view
            .update(cx, |view, cx| view.set_font_family(&applied, cx));
        if self.settings.editor_font_family == applied {
            return;
        }
        self.settings.editor_font_family = applied.clone();
        self.persist_settings(cx);
        tracing::info!(
            target: "workbench",
            "editor font family changed: {applied}"
        );
        self.set_status(format!("设置已保存：代码字体 {applied}"), false, cx);
    }

    /// 调整代码字号（`delta` 通常为 ±1），返回实际生效的字号。
    pub(crate) fn adjust_editor_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let size = self.settings.adjust_font_size(delta);
        self.diff_view.update(cx, |view, cx| {
            view.set_font_size(size, cx);
        });
        self.file_view.update(cx, |view, cx| {
            view.set_font_size(size, cx);
        });
        self.persist_settings(cx);
        tracing::info!(target: "workbench", "editor font size changed: {size:.0}px");
        self.set_status(format!("设置已保存：代码字号 {size:.0} px"), false, cx);
    }

    /// 恢复默认设置（主题 / 强调色 / 字体族 / 字号）。
    pub(crate) fn reset_settings_preferences(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let default = Settings::default();
        if self.settings == default {
            return;
        }
        let theme_changed = self.settings.theme != default.theme;
        self.settings = default;
        apply_theme_preferences(&self.settings, Some(window), cx);
        let family = self.settings.editor_font_family.clone();
        self.diff_view.update(cx, |view, cx| {
            view.set_font_family(&family, cx);
            view.set_font_size(DEFAULT_FONT_SIZE_PX, cx);
        });
        self.file_view.update(cx, |view, cx| {
            view.set_font_family(&family, cx);
            view.set_font_size(DEFAULT_FONT_SIZE_PX, cx);
        });
        self.persist_settings(cx);
        if theme_changed && !matches!(self.workspace, Workspace::Welcome) {
            self.refresh(cx);
        }
        tracing::info!(target: "workbench", "settings reset to defaults");
        self.set_status("设置已恢复默认值", false, cx);
    }

    /// 同步通过快捷键（`Ctrl+=` / `Ctrl+-` / `Ctrl+0`）改变后的字号到设置并保存。
    pub(crate) fn sync_editor_font_size(&mut self, size_px: f32, cx: &mut Context<Self>) {
        if (self.settings.editor_font_size_px - size_px).abs() > f32::EPSILON {
            self.settings.editor_font_size_px = size_px;
            self.settings.normalize();
            self.persist_settings(cx);
        }
    }

    /// 把当前设置写入 `<data-dir>/settings.json`；失败时写入日志与状态栏。
    pub(crate) fn persist_settings(&mut self, cx: &mut Context<Self>) {
        match self.settings.save(&self.app.data_dir) {
            Ok(path) => tracing::info!(target: "workbench", "settings saved: {}", path.display()),
            Err(error) => {
                tracing::warn!(target: "workbench", "settings save failed: {error}");
                self.set_status(format!("保存设置失败：{error}"), true, cx);
            }
        }
    }

    // ---- 渲染 ---------------------------------------------------------------

    /// 切换设置覆盖层左侧导航页签。
    pub(crate) fn set_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.settings_tab == tab {
            return;
        }
        self.settings_tab = tab;
        cx.notify();
    }

    /// 设置覆盖层（模态，左侧导航 + 右侧内容）。未打开时返回 `None`。
    pub(crate) fn render_settings_overlay(
        &self,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.settings_open {
            return None;
        }
        let panel = dialog_panel(860.0, 660.0, palette);
        let header = dialog_header(
            "设置",
            "外观、代码字体、更新、系统集成与快捷键（Ctrl+, 打开 / 关闭，Esc 关闭）",
            palette,
            cx,
            Workbench::close_settings,
        );

        let body = div()
            .id("settings-body")
            .w_full()
            .h(px(500.0))
            .flex()
            .child(render_settings_nav(self.settings_tab, palette, cx))
            .child(
                div()
                    .id("settings-content")
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_y_scroll()
                    .px(px(18.0))
                    .py(px(12.0))
                    .child(render_settings_content(self, palette, cx)),
            );

        let footer = dialog_footer(palette)
            .child(text_line(
                "更改会立即生效并保存到 settings.json".to_string(),
                palette.muted_foreground,
                10.5,
            ))
            .child(div().flex_1())
            .child(dialog_button(
                "settings-reset",
                "恢复默认",
                false,
                self.settings != Settings::default(),
                palette,
                cx,
                |this, window, cx| this.reset_settings_preferences(window, cx),
            ))
            .child(dialog_button(
                "settings-close",
                "关闭",
                true,
                true,
                palette,
                cx,
                |this, _window, cx| this.close_settings(cx),
            ));

        Some(modal_overlay(
            panel
                .child(header)
                .child(body)
                .child(footer.into_any_element())
                .into_any_element(),
        ))
    }
}

/// 左侧导航栏：外观 / 代码字体 / 更新 / 系统集成 / 快捷键。
fn render_settings_nav(
    active: SettingsTab,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let mut column = div()
        .id("settings-nav")
        .flex_none()
        .w(px(150.0))
        .h_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .py(px(10.0))
        .px(px(8.0))
        .border_r_1()
        .border_color(palette.border);
    for tab in SettingsTab::ALL {
        let selected = tab == active;
        let bg = if selected {
            palette.blue.opacity(0.25)
        } else {
            palette.sidebar
        };
        let hover_bg = if selected {
            palette.blue.opacity(0.35)
        } else {
            palette.list_hover
        };
        let fg = if selected {
            palette.foreground
        } else {
            palette.muted_foreground
        };
        column = column.child(
            div()
                .id(tab.id())
                .w_full()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .text_size(px(12.0))
                .text_color(fg)
                .bg(bg)
                .cursor_pointer()
                .hover(move |style| style.bg(hover_bg))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    this.set_settings_tab(tab, cx);
                }))
                .child(tab.label().to_string()),
        );
    }
    column.into_any_element()
}

/// 按当前页签渲染右侧内容。
fn render_settings_content(
    workbench: &Workbench,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let inner = match workbench.settings_tab {
        SettingsTab::Appearance => render_appearance_section(workbench, palette, cx),
        SettingsTab::Font => render_font_section(workbench, palette, cx),
        SettingsTab::Update => render_update_section(workbench, palette, cx),
        SettingsTab::Integration => render_integration_section(workbench, palette, cx),
        SettingsTab::Shortcuts => render_shortcuts_section(palette),
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(inner)
        .into_any_element()
}

/// 快捷键页签：只读展示当前生效的全部快捷键（暂不支持自定义）。
fn render_shortcuts_section(palette: UiPalette) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(dialog_section_title("快捷键（只读）", palette))
        .child(text_line(
            "快捷键为固定绑定，暂不支持自定义；按 F1 可打开完整帮助（含工作流程说明）。"
                .to_string(),
            palette.muted_foreground,
            10.5,
        ))
        .child(crate::palette_ui::render_help_keybindings(palette))
        .into_any_element()
}

/// 外观小节：主题（深色 / 浅色）与强调色。
fn render_appearance_section(
    workbench: &Workbench,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let settings = workbench.settings.clone();
    let theme_row = setting_row(
        "主题",
        palette,
        vec![
            theme_chip(
                "settings-theme-dark",
                ThemePreference::Dark.label(),
                settings.theme == ThemePreference::Dark,
                palette,
                cx,
                |this, window, cx| {
                    this.set_theme_preference(ThemePreference::Dark, window, cx);
                },
            ),
            theme_chip(
                "settings-theme-light",
                ThemePreference::Light.label(),
                settings.theme == ThemePreference::Light,
                palette,
                cx,
                |this, window, cx| {
                    this.set_theme_preference(ThemePreference::Light, window, cx);
                },
            ),
        ],
    );
    let accent_row = setting_row(
        "强调色",
        palette,
        vec![
            accent_chip(
                "settings-accent-blue",
                AccentPreference::Blue,
                settings.accent == AccentPreference::Blue,
                palette,
                cx,
                |this, window, cx| {
                    this.set_accent_preference(AccentPreference::Blue, window, cx);
                },
            ),
            accent_chip(
                "settings-accent-green",
                AccentPreference::Green,
                settings.accent == AccentPreference::Green,
                palette,
                cx,
                |this, window, cx| {
                    this.set_accent_preference(AccentPreference::Green, window, cx);
                },
            ),
            accent_chip(
                "settings-accent-purple",
                AccentPreference::Purple,
                settings.accent == AccentPreference::Purple,
                palette,
                cx,
                |this, window, cx| {
                    this.set_accent_preference(AccentPreference::Purple, window, cx);
                },
            ),
            accent_chip(
                "settings-accent-orange",
                AccentPreference::Orange,
                settings.accent == AccentPreference::Orange,
                palette,
                cx,
                |this, window, cx| {
                    this.set_accent_preference(AccentPreference::Orange, window, cx);
                },
            ),
        ],
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(dialog_section_title("外观", palette))
        .child(theme_row)
        .child(accent_row)
        .into_any_element()
}

/// 代码字体小节：字体族与字号。
fn render_font_section(
    workbench: &Workbench,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let settings = workbench.settings.clone();
    let mut family_chips = Vec::new();
    for (family, label) in FONT_FAMILY_OPTIONS {
        let selected = settings.editor_font_family == *family;
        let family = *family;
        family_chips.push(font_chip(
            SharedString::from(format!("settings-font-{family}")),
            label.to_string(),
            selected,
            palette,
            cx,
            move |this, cx| this.set_editor_font_family(family, cx),
        ));
    }
    let family_row = setting_row("字体", palette, family_chips);

    let size_row = setting_row(
        "字号",
        palette,
        vec![
            size_step_button("settings-font-dec", "−", palette, cx, |this, cx| {
                this.adjust_editor_font_size(-1.0, cx);
            }),
            size_value(settings.editor_font_size_px, palette),
            size_step_button("settings-font-inc", "+", palette, cx, |this, cx| {
                this.adjust_editor_font_size(1.0, cx);
            }),
            text_line(
                "Ctrl+= 增大 · Ctrl+- 减小 · Ctrl+0 重置".to_string(),
                palette.muted_foreground,
                10.5,
            ),
        ],
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(dialog_section_title("代码字体（Diff 区域）", palette))
        .child(family_row)
        .child(size_row)
        .into_any_element()
}

/// 自动更新小节：自动检查开关（每日首次启动检查一次）、检查更新按钮与状态。
fn render_update_section(
    workbench: &Workbench,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let auto = workbench.settings.auto_update;
    let state = &workbench.update_state;
    let busy = state.is_busy();
    let auto_row = setting_row(
        "自动更新",
        palette,
        vec![
            option_chip(
                "settings-auto-update-on",
                "开（每日首次启动检查）",
                auto,
                palette,
                cx,
                |this, cx| this.set_auto_update(true, cx),
                None,
            ),
            option_chip(
                "settings-auto-update-off",
                "关",
                !auto,
                palette,
                cx,
                |this, cx| this.set_auto_update(false, cx),
                None,
            ),
        ],
    );
    let (status_text, status_color) = match state {
        UpdateUiState::Idle => (
            format!("当前版本 v{CURRENT_VERSION}，尚未检查更新"),
            palette.muted_foreground,
        ),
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
    let mut controls = vec![dialog_button(
        "settings-update-check",
        "检查更新",
        false,
        !busy,
        palette,
        cx,
        |this, _window, cx| this.start_update_check(false, cx),
    )];
    if let UpdateUiState::Ready { .. } = state {
        controls.push(dialog_button(
            "settings-update-install",
            "重启并更新",
            true,
            true,
            palette,
            cx,
            |this, _window, cx| this.install_update_and_restart(cx),
        ));
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(dialog_section_title("更新（GitHub Release）", palette))
        .child(auto_row)
        .child(setting_row("版本", palette, controls))
        .child(text_line(status_text, status_color, 10.5))
        .child(text_line(
            "从 GitHub 最新 Release 下载 review-workbench.exe 并在重启后替换当前程序；自动更新开启时每日首次启动检查一次。".to_string(),
            palette.muted_foreground,
            10.5,
        ))
        .into_any_element()
}

/// 系统集成小节：Windows 资源管理器右键菜单 / 打开方式注册。
fn render_integration_section(
    workbench: &Workbench,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let installed = workbench.shell_integration_installed;
    let status_text = if installed {
        "已注册（当前用户 HKCU）"
    } else {
        "未注册"
    };
    let status_color = if installed {
        palette.green
    } else {
        palette.muted_foreground
    };
    let controls = vec![
        text_line(
            format!("资源管理器右键菜单：{status_text}"),
            status_color,
            11.0,
        ),
        dialog_button(
            "settings-shell-install",
            if installed {
                "重新注册"
            } else {
                "注册右键菜单"
            },
            false,
            true,
            palette,
            cx,
            |this, _window, cx| this.install_shell_integration(cx),
        ),
        dialog_button(
            "settings-shell-remove",
            "移除",
            false,
            installed,
            palette,
            cx,
            |this, _window, cx| this.remove_shell_integration(cx),
        ),
    ];
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(dialog_section_title(
            "系统集成（Windows 资源管理器 / 文件管理器）",
            palette,
        ))
        .child(setting_row("右键菜单", palette, controls))
        .child(text_line(
            "文件右键：用 AI Code Review Workbench 阅读 / 查看 Blame；目录右键 / 空白处：打开仓库。仅写入当前用户 HKCU，无需管理员权限。".to_string(),
            palette.muted_foreground,
            10.5,
        ))
        .child(text_line(
            "RustyFiles 等文件管理器可读取系统右键菜单，或配置外部命令：review-workbench.exe --read \"%1\" / --blame \"%1\"。".to_string(),
            palette.muted_foreground,
            10.5,
        ))
        .into_any_element()
}

/// 设置行：左侧固定宽度标签 + 右侧控件。
fn setting_row(label: &str, palette: UiPalette, controls: Vec<AnyElement>) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .flex_none()
                .w(px(56.0))
                .text_size(px(11.5))
                .text_color(palette.muted_foreground)
                .child(label.to_string()),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w(px(0.0))
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(controls),
        )
        .into_any_element()
}

/// 通用选项按钮（选中态保持可读：悬停时仍保留强调色底）。
#[allow(clippy::too_many_arguments)]
fn option_chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    on_click: impl Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
    leading: Option<AnyElement>,
) -> AnyElement {
    let bg = if selected {
        palette.blue.opacity(0.35)
    } else {
        palette.secondary
    };
    let border = if selected {
        palette.blue
    } else {
        palette.border
    };
    let hover_bg = if selected {
        palette.blue.opacity(0.5)
    } else {
        palette.list_hover
    };
    let mut chip = div()
        .id(id)
        .flex_none()
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(11.5))
        .line_height(px(24.0))
        .text_color(palette.foreground)
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
            cx.stop_propagation();
            on_click(this, cx);
        }));
    if let Some(leading) = leading {
        chip = chip.child(leading);
    }
    chip.child(label.into()).into_any_element()
}

fn theme_chip(
    id: &'static str,
    label: &str,
    selected: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> AnyElement {
    let bg = if selected {
        palette.blue.opacity(0.35)
    } else {
        palette.secondary
    };
    let border = if selected {
        palette.blue
    } else {
        palette.border
    };
    let hover_bg = if selected {
        palette.blue.opacity(0.5)
    } else {
        palette.list_hover
    };
    div()
        .id(id)
        .flex_none()
        .h(px(24.0))
        .px(px(10.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .text_size(px(11.5))
        .line_height(px(24.0))
        .text_color(palette.foreground)
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            handler(this, window, cx);
        }))
        .child(label.to_string())
        .into_any_element()
}

fn accent_chip(
    id: &'static str,
    accent: AccentPreference,
    selected: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> AnyElement {
    let swatch: gpui::Hsla = rgb(accent.swatch_hex()).into();
    let swatch = div()
        .flex_none()
        .w(px(10.0))
        .h(px(10.0))
        .rounded(px(5.0))
        .bg(swatch);
    let bg = if selected {
        palette.blue.opacity(0.35)
    } else {
        palette.secondary
    };
    let border = if selected {
        palette.blue
    } else {
        palette.border
    };
    let hover_bg = if selected {
        palette.blue.opacity(0.5)
    } else {
        palette.list_hover
    };
    div()
        .id(id)
        .flex_none()
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(11.5))
        .line_height(px(24.0))
        .text_color(palette.foreground)
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            handler(this, window, cx);
        }))
        .child(swatch)
        .child(accent.label().to_string())
        .into_any_element()
}

fn font_chip(
    id: SharedString,
    label: String,
    selected: bool,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: impl Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
) -> AnyElement {
    option_chip(id, label, selected, palette, cx, handler, None)
}

fn size_step_button(
    id: &'static str,
    label: &'static str,
    palette: UiPalette,
    cx: &mut Context<Workbench>,
    handler: impl Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
) -> AnyElement {
    option_chip(id, label, false, palette, cx, handler, None)
}

fn size_value(size_px: f32, palette: UiPalette) -> AnyElement {
    div()
        .flex_none()
        .w(px(52.0))
        .h(px(24.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.5))
        .text_color(palette.foreground)
        .child(format!("{size_px:.0} px"))
        .into_any_element()
}
