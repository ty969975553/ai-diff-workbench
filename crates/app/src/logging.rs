//! 日志初始化：`tracing` + `tracing-subscriber`，同时写入 stderr 与日志文件。
//!
//! - 日志级别由 `RUST_LOG` 控制，默认 `info`；
//! - 同时输出到 stderr 与 `<data-dir>\logs\workbench.log`（追加；数据目录默认
//!   `%LOCALAPPDATA%\ReviewWorkbench`，可用 `--data-dir` 覆盖）；
//! - 通过 `tracing-subscriber` 的 `tracing-log` 特性桥接 `log`，捕获 GPUI 的
//!   `Using GPU: ...`、`Created device with Direct3D 11.x feature level` 等日志行；
//! - 一个自定义 `Layer` 从日志中提取 GPU 适配器名称供状态栏显示（GPUI 未提供公开查询 API）。

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::filter::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

/// 默认日志过滤级别。
const DEFAULT_FILTER: &str = "info";
/// GPU 日志前缀（由 `gpui_renderer_d3d11` 输出）。
const GPU_LOG_PREFIX: &str = "Using GPU: ";

/// 日志初始化句柄：日志文件路径与 GPU 名称共享槽。
#[derive(Clone)]
pub struct LoggingHandle {
    log_path: Option<PathBuf>,
    gpu_name: Arc<Mutex<Option<String>>>,
}

impl LoggingHandle {
    /// 成功打开的日志文件路径；打开失败时为 `None`（仅写 stderr）。
    pub fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }

    /// 与日志捕获层共享的 GPU 名称槽，供工作台状态栏读取。
    pub fn gpu_slot(&self) -> Arc<Mutex<Option<String>>> {
        Arc::clone(&self.gpu_name)
    }
}

/// 初始化全局日志订阅者。应在解析命令行之后、创建窗口之前调用一次。
///
/// 日志文件写入 `<data_dir>\logs\workbench.log`。
pub fn init(data_dir: &Path) -> LoggingHandle {
    let gpu_name: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (sink, log_path) = open_log_sink(data_dir);
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(sink)
        .with_ansi(false)
        .with_target(true)
        .with_level(true);
    let gpu_layer = GpuCaptureLayer {
        gpu: Arc::clone(&gpu_name),
    };
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .with(gpu_layer);
    let init_result = subscriber.try_init();
    let handle = LoggingHandle {
        log_path: log_path.clone(),
        gpu_name,
    };
    match init_result {
        Ok(()) => {
            if log_path.is_none() {
                tracing::warn!(target: "workbench", "log file unavailable; logging to stderr only");
            }
        }
        Err(error) => {
            let mut stderr = io::stderr();
            let _ = writeln!(stderr, "logging initialization failed: {error}");
        }
    }
    handle
}

/// 打开日志文件（失败时返回空槽，不阻止应用启动）。
fn open_log_sink(data_dir: &Path) -> (SharedLogFile, Option<PathBuf>) {
    let path = data_dir.join("logs").join("workbench.log");
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        let _ = writeln!(
            io::stderr(),
            "cannot create log directory {}: {error}",
            parent.display()
        );
        return (
            SharedLogFile {
                file: Arc::new(Mutex::new(None)),
            },
            None,
        );
    }
    let opened = OpenOptions::new().create(true).append(true).open(&path);
    match opened {
        Ok(file) => (
            SharedLogFile {
                file: Arc::new(Mutex::new(Some(file))),
            },
            Some(path),
        ),
        Err(_) => (
            SharedLogFile {
                file: Arc::new(Mutex::new(None)),
            },
            None,
        ),
    }
}

/// 线程安全共享的日志文件。
#[derive(Clone)]
struct SharedLogFile {
    file: Arc<Mutex<Option<File>>>,
}

impl SharedLogFile {
    /// 追加写入一整条日志记录（失败时静默忽略，日志不能影响主流程）。
    fn write_record(&self, bytes: &[u8]) {
        if let Ok(mut guard) = self.file.lock()
            && let Some(file) = guard.as_mut()
        {
            let _ = file.write_all(bytes);
            let _ = file.flush();
        }
    }
}

impl<'a> MakeWriter<'a> for SharedLogFile {
    type Writer = EventWriter;

    fn make_writer(&'a self) -> Self::Writer {
        EventWriter {
            stderr: io::stderr(),
            shared: self.clone(),
            buffer: Vec::with_capacity(256),
        }
    }
}

/// 每条日志事件先缓冲，再一次性写入 stderr 与日志文件，避免多线程交叉。
struct EventWriter {
    stderr: io::Stderr,
    shared: SharedLogFile,
    buffer: Vec<u8>,
}

impl EventWriter {
    /// 把缓冲区内容输出到两个目标并清空缓冲。
    fn emit(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let _ = self.stderr.write_all(&self.buffer);
        let _ = self.stderr.flush();
        self.shared.write_record(&self.buffer);
        self.buffer.clear();
    }
}

impl Write for EventWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.emit();
        Ok(())
    }
}

impl Drop for EventWriter {
    fn drop(&mut self) {
        self.emit();
    }
}

/// 从 `log` 桥接事件中提取 GPU 适配器名称的 `tracing` Layer。
struct GpuCaptureLayer {
    gpu: Arc<Mutex<Option<String>>>,
}

impl<S> Layer<S> for GpuCaptureLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = GpuVisitor {
            gpu: Arc::clone(&self.gpu),
        };
        event.record(&mut visitor);
    }
}

/// 只关心 `message` 字段的事件访问器。
struct GpuVisitor {
    gpu: Arc<Mutex<Option<String>>>,
}

impl Visit for GpuVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            record_gpu_message(&self.gpu, value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let text = format!("{value:?}");
            record_gpu_message(&self.gpu, &text);
        }
    }
}

/// 若消息是 GPUI 的 `Using GPU: <name>` 行，则把名称写入共享槽（仅首次）。
fn record_gpu_message(slot: &Arc<Mutex<Option<String>>>, message: &str) {
    let Some(name) = parse_gpu_message(message) else {
        return;
    };
    if let Ok(mut guard) = slot.lock()
        && guard.is_none()
    {
        *guard = Some(name);
    }
}

/// 解析 `Using GPU: <name>` 日志消息，返回去除引号与空白后的适配器名称。
fn parse_gpu_message(message: &str) -> Option<String> {
    let trimmed = message.trim().trim_matches('"');
    let rest = trimmed.strip_prefix(GPU_LOG_PREFIX)?;
    let name = rest.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_message_parser_extracts_adapter_name() {
        assert_eq!(
            parse_gpu_message("Using GPU: NVIDIA GeForce RTX 2060 SUPER"),
            Some("NVIDIA GeForce RTX 2060 SUPER".to_string())
        );
        assert_eq!(
            parse_gpu_message("\"Using GPU: AMD Radeon RX 6700 XT\""),
            Some("AMD Radeon RX 6700 XT".to_string())
        );
        assert_eq!(parse_gpu_message("Using GPU:   "), None);
        assert_eq!(
            parse_gpu_message("Created device with Direct3D 11.0 feature level."),
            None
        );
        assert_eq!(parse_gpu_message(""), None);
    }

    #[test]
    fn slot_records_only_first_gpu_name() {
        let slot = Arc::new(Mutex::new(None));
        record_gpu_message(&slot, "Using GPU: First Adapter");
        record_gpu_message(&slot, "Using GPU: Second Adapter");
        assert_eq!(
            slot.lock().unwrap().clone(),
            Some("First Adapter".to_string())
        );
        record_gpu_message(&slot, "unrelated message");
        assert_eq!(
            slot.lock().unwrap().clone(),
            Some("First Adapter".to_string())
        );
    }
}
