//! 命令行参数解析（框架 R1 功能契约）。
//!
//! 用法：
//! `review-workbench.exe [<left> <right>]`
//! `review-workbench.exe <directory>`
//! `review-workbench.exe [--demo-lines <N>]`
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
AI Code Review Workbench

USAGE:
    review-workbench.exe [<left> <right>]
    review-workbench.exe <directory>
    review-workbench.exe [--demo-lines <N>]
    review-workbench.exe [--samples]
    review-workbench.exe --help

ARGUMENTS:
    <left> <right>    Compare two source files.
    <directory>       Open a Git repository (discovers the enclosing repository).
    --samples         Compare the built-in sample pair (original.rs / modified.rs).
    --demo-lines <N>  Generate N lines (1..=1000000) per side to demo virtualization.
    --help, -h        Print this help and exit.

No arguments: opens the welcome screen (open repository / compare files / open samples).
One file:     compares the file against an empty document.
";

/// 启动时打开的内容来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    /// 欢迎页：提供打开仓库 / 比较两个文件 / 打开示例的入口。
    Welcome,
    /// 内置示例对（Original / Version A）。
    Samples,
    /// 打开一个 Git 仓库目录（运行时 `GitRepo::discover`）。
    Repo(PathBuf),
    /// 比较两个文件；`right` 为 `None` 时右侧按空文档处理。
    Compare {
        /// 左侧（旧）文件路径。
        left: PathBuf,
        /// 右侧（新）文件路径；单文件启动时为 `None`。
        right: Option<PathBuf>,
    },
    /// 两侧各生成 `lines` 行演示文档并比较。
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
    /// 提供了超过两个位置参数。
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
                "--demo-lines cannot be combined with path arguments".to_string()
            }
            CliError::TooManyFiles => {
                "too many path arguments (expected a directory or two files)".to_string()
            }
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message())
    }
}

/// 解析命令行参数（不含程序名）。
///
/// 位置参数规则：0 个 => [`LaunchMode::Welcome`]；1 个且为已存在目录 => [`LaunchMode::Repo`]；
/// 1 个文件（或不存在路径）=> [`LaunchMode::Compare`] 且右侧为空；2 个 => [`LaunchMode::Compare`]。
pub fn parse_args<I>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = String>,
{
    let args: Vec<String> = args.into_iter().collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(CliAction::Help);
    }
    let mut demo_lines: Option<usize> = None;
    let mut samples = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut end_of_options = false;
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if !end_of_options && arg == "--" {
            end_of_options = true;
            index += 1;
            continue;
        }
        if !end_of_options && arg == "--samples" {
            samples = true;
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
        paths.push(PathBuf::from(arg));
        index += 1;
    }

    if let Some(lines) = demo_lines {
        if !paths.is_empty() {
            return Err(CliError::DemoWithFiles);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::Demo { lines },
        }));
    }
    if samples {
        if !paths.is_empty() {
            return Err(CliError::TooManyFiles);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::Samples,
        }));
    }

    let mode = match paths.len() {
        0 => LaunchMode::Welcome,
        1 => {
            let path = paths.remove(0);
            if path.is_dir() {
                LaunchMode::Repo(path)
            } else {
                LaunchMode::Compare {
                    left: path,
                    right: None,
                }
            }
        }
        2 => {
            let right = paths.remove(1);
            let left = paths.remove(0);
            LaunchMode::Compare {
                left,
                right: Some(right),
            }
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
    use std::path::Path;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn run(mode: LaunchMode) -> CliAction {
        CliAction::Run(CliOptions { mode })
    }

    #[test]
    fn no_arguments_opens_welcome() {
        assert_eq!(parse_args(args(&[])).unwrap(), run(LaunchMode::Welcome));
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
    fn single_directory_opens_repository() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(dir.is_dir());
        assert_eq!(
            parse_args(args(&[dir.to_string_lossy().as_ref()])).unwrap(),
            run(LaunchMode::Repo(dir))
        );
    }

    #[test]
    fn single_file_and_missing_path_open_compare() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("main.rs");
        assert!(file.is_file());
        assert_eq!(
            parse_args(args(&[file.to_string_lossy().as_ref()])).unwrap(),
            run(LaunchMode::Compare {
                left: file,
                right: None
            })
        );
        let missing = PathBuf::from("definitely-missing-path-12345");
        assert_eq!(
            parse_args(args(&["definitely-missing-path-12345"])).unwrap(),
            run(LaunchMode::Compare {
                left: missing,
                right: None
            })
        );
    }

    #[test]
    fn two_files_open_compare() {
        assert_eq!(
            parse_args(args(&["left.rs", "right.rs"])).unwrap(),
            run(LaunchMode::Compare {
                left: PathBuf::from("left.rs"),
                right: Some(PathBuf::from("right.rs"))
            })
        );
        assert_eq!(
            parse_args(args(&["a b.rs", "c d.rs"])).unwrap(),
            run(LaunchMode::Compare {
                left: PathBuf::from("a b.rs"),
                right: Some(PathBuf::from("c d.rs"))
            })
        );
    }

    #[test]
    fn samples_flag_selects_builtin_samples() {
        assert_eq!(
            parse_args(args(&["--samples"])).unwrap(),
            run(LaunchMode::Samples)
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
                run(LaunchMode::Demo { lines: expected })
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
            parse_args(args(&["--samples", "a.rs"])).unwrap_err(),
            CliError::TooManyFiles
        );
        assert_eq!(
            parse_args(args(&["--unknown"])).unwrap_err(),
            CliError::UnknownOption("--unknown".to_string())
        );
        assert!(CliError::TooManyFiles.message().contains("directory"));
        assert!(CliError::DemoWithFiles.message().contains("--demo-lines"));
    }

    #[test]
    fn end_of_options_and_file_named_dash() {
        assert_eq!(
            parse_args(args(&["--", "-weird-name.rs"])).unwrap(),
            run(LaunchMode::Compare {
                left: PathBuf::from("-weird-name.rs"),
                right: None
            })
        );
        assert_eq!(
            parse_args(args(&["-"])).unwrap(),
            run(LaunchMode::Compare {
                left: PathBuf::from("-"),
                right: None
            })
        );
    }
}
