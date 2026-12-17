//! Windows 资源管理器 / Open With 集成（仅写当前用户 HKCU，无需管理员权限）。
//!
//! 注册的右键菜单：
//! - 文件：用 AI Code Review Workbench 阅读（`--read "%1"`）
//! - 文件：查看 Blame（`--blame "%1"`）
//! - 目录：在 AI Code Review Workbench 中打开仓库（`"%1"`）
//! - 目录空白处：在 AI Code Review Workbench 中打开仓库（`"%V"`）
//! - 应用程序：`Applications\review-workbench.exe`（资源管理器「打开方式」/ 其他文件管理器调用）
//!
//! 实现不依赖额外 crate，通过隐藏窗口的 `reg.exe` 操作注册表；RustyFiles 等读取
//! 系统 Shell 菜单或支持配置外部命令的文件管理器可直接复用这些入口，或配置命令
//! `review-workbench.exe --read "%1"` / `review-workbench.exe --blame "%1"`。

use std::path::Path;
use std::process::{Command, Stdio};

/// 文件右键：在阅读视图打开。
const KEY_READ: &str = r"HKCU\Software\Classes\*\shell\ReviewWorkbenchRead";
/// 文件右键：在 Blame 视图打开。
const KEY_BLAME: &str = r"HKCU\Software\Classes\*\shell\ReviewWorkbenchBlame";
/// 目录右键：打开仓库。
const KEY_DIR: &str = r"HKCU\Software\Classes\Directory\shell\ReviewWorkbenchOpenRepo";
/// 目录空白处右键：打开仓库。
const KEY_DIR_BG: &str =
    r"HKCU\Software\Classes\Directory\Background\shell\ReviewWorkbenchOpenRepo";
/// 「打开方式」应用注册。
const KEY_APP: &str = r"HKCU\Software\Classes\Applications\review-workbench.exe";

/// 一条待写入的注册表值。
#[derive(Debug, Clone, PartialEq, Eq)]
struct RegWrite {
    key: String,
    name: Option<&'static str>,
    value: String,
}

/// 生成安装时写入的全部注册表值（纯函数，便于单测）。
fn install_plan(exe: &str) -> Vec<RegWrite> {
    let exe_arg = format!("\"{exe}\"");
    let icon = format!("\"{exe}\",0");
    let mut plan = Vec::new();
    let mut push = |key: &str, name: Option<&'static str>, value: String| {
        plan.push(RegWrite {
            key: key.to_string(),
            name,
            value,
        });
    };
    push(
        KEY_READ,
        None,
        "用 AI Code Review Workbench 阅读".to_string(),
    );
    push(KEY_READ, Some("Icon"), icon.clone());
    push(
        &format!("{KEY_READ}\\command"),
        None,
        format!("{exe_arg} --read \"%1\""),
    );
    push(
        KEY_BLAME,
        None,
        "查看 Blame（AI Code Review Workbench）".to_string(),
    );
    push(KEY_BLAME, Some("Icon"), icon.clone());
    push(
        &format!("{KEY_BLAME}\\command"),
        None,
        format!("{exe_arg} --blame \"%1\""),
    );
    push(
        KEY_DIR,
        None,
        "在 AI Code Review Workbench 中打开仓库".to_string(),
    );
    push(KEY_DIR, Some("Icon"), icon.clone());
    push(
        &format!("{KEY_DIR}\\command"),
        None,
        format!("{exe_arg} \"%1\""),
    );
    push(
        KEY_DIR_BG,
        None,
        "在 AI Code Review Workbench 中打开仓库".to_string(),
    );
    push(KEY_DIR_BG, Some("Icon"), icon.clone());
    push(
        &format!("{KEY_DIR_BG}\\command"),
        None,
        format!("{exe_arg} \"%V\""),
    );
    push(KEY_APP, None, "AI Code Review Workbench".to_string());
    push(
        KEY_APP,
        Some("FriendlyAppName"),
        "AI Code Review Workbench".to_string(),
    );
    push(KEY_APP, Some("DefaultIcon"), icon);
    push(
        &format!("{KEY_APP}\\shell\\open\\command"),
        None,
        format!("{exe_arg} --read \"%1\""),
    );
    plan
}

/// 卸载时删除的注册表根键。
fn remove_keys() -> [&'static str; 5] {
    [KEY_READ, KEY_BLAME, KEY_DIR, KEY_DIR_BG, KEY_APP]
}

/// 运行 `reg.exe`（隐藏控制台窗口）。
fn run_reg(args: &[&str]) -> Result<(), String> {
    let mut command = Command::new("reg");
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("无法启动 reg.exe：{error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(format!("reg.exe 退出码 {:?}", output.status.code()))
        } else {
            Err(stderr)
        }
    }
}

/// 查询某个注册表键是否存在。
fn key_exists(key: &str) -> bool {
    run_reg(&["query", key]).is_ok()
}

/// 资源管理器右键菜单是否已注册（检查文件阅读与目录两个入口）。
pub(crate) fn is_installed() -> bool {
    key_exists(KEY_READ) && key_exists(KEY_DIR)
}

/// 注册资源管理器右键菜单与「打开方式」应用项；`exe` 通常是当前可执行文件路径。
pub(crate) fn install(exe: &Path) -> Result<(), String> {
    let exe = exe.to_string_lossy();
    for entry in install_plan(&exe) {
        let mut args: Vec<&str> = vec!["add", &entry.key];
        if let Some(name) = entry.name {
            args.push("/v");
            args.push(name);
        } else {
            args.push("/ve");
        }
        args.extend(["/t", "REG_SZ", "/d", &entry.value, "/f"]);
        run_reg(&args)?;
    }
    Ok(())
}

/// 移除资源管理器右键菜单与「打开方式」应用项（键不存在时忽略）。
pub(crate) fn remove() -> Result<(), String> {
    for key in remove_keys() {
        if key_exists(key) {
            run_reg(&["delete", key, "/f"])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_plan_contains_expected_verbs_and_quoted_commands() {
        let plan = install_plan(r"C:\Program Files\Review Workbench\review-workbench.exe");
        let find = |key: &str, name: Option<&str>| {
            plan.iter()
                .find(|entry| entry.key == key && entry.name == name)
                .map(|entry| entry.value.as_str())
                .unwrap_or_else(|| panic!("missing registry entry {key} {name:?}"))
        };
        assert_eq!(
            find(&format!("{KEY_READ}\\command"), None),
            "\"C:\\Program Files\\Review Workbench\\review-workbench.exe\" --read \"%1\""
        );
        assert_eq!(
            find(&format!("{KEY_BLAME}\\command"), None),
            "\"C:\\Program Files\\Review Workbench\\review-workbench.exe\" --blame \"%1\""
        );
        assert_eq!(
            find(&format!("{KEY_DIR}\\command"), None),
            "\"C:\\Program Files\\Review Workbench\\review-workbench.exe\" \"%1\""
        );
        assert_eq!(
            find(&format!("{KEY_DIR_BG}\\command"), None),
            "\"C:\\Program Files\\Review Workbench\\review-workbench.exe\" \"%V\""
        );
        assert_eq!(
            find(&format!("{KEY_APP}\\shell\\open\\command"), None),
            "\"C:\\Program Files\\Review Workbench\\review-workbench.exe\" --read \"%1\""
        );
        assert_eq!(
            find(KEY_APP, Some("FriendlyAppName")),
            "AI Code Review Workbench"
        );
        assert_eq!(find(KEY_READ, None), "用 AI Code Review Workbench 阅读");
    }

    #[test]
    fn install_and_remove_cover_same_five_roots() {
        let plan = install_plan("C:\\app\\review-workbench.exe");
        let roots = remove_keys();
        for root in roots {
            assert!(
                plan.iter()
                    .any(|entry| entry.key == root || entry.key.starts_with(&format!("{root}\\"))),
                "plan does not touch {root}"
            );
        }
    }
}
