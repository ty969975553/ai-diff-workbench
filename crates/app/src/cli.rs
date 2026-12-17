//! 命令行参数解析（框架迭代第 2 轮：应用服务、会话与版本）。
//!
//! 用法：
//! `review-workbench.exe [--data-dir <path>] [<left> <right>]`
//! `review-workbench.exe [--data-dir <path>] <directory>`
//! `review-workbench.exe [--data-dir <path>] [--demo-lines <N>]`
//! `review-workbench.exe [--data-dir <path>] [--samples]`
//! `review-workbench.exe [--data-dir <path>] --demo-review <dir>`
//! `review-workbench.exe [--data-dir <path>] --read <file>`
//! `review-workbench.exe [--data-dir <path>] --blame <file>`
//! `review-workbench.exe --help`

use std::fmt;
use std::path::{Path, PathBuf};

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
    review-workbench.exe [--data-dir <path>] [<left> <right>]
    review-workbench.exe [--data-dir <path>] <directory>
    review-workbench.exe [--data-dir <path>] [--demo-lines <N>]
    review-workbench.exe [--data-dir <path>] [--samples]
    review-workbench.exe [--data-dir <path>] --demo-review <dir>
    review-workbench.exe [--data-dir <path>] --read <file>
    review-workbench.exe [--data-dir <path>] --blame <file>
    review-workbench.exe --help

ARGUMENTS:
    <left> <right>        Compare two source files.
    <directory>           Open a Git repository (discovers the enclosing repository).
    --data-dir <path>     Application data directory (SQLite, snapshots, versions, logs).
                          Default: %LOCALAPPDATA%\\ReviewWorkbench (for --demo-review
                          without --data-dir: <dir>\\data).
    --samples             Compare the built-in sample pair (original.rs / modified.rs).
    --demo-lines <N>      Generate N lines (1..=1000000) per side to demo virtualization.
    --demo-review <dir>   Seed a demo Git repository in <dir>\\repo with a review
                          session, versions, and annotations, then open that session.
    --read <file>         Open a file in the reader view of its Git repository.
    --blame <file>        Open a file in Blame view of its Git repository.
    --help, -h            Print this help and exit.

No arguments: opens the welcome screen (open repository / compare files / open samples).
One file:     compares the file against an empty document.
";

/// `--read` / `--blame` 打开单文件时使用的视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOpenMode {
    /// 阅读视图。
    Read,
    /// Blame 视图。
    Blame,
}

impl FileOpenMode {
    /// 命令与日志用的标签。
    pub const fn label(self) -> &'static str {
        match self {
            FileOpenMode::Read => "read",
            FileOpenMode::Blame => "blame",
        }
    }
}

/// 启动时打开的内容来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    /// 欢迎页：提供打开仓库 / 比较两个文件 / 打开示例的入口。
    Welcome,
    /// 内置示例对（Original / Version A）。
    Samples,
    /// 打开一个 Git 仓库目录（运行时后台向上发现仓库）。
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
    /// 在 `<dir>\repo` 生成演示仓库与会话 / 版本 / 批注后打开该会话（spec 4.4 验收演示）。
    DemoReview(PathBuf),
    /// 从资源管理器 / 外部文件管理器打开单文件：打开文件所在仓库并进入阅读或 Blame 视图。
    OpenFile {
        /// 文件路径（或仓库目录）。
        path: PathBuf,
        /// 阅读 / Blame 模式。
        mode: FileOpenMode,
    },
}

/// 解析后的运行选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOptions {
    /// 启动模式。
    pub mode: LaunchMode,
    /// `--data-dir` 显式指定的应用数据目录；未指定时由 [`resolve_data_dir`] 决定默认值。
    pub data_dir: Option<PathBuf>,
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
    /// `--data-dir` 的值为空。
    InvalidDataDir(String),
    /// `--demo-review` 的值为空。
    InvalidDemoReview(String),
    /// `--demo-lines` 与文件参数不能同时使用。
    DemoWithFiles,
    /// `--demo-review` 不能与路径参数 / `--samples` / `--demo-lines` 同时使用。
    DemoReviewConflict,
    /// `--read` / `--blame` 不能与路径参数或其他启动模式同时使用。
    OpenFileConflict,
    /// `--read` / `--blame` 的值为空。
    InvalidOpenFile(String),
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
            CliError::InvalidDataDir(value) => {
                format!("invalid --data-dir value \"{value}\" (expected a path)")
            }
            CliError::InvalidDemoReview(value) => {
                format!("invalid --demo-review value \"{value}\" (expected a directory path)")
            }
            CliError::DemoWithFiles => {
                "--demo-lines cannot be combined with path arguments".to_string()
            }
            CliError::DemoReviewConflict => {
                "--demo-review cannot be combined with path arguments, --samples or --demo-lines"
                    .to_string()
            }
            CliError::OpenFileConflict => {
                "--read / --blame cannot be combined with path arguments or other launch modes"
                    .to_string()
            }
            CliError::InvalidOpenFile(value) => {
                format!("invalid --read / --blame value \"{value}\" (expected a file path)")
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
/// `--data-dir` 可与任意模式组合；`--demo-review` 独立成模式。
#[allow(clippy::too_many_lines)]
pub fn parse_args<I>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = String>,
{
    let args: Vec<String> = args.into_iter().collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(CliAction::Help);
    }
    let mut demo_lines: Option<usize> = None;
    let mut demo_review: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut file_open: Option<(PathBuf, FileOpenMode)> = None;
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
        if !end_of_options && arg == "--data-dir" {
            let Some(value) = args.get(index + 1) else {
                return Err(CliError::MissingValue("--data-dir"));
            };
            data_dir = Some(parse_data_dir(value)?);
            index += 2;
            continue;
        }
        if !end_of_options && let Some(value) = arg.strip_prefix("--data-dir=") {
            data_dir = Some(parse_data_dir(value)?);
            index += 1;
            continue;
        }
        if !end_of_options && arg == "--demo-review" {
            let Some(value) = args.get(index + 1) else {
                return Err(CliError::MissingValue("--demo-review"));
            };
            demo_review = Some(parse_demo_review(value)?);
            index += 2;
            continue;
        }
        if !end_of_options && let Some(value) = arg.strip_prefix("--demo-review=") {
            demo_review = Some(parse_demo_review(value)?);
            index += 1;
            continue;
        }
        if !end_of_options && (arg == "--read" || arg == "--blame") {
            let mode = if arg == "--read" {
                FileOpenMode::Read
            } else {
                FileOpenMode::Blame
            };
            if file_open.is_some() {
                return Err(CliError::OpenFileConflict);
            }
            let Some(value) = args.get(index + 1) else {
                return Err(CliError::MissingValue(if mode == FileOpenMode::Read {
                    "--read"
                } else {
                    "--blame"
                }));
            };
            file_open = Some((parse_open_file(value)?, mode));
            index += 2;
            continue;
        }
        if !end_of_options && let Some(value) = arg.strip_prefix("--read=") {
            if file_open.is_some() {
                return Err(CliError::OpenFileConflict);
            }
            file_open = Some((parse_open_file(value)?, FileOpenMode::Read));
            index += 1;
            continue;
        }
        if !end_of_options && let Some(value) = arg.strip_prefix("--blame=") {
            if file_open.is_some() {
                return Err(CliError::OpenFileConflict);
            }
            file_open = Some((parse_open_file(value)?, FileOpenMode::Blame));
            index += 1;
            continue;
        }
        if !end_of_options && arg.starts_with('-') && arg != "-" {
            return Err(CliError::UnknownOption(arg.clone()));
        }
        paths.push(PathBuf::from(arg));
        index += 1;
    }

    resolve_launch(
        LaunchInputs {
            demo_review,
            demo_lines,
            samples,
            file_open,
            paths,
        },
        data_dir,
    )
}

/// 选项解析后的原始输入（用于构造最终启动模式）。
struct LaunchInputs {
    demo_review: Option<PathBuf>,
    demo_lines: Option<usize>,
    samples: bool,
    file_open: Option<(PathBuf, FileOpenMode)>,
    paths: Vec<PathBuf>,
}

/// 由解析出的选项与位置参数确定启动模式。
fn resolve_launch(
    mut inputs: LaunchInputs,
    data_dir: Option<PathBuf>,
) -> Result<CliAction, CliError> {
    if let Some((path, mode)) = inputs.file_open {
        if inputs.demo_review.is_some()
            || inputs.demo_lines.is_some()
            || inputs.samples
            || !inputs.paths.is_empty()
        {
            return Err(CliError::OpenFileConflict);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::OpenFile { path, mode },
            data_dir,
        }));
    }
    if let Some(dir) = inputs.demo_review {
        if inputs.samples || inputs.demo_lines.is_some() || !inputs.paths.is_empty() {
            return Err(CliError::DemoReviewConflict);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::DemoReview(dir),
            data_dir,
        }));
    }
    if let Some(lines) = inputs.demo_lines {
        if !inputs.paths.is_empty() {
            return Err(CliError::DemoWithFiles);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::Demo { lines },
            data_dir,
        }));
    }
    if inputs.samples {
        if !inputs.paths.is_empty() {
            return Err(CliError::TooManyFiles);
        }
        return Ok(CliAction::Run(CliOptions {
            mode: LaunchMode::Samples,
            data_dir,
        }));
    }

    let mode = match inputs.paths.len() {
        0 => LaunchMode::Welcome,
        1 => {
            let path = inputs.paths.remove(0);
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
            let right = inputs.paths.remove(1);
            let left = inputs.paths.remove(0);
            LaunchMode::Compare {
                left,
                right: Some(right),
            }
        }
        _ => return Err(CliError::TooManyFiles),
    };
    Ok(CliAction::Run(CliOptions { mode, data_dir }))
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

/// 解析 `--data-dir` 的值（不允许空字符串）。
fn parse_data_dir(value: &str) -> Result<PathBuf, CliError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(CliError::InvalidDataDir(value.to_string()))
    } else {
        Ok(PathBuf::from(trimmed))
    }
}

/// 解析 `--demo-review` 的值（不允许空字符串）。
fn parse_demo_review(value: &str) -> Result<PathBuf, CliError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(CliError::InvalidDemoReview(value.to_string()))
    } else {
        Ok(PathBuf::from(trimmed))
    }
}

/// 解析 `--read` / `--blame` 的文件路径（不允许空字符串）。
fn parse_open_file(value: &str) -> Result<PathBuf, CliError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(CliError::InvalidOpenFile(value.to_string()))
    } else {
        Ok(PathBuf::from(trimmed))
    }
}

/// 计算实际使用的应用数据目录。
///
/// 优先级：显式 `--data-dir` → `--demo-review <dir>` 的 `<dir>\data` →
/// `%LOCALAPPDATA%\ReviewWorkbench`（缺少该环境变量时回退到系统临时目录下的 `ReviewWorkbench`）。
pub fn resolve_data_dir(
    options: &CliOptions,
    local_app_data: Option<&Path>,
    temp_dir: &Path,
) -> PathBuf {
    if let Some(dir) = &options.data_dir {
        return dir.clone();
    }
    if let LaunchMode::DemoReview(dir) = &options.mode {
        return dir.join("data");
    }
    match local_app_data {
        Some(base) => base.join("ReviewWorkbench"),
        None => temp_dir.join("ReviewWorkbench"),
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
        CliAction::Run(CliOptions {
            mode,
            data_dir: None,
        })
    }

    fn run_with_data(mode: LaunchMode, data_dir: &str) -> CliAction {
        CliAction::Run(CliOptions {
            mode,
            data_dir: Some(PathBuf::from(data_dir)),
        })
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
        assert!(USAGE.contains("--data-dir"));
        assert!(USAGE.contains("--demo-review"));
        assert!(USAGE.contains("review-workbench.exe"));
    }

    #[test]
    fn read_and_blame_options_select_open_file_mode() {
        assert_eq!(
            parse_args(args(&["--read", "C:/repo/src/a.rs"])).unwrap(),
            run(LaunchMode::OpenFile {
                path: PathBuf::from("C:/repo/src/a.rs"),
                mode: FileOpenMode::Read,
            })
        );
        assert_eq!(
            parse_args(args(&["--data-dir", "D:/data", "--blame=C:/repo/src/a.rs"])).unwrap(),
            CliAction::Run(CliOptions {
                mode: LaunchMode::OpenFile {
                    path: PathBuf::from("C:/repo/src/a.rs"),
                    mode: FileOpenMode::Blame,
                },
                data_dir: Some(PathBuf::from("D:/data")),
            })
        );
        assert_eq!(
            parse_args(args(&["--blame", "C:/repo/src/a.rs"])).unwrap(),
            run(LaunchMode::OpenFile {
                path: PathBuf::from("C:/repo/src/a.rs"),
                mode: FileOpenMode::Blame,
            })
        );
        assert!(matches!(
            parse_args(args(&["--read"])),
            Err(CliError::MissingValue("--read"))
        ));
        assert!(matches!(
            parse_args(args(&["--read", "  "])),
            Err(CliError::InvalidOpenFile(_))
        ));
        assert!(matches!(
            parse_args(args(&["--read", "a.rs", "b.rs"])),
            Err(CliError::OpenFileConflict)
        ));
        assert!(matches!(
            parse_args(args(&["--read", "a.rs", "--blame", "a.rs"])),
            Err(CliError::OpenFileConflict)
        ));
        assert!(matches!(
            parse_args(args(&["--read", "a.rs", "--samples"])),
            Err(CliError::OpenFileConflict)
        ));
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
    fn data_dir_option_forms_apply_to_any_mode() {
        assert_eq!(
            parse_args(args(&["--data-dir", "C:/tmp/rw-data"])).unwrap(),
            run_with_data(LaunchMode::Welcome, "C:/tmp/rw-data")
        );
        assert_eq!(
            parse_args(args(&["--data-dir=D:/data dir", "--samples"])).unwrap(),
            run_with_data(LaunchMode::Samples, "D:/data dir")
        );
        assert_eq!(
            parse_args(args(&["left.rs", "right.rs", "--data-dir", "x"])).unwrap(),
            run_with_data(
                LaunchMode::Compare {
                    left: PathBuf::from("left.rs"),
                    right: Some(PathBuf::from("right.rs"))
                },
                "x"
            )
        );
    }

    #[test]
    fn demo_review_option_forms() {
        for (input, expected) in [
            (vec!["--demo-review", "C:/tmp/demo"], "C:/tmp/demo"),
            (vec!["--demo-review=C:/tmp/demo2"], "C:/tmp/demo2"),
        ] {
            let parsed = parse_args(args(&input)).unwrap();
            assert_eq!(parsed, run(LaunchMode::DemoReview(PathBuf::from(expected))));
            assert_eq!(
                parsed,
                CliAction::Run(CliOptions {
                    mode: LaunchMode::DemoReview(PathBuf::from(expected)),
                    data_dir: None,
                })
            );
        }
        assert_eq!(
            parse_args(args(&["--demo-review", "D:/demo", "--data-dir", "D:/data"])).unwrap(),
            run_with_data(LaunchMode::DemoReview(PathBuf::from("D:/demo")), "D:/data")
        );
    }

    #[test]
    fn data_dir_resolution_priority() {
        let local = Path::new("C:/Users/tester/AppData/Local");
        let temp = Path::new("C:/temp");
        let explicit = CliOptions {
            mode: LaunchMode::DemoReview(PathBuf::from("C:/demo")),
            data_dir: Some(PathBuf::from("E:/explicit")),
        };
        assert_eq!(
            resolve_data_dir(&explicit, Some(local), temp),
            PathBuf::from("E:/explicit")
        );
        let demo_default = CliOptions {
            mode: LaunchMode::DemoReview(PathBuf::from("C:/demo")),
            data_dir: None,
        };
        assert_eq!(
            resolve_data_dir(&demo_default, Some(local), temp),
            PathBuf::from("C:/demo/data")
        );
        let welcome = CliOptions {
            mode: LaunchMode::Welcome,
            data_dir: None,
        };
        assert_eq!(
            resolve_data_dir(&welcome, Some(local), temp),
            local.join("ReviewWorkbench")
        );
        assert_eq!(
            resolve_data_dir(&welcome, None, temp),
            temp.join("ReviewWorkbench")
        );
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
        assert_eq!(
            parse_args(args(&["--data-dir"])).unwrap_err(),
            CliError::MissingValue("--data-dir")
        );
        assert!(matches!(
            parse_args(args(&["--data-dir", "  "])),
            Err(CliError::InvalidDataDir(_))
        ));
        assert_eq!(
            parse_args(args(&["--demo-review"])).unwrap_err(),
            CliError::MissingValue("--demo-review")
        );
        assert!(matches!(
            parse_args(args(&["--demo-review="])),
            Err(CliError::InvalidDemoReview(_))
        ));
        for conflict in [
            vec!["--demo-review", "d", "a.rs"],
            vec!["--demo-review", "d", "--samples"],
            vec!["--demo-review", "d", "--demo-lines", "5"],
        ] {
            assert_eq!(
                parse_args(args(&conflict)).unwrap_err(),
                CliError::DemoReviewConflict,
                "expected conflict for {conflict:?}"
            );
        }
        assert!(CliError::TooManyFiles.message().contains("directory"));
        assert!(CliError::DemoWithFiles.message().contains("--demo-lines"));
        assert!(
            CliError::DemoReviewConflict
                .message()
                .contains("--demo-review")
        );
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
