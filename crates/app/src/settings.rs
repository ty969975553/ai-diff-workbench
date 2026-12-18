//! 应用偏好设置：主题 / 强调色 / 代码字体与字号。
//!
//! - 设置界面的选项在这里定义纯数据模型（不依赖 GPUI，可在普通单元测试中验证）；
//! - 持久化到 `<data-dir>/settings.json`；文件缺失时使用默认值，内容非法时记录告警并
//!   回退默认值，绝不阻止应用启动；
//! - 修改立即保存（见 `settings_ui` 的 `Workbench` 方法）。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// 设置文件名（位于应用数据目录下）。
pub(crate) const SETTINGS_FILE_NAME: &str = "settings.json";
/// 设置文件格式版本。
pub(crate) const SETTINGS_VERSION: u32 = 1;

/// 代码字号下限（与 `rw-ui-diff` 的 `MIN_FONT_SIZE_PX` 一致）。
pub(crate) const MIN_FONT_SIZE_PX: f32 = 9.0;
/// 代码字号上限（与 `rw-ui-diff` 的 `MAX_FONT_SIZE_PX` 一致）。
pub(crate) const MAX_FONT_SIZE_PX: f32 = 32.0;
/// 默认代码字号。
pub(crate) const DEFAULT_FONT_SIZE_PX: f32 = 13.0;
/// 默认代码字体族。
pub(crate) const DEFAULT_FONT_FAMILY: &str = "Cascadia Mono";
/// 深色主题使用的语法高亮主题。
pub(crate) const SYNTAX_THEME_DARK: &str = "base16-ocean.dark";
/// 浅色主题使用的语法高亮主题。
pub(crate) const SYNTAX_THEME_LIGHT: &str = "InspiredGitHub";

/// 设置界面可选的代码字体族：`(字体名, 显示标签)`。
pub(crate) const FONT_FAMILY_OPTIONS: &[(&str, &str)] = &[
    ("Cascadia Mono", "Cascadia Mono（默认）"),
    ("Consolas", "Consolas"),
    ("JetBrains Mono", "JetBrains Mono"),
    ("Fira Code", "Fira Code"),
];

/// 主题偏好。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemePreference {
    /// 深色主题（默认）。
    Dark,
    /// 浅色主题。
    Light,
}

impl ThemePreference {
    /// 设置界面显示的中文标签。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }

    /// 持久化名称。
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }
}

/// 强调色偏好（覆盖主题的 `blue` 强调色；蓝色为默认主题色）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccentPreference {
    /// 默认蓝色（保持主题原色）。
    Blue,
    /// 绿色。
    Green,
    /// 紫色。
    Purple,
    /// 橙色。
    Orange,
}

impl AccentPreference {
    /// 设置界面显示的中文标签。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Blue => "蓝色",
            Self::Green => "绿色",
            Self::Purple => "紫色",
            Self::Orange => "橙色",
        }
    }

    /// 持久化名称。
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Purple => "purple",
            Self::Orange => "orange",
        }
    }

    /// 强调色 RGB 值；`None` 表示保持主题默认蓝色。
    pub(crate) fn rgb_hex(self) -> Option<u32> {
        match self {
            Self::Blue => None,
            Self::Green => Some(0x22c55e),
            Self::Purple => Some(0xa855f7),
            Self::Orange => Some(0xf97316),
        }
    }

    /// 设置界面色块显示用的 RGB 值（蓝色也给出具体色值）。
    pub(crate) fn swatch_hex(self) -> u32 {
        self.rgb_hex().unwrap_or(0x3b82f6)
    }

    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "blue" => Some(Self::Blue),
            "green" => Some(Self::Green),
            "purple" => Some(Self::Purple),
            "orange" => Some(Self::Orange),
            _ => None,
        }
    }
}

/// 应用偏好设置。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Settings {
    /// 主题（深色 / 浅色）。
    pub(crate) theme: ThemePreference,
    /// 强调色。
    pub(crate) accent: AccentPreference,
    /// 代码字体族。
    pub(crate) editor_font_family: String,
    /// 代码字号（逻辑像素，9..=32）。
    pub(crate) editor_font_size_px: f32,
    /// 是否在每日首次启动时自动检查并下载更新（默认开启）。
    pub(crate) auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::Dark,
            accent: AccentPreference::Blue,
            editor_font_family: DEFAULT_FONT_FAMILY.to_string(),
            editor_font_size_px: DEFAULT_FONT_SIZE_PX,
            auto_update: true,
        }
    }
}

impl Settings {
    /// 设置文件路径（`<data-dir>/settings.json`）。
    pub(crate) fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SETTINGS_FILE_NAME)
    }

    /// 把字段钳制到有效范围（字号 9..=32、字体族非空）。
    pub(crate) fn normalize(&mut self) {
        if !self.editor_font_size_px.is_finite() {
            self.editor_font_size_px = DEFAULT_FONT_SIZE_PX;
        }
        self.editor_font_size_px = self
            .editor_font_size_px
            .clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX);
        let family = self.editor_font_family.trim();
        self.editor_font_family = if family.is_empty() {
            DEFAULT_FONT_FAMILY.to_string()
        } else {
            family.chars().take(64).collect()
        };
    }

    /// 调整代码字号并返回实际生效的字号（每次 1 px）。
    pub(crate) fn adjust_font_size(&mut self, delta: f32) -> f32 {
        self.editor_font_size_px =
            (self.editor_font_size_px + delta).clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX);
        self.editor_font_size_px
    }

    /// 序列化为格式化 JSON 文本。
    pub(crate) fn to_json_string(&self) -> String {
        let value = json!({
            "version": SETTINGS_VERSION,
            "theme": self.theme.as_str(),
            "accent": self.accent.as_str(),
            "editor_font_family": self.editor_font_family,
            "editor_font_size_px": self.editor_font_size_px,
            "auto_update": self.auto_update,
        });
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    }

    /// 从 JSON 文本解析设置；未知字段忽略，非法取值回退默认值，字号始终钳制。
    ///
    /// 返回 `(settings, warnings)`：`warnings` 说明被忽略的非法取值。
    pub(crate) fn from_json_str(text: &str) -> (Self, Vec<String>) {
        let mut settings = Self::default();
        let mut warnings = Vec::new();
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(error) => {
                warnings.push(format!("settings.json 无法解析（{error}），已使用默认设置"));
                return (settings, warnings);
            }
        };
        let Some(object) = value.as_object() else {
            warnings.push("settings.json 根节点不是对象，已使用默认设置".to_string());
            return (settings, warnings);
        };
        if let Some(theme) = object.get("theme") {
            match theme.as_str().and_then(ThemePreference::parse) {
                Some(parsed) => settings.theme = parsed,
                None => warnings.push(format!("忽略未知的 theme 取值：{theme}（使用默认深色）")),
            }
        }
        if let Some(accent) = object.get("accent") {
            match accent.as_str().and_then(AccentPreference::parse) {
                Some(parsed) => settings.accent = parsed,
                None => warnings.push(format!("忽略未知的 accent 取值：{accent}（使用默认蓝色）")),
            }
        }
        if let Some(family) = object.get("editor_font_family").and_then(Value::as_str) {
            settings.editor_font_family = family.to_string();
        }
        if let Some(size) = object.get("editor_font_size_px") {
            match size.as_f64() {
                Some(number) if number.is_finite() => {
                    settings.editor_font_size_px = number as f32;
                }
                _ => warnings.push(format!("忽略非法的 editor_font_size_px 取值：{size}")),
            }
        }
        if let Some(auto_update) = object.get("auto_update") {
            match auto_update.as_bool() {
                Some(value) => settings.auto_update = value,
                None => warnings.push(format!("忽略非法的 auto_update 取值：{auto_update}")),
            }
        }
        settings.normalize();
        (settings, warnings)
    }

    /// 从 `<data-dir>/settings.json` 读取设置。
    ///
    /// 文件不存在返回默认设置且不告警；读取失败或内容非法时返回默认设置 / 可用字段，
    /// 并附带一条说明（调用方写入日志 / 状态栏）。
    pub(crate) fn load(data_dir: &Path) -> (Self, Option<String>) {
        let path = Self::path(data_dir);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(error) => {
                return (
                    Self::default(),
                    Some(format!(
                        "无法读取 {}：{error}，已使用默认设置",
                        path.display()
                    )),
                );
            }
        };
        let (settings, warnings) = Self::from_json_str(&text);
        let message = if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("；"))
        };
        (settings, message)
    }

    /// 保存到 `<data-dir>/settings.json`（写临时文件后重命名，失败不破坏旧文件）。
    pub(crate) fn save(&self, data_dir: &Path) -> io::Result<PathBuf> {
        fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let temp = data_dir.join(format!("{SETTINGS_FILE_NAME}.tmp"));
        fs::write(&temp, self.to_json_string())?;
        fs::rename(&temp, &path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_roundtrip_through_json() {
        let settings = Settings::default();
        let (parsed, warnings) = Settings::from_json_str(&settings.to_json_string());
        assert!(warnings.is_empty());
        assert_eq!(parsed, settings);
    }

    #[test]
    fn custom_settings_roundtrip_through_json() {
        let settings = Settings {
            theme: ThemePreference::Light,
            accent: AccentPreference::Purple,
            editor_font_family: "JetBrains Mono".to_string(),
            editor_font_size_px: 17.0,
            auto_update: false,
        };
        let (parsed, warnings) = Settings::from_json_str(&settings.to_json_string());
        assert!(warnings.is_empty());
        assert_eq!(parsed, settings);
    }

    #[test]
    fn unknown_values_fall_back_to_defaults_with_warnings() {
        let text = r#"{
            "theme": "sepia",
            "accent": "pink",
            "editor_font_family": "   ",
            "editor_font_size_px": "large"
        }"#;
        let (parsed, warnings) = Settings::from_json_str(text);
        assert_eq!(parsed, Settings::default());
        // 主题、强调色、字号三处非法取值各有警告；空白字体族静默回退默认值。
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn font_size_is_clamped_and_non_finite_is_replaced() {
        let (mut settings, _) = Settings::from_json_str(r#"{"editor_font_size_px": 500}"#);
        assert_eq!(settings.editor_font_size_px, MAX_FONT_SIZE_PX);
        settings.editor_font_size_px = -5.0;
        settings.normalize();
        assert_eq!(settings.editor_font_size_px, MIN_FONT_SIZE_PX);
        settings.editor_font_size_px = f32::NAN;
        settings.normalize();
        assert_eq!(settings.editor_font_size_px, DEFAULT_FONT_SIZE_PX);
    }

    #[test]
    fn adjust_font_size_stays_in_range() {
        let mut settings = Settings::default();
        for _ in 0..100 {
            settings.adjust_font_size(1.0);
        }
        assert_eq!(settings.editor_font_size_px, MAX_FONT_SIZE_PX);
        for _ in 0..100 {
            settings.adjust_font_size(-1.0);
        }
        assert_eq!(settings.editor_font_size_px, MIN_FONT_SIZE_PX);
    }

    #[test]
    fn missing_file_loads_defaults_without_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (settings, warning) = Settings::load(dir.path());
        assert_eq!(settings, Settings::default());
        assert!(warning.is_none());
    }

    #[test]
    fn save_then_load_returns_saved_settings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let settings = Settings {
            theme: ThemePreference::Light,
            accent: AccentPreference::Orange,
            editor_font_family: "Consolas".to_string(),
            editor_font_size_px: 15.0,
            auto_update: false,
        };
        let path = settings.save(dir.path()).expect("save");
        assert_eq!(path, Settings::path(dir.path()));
        let (loaded, warning) = Settings::load(dir.path());
        assert!(warning.is_none());
        assert_eq!(loaded, settings);
    }

    #[test]
    fn corrupt_file_loads_defaults_with_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(Settings::path(dir.path()), "{ not json").expect("write");
        let (settings, warning) = Settings::load(dir.path());
        assert_eq!(settings, Settings::default());
        assert!(warning.is_some());
    }

    #[test]
    fn accent_swatch_and_rgb_mapping() {
        assert_eq!(AccentPreference::Blue.rgb_hex(), None);
        assert_eq!(AccentPreference::Green.rgb_hex(), Some(0x22c55e));
        assert_eq!(AccentPreference::Blue.swatch_hex(), 0x3b82f6);
    }
}
