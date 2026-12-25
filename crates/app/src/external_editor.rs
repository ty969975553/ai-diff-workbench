//! 外部编辑器（VS Code）跳转集成。
//!
//! 通过 VS Code 注册的 `vscode://file/<绝对路径>:<行号>` 协议链接打开文件并定位到行，
//! 不依赖 `code` 命令是否在 PATH 中。纯构造逻辑可单元测试，实际启动只发起请求、不等待。

use std::path::Path;
use std::process::{Command, Stdio};

/// 构造 VS Code 协议链接：`vscode://file/<正斜杠绝对路径>:<行号>`。
///
/// 例如 `vscode://file/C:/code/my%20repo/src/a.cpp:1257`。
pub(crate) fn vscode_file_uri(path: &Path, line: u32) -> String {
    let slash = path.to_string_lossy().replace('\\', "/");
    let normalized = if slash.starts_with('/') {
        slash
    } else {
        format!("/{slash}")
    };
    format!("vscode://file{}:{}", percent_encode(&normalized), line)
}

/// 构造 `code --goto` 的定位参数：`<绝对路径>:<行号>`。
#[allow(dead_code)]
pub(crate) fn goto_argument(path: &Path, line: u32) -> String {
    format!("{}:{line}", path.display())
}

/// 对 URI 路径做最小百分号编码：保留 ASCII 字母数字与 `-_.~/:`，其余按 UTF-8 字节编码。
fn percent_encode(input: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = char::from(*byte);
        let keep = byte.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~' | '/' | ':');
        if keep {
            out.push(ch);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 在 VS Code 中打开文件并定位到行；返回实际使用的 URI。
///
/// 仅发起请求，不等待编辑器退出；调用方负责更新状态栏与日志。
pub(crate) fn open_in_vscode(path: &Path, line: u32) -> Result<String, String> {
    let uri = vscode_file_uri(path, line);
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd.exe");
        command
            .args(["/C", "start", "", &uri])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::app_env::hide_console_window(&mut command);
        command
            .spawn()
            .map(|_| uri)
            .map_err(|error| format!("无法调用系统协议处理器：{error}"))
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        Command::new(opener)
            .arg(&uri)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| uri)
            .map_err(|error| format!("无法启动 {opener}：{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::{goto_argument, percent_encode, vscode_file_uri};
    use std::path::Path;

    #[test]
    fn vscode_uri_encodes_spaces_and_uses_forward_slashes() {
        let uri = vscode_file_uri(
            Path::new(r"C:\code\ai-diff-workbench\crates\my lib\src\a b.cpp"),
            42,
        );
        assert_eq!(
            uri,
            "vscode://file/C:/code/ai-diff-workbench/crates/my%20lib/src/a%20b.cpp:42"
        );
    }

    #[test]
    fn vscode_uri_encodes_non_ascii_and_hash() {
        assert_eq!(
            vscode_file_uri(Path::new(r"D:\项目\a#1.rs"), 7),
            "vscode://file/D:/%E9%A1%B9%E7%9B%AE/a%231.rs:7"
        );
    }

    #[test]
    fn goto_argument_keeps_platform_path() {
        let arg = goto_argument(Path::new(r"C:\repo\src\x.cpp"), 1257);
        assert_eq!(arg, r"C:\repo\src\x.cpp:1257");
    }

    #[test]
    fn percent_encode_keeps_unreserved_and_colon() {
        assert_eq!(percent_encode("/C:/a-b_c.d~e/f:1"), "/C:/a-b_c.d~e/f:1");
        assert_eq!(percent_encode("a b"), "a%20b");
    }
}
