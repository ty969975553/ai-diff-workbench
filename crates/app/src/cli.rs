//! 命令行参数解析（Phase 0 功能契约）。
//!
//! 用法：
//! `review-workbench.exe [--demo-lines <N>] [LEFT_FILE] [RIGHT_FILE]`
//! `review-workbench.exe --help`

use std::fmt;
use std::path::PathBuf;

/// 应用显示名称。
pub const APP_NAME: &str = "AI Code Review Workbench";
/// `--demo-lines` 允许的最小行数。
pub const DEMO_LINES_MIN: usize = 1;
/// `--demo-lines` 允许的最大行数。
pub const DEMO_LINES_MAX: usize = 1_000_000;

/// `--help` 输出的用法文本。
pub const USAGE: &str = "\
AI Code Review Workbench (Phase 0)

USAGE:
    review-workbench.exe [--demo-lines <N>] [LEFT_FILE] [RIGHT_FILE]
    review-workbench.exe --help

ARGUMENTS:
    LEFT_FILE         File loaded into the left pane.
    RIGHT_FILE        Optional file loaded into the right pane.
    --demo-lines <N>  Generate N lines (1..=1000000) in both panes to demo virtualization.
    --help, -h        Print this help and exit.

No files: opens the built-in sample pair (original.rs / modified.rs).
One file:  the left pane loads it; the right pane shows the \"Ctrl+O 打开文件\" hint.
";

/// 启动时打开的内容来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    /// 内置示例对（Original / Version A）。
    BuiltinSamples,
    /// 仅左侧打开一个文件；右侧为空状态。
    OneFile(PathBuf),
    /// 左右各打开一个文件。
    TwoFiles(PathBuf, PathBuf),
    /// 两个面板各生成 `lines` 行演示文档。
    Demo {
        /// 每个面板的行数（1..=1000000）。
        lines: usize,
    },
}

/// 解析后的运行选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOptions {
    /// 启动模式。
    pub mode: LaunchMode,
}

/// 命令行解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    /// 打印用法后退出。
    Help,
    /// 启动 GUI。
    Run(CliOptions),
}

/// 命令行解析错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    /// 未知的以 `-` 开头的选项。
    UnknownOption(String),
    /// 选项缺少参数值。
    MissingValue(&'static str),
    /// `--demo-lines` 的值不是 `1..=1000000` 的整数。
    InvalidDemoLines(String),
    /// `--demo-lines` 与文件参数不能同时使用。
    DemoWithFiles,
    /// 提供了超过两个文件参数。
    TooManyFiles,
}

impl CliError {
    /// 面向用户的错误说明（英文，便于控制台阅读）。
    pub fn message(&self) -> String {
        match self {
            CliError::UnknownOption(option) => format!("unknown option: {option}"),
            CliError::MissingValue(option) => format!("missing value for {option}"),
            CliError::InvalidDemoLines(value) => format!(
                "invalid --demo-lines value \"{value}\" (expected an integer in {DEMO_LINES_MIN}..={DEMO_LINES_MAX})"
            ),
            CliError::DemoWithFiles => {
                "--demo-lines cannot be combined with file arguments".to_string()
            }
            CliError::TooManyFiles => "too many file arguments (expected at most two)".to_string(),
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message())
    }
}

/// 解析命令行参数（不含程序名）。
pub fn parse_args<I>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = String>,
{
    let args: Vec<String> = args.into_iter().collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(CliAction::Help);
    }
    let mut demo_lines: Option<usize> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut end_of_options = false;
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if !end_of_options && arg == "--" {
            end_of_options = true;
            index += 1;
            continue;
        }
        if !end_of_options && arg == "--demo-lines" {
            let Some(value) = args.get(index + 1) else {
                return Err(CliError::MissingValue("--demo-lines"));
            };
            demo_lines = Some(parse_demo_lines(value)?);
            index += 2;
            continue;
        }
        if !end_of_options && let Some(value) = arg.strip_prefix("--demo-lines=") {
            demo_lines = Some(parse_demo_lines(value)?);
            index += 1;
            continue;
        }
        if !end_of_options && arg.starts_with('-') && arg != "-" {
            return Err(CliError::UnknownOption(arg.clone()));
        }
        files.push(PathBuf::from(arg));
        index += 1;
    }

    if let Some(lines) = demo_lines {
        if !files.is_empty() {
            return Err(CliError::DemoWithFiles);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::Demo { lines },
        }));
    }

    let mode = match files.len() {
        0 => LaunchMode::BuiltinSamples,
        1 => LaunchMode::OneFile(files.remove(0)),
        2 => {
            let right = files.remove(1);
            let left = files.remove(0);
            LaunchMode::TwoFiles(left, right)
        }
        _ => return Err(CliError::TooManyFiles),
    };
    Ok(CliAction::Run(CliOptions { mode }))
}

/// 解析并校验 `--demo-lines` 的取值。
fn parse_demo_lines(value: &str) -> Result<usize, CliError> {
    let trimmed = value.trim();
    let parsed = trimmed.parse::<usize>().ok();
    match parsed {
        Some(lines) if (DEMO_LINES_MIN..=DEMO_LINES_MAX).contains(&lines) => Ok(lines),
        _ => Err(CliError::InvalidDemoLines(value.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn no_arguments_opens_builtin_samples() {
        let action = parse_args(args(&[])).unwrap();
        assert_eq!(
            action,
            CliAction::Run(CliOptions {
                mode: LaunchMode::BuiltinSamples
            })
        );
    }

    #[test]
    fn help_is_recognised_even_with_other_arguments() {
        assert_eq!(parse_args(args(&["--help"])).unwrap(), CliAction::Help);
        assert_eq!(parse_args(args(&["-h"])).unwrap(), CliAction::Help);
        assert_eq!(
            parse_args(args(&["a.rs", "--help"])).unwrap(),
            CliAction::Help
        );
        assert!(USAGE.contains("--demo-lines"));
        assert!(USAGE.contains("review-workbench.exe"));
    }

    #[test]
    fn one_and_two_files() {
        assert_eq!(
            parse_args(args(&["left.rs"])).unwrap(),
            CliAction::Run(CliOptions {
                mode: LaunchMode::OneFile(PathBuf::from("left.rs"))
            })
        );
        assert_eq!(
            parse_args(args(&["left.rs", "right.rs"])).unwrap(),
            CliAction::Run(CliOptions {
                mode: LaunchMode::TwoFiles(PathBuf::from("left.rs"), PathBuf::from("right.rs"))
            })
        );
        assert_eq!(
            parse_args(args(&["a b.rs", "c d.rs"])).unwrap(),
            CliAction::Run(CliOptions {
                mode: LaunchMode::TwoFiles(PathBuf::from("a b.rs"), PathBuf::from("c d.rs"))
            })
        );
    }

    #[test]
    fn demo_lines_forms() {
        for (input, expected) in [
            (vec!["--demo-lines", "100000"], 100_000usize),
            (vec!["--demo-lines=1"], 1),
            (vec!["--demo-lines", "1000000"], 1_000_000),
        ] {
            assert_eq!(
                parse_args(args(&input)).unwrap(),
                CliAction::Run(CliOptions {
                    mode: LaunchMode::Demo { lines: expected }
                })
            );
        }
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        assert_eq!(
            parse_args(args(&["--demo-lines"])).unwrap_err(),
            CliError::MissingValue("--demo-lines")
        );
        for bad in ["0", "-5", "1000001", "abc", "1.5", ""] {
            assert!(matches!(
                parse_args(args(&["--demo-lines", bad])),
                Err(CliError::InvalidDemoLines(_))
            ));
        }
        assert_eq!(
            parse_args(args(&["a.rs", "b.rs", "c.rs"])).unwrap_err(),
            CliError::TooManyFiles
        );
        assert_eq!(
            parse_args(args(&["--demo-lines", "10", "a.rs"])).unwrap_err(),
            CliError::DemoWithFiles
        );
        assert_eq!(
            parse_args(args(&["--unknown"])).unwrap_err(),
            CliError::UnknownOption("--unknown".to_string())
        );
        assert!(CliError::TooManyFiles.message().contains("two"));
    }

    #[test]
    fn end_of_options_and_file_named_dash() {
        assert_eq!(
            parse_args(args(&["--", "-weird-name.rs"])).unwrap(),
            CliAction::Run(CliOptions {
                mode: LaunchMode::OneFile(PathBuf::from("-weird-name.rs"))
            })
        );
        assert_eq!(
            parse_args(args(&["-"])).unwrap(),
            CliAction::Run(CliOptions {
                mode: LaunchMode::OneFile(PathBuf::from("-"))
            })
        );
    }
}
