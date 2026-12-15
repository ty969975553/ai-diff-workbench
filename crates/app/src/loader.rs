//! 后台加载请求与结果（文件 IO + 解码、内置示例、演示文档生成）。
//!
//! 本模块的 [`load`] 是同步阻塞函数，只能在工作台的后台任务（`cx.background_spawn`）中调用；
//! UI 线程通过 generation 编号丢弃过期结果（见 `workbench`）。

use std::path::{Path, PathBuf};
use std::time::Instant;

use rw_diff_engine::{LoadError, TextDocument};

use crate::samples::{DemoVariant, SampleKind, generate_demo_document, load_sample_document};

/// 一次后台加载请求。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadRequest {
    /// 从磁盘文件加载（经 `TextDocument::load_file`：大小检查 + IO + 解码）。
    File(PathBuf),
    /// 加载内置示例文件。
    Sample(SampleKind),
    /// 生成演示文档。
    Demo {
        /// 行数（1..=1000000）。
        lines: usize,
        /// 左右变体。
        variant: DemoVariant,
    },
}

impl LoadRequest {
    /// 加载期间与加载后显示的名称。
    pub fn display_name(&self) -> String {
        match self {
            LoadRequest::File(path) => file_display_name(path),
            LoadRequest::Sample(kind) => kind.display_name().to_string(),
            LoadRequest::Demo { variant, .. } => variant.display_name().to_string(),
        }
    }

    /// 写入日志的 ASCII 描述。
    pub fn log_description(&self) -> String {
        match self {
            LoadRequest::File(path) => format!("kind=file path={}", path.display()),
            LoadRequest::Sample(kind) => format!("kind=sample name={}", kind.display_name()),
            LoadRequest::Demo { lines, variant } => format!(
                "kind=demo lines={lines} variant={}",
                match variant {
                    DemoVariant::Original => "original",
                    DemoVariant::Modified => "modified",
                }
            ),
        }
    }
}

/// 面向用户的加载失败原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadFailure {
    /// 文件被判定为二进制。
    Binary,
    /// 读取文件时发生 IO 错误（底层错误文本）。
    Io(String),
    /// 文件超过大小上限。
    TooLarge {
        /// 文件字节数。
        bytes: u64,
        /// 上限字节数。
        limit: u64,
    },
}

impl LoadFailure {
    /// 状态栏与错误视图显示的中文消息。
    pub fn message(&self) -> String {
        match self {
            LoadFailure::Binary => "该文件被判定为二进制文件，无法作为文本显示".to_string(),
            LoadFailure::Io(detail) => format!("读取文件失败：{detail}"),
            LoadFailure::TooLarge { bytes, limit } => {
                format!("文件过大（{bytes} 字节，超过上限 {limit} 字节）")
            }
        }
    }

    /// 日志用的 ASCII 类别标签。
    pub fn kind(&self) -> &'static str {
        match self {
            LoadFailure::Binary => "binary",
            LoadFailure::Io(_) => "io",
            LoadFailure::TooLarge { .. } => "too_large",
        }
    }
}

/// 后台加载完成后的结果（含耗时）。
#[derive(Debug)]
pub struct LoadCompleted {
    /// 显示名称。
    pub display_name: String,
    /// 加载结果。
    pub outcome: Result<TextDocument, LoadFailure>,
    /// 后台加载耗时（毫秒，包含 IO / 解码 / 生成）。
    pub elapsed_ms: f64,
}

/// 同步执行一次加载请求并计时。必须在后台线程调用。
pub fn load(request: LoadRequest) -> LoadCompleted {
    let display_name = request.display_name();
    let started = Instant::now();
    let outcome = match request {
        LoadRequest::File(path) => TextDocument::load_file(&path).map_err(map_error),
        LoadRequest::Sample(kind) => load_sample_document(kind).map_err(map_error),
        LoadRequest::Demo { lines, variant } => {
            generate_demo_document(lines, variant).map_err(map_error)
        }
    };
    LoadCompleted {
        display_name,
        outcome,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
    }
}

/// 文件路径对应的简短显示名（优先文件名，否则完整路径）。
fn file_display_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

/// 把引擎的 [`LoadError`] 映射为面向用户的 [`LoadFailure`]。
fn map_error(error: LoadError) -> LoadFailure {
    match error {
        LoadError::Io { source, .. } => LoadFailure::Io(source.to_string()),
        LoadError::Binary { .. } => LoadFailure::Binary,
        LoadError::TooLarge { bytes, limit, .. } => LoadFailure::TooLarge { bytes, limit },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_diff_engine::{EolStyle, TextEncoding};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("diff-engine")
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    #[test]
    fn load_file_decodes_gbk_fixture() {
        let path = fixture("gbk_chinese.txt");
        let request = LoadRequest::File(path.clone());
        assert_eq!(request.display_name(), "gbk_chinese.txt");
        assert!(request.log_description().contains("kind=file"));
        let completed = load(request);
        assert_eq!(completed.display_name, "gbk_chinese.txt");
        let doc = completed.outcome.unwrap();
        assert_eq!(doc.encoding(), &TextEncoding::Gb18030);
        assert!(doc.fallback_used());
        assert_eq!(doc.line_count(), 3);
        assert!(completed.elapsed_ms >= 0.0);
    }

    #[test]
    fn load_binary_fixture_reports_error_state() {
        let completed = load(LoadRequest::File(fixture("binary_nul.bin")));
        let failure = completed.outcome.unwrap_err();
        assert_eq!(failure, LoadFailure::Binary);
        assert_eq!(failure.kind(), "binary");
        assert!(failure.message().contains("二进制"));
    }

    #[test]
    fn load_missing_file_reports_io_error() {
        let missing = fixture("does_not_exist_12345.txt");
        let completed = load(LoadRequest::File(missing));
        let failure = completed.outcome.unwrap_err();
        assert_eq!(failure.kind(), "io");
        assert!(failure.message().contains("读取文件失败"));
    }

    #[test]
    fn load_sample_and_demo_requests() {
        let sample = load(LoadRequest::Sample(SampleKind::Original));
        assert_eq!(sample.display_name, "original.rs");
        let doc = sample.outcome.unwrap();
        assert_eq!(doc.line_count(), 4995);
        assert_eq!(doc.eol().style, EolStyle::Lf);

        let request = LoadRequest::Demo {
            lines: 1500,
            variant: DemoVariant::Modified,
        };
        assert!(request.log_description().contains("lines=1500"));
        let demo = load(request);
        assert_eq!(demo.display_name, "demo-modified.txt");
        let doc = demo.outcome.unwrap();
        assert_eq!(doc.line_count(), 1500);
        assert!(doc.line(999).unwrap().contains("TOKEN_RIGHT_LINE_1000"));
    }

    #[test]
    fn failure_messages_are_user_facing() {
        assert!(
            LoadFailure::TooLarge {
                bytes: 300,
                limit: 256
            }
            .message()
            .contains("300")
        );
        assert_eq!(LoadFailure::Io("x".into()).kind(), "io");
        assert_eq!(
            LoadFailure::TooLarge { bytes: 1, limit: 0 }.kind(),
            "too_large"
        );
    }
}
