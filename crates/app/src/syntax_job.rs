//! 视口懒语法高亮：响应 `DiffView` 的 [`SyntaxRangeRequested`]，在后台用
//! [`IncrementalHighlighter`] 计算请求区间，再由宿主回传 `DiffView::set_syntax_spans`。
//!
//! 打开文件只做读取 / 解码 / 行级 Diff；整篇文档的语法高亮改为按可视区间按需计算，
//! 避免大文件（数千到上万行）每次点击都要等整篇高亮完成才显示 Diff。
//!
//! 每份文档（侧 × 主题 × 语法路径 × 文档实例）缓存一个增量高亮器，跨请求复用检查点与
//! 已扫描行的 span；切换文件 / 主题时由宿主丢弃旧实例（键不匹配时重新创建）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rw_diff_engine::{IncrementalHighlighter, SyntaxError, SyntaxSpan, TextDocument};
use rw_ui_diff::DiffSide;

use crate::diff_job::{SyntaxSlot, shared_highlighter};

/// 某一侧缓存的增量高亮器及其键。
struct CachedSyntax {
    theme: &'static str,
    path: String,
    document: Arc<TextDocument>,
    incremental: Arc<IncrementalHighlighter>,
}

/// 两侧各缓存一个增量高亮器（默认空）。
#[derive(Default)]
pub(crate) struct SyntaxCache {
    left: Option<CachedSyntax>,
    right: Option<CachedSyntax>,
}

impl SyntaxCache {
    /// 取（必要时创建）某一侧的增量高亮器；共享高亮器初始化失败时返回 `None`。
    fn get_or_create(
        &mut self,
        side: DiffSide,
        slot: &SyntaxSlot,
        theme: &'static str,
        path: &str,
        document: &Arc<TextDocument>,
    ) -> Option<Arc<IncrementalHighlighter>> {
        let existing = match side {
            DiffSide::Left => self.left.as_ref(),
            DiffSide::Right => self.right.as_ref(),
        };
        if let Some(cached) = existing
            && cached.theme == theme
            && cached.path == path
            && Arc::ptr_eq(&cached.document, document)
        {
            return Some(cached.incremental.clone());
        }
        let highlighter = shared_highlighter(slot)?;
        let incremental = Arc::new(highlighter.incremental(path, document.clone()));
        let entry = CachedSyntax {
            theme,
            path: path.to_string(),
            document: document.clone(),
            incremental: incremental.clone(),
        };
        match side {
            DiffSide::Left => self.left = Some(entry),
            DiffSide::Right => self.right = Some(entry),
        }
        Some(incremental)
    }
}

/// 一次视口语法高亮请求所需的全部输入（[`highlight_range`] 的参数）。
pub(crate) struct RangeRequest<'a> {
    /// 当前主题对应的共享语法高亮器槽。
    pub slot: &'a SyntaxSlot,
    /// 增量高亮器缓存（每侧一个）。
    pub cache: &'a Arc<Mutex<SyntaxCache>>,
    /// 要高亮的代码侧。
    pub side: DiffSide,
    /// 高亮主题名（`settings::SYNTAX_THEME_*`）。
    pub theme: &'static str,
    /// 语法选择用的路径（重命名时左侧为旧路径）。
    pub path: &'a str,
    /// 该侧文档（与缓存条目按实例指针比较）。
    pub document: &'a Arc<TextDocument>,
    /// 起始行下标（0 开始，包含）。
    pub start_line: usize,
    /// 结束行下标（0 开始，不包含）。
    pub end_line: usize,
    /// 取消标志（切换文件 / 重新加载时置位）。
    pub cancel: &'a AtomicBool,
}

/// 在后台线程高亮某一侧 `[start_line, end_line)`（0 开始，越界自动钳制）。
///
/// 返回的 `spans[i]` 对应文档行 `start_line + i`；空行 / 无语法时为空 `Vec`。
/// 高亮器初始化失败时返回与请求范围等长的空 span，避免宿主反复请求。
pub(crate) fn highlight_range(
    request: RangeRequest<'_>,
) -> Result<Vec<Vec<SyntaxSpan>>, SyntaxError> {
    let RangeRequest {
        slot,
        cache,
        side,
        theme,
        path,
        document,
        start_line,
        end_line,
        cancel,
    } = request;
    if cancel.load(Ordering::Relaxed) {
        return Err(SyntaxError::Cancelled);
    }
    let incremental = {
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cancel.load(Ordering::Relaxed) {
            return Err(SyntaxError::Cancelled);
        }
        guard.get_or_create(side, slot, theme, path, document)
    };
    let Some(incremental) = incremental else {
        let total = document.line_count();
        let start = start_line.min(total);
        let end = end_line.min(total).max(start);
        return Ok(vec![Vec::new(); end - start]);
    };
    let range = incremental.highlight_range_cancellable(start_line, end_line, cancel)?;
    Ok(range.spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff_job::new_syntax_slot;
    use crate::settings::SYNTAX_THEME_DARK;

    fn document(text: &str) -> Arc<TextDocument> {
        Arc::new(TextDocument::from_text(text))
    }

    fn request<'a>(
        slot: &'a SyntaxSlot,
        cache: &'a Arc<Mutex<SyntaxCache>>,
        side: DiffSide,
        path: &'a str,
        document: &'a Arc<TextDocument>,
        cancel: &'a AtomicBool,
    ) -> RangeRequest<'a> {
        RangeRequest {
            slot,
            cache,
            side,
            theme: SYNTAX_THEME_DARK,
            path,
            document,
            start_line: 0,
            end_line: document.line_count(),
            cancel,
        }
    }

    #[test]
    fn highlight_range_returns_spans_for_requested_lines_and_caches() {
        let slot = new_syntax_slot();
        let cache = Arc::new(Mutex::new(SyntaxCache::default()));
        let doc = document("fn main() {\n    let x = 1;\n}\n");
        let cancel = AtomicBool::new(false);
        let req = || request(&slot, &cache, DiffSide::Right, "main.rs", &doc, &cancel);
        let spans = highlight_range(req()).expect("highlight");
        assert_eq!(spans.len(), 3);
        assert!(!spans[0].is_empty(), "keyword line should have spans");
        // 第二次请求同一区间命中高亮器缓存（同一实例复用）。
        let again = highlight_range(req()).expect("cached highlight");
        assert_eq!(again, spans);
    }

    #[test]
    fn switching_document_replaces_cached_highlighter() {
        let slot = new_syntax_slot();
        let cache = Arc::new(Mutex::new(SyntaxCache::default()));
        let first = document("let a = 1;\n");
        let second = document("let b = 2;\n");
        let cancel = AtomicBool::new(false);
        let one = highlight_range(request(
            &slot,
            &cache,
            DiffSide::Left,
            "a.rs",
            &first,
            &cancel,
        ))
        .expect("first");
        assert_eq!(one.len(), 1);
        let two = highlight_range(request(
            &slot,
            &cache,
            DiffSide::Left,
            "b.rs",
            &second,
            &cancel,
        ))
        .expect("second");
        assert_eq!(two.len(), 1);
        assert!(!two[0].is_empty());
        // 缓存槽确实换成了第二份文档的高亮器（而不是复用旧实例）。
        let guard = cache.lock().expect("cache lock");
        let cached = guard.left.as_ref().expect("left cached");
        assert_eq!(cached.path, "b.rs");
        assert!(Arc::ptr_eq(&cached.document, &second));
        assert!(!Arc::ptr_eq(&cached.document, &first));
    }

    #[test]
    fn cancelled_request_returns_cancelled() {
        let slot = new_syntax_slot();
        let cache = Arc::new(Mutex::new(SyntaxCache::default()));
        let doc = document("let a = 1;\n");
        let cancel = AtomicBool::new(true);
        let result = highlight_range(request(
            &slot,
            &cache,
            DiffSide::Right,
            "a.rs",
            &doc,
            &cancel,
        ));
        assert!(matches!(result, Err(SyntaxError::Cancelled)));
    }
}
