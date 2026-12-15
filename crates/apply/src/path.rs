//! 工作区相对路径的校验与大小写碰撞检测（Windows 语义）。

/// Windows 保留设备名（不区分大小写，带扩展名同样保留，例如 `CON.txt`）。
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 单个路径组件的最大 UTF-16 长度（NTFS 限制 255）。
const MAX_COMPONENT_CHARS: usize = 255;

/// 校验工作区相对路径，返回 `Err(原因)` 表示非法。
///
/// 规则：
/// - 必须非空，使用 `/` 或 `\` 分隔，且不能有空组件（首尾分隔符、重复分隔符）。
/// - 拒绝绝对路径、盘符前缀、`.` / `..` 组件。
/// - 拒绝 `.git` 组件（从不触碰用户 Git 元数据）。
/// - 每个组件拒绝 `:`（ADS 数据流）、`< > " | ? *`、控制字符、尾随点或空格、
///   Windows 保留设备名（`CON`、`PRN`、`AUX`、`NUL`、`COM1`–`COM9`、`LPT1`–`LPT9`）
///   以及超过 255 个字符的组件。
pub(crate) fn validate_rel_path(rel_path: &str) -> Result<(), String> {
    if rel_path.is_empty() {
        return Err("empty path".to_owned());
    }
    let mut components = Vec::new();
    let mut current = String::new();
    for ch in rel_path.chars() {
        if ch == '/' || ch == '\\' {
            components.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    components.push(current);
    for component in &components {
        validate_component(component)?;
    }
    Ok(())
}

/// 校验单个路径组件。
fn validate_component(component: &str) -> Result<(), String> {
    if component.is_empty() {
        return Err("empty path component".to_owned());
    }
    if component == "." || component == ".." {
        return Err(format!(
            "path traversal component `{component}` is not allowed"
        ));
    }
    if component.eq_ignore_ascii_case(".git") {
        return Err("refuses to touch .git metadata".to_owned());
    }
    if component.chars().count() > MAX_COMPONENT_CHARS {
        return Err("path component exceeds 255 characters".to_owned());
    }
    if component.contains(':') {
        return Err(format!(
            "`{component}` contains `:` (drive prefix or ADS stream)"
        ));
    }
    if let Some(bad) = component
        .chars()
        .find(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || (*c as u32) < 0x20)
    {
        return Err(format!(
            "`{component}` contains illegal character U+{:04X}",
            bad as u32
        ));
    }
    if component.ends_with('.') || component.ends_with(' ') {
        return Err(format!("`{component}` ends with a dot or space"));
    }
    if is_reserved_device_name(component) {
        return Err(format!("`{component}` is a reserved Windows device name"));
    }
    Ok(())
}

/// 判断组件是否为 Windows 保留设备名（取第一个 `.` 之前的部分，忽略大小写）。
fn is_reserved_device_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// 用于大小写不敏感碰撞比较的规范化键：统一分隔符并转小写。
pub(crate) fn collision_key(rel_path: &str) -> String {
    rel_path.replace('\\', "/").to_lowercase()
}

/// 返回路径中所有前缀目录键（统一 `/` 分隔、小写），用于检测文件 / 目录前缀冲突。
pub(crate) fn prefix_keys(key: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in key.char_indices() {
        if ch == '/' && idx > start {
            out.push(&key[..idx]);
            start = idx + 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_relative_paths() {
        assert!(validate_rel_path("a.txt").is_ok());
        assert!(validate_rel_path("dir/sub/file.rs").is_ok());
        assert!(validate_rel_path("中文/文件.txt").is_ok());
        assert!(validate_rel_path("a\\b\\c.txt").is_ok());
    }

    #[test]
    fn rejects_windows_unsafe_paths() {
        for bad in [
            "",
            "/abs.txt",
            "\\abs.txt",
            "C:/drive.txt",
            "../up.txt",
            "a/../b.txt",
            "a//b.txt",
            "dir/",
            "./a.txt",
            "a/con.txt",
            "NUL",
            "com1",
            "LPT9.log",
            "trail.",
            "trail ",
            "stream:ads",
            "bad<char",
            ".git/config",
            ".GIT/HEAD",
        ] {
            assert!(validate_rel_path(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn collision_key_normalizes_separators_and_case() {
        assert_eq!(
            collision_key("Dir\\File.TXT"),
            collision_key("dir/file.txt")
        );
        assert_eq!(prefix_keys("dir/sub/file.txt"), vec!["dir", "dir/sub"]);
    }
}
