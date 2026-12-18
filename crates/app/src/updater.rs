//! GitHub 自动更新：检查最新 Release、下载新版 EXE、生成并启动自替换脚本。
//!
//! - 检查：`GET https://api.github.com/repos/<owner>/<repo>/releases/latest`，按 `tag_name`
//!   与当前 `CARGO_PKG_VERSION` 做数字版本比较；
//! - 下载：取 Release 中的 `review-workbench.exe`（或唯一 `.exe` 资产），校验 PE 魔数
//!   `MZ` 与资产大小后保存到 `<data-dir>/update/`；
//! - 安装：生成 PowerShell 等待脚本，等待当前进程退出后把新 EXE 覆盖到当前可执行文件位置
//!   并重启应用；
//! - 启动检查状态（上次检查日期）保存在 `<data-dir>/update-state.json`，用于「每日首次
//!   启动检查一次」。
//!
//! 本模块不依赖 GPUI：网络函数是同步阻塞的，必须在后台任务中调用；纯解析 / 比较 / 日期
//! 逻辑有单元测试覆盖。

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// 最新 Release 查询地址（GitHub REST API，未认证限流 60 次/小时/IP）。
pub(crate) const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/ty969975553/ai-diff-workbench/releases/latest";
/// 最新 Release 网页地址（API 限流时的回退：302 跳转到 `/releases/tag/<tag>`）。
pub(crate) const LATEST_RELEASE_WEB: &str =
    "https://github.com/ty969975553/ai-diff-workbench/releases/latest";
/// Release 资产下载地址前缀（`<prefix>/<tag>/review-workbench.exe`）。
pub(crate) const RELEASES_DOWNLOAD_BASE: &str =
    "https://github.com/ty969975553/ai-diff-workbench/releases/download";
/// Release 页面地址前缀。
pub(crate) const RELEASES_TAG_BASE: &str =
    "https://github.com/ty969975553/ai-diff-workbench/releases/tag";
/// 当前程序版本。
pub(crate) const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 更新下载目录（位于数据目录下）。
pub(crate) const UPDATE_DIR_NAME: &str = "update";
/// 更新检查状态文件名（位于数据目录下）。
pub(crate) const UPDATE_STATE_FILE_NAME: &str = "update-state.json";
/// 默认下载资产名。
const DEFAULT_ASSET_NAME: &str = "review-workbench.exe";
/// 检查更新的连接 / 请求超时。
const CHECK_TIMEOUT_SECS: u64 = 15;
/// 下载更新的整体请求超时。
const DOWNLOAD_TIMEOUT_SECS: u64 = 600;

/// 数字版本号（忽略前导 `v` / `V`、预发布与构建元数据；缺失段补 0）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    parts: Vec<u64>,
}

impl Version {
    /// 解析版本文本（例如 `v0.1.0`、`0.2`、`1.2.3-beta+build`）。
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let trimmed = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed).trim();
        if core.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        for segment in core.split('.') {
            let digits: String = segment
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect();
            if digits.is_empty() {
                return None;
            }
            parts.push(digits.parse::<u64>().ok()?);
        }
        while parts.len() < 3 {
            parts.push(0);
        }
        Some(Self { parts })
    }

    /// 规范显示文本（`major.minor.patch`）。
    pub(crate) fn display(&self) -> String {
        self.parts
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }

    /// 与另一版本比较（逐段比较，缺失段视为 0）。
    pub(crate) fn cmp_version(&self, other: &Self) -> std::cmp::Ordering {
        let len = self.parts.len().max(other.parts.len());
        for index in 0..len {
            let left = self.parts.get(index).copied().unwrap_or(0);
            let right = other.parts.get(index).copied().unwrap_or(0);
            match left.cmp(&right) {
                std::cmp::Ordering::Equal => {}
                ordering => return ordering,
            }
        }
        std::cmp::Ordering::Equal
    }

    /// 远端版本是否比当前版本更新。
    pub(crate) fn is_newer_than(&self, current: &Self) -> bool {
        self.cmp_version(current) == std::cmp::Ordering::Greater
    }
}

/// Release 中可下载的 EXE 资产。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseAsset {
    /// 资产文件名（例如 `review-workbench.exe`）。
    pub(crate) name: String,
    /// 下载地址。
    pub(crate) download_url: String,
    /// 资产字节数（未知时为 0）。
    pub(crate) size: u64,
}

/// 从 GitHub API 解析出的最新 Release 信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseInfo {
    /// 标签名（例如 `v0.1.0`）。
    pub(crate) tag: String,
    /// 解析后的版本号。
    pub(crate) version: Version,
    /// 匹配到的 EXE 资产；Release 未附带 EXE 时为 `None`。
    pub(crate) asset: Option<ReleaseAsset>,
    /// Release 页面地址（日志 / 提示用）。
    pub(crate) html_url: Option<String>,
    /// Release 说明（GitHub 自动生成的版本差异文案，Markdown）。
    pub(crate) body: Option<String>,
}

impl ReleaseInfo {
    /// 下载文件的建议名称。
    pub(crate) fn download_file_name(&self) -> String {
        format!(
            "review-workbench-{}.exe",
            sanitize_file_component(&self.tag)
        )
    }
}

/// 解析 GitHub `releases/latest` 返回的 JSON。
pub(crate) fn parse_latest_release(json_text: &str) -> Result<ReleaseInfo, String> {
    let value: Value = serde_json::from_str(json_text)
        .map_err(|error| format!("Release 信息不是合法 JSON：{error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "Release 信息根节点不是对象".to_string())?;
    let tag = object
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .ok_or_else(|| "Release 信息缺少 tag_name".to_string())?
        .to_string();
    let version =
        Version::parse(&tag).ok_or_else(|| format!("无法解析 Release 标签版本号：{tag}"))?;
    let html_url = object
        .get("html_url")
        .and_then(Value::as_str)
        .map(str::to_string);
    let body = object
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|body| !body.is_empty())
        .map(str::to_string);

    let mut exact: Option<ReleaseAsset> = None;
    let mut first_exe: Option<ReleaseAsset> = None;
    if let Some(assets) = object.get("assets").and_then(Value::as_array) {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(download_url) = asset.get("browser_download_url").and_then(Value::as_str)
            else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".exe") {
                continue;
            }
            let parsed = ReleaseAsset {
                name: name.to_string(),
                download_url: download_url.to_string(),
                size: asset.get("size").and_then(Value::as_u64).unwrap_or(0),
            };
            if name.eq_ignore_ascii_case(DEFAULT_ASSET_NAME) {
                exact = Some(parsed);
                break;
            }
            if first_exe.is_none() {
                first_exe = Some(parsed);
            }
        }
    }
    let asset = exact.or(first_exe);
    Ok(ReleaseInfo {
        tag,
        version,
        asset,
        html_url,
        body,
    })
}

/// 判断 Release 是否比当前版本更新。
pub(crate) fn is_release_newer(release: &ReleaseInfo, current: &Version) -> bool {
    release.version.is_newer_than(current)
}

/// 当前编译版本对应的 [`Version`]。
pub(crate) fn current_version() -> Version {
    Version::parse(CURRENT_VERSION).unwrap_or(Version {
        parts: vec![0, 0, 0],
    })
}

fn build_client(timeout_secs: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(format!("review-workbench/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|error| format!("创建 HTTP 客户端失败：{error}"))
}

/// 同步查询 GitHub 最新 Release（阻塞，需在后台任务中调用）。
///
/// 优先走 `github.com/.../releases/latest` 的 302 重定向解析最新标签，再按固定规则
/// 拼出 EXE 下载地址（不消耗 GitHub REST API 配额）；网页接口失败时才回退到 REST API。
pub(crate) fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    match fetch_latest_release_web() {
        Ok(release) => Ok(release),
        Err(web_error) => match fetch_latest_release_api() {
            Ok(release) => {
                tracing::info!(
                    target: "workbench",
                    "web releases/latest unavailable ({web_error}); fell back to REST API: {}",
                    release.tag
                );
                Ok(release)
            }
            Err(api_error) => Err(format!(
                "网页接口失败：{web_error}；REST API 回退也失败：{api_error}"
            )),
        },
    }
}

/// 按标签查询 Release 说明（仅供发现新版本时展示差异文案，失败时静默返回 `None`）。
pub(crate) fn fetch_release_notes(tag: &str) -> Option<String> {
    let client = build_client(CHECK_TIMEOUT_SECS).ok()?;
    let url =
        format!("https://api.github.com/repos/ty969975553/ai-diff-workbench/releases/tags/{tag}");
    let response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let text = response.text().ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|body| !body.is_empty())
        .map(str::to_string)
}

fn fetch_latest_release_api() -> Result<ReleaseInfo, String> {
    let client = build_client(CHECK_TIMEOUT_SECS)?;
    let response = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .map_err(|error| format!("请求 GitHub Release 失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        let remaining = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        if status.as_u16() == 403 && remaining == "0" {
            return Err(
                "GitHub API 返回 HTTP 403：未认证请求触发限流（60 次/小时/IP）".to_string(),
            );
        }
        if status.as_u16() == 404 {
            return Err(
                "GitHub Release 接口返回 404：仓库可能为私有或尚未发布任何 Release（自动更新需要公开仓库且至少发布一个 Release）"
                    .to_string(),
            );
        }
        return Err(format!("GitHub Release 接口返回 HTTP {status}"));
    }
    let text = response
        .text()
        .map_err(|error| format!("读取 Release 响应失败：{error}"))?;
    parse_latest_release(&text)
}

/// API 不可用时的网页回退：`GET releases/latest` 不跟随重定向，从 `Location` 读取标签名。
fn fetch_latest_release_web() -> Result<ReleaseInfo, String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(format!("review-workbench/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(CHECK_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("创建 HTTP 客户端失败：{error}"))?;
    let response = client
        .get(LATEST_RELEASE_WEB)
        .send()
        .map_err(|error| format!("请求 GitHub releases/latest 失败：{error}"))?;
    let status = response.status();
    if status.is_success() {
        return Err("GitHub releases/latest 未返回重定向（可能尚未发布任何 Release）".to_string());
    }
    if !status.is_redirection() {
        return Err(format!("GitHub 网页 Release 接口返回 HTTP {status}"));
    }
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| "GitHub releases/latest 重定向缺少 Location".to_string())?;
    let tag = parse_tag_from_release_location(location)
        .ok_or_else(|| format!("GitHub releases/latest 重定向未指向 Release 标签：{location}"))?;
    let version =
        Version::parse(&tag).ok_or_else(|| format!("无法解析 Release 标签版本号：{tag}"))?;
    let asset = ReleaseAsset {
        name: DEFAULT_ASSET_NAME.to_string(),
        download_url: format!("{RELEASES_DOWNLOAD_BASE}/{tag}/{DEFAULT_ASSET_NAME}"),
        size: 0,
    };
    Ok(ReleaseInfo {
        tag: tag.clone(),
        version,
        asset: Some(asset),
        html_url: Some(format!("{RELEASES_TAG_BASE}/{tag}")),
        body: None,
    })
}

/// 从 `Location: https://github.com/<owner>/<repo>/releases/tag/<tag>?...` 提取标签名。
pub(crate) fn parse_tag_from_release_location(location: &str) -> Option<String> {
    let path = location.split(['?', '#']).next()?;
    let marker = "/releases/tag/";
    let index = path.find(marker)?;
    let tag = &path[index + marker.len()..];
    let tag = tag.trim_matches('/');
    if tag.is_empty() || tag.contains('/') {
        return None;
    }
    Some(tag.to_string())
}

/// 下载 Release 中的 EXE 到 `<data-dir>/update/`，校验 PE 魔数后返回本地路径。
///
/// 阻塞函数，需在后台任务中调用。
pub(crate) fn download_update(release: &ReleaseInfo, data_dir: &Path) -> Result<PathBuf, String> {
    let asset = release
        .asset
        .as_ref()
        .ok_or_else(|| format!("Release {} 没有附带可下载的 EXE", release.tag))?;
    let update_dir = data_dir.join(UPDATE_DIR_NAME);
    fs::create_dir_all(&update_dir)
        .map_err(|error| format!("无法创建更新目录 {}：{error}", update_dir.display()))?;
    let target = update_dir.join(release.download_file_name());
    let temp = update_dir.join(format!("{}.download", release.download_file_name()));

    if let Ok(metadata) = fs::metadata(&target)
        && metadata.is_file()
        && metadata.len() > 0
        && (asset.size == 0 || metadata.len() == asset.size)
        && is_pe_executable(&target)
    {
        return Ok(target);
    }

    let client = build_client(DOWNLOAD_TIMEOUT_SECS)?;
    let mut response = client
        .get(&asset.download_url)
        .send()
        .map_err(|error| format!("下载更新失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("下载更新失败：HTTP {status}"));
    }
    let mut file = fs::File::create(&temp)
        .map_err(|error| format!("无法创建临时文件 {}：{error}", temp.display()))?;
    let mut buffer = [0u8; 64 * 1024];
    let mut written: u64 = 0;
    loop {
        let read = response
            .read(&mut buffer)
            .map_err(|error| format!("下载更新中断：{error}"))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .map_err(|error| format!("写入更新文件失败：{error}"))?;
        written = written.saturating_add(read as u64);
    }
    drop(file);

    if written == 0 {
        let _ = fs::remove_file(&temp);
        return Err("下载的更新文件为空".to_string());
    }
    if asset.size > 0 && written != asset.size {
        let _ = fs::remove_file(&temp);
        return Err(format!(
            "下载文件大小不符：期望 {} 字节，实际 {} 字节",
            asset.size, written
        ));
    }
    if !is_pe_executable(&temp) {
        let _ = fs::remove_file(&temp);
        return Err("下载的文件不是有效的 Windows 可执行文件（缺少 MZ 头）".to_string());
    }
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    fs::rename(&temp, &target).map_err(|error| format!("保存更新文件失败：{error}"))?;
    Ok(target)
}

/// 检查文件头是否为 PE 可执行文件（`MZ` 魔数）。
pub(crate) fn is_pe_executable(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    bytes.len() >= 2 && bytes[0] == b'M' && bytes[1] == b'Z'
}

/// 把当前可执行文件所在路径替换为新建的 `review-workbench-…-writetest` 文件并删除。
///
/// 用于在真正重启替换前确认当前 EXE 所在目录可写（例如安装在 Program Files 时会失败）。
pub(crate) fn check_install_dir_writable(target_exe: &Path) -> Result<(), String> {
    let parent = target_exe
        .parent()
        .ok_or_else(|| format!("无法确定程序所在目录：{}", target_exe.display()))?;
    let probe = parent.join(format!(".rw-update-probe-{}.tmp", std::process::id()));
    fs::write(&probe, b"probe")
        .map_err(|error| format!("程序所在目录不可写（{}）：{error}", parent.display()))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// PowerShell 单引号字符串转义。
fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// 生成等待当前进程退出并替换 EXE 的 PowerShell 脚本内容。
///
/// 脚本流程：等待 `pid` 退出 → 备份并覆盖目标 EXE → 启动新版本 → 清理备份与脚本自身。
pub(crate) fn install_script_contents(pid: u32, new_exe: &Path, target_exe: &Path) -> String {
    let target = ps_quote(&target_exe.to_string_lossy());
    let new_path = ps_quote(&new_exe.to_string_lossy());
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$target = {target}
$new = {new_path}
for ($i = 0; $i -lt 900; $i++) {{
    if (-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 200
}}
Start-Sleep -Milliseconds 400
$backup = "$target.old"
if (Test-Path -LiteralPath $backup) {{ Remove-Item -LiteralPath $backup -Force }}
if (Test-Path -LiteralPath $target) {{ Move-Item -LiteralPath $target -Destination $backup -Force }}
Copy-Item -LiteralPath $new -Destination $target -Force
if (Test-Path -LiteralPath $target) {{
    Start-Process -FilePath $target -WorkingDirectory (Split-Path -Parent $target)
    Remove-Item -LiteralPath $backup -Force
}}
Remove-Item -LiteralPath $new -Force
Remove-Item -LiteralPath $PSCommandPath -Force
"#
    )
}

/// 把安装脚本写入 `<data-dir>/update/`，返回脚本路径。
pub(crate) fn write_install_script(
    data_dir: &Path,
    pid: u32,
    new_exe: &Path,
    target_exe: &Path,
) -> Result<PathBuf, String> {
    let update_dir = data_dir.join(UPDATE_DIR_NAME);
    fs::create_dir_all(&update_dir)
        .map_err(|error| format!("无法创建更新目录 {}：{error}", update_dir.display()))?;
    let script_path = update_dir.join("install-update.ps1");
    fs::write(
        &script_path,
        install_script_contents(pid, new_exe, target_exe),
    )
    .map_err(|error| format!("写入更新脚本失败：{error}"))?;
    Ok(script_path)
}

/// 启动隐藏的 PowerShell 安装脚本（调用后应尽快退出当前进程）。
pub(crate) fn spawn_install_script(script: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new("powershell.exe");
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
        .arg(script)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::app_env::hide_console_window(&mut command);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("启动更新脚本失败：{error}"))
}

/// 每日检查状态（`<data-dir>/update-state.json`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UpdateCheckState {
    /// 上次检查的 UTC 日期（`YYYY-MM-DD`）。
    pub(crate) last_check_date: Option<String>,
}

impl UpdateCheckState {
    /// 从数据目录读取；文件缺失或损坏时返回默认状态。
    pub(crate) fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(UPDATE_STATE_FILE_NAME);
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let last_check_date = value
            .get("last_check_date")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|date| !date.is_empty())
            .map(str::to_string);
        Self { last_check_date }
    }

    /// 写回数据目录（临时文件 + 重命名）。
    pub(crate) fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join(UPDATE_STATE_FILE_NAME);
        let temp = data_dir.join(format!("{UPDATE_STATE_FILE_NAME}.tmp"));
        let value = json!({
            "last_check_date": self.last_check_date,
        });
        fs::write(
            &temp,
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into()),
        )?;
        fs::rename(&temp, &path)
    }

    /// 今天是否尚未检查过（`today` 为 `YYYY-MM-DD`）。
    pub(crate) fn needs_daily_check(&self, today: &str) -> bool {
        self.last_check_date.as_deref() != Some(today)
    }
}

/// 把 unix 秒转换为 UTC 日期（Howard Hinnant 的 civil_from_days 算法）。
pub(crate) fn utc_date_from_unix_seconds(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// 当前 UTC 日期（`YYYY-MM-DD`）。
pub(crate) fn today_utc_date() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    utc_date_from_unix_seconds(seconds)
}

/// 把标签等文本转换为安全的文件名片段。
fn sanitize_file_component(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(48)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing_and_comparison() {
        let a = Version::parse("v0.1.0").expect("parse");
        assert_eq!(a.display(), "0.1.0");
        let b = Version::parse("0.10.0").expect("parse");
        assert!(b.is_newer_than(&a));
        assert!(!a.is_newer_than(&b));
        assert!(!a.is_newer_than(&a));
        let prerelease = Version::parse("v1.2.3-beta+abc").expect("parse");
        assert_eq!(prerelease.display(), "1.2.3");
        assert!(Version::parse("0.2").expect("parse").is_newer_than(&a));
        assert!(Version::parse("not-a-version").is_none());
    }

    #[test]
    fn parse_latest_release_picks_exe_asset() {
        let json_text = r##"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/ty969975553/ai-diff-workbench/releases/tag/v0.2.0",
            "body": "What's Changed\n* fix: demo",
            "assets": [
                {"name": "notes.txt", "browser_download_url": "https://example.com/notes.txt", "size": 10},
                {"name": "review-workbench.exe", "browser_download_url": "https://example.com/review-workbench.exe", "size": 12345}
            ]
        }"##;
        let release = parse_latest_release(json_text).expect("parse");
        assert_eq!(release.tag, "v0.2.0");
        assert_eq!(release.version.display(), "0.2.0");
        assert!(
            release
                .body
                .as_deref()
                .is_some_and(|body| body.contains("What's Changed"))
        );
        assert!(is_release_newer(&release, &current_version()));
        assert_eq!(release.download_file_name(), "review-workbench-v0.2.0.exe");
        let asset = release.asset.expect("asset");
        assert_eq!(asset.name, "review-workbench.exe");
        assert_eq!(
            asset.download_url,
            "https://example.com/review-workbench.exe"
        );
        assert_eq!(asset.size, 12345);
    }

    #[test]
    fn parse_latest_release_without_exe_asset() {
        let json_text = r#"{"tag_name":"v0.1.0","assets":[{"name":"a.zip","browser_download_url":"u","size":1}]}"#;
        let release = parse_latest_release(json_text).expect("parse");
        assert!(release.asset.is_none());
    }

    #[test]
    fn parse_latest_release_rejects_bad_payloads() {
        assert!(parse_latest_release("not json").is_err());
        assert!(parse_latest_release("[]").is_err());
        assert!(parse_latest_release(r#"{"assets":[]}"#).is_err());
    }

    #[test]
    fn date_conversion_matches_known_dates() {
        assert_eq!(utc_date_from_unix_seconds(0), "1970-01-01");
        assert_eq!(utc_date_from_unix_seconds(1_704_067_200), "2024-01-01");
        assert_eq!(utc_date_from_unix_seconds(1_735_689_600), "2025-01-01");
    }

    #[test]
    fn daily_check_state_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = UpdateCheckState::load(dir.path());
        assert!(state.needs_daily_check("2026-12-18"));
        let mut state = state;
        state.last_check_date = Some("2026-12-18".to_string());
        state.save(dir.path()).expect("save");
        let loaded = UpdateCheckState::load(dir.path());
        assert!(!loaded.needs_daily_check("2026-12-18"));
        assert!(loaded.needs_daily_check("2026-12-19"));
    }

    #[test]
    fn install_script_waits_for_pid_and_quotes_paths() {
        let script = install_script_contents(
            4242,
            Path::new(r"C:\tmp\new's.exe"),
            Path::new(r"C:\Program Files\App\review-workbench.exe"),
        );
        assert!(script.contains("Get-Process -Id 4242"));
        assert!(script.contains(r"'C:\Program Files\App\review-workbench.exe'"));
        assert!(script.contains(r"'C:\tmp\new''s.exe'"));
        assert!(script.contains("Copy-Item"));
        assert!(script.contains("Start-Process"));
    }

    #[test]
    fn pe_magic_detection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let good = dir.path().join("good.exe");
        let bad = dir.path().join("bad.exe");
        fs::write(&good, b"MZ\x90\x00rest").expect("write");
        fs::write(&bad, b"<!DOCTYPE html>").expect("write");
        assert!(is_pe_executable(&good));
        assert!(!is_pe_executable(&bad));
        assert!(!is_pe_executable(&dir.path().join("missing.exe")));
    }

    #[test]
    fn parse_latest_tag_from_web_redirect_location() {
        assert_eq!(
            parse_tag_from_release_location(
                "https://github.com/ty969975553/ai-diff-workbench/releases/tag/v0.1.2"
            ),
            Some("v0.1.2".to_string())
        );
        assert_eq!(
            parse_tag_from_release_location(
                "/ty969975553/ai-diff-workbench/releases/tag/v0.1.3?x=1"
            ),
            Some("v0.1.3".to_string())
        );
        assert_eq!(
            parse_tag_from_release_location(
                "https://github.com/ty969975553/ai-diff-workbench/releases"
            ),
            None
        );
    }
}
