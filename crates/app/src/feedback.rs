//! 反馈功能：截取当前窗口、生成 GitHub Issue 预填链接与环境信息。
//!
//! 不内置任何 GitHub Token：默认流程是把标题 / 正文预填到 GitHub 新建 Issue 页面，
//! 并把截图复制到剪贴板，用户在浏览器正文中 `Ctrl+V` 粘贴截图后提交。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::about_ui::GIT_COMMIT_HASH;
use crate::updater::CURRENT_VERSION;

/// GitHub 新建 Issue 页面（仓库固定为当前项目）。
pub(crate) const NEW_ISSUE_URL: &str =
    "https://github.com/ty969975553/ai-diff-workbench/issues/new";
/// 反馈截图保存目录名（位于应用数据目录下）。
pub(crate) const FEEDBACK_DIR_NAME: &str = "feedback";
/// Issue 标题中描述摘要的最大字符数。
const TITLE_SUMMARY_MAX_CHARS: usize = 48;

/// 反馈分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedbackCategory {
    /// 缺陷。
    Bug,
    /// 体验问题。
    Experience,
    /// 功能建议。
    Suggestion,
}

impl FeedbackCategory {
    /// 全部分类（界面顺序）。
    pub(crate) const ALL: [Self; 3] = [Self::Bug, Self::Experience, Self::Suggestion];

    /// 中文标签。
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Bug => "缺陷",
            Self::Experience => "体验",
            Self::Suggestion => "建议",
        }
    }

    /// Issue 标题前缀。
    pub(crate) const fn title_prefix(self) -> &'static str {
        match self {
            Self::Bug => "[缺陷] ",
            Self::Experience => "[体验] ",
            Self::Suggestion => "[建议] ",
        }
    }
}

/// 反馈正文中的环境信息（不包含仓库路径、用户名等隐私数据）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FeedbackEnv {
    /// 应用版本。
    pub version: String,
    /// 构建期 Git 短哈希。
    pub commit: String,
    /// 操作系统与架构。
    pub platform: String,
    /// 当前工作区模式（欢迎 / 比较 / 仓库 / 会话）。
    pub mode: String,
    /// GPU 适配器名称（未知时为空）。
    pub gpu: String,
}

impl FeedbackEnv {
    /// 由当前运行时环境构造。
    pub(crate) fn current(mode: &str, gpu: Option<&str>) -> Self {
        let platform = match std::env::consts::OS {
            "windows" => format!("Windows ({})", std::env::consts::ARCH),
            other => format!("{other} ({})", std::env::consts::ARCH),
        };
        Self {
            version: format!("v{CURRENT_VERSION}"),
            commit: GIT_COMMIT_HASH.to_string(),
            platform,
            mode: mode.to_string(),
            gpu: gpu.unwrap_or_default().to_string(),
        }
    }
}

/// 已截取的反馈截图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CapturedScreenshot {
    /// 截图 PNG 文件路径。
    pub path: PathBuf,
    /// PNG 原始字节（用于放入剪贴板）。
    pub bytes: Vec<u8>,
}

/// 由分类与用户描述生成 Issue 标题（取描述首个非空行，截断到 48 字符）。
pub(crate) fn build_issue_title(category: FeedbackCategory, description: &str) -> String {
    let first_line = description
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("用户反馈");
    let total_chars = first_line.chars().count();
    let mut summary: String = first_line.chars().take(TITLE_SUMMARY_MAX_CHARS).collect();
    if total_chars > TITLE_SUMMARY_MAX_CHARS {
        summary.push('…');
    }
    format!("{}{}", category.title_prefix(), summary)
}

/// 生成 Issue 正文（用户描述 + 环境信息 + 截图提示）。
pub(crate) fn build_issue_body(
    category: FeedbackCategory,
    description: &str,
    env: &FeedbackEnv,
    screenshot_file: Option<&str>,
) -> String {
    let mut body = String::new();
    body.push_str("### 反馈类型\n\n");
    body.push_str(category.label());
    body.push_str("\n\n### 问题描述\n\n");
    body.push_str(description.trim());
    body.push_str("\n\n### 环境信息\n\n");
    body.push_str(&format!(
        "- 应用版本：{}（commit `{}`）\n",
        env.version, env.commit
    ));
    body.push_str(&format!("- 平台：{}\n", env.platform));
    body.push_str(&format!("- 模式：{}\n", env.mode));
    if !env.gpu.is_empty() {
        body.push_str(&format!("- GPU：{}\n", env.gpu));
    }
    if let Some(file) = screenshot_file {
        body.push_str("\n### 截图\n\n");
        body.push_str(&format!(
            "（请在此处按 `Ctrl+V` 粘贴截图 `{file}`；若未粘贴成功，可把本地保存的截图文件拖入此处，然后删除本行说明。）\n"
        ));
    }
    body
}

/// 生成 GitHub 新建 Issue 链接（标题与正文经 URL 编码）。
pub(crate) fn issue_url(title: &str, body: &str) -> String {
    format!(
        "{NEW_ISSUE_URL}?title={}&body={}",
        percent_encode(title),
        percent_encode(body)
    )
}

/// 对 URL 查询参数值做百分号编码（保留 ASCII 字母数字与 `-_.~`）。
pub(crate) fn percent_encode(input: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = char::from(*byte);
        let keep = byte.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~');
        if keep {
            out.push(ch);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 把截取的 PNG 文件以 Windows 位图格式写入剪贴板，保证浏览器 / GitHub 网页编辑器
/// 在正文中按 `Ctrl+V` 能识别为图片。
///
/// 不使用 GPUI 的 `ClipboardItem::new_image`：它只写入注册的 `PNG` 私有格式，
/// Chrome / Edge 粘贴到 GitHub Issue 文本框时不会识别；这里用
/// `System.Windows.Forms.Clipboard::SetImage` 写入 `CF_BITMAP` / `CF_DIB`（同时保留位图）。
pub(crate) fn copy_image_to_clipboard(path: &Path) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = path;
        return Err("当前平台暂不支持自动复制截图到剪贴板".to_string());
    }
    #[cfg(windows)]
    {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let script_path = dir.join("copy-image.ps1");
        let script = clipboard_image_script(path);
        fs::write(&script_path, script).map_err(|error| format!("写入剪贴板脚本失败：{error}"))?;
        let mut command = Command::new("powershell.exe");
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-STA",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::app_env::hide_console_window(&mut command);
        let output = command
            .output()
            .map_err(|error| format!("无法启动剪贴板脚本：{error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let summary: String = stderr.chars().take(500).collect();
            tracing::warn!(
                target: "workbench",
                "feedback clipboard script failed: code={:?} stderr={}",
                output.status.code(),
                summary
            );
            return Err("剪贴板可能正被其它程序占用，请稍后重试".to_string());
        }
        Ok(())
    }
}

/// 生成把图片写入 Windows 位图剪贴板的 PowerShell 脚本。
#[cfg(windows)]
fn clipboard_image_script(path: &Path) -> String {
    const TEMPLATE: &str = r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$img = [System.Drawing.Image]::FromFile('__PATH__')
try {
    $ok = $false
    for ($i = 0; $i -lt 5 -and -not $ok; $i++) {
        try {
            [System.Windows.Forms.Clipboard]::SetImage($img)
            $ok = $true
        } catch {
            Start-Sleep -Milliseconds 150
        }
    }
    if (-not $ok) { Write-Error 'clipboard busy'; exit 1 }
} finally {
    $img.Dispose()
}
exit 0
"#;
    let escaped = path.display().to_string().replace('\'', "''");
    TEMPLATE.replace("__PATH__", &escaped)
}

/// 用系统默认浏览器打开 URL（仅发起请求，不等待关闭）。
pub(crate) fn open_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd.exe");
        command
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::app_env::hide_console_window(&mut command);
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("无法打开浏览器：{error}"))
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        Command::new(opener)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("无法打开浏览器：{error}"))
    }
}

/// 截取当前进程的最大可见窗口并保存到 `<data-dir>/feedback/`。
///
/// 通过隐藏的 PowerShell + Win32 `PrintWindow` 完成（不依赖额外 crate / unsafe）；
/// 调用方应在后台线程执行。返回 PNG 路径与字节，供预览与剪贴板使用。
pub(crate) fn capture_current_window(
    pid: u32,
    data_dir: &Path,
) -> Result<CapturedScreenshot, String> {
    #[cfg(not(windows))]
    {
        let _ = (pid, data_dir);
        return Err("当前平台暂不支持自动截图，请手动粘贴截图".to_string());
    }
    #[cfg(windows)]
    {
        let dir = data_dir.join(FEEDBACK_DIR_NAME);
        fs::create_dir_all(&dir).map_err(|error| format!("无法创建截图目录：{error}"))?;
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| format!("系统时间异常：{error}"))?
            .as_millis();
        let out_path = dir.join(format!("feedback-{millis}.png"));
        let script_path = dir.join("capture-window.ps1");
        let script = capture_script(pid, &out_path);
        fs::write(&script_path, script).map_err(|error| format!("写入截图脚本失败：{error}"))?;

        let mut command = Command::new("powershell.exe");
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::app_env::hide_console_window(&mut command);
        let output = command
            .output()
            .map_err(|error| format!("无法启动截图脚本：{error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let summary: String = stderr.chars().take(600).collect();
            tracing::warn!(
                target: "workbench",
                "feedback capture script failed: code={:?} stderr={}",
                output.status.code(),
                summary
            );
            return Err("无法截取当前窗口（可点「重新截图」重试，或仍只提交文字反馈）".to_string());
        }
        let bytes = fs::read(&out_path).map_err(|error| format!("读取截图失败：{error}"))?;
        if bytes.is_empty() {
            return Err("截图文件为空".to_string());
        }
        Ok(CapturedScreenshot {
            path: out_path,
            bytes,
        })
    }
}

/// 生成 Windows 截图脚本（PowerShell + Add-Type C#）。
#[cfg(windows)]
fn capture_script(pid: u32, out_path: &Path) -> String {
    const TEMPLATE: &str = r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
if (-not ('RwFeedbackCapture' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class RwFeedbackCapture {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
    public static IntPtr Find(uint pid) {
        IntPtr best = IntPtr.Zero; long bestArea = 0;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h)) {
                RECT r; GetWindowRect(h, out r);
                long area = (long)(r.Right - r.Left) * (long)(r.Bottom - r.Top);
                if (area > bestArea) { bestArea = area; best = h; }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }
    public static bool Capture(IntPtr h, string path) {
        RECT r; GetWindowRect(h, out r);
        int w = r.Right - r.Left, ht = r.Bottom - r.Top;
        if (w <= 0 || ht <= 0) return false;
        using (var bmp = new Bitmap(w, ht, PixelFormat.Format32bppArgb)) {
            bool ok;
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                ok = PrintWindow(h, hdc, 2); // PW_RENDERFULLCONTENT
                g.ReleaseHdc(hdc);
            }
            if (!ok) return false;
            bmp.Save(path, ImageFormat.Png);
            return true;
        }
    }
}
"@
}
$targetPid = __PID__
$outPath = '__OUT_PATH__'
$h = [RwFeedbackCapture]::Find([uint32]$targetPid)
if ($h -eq [IntPtr]::Zero) { Write-Error 'window not found'; exit 1 }
if (-not [RwFeedbackCapture]::Capture($h, $outPath)) { Write-Error 'PrintWindow failed'; exit 1 }
exit 0
"#;
    let escaped = out_path.to_string_lossy().replace('\'', "''");
    TEMPLATE
        .replace("__PID__", &pid.to_string())
        .replace("__OUT_PATH__", &escaped)
}

/// 反馈描述是否足够生成一个 URL（避免浏览器 / GitHub 截断超长链接）。
pub(crate) fn issue_url_length_ok(url: &str) -> bool {
    url.len() <= 7500
}

/// 用于日志 / 测试的标题与正文打包文本（复制到剪贴板的手动兜底）。
pub(crate) fn copy_text(title: &str, body: &str) -> String {
    format!("{title}\n\n{body}")
}

#[cfg(test)]
mod tests {
    use super::{
        FeedbackCategory, FeedbackEnv, build_issue_body, build_issue_title, copy_text, issue_url,
        issue_url_length_ok, percent_encode,
    };

    fn env() -> FeedbackEnv {
        FeedbackEnv {
            version: "v0.1.4".to_string(),
            commit: "abc1234".to_string(),
            platform: "Windows (x86_64)".to_string(),
            mode: "仓库模式".to_string(),
            gpu: "RTX 2060".to_string(),
        }
    }

    #[test]
    fn title_uses_first_non_empty_line_and_caps_length() {
        assert_eq!(
            build_issue_title(FeedbackCategory::Bug, "\n\n  打开仓库后闪退  \n更多细节"),
            "[缺陷] 打开仓库后闪退"
        );
        let long = "一".repeat(80);
        let title = build_issue_title(FeedbackCategory::Suggestion, &long);
        assert!(title.starts_with("[建议] "));
        assert!(title.ends_with('…'));
        assert_eq!(title.chars().count(), "[建议] ".chars().count() + 48 + 1);
    }

    #[test]
    fn body_contains_description_environment_and_screenshot_hint() {
        let body = build_issue_body(
            FeedbackCategory::Experience,
            "  字号太小，看不清  ",
            &env(),
            Some("feedback-123.png"),
        );
        assert!(body.contains("体验"));
        assert!(body.contains("字号太小，看不清"));
        assert!(body.contains("v0.1.4（commit `abc1234`）"));
        assert!(body.contains("Windows (x86_64)"));
        assert!(body.contains("仓库模式"));
        assert!(body.contains("RTX 2060"));
        assert!(body.contains("feedback-123.png"));
        assert!(body.contains("Ctrl+V"));

        let without_shot = build_issue_body(FeedbackCategory::Bug, "崩溃", &env(), None);
        assert!(!without_shot.contains("### 截图"));
        assert!(!without_shot.contains("Ctrl+V"));
    }

    #[test]
    fn issue_url_encodes_query_values() {
        let url = issue_url("[缺陷] 中文 & 空格", "第一行\n第二行 #1");
        assert!(
            url.starts_with("https://github.com/ty969975553/ai-diff-workbench/issues/new?title=")
        );
        assert!(url.contains(
            "title=%5B%E7%BC%BA%E9%99%B7%5D%20%E4%B8%AD%E6%96%87%20%26%20%E7%A9%BA%E6%A0%BC"
        ));
        assert!(
            url.contains("body=%E7%AC%AC%E4%B8%80%E8%A1%8C%0A%E7%AC%AC%E4%BA%8C%E8%A1%8C%20%231")
        );
        assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
        assert!(issue_url_length_ok(&url));
        let huge = "x".repeat(8000);
        assert!(!issue_url_length_ok(&issue_url("t", &huge)));
    }

    #[test]
    fn copy_text_combines_title_and_body() {
        assert_eq!(copy_text("标题", "正文"), "标题\n\n正文");
    }
}
