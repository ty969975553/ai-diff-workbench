//! 后台 Diff 计算：内容来源读取、解码、行级 Diff 与语法高亮。
//!
//! 本模块的全部入口都是同步阻塞函数，只能在 `cx.background_spawn` 的后台任务中调用；
//! 结果通过 generation 编号回到 UI 线程（见 `workbench`）。语法高亮器在首次使用时
//! 于后台线程初始化并缓存，之后被所有后台任务共享只读使用。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use rw_diff_engine::{
    DiffError, DiffOptions, FileDiff, FileStatus, HighlightedDocument, LoadError, MAX_FILE_BYTES,
    MAX_SYNTAX_LINE_LIMIT, SyntaxError, SyntaxHighlighter, TextDocument, diff_bytes,
    diff_file_cancellable,
};

use crate::samples::{DemoVariant, SampleKind, generate_demo_text};

/// 共享的语法高亮器槽：首次在后台线程创建，之后所有任务复用。
///
/// 每个槽绑定一个内置高亮主题（深色 / 浅色主题各一个槽，见 `settings::SyntaxTheme`）。
#[derive(Clone)]
pub(crate) struct SyntaxSlot {
    theme: &'static str,
    highlighter: Arc<OnceLock<Option<Arc<SyntaxHighlighter>>>>,
}

impl SyntaxSlot {
    fn new(theme: &'static str) -> Self {
        Self {
            theme,
            highlighter: Arc::new(OnceLock::new()),
        }
    }
}

/// 创建使用默认高亮主题（`base16-ocean.dark`）的语法高亮器槽。
pub(crate) fn new_syntax_slot() -> SyntaxSlot {
    SyntaxSlot::new(crate::settings::SYNTAX_THEME_DARK)
}

/// 创建使用指定内置高亮主题的语法高亮器槽（浅色主题使用 `InspiredGitHub`）。
pub(crate) fn new_syntax_slot_with_theme(theme: &'static str) -> SyntaxSlot {
    SyntaxSlot::new(theme)
}

/// 取得（必要时初始化）共享语法高亮器；初始化失败时返回 `None`（Diff 仍然可用）。
fn shared_highlighter(slot: &SyntaxSlot) -> Option<Arc<SyntaxHighlighter>> {
    slot.highlighter
        .get_or_init(|| match SyntaxHighlighter::with_theme(slot.theme) {
            Ok(highlighter) => Some(Arc::new(highlighter)),
            Err(error) => {
                tracing::warn!(target: "workbench", "syntax highlighter init failed: {error}");
                None
            }
        })
        .clone()
}

/// 后台 Diff 任务的失败原因。
#[derive(Debug)]
pub(crate) enum JobError {
    /// 任务被取消标志中止（结果应被丢弃）。
    Cancelled,
    /// 面向用户的错误或提示消息（状态栏 / Diff 错误视图显示）。
    Message(String),
}

/// 比较模式一侧的内容来源。
#[derive(Clone, Debug)]
pub(crate) enum SourceSpec {
    /// 磁盘文件。
    File(PathBuf),
    /// 内置示例文件。
    Sample(SampleKind),
    /// 生成的演示文档。
    Demo {
        /// 每个面板的行数。
        lines: usize,
        /// 左右变体。
        variant: DemoVariant,
    },
    /// 空文档（例如单文件启动时的右侧）。
    Empty {
        /// 显示标题。
        title: String,
    },
}

impl SourceSpec {
    /// 侧标题（文件优先显示文件名，否则完整路径 / 示例名）。
    pub(crate) fn title(&self) -> String {
        match self {
            SourceSpec::File(path) => file_display_name(path),
            SourceSpec::Sample(kind) => kind.display_name().to_string(),
            SourceSpec::Demo { variant, .. } => variant.display_name().to_string(),
            SourceSpec::Empty { title } => title.clone(),
        }
    }

    /// 用于 Hunk 稳定 ID 与语法识别的路径字符串。
    pub(crate) fn path_string(&self) -> String {
        match self {
            SourceSpec::File(path) => path.display().to_string(),
            SourceSpec::Sample(kind) => kind.display_name().to_string(),
            SourceSpec::Demo { variant, .. } => variant.display_name().to_string(),
            SourceSpec::Empty { title } => title.clone(),
        }
    }

    /// 写入日志的来源描述。
    pub(crate) fn log_description(&self) -> String {
        match self {
            SourceSpec::File(path) => format!("file:{}", path.display()),
            SourceSpec::Sample(kind) => format!("sample:{}", kind.display_name()),
            SourceSpec::Demo { lines, variant } => format!(
                "demo:{lines}:{}",
                match variant {
                    DemoVariant::Original => "original",
                    DemoVariant::Modified => "modified",
                }
            ),
            SourceSpec::Empty { title } => format!("empty:{title}"),
        }
    }

    /// 读取内容字节（含文件大小上限检查）。
    fn load_bytes(&self) -> Result<Vec<u8>, JobError> {
        match self {
            SourceSpec::File(path) => read_file_bytes(path),
            SourceSpec::Sample(kind) => Ok(kind.bytes().to_vec()),
            SourceSpec::Demo { lines, variant } => {
                Ok(generate_demo_text(*lines, *variant).into_bytes())
            }
            SourceSpec::Empty { .. } => Ok(Vec::new()),
        }
    }
}

/// 比较模式的一对输入来源（用于首次加载与 F5 刷新）。
#[derive(Clone, Debug)]
pub(crate) struct CompareInputs {
    /// 左侧（旧）来源。
    pub left: SourceSpec,
    /// 右侧（新）来源。
    pub right: SourceSpec,
}

/// 后台准备好的 Diff 结果（可直接注入 DiffView）。
pub(crate) struct PreparedDiff {
    /// 文件 Diff。
    pub diff: FileDiff,
    /// 左侧文档（二进制时为空的占位文档）。
    pub left: Arc<TextDocument>,
    /// 右侧文档（二进制时为空的占位文档）。
    pub right: Arc<TextDocument>,
    /// 左侧语法高亮（高亮失败或被跳过时为 `None`）。
    pub left_syntax: Option<HighlightedDocument>,
    /// 右侧语法高亮（高亮失败或被跳过时为 `None`）。
    pub right_syntax: Option<HighlightedDocument>,
}

/// 读取文件字节：先检查大小上限，再读取内容。
pub(crate) fn read_file_bytes(path: &std::path::Path) -> Result<Vec<u8>, JobError> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        JobError::Message(format!("读取文件失败：{}（{error}）", path.display()))
    })?;
    let bytes_len = metadata.len();
    if bytes_len > MAX_FILE_BYTES {
        return Err(JobError::Message(too_large_message(bytes_len)));
    }
    std::fs::read(path)
        .map_err(|error| JobError::Message(format!("读取文件失败：{}（{error}）", path.display())))
}

/// 超限文件的面向用户提示。
pub(crate) fn too_large_message(bytes: u64) -> String {
    format!("文件过大（{bytes} 字节，超过上限 {MAX_FILE_BYTES} 字节）")
}

/// 在后台准备比较模式的 Diff（读取两侧内容、解码、Diff、语法高亮）。
pub(crate) fn run_compare(
    inputs: &CompareInputs,
    options: &DiffOptions,
    cancel: &AtomicBool,
    slot: &SyntaxSlot,
) -> Result<PreparedDiff, JobError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    let left_bytes = inputs.left.load_bytes()?;
    let right_bytes = inputs.right.load_bytes()?;
    let left_path = inputs.left.path_string();
    let right_path = inputs.right.path_string();
    let diff_path = if matches!(inputs.right, SourceSpec::Empty { .. }) {
        left_path.clone()
    } else {
        right_path.clone()
    };
    let status = infer_compare_status(&left_bytes, &right_bytes);
    prepare_from_bytes(
        &diff_path,
        None,
        status,
        &left_bytes,
        &right_bytes,
        &left_path,
        &right_path,
        options,
        cancel,
        slot,
    )
}

/// 比较模式下根据两侧内容推断状态（空 -> 非空为 Added，反之为 Deleted，否则 Modified）。
fn infer_compare_status(left_bytes: &[u8], right_bytes: &[u8]) -> FileStatus {
    let left_empty = left_bytes.is_empty();
    let right_empty = right_bytes.is_empty();
    match (left_empty, right_empty) {
        (true, false) => FileStatus::Added,
        (false, true) => FileStatus::Deleted,
        _ => FileStatus::Modified,
    }
}

/// 从原始字节准备 Diff：二进制走 `diff_bytes`，文本解码后计算 Diff 与两侧语法高亮。
///
/// `left_highlight_path` / `right_highlight_path` 只用于语法选择（可以不同于用于
/// Hunk ID 的 `path`，例如重命名时左侧使用旧路径）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_from_bytes(
    path: &str,
    old_path: Option<&str>,
    status: FileStatus,
    left_bytes: &[u8],
    right_bytes: &[u8],
    left_highlight_path: &str,
    right_highlight_path: &str,
    options: &DiffOptions,
    cancel: &AtomicBool,
    slot: &SyntaxSlot,
) -> Result<PreparedDiff, JobError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    check_size(left_bytes)?;
    check_size(right_bytes)?;
    let left_doc = decode_text(left_bytes)?;
    let right_doc = decode_text(right_bytes)?;
    let (Some(left_doc), Some(right_doc)) = (left_doc, right_doc) else {
        return Ok(binary_prepared(path, left_bytes, right_bytes, options));
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    let diff = diff_file_cancellable(
        path, old_path, status, &left_doc, &right_doc, options, cancel,
    )
    .map_err(|error| match error {
        DiffError::Cancelled => JobError::Cancelled,
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(JobError::Cancelled);
    }
    let highlighter = shared_highlighter(slot);
    let left_syntax = highlight_side(
        highlighter.as_deref(),
        left_highlight_path,
        &left_doc,
        cancel,
    )?;
    let right_syntax = highlight_side(
        highlighter.as_deref(),
        right_highlight_path,
        &right_doc,
        cancel,
    )?;
    Ok(PreparedDiff {
        diff,
        left: Arc::new(left_doc),
        right: Arc::new(right_doc),
        left_syntax,
        right_syntax,
    })
}

/// 重新计算已有文档的 Diff（不重新读取内容、不重算语法高亮）。
pub(crate) fn recompute_diff(
    path: &str,
    old_path: Option<&str>,
    status: FileStatus,
    left: &TextDocument,
    right: &TextDocument,
    options: &DiffOptions,
    cancel: &AtomicBool,
) -> Result<FileDiff, JobError> {
    diff_file_cancellable(path, old_path, status, left, right, options, cancel).map_err(|error| {
        match error {
            DiffError::Cancelled => JobError::Cancelled,
        }
    })
}

/// 检查单侧字节数是否超过文件大小上限。
fn check_size(bytes: &[u8]) -> Result<(), JobError> {
    let bytes_len = bytes.len() as u64;
    if bytes_len > MAX_FILE_BYTES {
        Err(JobError::Message(too_large_message(bytes_len)))
    } else {
        Ok(())
    }
}

/// 解码一侧字节：二进制返回 `Ok(None)`，其他解码错误返回提示消息。
fn decode_text(bytes: &[u8]) -> Result<Option<TextDocument>, JobError> {
    match TextDocument::from_bytes(bytes) {
        Ok(document) => Ok(Some(document)),
        Err(LoadError::Binary { .. }) => Ok(None),
        Err(error) => Err(JobError::Message(format!("解码失败：{error}"))),
    }
}

/// 构造二进制 Diff（状态 `Binary`，无 hunk / 行，语法高亮为空）。
fn binary_prepared(
    path: &str,
    left_bytes: &[u8],
    right_bytes: &[u8],
    options: &DiffOptions,
) -> PreparedDiff {
    let diff = diff_bytes(path, left_bytes, right_bytes, options);
    PreparedDiff {
        diff,
        left: Arc::new(TextDocument::from_text("")),
        right: Arc::new(TextDocument::from_text("")),
        left_syntax: None,
        right_syntax: None,
    }
}

/// 高亮一侧文档；高亮器缺失或非法主题时返回 `None`，取消时返回 [`JobError::Cancelled`]。
fn highlight_side(
    highlighter: Option<&SyntaxHighlighter>,
    path: &str,
    document: &TextDocument,
    cancel: &AtomicBool,
) -> Result<Option<HighlightedDocument>, JobError> {
    let Some(highlighter) = highlighter else {
        return Ok(None);
    };
    match highlighter.highlight_document_cancellable(path, document, MAX_SYNTAX_LINE_LIMIT, cancel)
    {
        Ok(highlighted) => Ok(Some(highlighted)),
        Err(SyntaxError::Cancelled) => Err(JobError::Cancelled),
        Err(error) => {
            tracing::warn!(target: "workbench", "syntax highlight failed: {error}");
            Ok(None)
        }
    }
}

/// 路径对应的简短显示名（优先文件名，否则完整路径）。
pub(crate) fn file_display_name(path: &std::path::Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_status_inference() {
        assert_eq!(infer_compare_status(b"", b"x"), FileStatus::Added);
        assert_eq!(infer_compare_status(b"x", b""), FileStatus::Deleted);
        assert_eq!(infer_compare_status(b"x", b"y"), FileStatus::Modified);
        assert_eq!(infer_compare_status(b"", b""), FileStatus::Modified);
    }

    #[test]
    fn prepare_from_bytes_marks_binary() {
        let cancel = AtomicBool::new(false);
        let slot = new_syntax_slot();
        let prepared = prepare_from_bytes(
            "a.bin",
            None,
            FileStatus::Modified,
            b"a\0b",
            b"c\0d",
            "a.bin",
            "a.bin",
            &DiffOptions::default(),
            &cancel,
            &slot,
        )
        .expect("binary diff should be prepared");
        assert!(prepared.diff.is_binary());
        assert!(prepared.left_syntax.is_none());
        assert!(prepared.right_syntax.is_none());
        assert_eq!(prepared.left.line_count(), 0);
    }

    #[test]
    fn prepare_from_bytes_diff_skips_syntax_for_empty_plain_paths() {
        let cancel = AtomicBool::new(false);
        let slot = new_syntax_slot();
        let prepared = prepare_from_bytes(
            "a.txt",
            None,
            FileStatus::Modified,
            b"one\ntwo\n",
            b"one\nthree\n",
            "a.txt",
            "a.txt",
            &DiffOptions::default(),
            &cancel,
            &slot,
        )
        .expect("text diff should be prepared");
        assert!(!prepared.diff.is_binary());
        assert_eq!(prepared.diff.hunks.len(), 1);
        assert_eq!(prepared.left.line_count(), 2);
        assert_eq!(prepared.right.line_count(), 2);
        assert!(prepared.left_syntax.is_some());
        assert!(prepared.right_syntax.is_some());
    }

    #[test]
    fn prepare_from_bytes_honours_cancellation() {
        let cancel = AtomicBool::new(true);
        let slot = new_syntax_slot();
        let result = prepare_from_bytes(
            "a.txt",
            None,
            FileStatus::Modified,
            b"a\n",
            b"b\n",
            "a.txt",
            "a.txt",
            &DiffOptions::default(),
            &cancel,
            &slot,
        );
        assert!(matches!(result, Err(JobError::Cancelled)));
    }
}
