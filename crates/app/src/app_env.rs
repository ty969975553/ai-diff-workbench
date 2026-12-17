//! 启动环境解析：应用数据目录与人工身份（HumanIdentity）。
//!
//! - 数据目录：`--data-dir` → `--demo-review <dir>` 的 `<dir>\data` →
//!   `%LOCALAPPDATA%\ReviewWorkbench`（缺少环境变量时使用临时目录下的 `ReviewWorkbench`）。
//! - 人工身份：优先读取已知仓库的 `git config user.name`（命令行目录 / `--demo-review`
//!   无法在仓库生成前读取时回退），其次读取全局或当前目录的 `git config user.name`，
//!   最后回退 Windows 环境变量 `USERNAME`（仍缺失时为 `user`）。该名称用于批注作者、
//!   人工决策与审批审计。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::cli::{CliOptions, LaunchMode};

/// 解析后、供界面与后台任务使用的启动配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StartupConfig {
    /// 启动模式。
    pub launch: LaunchMode,
    /// 应用数据目录（SQLite、私有快照库、版本物化目录、日志）。
    pub data_dir: PathBuf,
    /// 人工身份名称。
    pub human_name: String,
}

/// 由命令行选项与环境变量构造启动配置（不在窗口出现前启动任何外部进程）。
///
/// 人工身份优先按 Git 配置解析，但 `git config` 解析被延迟到服务启动的后台任务里
/// （见 [`resolve_human_name_for_launch`]）；这里先用环境变量给出快速回退值，
/// 避免从资源管理器启动时窗口出现前同步拉起 `git.exe`（慢且会闪控制台窗口）。
pub(crate) fn startup_config(options: &CliOptions) -> StartupConfig {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let temp = std::env::temp_dir();
    let data_dir = crate::cli::resolve_data_dir(options, local.as_deref(), &temp);
    StartupConfig {
        launch: options.mode.clone(),
        data_dir,
        human_name: quick_human_name(),
    }
}

/// 不启动外部进程的快速人工名称回退（`USERNAME` → `user`）。
pub(crate) fn quick_human_name() -> String {
    choose_human_name(None, None, std::env::var("USERNAME").ok().as_deref())
}

/// 按启动模式涉及的仓库提示解析人工身份（后台线程调用，避免阻塞窗口启动）。
pub(crate) fn resolve_human_name_for_launch(launch: &LaunchMode) -> String {
    let repo_hint = match launch {
        LaunchMode::Repo(path) => Some(path.as_path()),
        LaunchMode::OpenFile { path, .. } => path.parent(),
        _ => None,
    };
    resolve_human_name(repo_hint)
}

/// 隐藏子进程控制台窗口（Windows GUI 子系统下避免闪黑框）。
pub(crate) fn hide_console_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

/// 解析人工身份名称。
///
/// 1. 若提供了仓库路径，读取该仓库的 `git config user.name`；
/// 2. 否则读取全局 / 当前目录的 `git config user.name`；
/// 3. 否则使用 Windows `USERNAME`；都缺失时回退 `user`。
pub(crate) fn resolve_human_name(repo_hint: Option<&Path>) -> String {
    let repo_name = repo_hint.and_then(git_user_name);
    let global_name = if repo_name.is_none() {
        std::env::current_dir()
            .ok()
            .and_then(|dir| git_user_name(&dir))
    } else {
        None
    };
    let username = std::env::var("USERNAME").ok();
    choose_human_name(repo_name, global_name, username.as_deref())
}

/// 纯选择逻辑：仓库配置 → 全局配置 → Windows 用户名 → `user`。
pub(crate) fn choose_human_name(
    repo_name: Option<String>,
    global_name: Option<String>,
    username: Option<&str>,
) -> String {
    let non_empty = |value: String| {
        let trimmed = value.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    };
    repo_name
        .and_then(non_empty)
        .or_else(|| global_name.and_then(non_empty))
        .or_else(|| {
            username
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "user".to_string())
}

/// 读取 `git config --get user.name`（在 `dir` 下执行；隐藏控制台窗口）。
fn git_user_name(dir: &Path) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(["config", "--get", "user.name"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    hide_console_window(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if name.is_empty() { None } else { Some(name) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_name_priority_and_fallbacks() {
        assert_eq!(
            choose_human_name(
                Some("  Repo User ".to_string()),
                Some("Global User".to_string()),
                Some("winuser")
            ),
            "Repo User"
        );
        assert_eq!(
            choose_human_name(None, Some("Global User".to_string()), Some("winuser")),
            "Global User"
        );
        assert_eq!(
            choose_human_name(Some("  ".to_string()), None, Some("winuser")),
            "winuser"
        );
        assert_eq!(choose_human_name(None, None, Some("  ")), "user");
        assert_eq!(choose_human_name(None, None, None), "user");
    }
}
