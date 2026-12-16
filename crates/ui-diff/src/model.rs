//! 与 GPUI 无关的代码面板视图模型（[`PaneModel`]）。
//!
//! 本模块只依赖标准库与 `rw-diff-engine` 的 [`TextDocument`]，不引入任何 GPUI 类型，
//! 因此可以在普通单元测试中完整验证：
//!
//! - 文档状态机（空 / 加载中 / 就绪 / 错误）；
//! - 光标、翻页、首尾行与程序化滚动请求；
//! - 跳转行输入的解析与校验；
//! - 查找（中文、emoji、大小写不敏感、回绕导航）；
//! - 字号范围（9..=32 px，默认 13 px）与行高 / 视口行数；
//! - 长行水平滚动范围与偏移钳制。
//!
//! GPUI 视图（[`crate::code_pane`]）只负责渲染与把用户输入转发给本模型。

use std::ops::Range;

use rw_diff_engine::TextDocument;

/// 默认字号（逻辑像素）。
pub const DEFAULT_FONT_SIZE_PX: f32 = 13.0;
/// 默认等宽字体族（渲染时回退 Consolas / 微软雅黑 UI）。
pub const DEFAULT_FONT_FAMILY: &str = "Cascadia Mono";
/// 允许的最小字号（逻辑像素）。
pub const MIN_FONT_SIZE_PX: f32 = 9.0;
/// 允许的最大字号（逻辑像素）。
pub const MAX_FONT_SIZE_PX: f32 = 32.0;
/// 每次调整字号的步长（逻辑像素）。
pub const FONT_SIZE_STEP_PX: f32 = 1.0;
/// 模型在尚未测量到面板尺寸时使用的默认视口行数。
pub const DEFAULT_VIEWPORT_ROWS: usize = 30;

/// 等宽字体字宽与字号的比例（Cascadia Mono / Consolas 约 0.6 em）。
const CHAR_WIDTH_RATIO: f32 = 0.6;
/// 行高与字号的比例（13 px 字号对应约 22 px 行高）。
const LINE_HEIGHT_RATIO: f32 = 1.7;
/// 行高至少比字号多出的像素，保证上下留白。
const LINE_HEIGHT_EXTRA_PX: f32 = 4.0;
/// 行号栏左侧与右侧的最小留白（像素）。
const GUTTER_PADDING_PX: f32 = 24.0;
/// 行号栏最小宽度（像素）。
const GUTTER_MIN_WIDTH_PX: f32 = 46.0;
/// 代码文本区左内边距（像素）。
const CODE_LEFT_PADDING_PX: f32 = 12.0;
/// 代码文本区右内边距（像素），保证滚动到末尾时最后一个字符不贴边。
const CODE_RIGHT_PADDING_PX: f32 = 24.0;
/// 错误信息中回显输入的最大字符数。
const MAX_ECHO_CHARS: usize = 24;

/// 面板内容的加载状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneStatus {
    /// 尚未加载任何文件（显示 `Ctrl+O 打开文件` 提示）。
    Empty,
    /// 正在后台加载 / 解码。
    Loading,
    /// 文档已就绪。
    Ready,
    /// 加载失败（二进制文件、IO 错误、文件过大等），附带面向用户的错误信息。
    Error(String),
}

/// 程序化滚动策略，由视图映射为 `UniformList` 的滚动方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPolicy {
    /// 不改变滚动位置（例如点击当前可见行）。
    None,
    /// 仅在目标行不可见时做最小滚动。
    Nearest,
    /// 将目标行滚动到视口顶部。
    Top,
    /// 将目标行滚动到视口垂直居中。
    Center,
    /// 将目标行滚动到视口底部。
    Bottom,
}

/// 模型向视图发出的滚动请求（行号从 0 开始）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollRequest {
    /// 目标行（0 开始）。
    pub line: usize,
    /// 滚动策略。
    pub policy: ScrollPolicy,
}

/// 一次查找命中：行号从 0 开始，字节范围位于该行内容（不含行终止符）之内。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindMatch {
    /// 所在行（0 开始）。
    pub line: usize,
    /// 命中在行内容中的起始字节偏移（UTF-8 字符边界）。
    pub start_byte: usize,
    /// 命中在行内容中的结束字节偏移（UTF-8 字符边界，不含）。
    pub end_byte: usize,
}

impl FindMatch {
    /// 命中的字节范围，可直接用于 `StyledText` 高亮。
    pub fn byte_range(&self) -> Range<usize> {
        self.start_byte..self.end_byte
    }
}

/// 跳转行输入校验错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoToLineError {
    /// 当前面板没有已加载的文档。
    NoDocument,
    /// 输入为空（或仅空白）。
    Empty,
    /// 输入包含非数字字符；字段为去除首尾空白后的原始输入。
    NotADigit(String),
    /// 行号不是正整数或超出文档范围。
    OutOfRange {
        /// 请求的行号（1 开始；数字过大时为 `u64::MAX`）。
        requested: u64,
        /// 当前文档总行数。
        line_count: usize,
    },
}

impl GoToLineError {
    /// 用于状态栏的中文提示文本。
    pub fn message(&self) -> String {
        match self {
            GoToLineError::NoDocument => "当前面板没有可跳转的文档".to_string(),
            GoToLineError::Empty => "请输入行号".to_string(),
            GoToLineError::NotADigit(input) => {
                let echo: String = input.chars().take(MAX_ECHO_CHARS).collect();
                format!("行号无效：\"{echo}\" 不是数字")
            }
            GoToLineError::OutOfRange {
                requested,
                line_count,
            } => {
                if *line_count == 0 {
                    "当前文档没有行，无法跳转".to_string()
                } else {
                    format!("行号超出范围：{requested}（有效范围 1..={line_count}）")
                }
            }
        }
    }
}

/// 在纯文本中解析“跳转到第 N 行”的输入（1 开始）。
///
/// 规则：去除首尾空白后必须全部是 ASCII 数字，且 `1 <= N <= line_count`。
/// 返回 0 开始的行号。该函数不检查文档是否存在，调用方应先检查。
pub fn parse_go_to_line(input: &str, line_count: usize) -> Result<usize, GoToLineError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(GoToLineError::Empty);
    }
    if !trimmed.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(GoToLineError::NotADigit(trimmed.to_string()));
    }
    let requested = trimmed.parse::<u64>().unwrap_or(u64::MAX);
    if requested == 0 || requested > line_count as u64 {
        return Err(GoToLineError::OutOfRange {
            requested,
            line_count,
        });
    }
    Ok((requested - 1) as usize)
}

/// 等宽字体在给定字号下的字宽（逻辑像素）。
pub fn char_width_px(font_size_px: f32) -> f32 {
    font_size_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX) * CHAR_WIDTH_RATIO
}

/// 给定字号对应的行高（逻辑像素）。
pub fn row_height_px(font_size_px: f32) -> f32 {
    let size = font_size_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX);
    (size * LINE_HEIGHT_RATIO)
        .round()
        .max(size + LINE_HEIGHT_EXTRA_PX)
}

/// 根据垂直滚动偏移计算视口顶部行（0 开始）。
///
/// GPUI 的滚动偏移向下为负值；这里对部分可见的首行向下取整。
pub fn top_row_for_offset(offset_y_px: f32, row_height_px: f32) -> usize {
    if !offset_y_px.is_finite() || !row_height_px.is_finite() || row_height_px <= 0.0 {
        return 0;
    }
    let top = (-offset_y_px / row_height_px).floor();
    if top <= 0.0 { 0 } else { top as usize }
}

/// 查找状态：查询文本、全部命中与当前命中索引。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindState {
    query: String,
    matches: Vec<FindMatch>,
    current: Option<usize>,
}

impl FindState {
    /// 当前查询文本。
    pub fn query(&self) -> &str {
        &self.query
    }

    /// 文档中全部命中（按行号、再按起始字节升序排列，互不重叠）。
    pub fn matches(&self) -> &[FindMatch] {
        &self.matches
    }

    /// 命中总数。
    pub fn total(&self) -> usize {
        self.matches.len()
    }

    /// 当前命中在 [`FindState::matches`] 中的索引。
    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    /// 当前命中的信息。
    pub fn current(&self) -> Option<FindMatch> {
        self.current
            .and_then(|index| self.matches.get(index).copied())
    }

    /// 供状态栏显示的 `(当前序号, 总数)`，序号从 1 开始；没有当前命中时为 `None`。
    pub fn position(&self) -> Option<(usize, usize)> {
        let index = self.current?;
        Some((index + 1, self.matches.len()))
    }

    /// 某一行的全部命中（连续切片；没有命中时为空切片）。
    pub fn matches_on_line(&self, line: usize) -> &[FindMatch] {
        let start = self.matches.partition_point(|hit| hit.line < line);
        let rest = &self.matches[start..];
        let len = rest.partition_point(|hit| hit.line == line);
        &rest[..len]
    }

    /// 重新设置查询文本：重新扫描文档并把当前命中重置为 `None`。
    pub fn set_query(&mut self, query: &str, document: Option<&TextDocument>) {
        self.query = query.to_string();
        self.matches = match document {
            Some(doc) if !query.is_empty() => find_matches(doc, query),
            _ => Vec::new(),
        };
        self.current = None;
    }

    /// 选中下一个命中（末尾回绕；当前未选中任何命中时选第一个），返回新选中的命中。
    pub fn select_next(&mut self) -> Option<FindMatch> {
        let total = self.matches.len();
        if total == 0 {
            self.current = None;
            return None;
        }
        let index = match self.current {
            Some(current) => (current + 1) % total,
            None => 0,
        };
        self.current = Some(index);
        self.matches.get(index).copied()
    }

    /// 选中上一个命中（头部回绕；当前未选中任何命中时选最后一个），返回新选中的命中。
    pub fn select_previous(&mut self) -> Option<FindMatch> {
        let total = self.matches.len();
        if total == 0 {
            self.current = None;
            return None;
        }
        let index = match self.current {
            Some(current) => (current + total - 1) % total,
            None => total - 1,
        };
        self.current = Some(index);
        self.matches.get(index).copied()
    }
}

/// 在文档中执行大小写不敏感的纯文本查找。
///
/// - 空查询返回空集合；
/// - 中文与 emoji 按 Unicode 标量逐字符匹配（emoji 的 UTF-8 字节范围原样返回）；
/// - 拉丁字母按 `char::to_lowercase` 折叠，大小写不同也能命中，但高亮范围仍指向
///   原文的字节边界；
/// - 同一行内的命中互不重叠，按起始位置升序返回。
pub fn find_matches(document: &TextDocument, query: &str) -> Vec<FindMatch> {
    let needle = lowercase_chars(query);
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for line_index in 0..document.line_count() {
        let Some(line) = document.line(line_index) else {
            continue;
        };
        collect_line_matches(line_index, line, &needle, &mut matches);
    }
    matches
}

/// 把字符串折叠为小写字符序列（Unicode 感知）。
fn lowercase_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// 收集单行内的全部命中。
fn collect_line_matches(line_index: usize, line: &str, needle: &[char], out: &mut Vec<FindMatch>) {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    if chars.is_empty() {
        return;
    }
    let mut start = 0usize;
    while start < chars.len() {
        match match_at(&chars, start, needle, line.len()) {
            Some((end_char, end_byte)) => {
                out.push(FindMatch {
                    line: line_index,
                    start_byte: chars[start].0,
                    end_byte,
                });
                start = if end_char > start {
                    end_char
                } else {
                    start + 1
                };
            }
            None => start += 1,
        }
    }
}

/// 尝试从 `chars[start]` 开始匹配 `needle`，返回 `(结束字符索引, 结束字节偏移)`。
fn match_at(
    chars: &[(usize, char)],
    start: usize,
    needle: &[char],
    line_len: usize,
) -> Option<(usize, usize)> {
    let mut matched = 0usize;
    let mut cursor = start;
    while matched < needle.len() {
        let &(_, hay_char) = chars.get(cursor)?;
        for lower in hay_char.to_lowercase() {
            if needle.get(matched) != Some(&lower) {
                return None;
            }
            matched += 1;
        }
        cursor += 1;
    }
    let end_byte = chars.get(cursor).map_or(line_len, |&(byte, _)| byte);
    Some((cursor, end_byte))
}

/// 单个代码面板的视图模型。
///
/// 持有文档（[`TextDocument`]）、光标行、视口尺寸、程序化滚动请求、查找状态、
/// 字号与水平滚动偏移。所有字段私有，外部通过有语义的方法修改状态。
#[derive(Clone, Debug)]
pub struct PaneModel {
    status: PaneStatus,
    document: Option<TextDocument>,
    display_name: String,
    cursor_line: usize,
    viewport_rows: usize,
    viewport_width_px: f32,
    viewport_height_px: f32,
    scroll_target: Option<ScrollRequest>,
    find: FindState,
    font_size_px: f32,
    h_offset_px: f32,
}

impl Default for PaneModel {
    fn default() -> Self {
        Self::new()
    }
}

impl PaneModel {
    /// 创建空面板模型（默认字号 13 px）。
    pub fn new() -> Self {
        Self {
            status: PaneStatus::Empty,
            document: None,
            display_name: "未打开文件".to_string(),
            cursor_line: 0,
            viewport_rows: DEFAULT_VIEWPORT_ROWS,
            viewport_width_px: 0.0,
            viewport_height_px: 0.0,
            scroll_target: None,
            find: FindState::default(),
            font_size_px: DEFAULT_FONT_SIZE_PX,
            h_offset_px: 0.0,
        }
    }

    // ---- 状态与文档 -------------------------------------------------------

    /// 当前加载状态。
    pub fn status(&self) -> &PaneStatus {
        &self.status
    }

    /// 当前文档（仅就绪时存在）。
    pub fn document(&self) -> Option<&TextDocument> {
        self.document.as_ref()
    }

    /// 面板显示名（文件名或示例名）。
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// 是否已有就绪文档。
    pub fn has_document(&self) -> bool {
        self.document.is_some()
    }

    /// 文档总行数；无文档时为 0。
    pub fn line_count(&self) -> usize {
        self.document.as_ref().map_or(0, TextDocument::line_count)
    }

    /// 读取某一行内容；越界或无文档时返回 `None`。
    pub fn line_text(&self, line: usize) -> Option<&str> {
        self.document.as_ref()?.line(line)
    }

    /// 进入加载状态：清除旧文档、光标与查找状态。
    pub fn begin_loading(&mut self, display_name: impl Into<String>) {
        self.status = PaneStatus::Loading;
        self.document = None;
        self.display_name = display_name.into();
        self.reset_view_state();
    }

    /// 设置加载失败状态；保留显示名并清除旧文档。
    pub fn set_error(&mut self, display_name: impl Into<String>, message: impl Into<String>) {
        self.status = PaneStatus::Error(message.into());
        self.document = None;
        self.display_name = display_name.into();
        self.reset_view_state();
    }

    /// 重置为空状态（未打开文件）。
    pub fn set_empty(&mut self) {
        self.status = PaneStatus::Empty;
        self.document = None;
        self.display_name = "未打开文件".to_string();
        self.reset_view_state();
    }

    /// 安装已加载的文档：光标回到第 1 行、滚动到顶部、清除水平偏移与查找状态。
    pub fn set_document(&mut self, document: TextDocument, display_name: impl Into<String>) {
        self.status = PaneStatus::Ready;
        self.document = Some(document);
        self.display_name = display_name.into();
        self.reset_view_state();
        if self.line_count() > 0 {
            self.scroll_target = Some(ScrollRequest {
                line: 0,
                policy: ScrollPolicy::Top,
            });
        }
    }

    /// 清除与当前文档绑定的视图状态（光标、滚动、查找、水平偏移）。
    fn reset_view_state(&mut self) {
        self.cursor_line = 0;
        self.scroll_target = None;
        self.find = FindState::default();
        self.h_offset_px = 0.0;
    }

    // ---- 光标与滚动 -------------------------------------------------------

    /// 当前光标行（0 开始）。
    pub fn cursor_line(&self) -> usize {
        self.cursor_line
    }

    /// 状态栏显示用的 1 开始光标行号；无文档时为 `None`，空文档为 `Some(0)`。
    pub fn cursor_display_line(&self) -> Option<usize> {
        if !self.has_document() {
            return None;
        }
        if self.line_count() == 0 {
            Some(0)
        } else {
            Some(self.cursor_line + 1)
        }
    }

    /// 视口一次可见的行数。
    pub fn viewport_rows(&self) -> usize {
        self.viewport_rows
    }

    /// 视口宽度（逻辑像素）。
    pub fn viewport_width_px(&self) -> f32 {
        self.viewport_width_px
    }

    /// 设置视口可见行数（最小为 1）。
    pub fn set_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows.max(1);
    }

    /// 设置视口像素尺寸，重新计算可见行数并钳制水平偏移。
    ///
    /// 返回水平偏移是否因钳制而改变。
    pub fn set_viewport_size(&mut self, width_px: f32, height_px: f32) -> bool {
        let width = if width_px.is_finite() {
            width_px.max(1.0)
        } else {
            1.0
        };
        let height = if height_px.is_finite() {
            height_px.max(1.0)
        } else {
            1.0
        };
        let rows = (height / self.row_height_px()).floor();
        let rows = if rows.is_finite() && rows >= 1.0 {
            rows as usize
        } else {
            1
        };
        self.viewport_width_px = width;
        self.viewport_height_px = height;
        self.viewport_rows = rows;
        self.clamp_h_offset()
    }

    /// 取出并清除待应用的滚动请求。
    pub fn take_scroll_target(&mut self) -> Option<ScrollRequest> {
        self.scroll_target.take()
    }

    /// 请求滚动到当前光标行。
    pub fn request_scroll_to_cursor(&mut self, policy: ScrollPolicy) {
        if self.line_count() > 0 && policy != ScrollPolicy::None {
            self.scroll_target = Some(ScrollRequest {
                line: self.cursor_line,
                policy,
            });
        }
    }

    /// 把光标设置到指定行（越界时钳制到合法范围），并按策略请求滚动。
    pub fn set_cursor_line(&mut self, line: usize, policy: ScrollPolicy) {
        let count = self.line_count();
        if count == 0 {
            self.cursor_line = 0;
            return;
        }
        let clamped = line.min(count - 1);
        self.cursor_line = clamped;
        if policy != ScrollPolicy::None {
            self.scroll_target = Some(ScrollRequest {
                line: clamped,
                policy,
            });
        }
    }

    /// 光标上移一行。
    pub fn move_cursor_up(&mut self) {
        if self.line_count() == 0 || self.cursor_line == 0 {
            return;
        }
        self.set_cursor_line(self.cursor_line - 1, ScrollPolicy::Nearest);
    }

    /// 光标下移一行。
    pub fn move_cursor_down(&mut self) {
        let count = self.line_count();
        if count == 0 || self.cursor_line + 1 >= count {
            return;
        }
        self.set_cursor_line(self.cursor_line + 1, ScrollPolicy::Nearest);
    }

    /// 光标上翻一页（移动 `viewport_rows` 行）。
    pub fn page_up(&mut self) {
        let count = self.line_count();
        if count == 0 || self.cursor_line == 0 {
            return;
        }
        let target = self.cursor_line.saturating_sub(self.viewport_rows);
        self.set_cursor_line(target, ScrollPolicy::Nearest);
    }

    /// 光标下翻一页（移动 `viewport_rows` 行）。
    pub fn page_down(&mut self) {
        let count = self.line_count();
        if count == 0 || self.cursor_line + 1 >= count {
            return;
        }
        let target = self.cursor_line.saturating_add(self.viewport_rows);
        self.set_cursor_line(target, ScrollPolicy::Nearest);
    }

    /// 光标跳到第一行并滚动到顶部。
    pub fn move_cursor_home(&mut self) {
        if self.line_count() == 0 {
            return;
        }
        self.set_cursor_line(0, ScrollPolicy::Top);
    }

    /// 光标跳到最后一行并确保其可见。
    pub fn move_cursor_end(&mut self) {
        let count = self.line_count();
        if count == 0 {
            return;
        }
        self.set_cursor_line(count - 1, ScrollPolicy::Nearest);
    }

    /// 解析并执行“跳转到行”输入；成功时把光标移到目标行并居中滚动。
    pub fn go_to_line(&mut self, input: &str) -> Result<usize, GoToLineError> {
        if !self.has_document() {
            return Err(GoToLineError::NoDocument);
        }
        let line = parse_go_to_line(input, self.line_count())?;
        self.set_cursor_line(line, ScrollPolicy::Center);
        Ok(line)
    }

    // ---- 字号 -------------------------------------------------------------

    /// 当前字号（逻辑像素）。
    pub fn font_size_px(&self) -> f32 {
        self.font_size_px
    }

    /// 当前行高（逻辑像素）。
    pub fn row_height_px(&self) -> f32 {
        row_height_px(self.font_size_px)
    }

    /// 当前字宽（逻辑像素）。
    pub fn char_width_px(&self) -> f32 {
        char_width_px(self.font_size_px)
    }

    /// 设置字号（钳制到 `9..=32`），同步更新视口行数并重新钳制水平偏移。
    ///
    /// 返回实际生效的字号。
    pub fn set_font_size_px(&mut self, font_size_px: f32) -> f32 {
        let clamped = if font_size_px.is_finite() {
            font_size_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX)
        } else {
            DEFAULT_FONT_SIZE_PX
        };
        self.font_size_px = clamped;
        if self.viewport_height_px > 0.0 {
            let rows = (self.viewport_height_px / self.row_height_px()).floor();
            self.viewport_rows = if rows.is_finite() && rows >= 1.0 {
                rows as usize
            } else {
                1
            };
        }
        let _ = self.clamp_h_offset();
        self.font_size_px
    }

    /// 增大字号一档，返回实际字号。
    pub fn increase_font_size(&mut self) -> f32 {
        self.set_font_size_px(self.font_size_px + FONT_SIZE_STEP_PX)
    }

    /// 减小字号一档，返回实际字号。
    pub fn decrease_font_size(&mut self) -> f32 {
        self.set_font_size_px(self.font_size_px - FONT_SIZE_STEP_PX)
    }

    /// 恢复默认字号 13 px，返回实际字号。
    pub fn reset_font_size(&mut self) -> f32 {
        self.set_font_size_px(DEFAULT_FONT_SIZE_PX)
    }

    // ---- 水平滚动范围 -----------------------------------------------------

    /// 行号栏宽度（逻辑像素）：随最大行号位数与字号变化。
    pub fn gutter_width_px(&self) -> f32 {
        let digits = self.line_count().max(1).to_string().len() as f32;
        (digits * self.char_width_px() + GUTTER_PADDING_PX).max(GUTTER_MIN_WIDTH_PX)
    }

    /// 内容总宽度：行号栏 + 文本区左右内边距 + 最长行宽度。
    pub fn content_width_px(&self) -> f32 {
        let Some(doc) = &self.document else {
            return self.viewport_width_px;
        };
        let text_width = doc.max_line_chars() as f32 * self.char_width_px();
        self.gutter_width_px() + CODE_LEFT_PADDING_PX + text_width + CODE_RIGHT_PADDING_PX
    }

    /// 最大水平偏移（不小于 0）。
    pub fn max_h_offset_px(&self) -> f32 {
        if self.document.is_none() {
            return 0.0;
        }
        (self.content_width_px() - self.viewport_width_px).max(0.0)
    }

    /// 当前水平滚动偏移（像素，向右滚动为正）。
    pub fn h_offset_px(&self) -> f32 {
        self.h_offset_px
    }

    /// 按增量滚动水平偏移（正数向右），返回钳制后的新偏移。
    pub fn scroll_horizontal_by(&mut self, delta_px: f32) -> f32 {
        if self.document.is_none() {
            self.h_offset_px = 0.0;
            return 0.0;
        }
        if !delta_px.is_finite() {
            return self.h_offset_px;
        }
        let max = self.max_h_offset_px();
        self.h_offset_px = (self.h_offset_px + delta_px).clamp(0.0, max);
        self.h_offset_px
    }

    /// 把水平偏移复位到 0。
    pub fn reset_h_offset(&mut self) {
        self.h_offset_px = 0.0;
    }

    /// 把水平偏移钳制到 `0..=max_h_offset_px()`；返回是否发生改变。
    fn clamp_h_offset(&mut self) -> bool {
        let max = self.max_h_offset_px();
        let clamped = if self.h_offset_px.is_finite() {
            self.h_offset_px.clamp(0.0, max)
        } else {
            0.0
        };
        let changed = (clamped - self.h_offset_px).abs() > 0.01;
        self.h_offset_px = clamped;
        changed
    }

    // ---- 查找 -------------------------------------------------------------

    /// 当前查找状态。
    pub fn find(&self) -> &FindState {
        &self.find
    }

    /// 设置查找文本并重新扫描当前文档；当前命中重置为 `None`。
    pub fn set_find_query(&mut self, query: &str) {
        self.find.set_query(query, self.document.as_ref());
    }

    /// 跳到下一个命中（从当前光标行开始，末尾回绕到第一个）。
    pub fn find_next(&mut self) -> Option<FindMatch> {
        let total = self.find.matches.len();
        if total == 0 {
            self.find.current = None;
            return None;
        }
        let index = match self.find.current {
            Some(current) => (current + 1) % total,
            None => {
                let index = self
                    .find
                    .matches
                    .partition_point(|hit| hit.line < self.cursor_line);
                if index >= total { 0 } else { index }
            }
        };
        self.select_find_match(index)
    }

    /// 跳到上一个命中（头部回绕到最后一个）。
    pub fn find_previous(&mut self) -> Option<FindMatch> {
        let total = self.find.matches.len();
        if total == 0 {
            self.find.current = None;
            return None;
        }
        let index = match self.find.current {
            Some(current) => (current + total - 1) % total,
            None => {
                let index = self
                    .find
                    .matches
                    .partition_point(|hit| hit.line <= self.cursor_line);
                if index == 0 { total - 1 } else { index - 1 }
            }
        };
        self.select_find_match(index)
    }

    /// 把当前命中切换到 `index`，移动光标并请求最小的垂直滚动。
    fn select_find_match(&mut self, index: usize) -> Option<FindMatch> {
        let hit = *self.find.matches.get(index)?;
        self.find.current = Some(index);
        self.cursor_line = hit.line.min(self.line_count().saturating_sub(1));
        self.scroll_target = Some(ScrollRequest {
            line: self.cursor_line,
            policy: ScrollPolicy::Nearest,
        });
        Some(hit)
    }

    /// 某一行的全部查找命中。
    pub fn find_matches_on_line(&self, line: usize) -> &[FindMatch] {
        self.find.matches_on_line(line)
    }

    /// 清空查找状态。
    pub fn clear_find(&mut self) {
        self.find = FindState::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model_with_text(text: &str) -> PaneModel {
        let mut model = PaneModel::new();
        model.set_viewport_size(640.0, 220.0);
        model.set_document(TextDocument::from_text(text), "test.txt");
        model
    }

    #[test]
    fn new_model_is_empty_with_defaults() {
        let model = PaneModel::new();
        assert_eq!(model.status(), &PaneStatus::Empty);
        assert!(!model.has_document());
        assert_eq!(model.line_count(), 0);
        assert_eq!(model.cursor_line(), 0);
        assert_eq!(model.cursor_display_line(), None);
        assert_eq!(model.font_size_px(), DEFAULT_FONT_SIZE_PX);
        assert_eq!(model.row_height_px(), 22.0);
        assert_eq!(model.viewport_rows(), DEFAULT_VIEWPORT_ROWS);
        assert_eq!(model.h_offset_px(), 0.0);
        assert_eq!(model.max_h_offset_px(), 0.0);
        assert_eq!(model.display_name(), "未打开文件");
        assert_eq!(model.find().total(), 0);
    }

    #[test]
    fn set_document_resets_view_state_and_exposes_metadata() {
        let mut model = PaneModel::new();
        model.set_viewport_size(640.0, 220.0);
        let doc = TextDocument::from_text("第一行\n第二行\n第三行\n");
        model.set_document(doc, "sample.rs");
        assert_eq!(model.status(), &PaneStatus::Ready);
        assert!(model.has_document());
        assert_eq!(model.display_name(), "sample.rs");
        assert_eq!(model.line_count(), 3);
        assert_eq!(model.cursor_display_line(), Some(1));
        assert_eq!(model.line_text(1), Some("第二行"));
        assert_eq!(model.line_text(3), None);
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 0,
                policy: ScrollPolicy::Top
            })
        );
        assert_eq!(model.take_scroll_target(), None);
        model.scroll_horizontal_by(200.0);
        model.set_find_query("第");
        assert_eq!(model.find().total(), 3);
        // 重新加载文档后，水平偏移与查找状态都应复位。
        model.set_document(TextDocument::from_text("new\n"), "other.rs");
        assert_eq!(model.h_offset_px(), 0.0);
        assert_eq!(model.find().total(), 0);
        assert_eq!(model.cursor_line(), 0);
    }

    #[test]
    fn cursor_moves_and_clamps() {
        let mut model = model_with_text("a\nb\nc\n");
        let _ = model.take_scroll_target();
        assert_eq!(model.cursor_line(), 0);
        model.move_cursor_up();
        assert_eq!(model.cursor_line(), 0);
        assert_eq!(model.take_scroll_target(), None);

        model.move_cursor_down();
        assert_eq!(model.cursor_line(), 1);
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 1,
                policy: ScrollPolicy::Nearest
            })
        );
        model.set_cursor_line(99, ScrollPolicy::None);
        assert_eq!(model.cursor_line(), 2);
        assert_eq!(model.take_scroll_target(), None);
        model.move_cursor_down();
        assert_eq!(model.cursor_line(), 2);

        model.move_cursor_home();
        assert_eq!(model.cursor_line(), 0);
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 0,
                policy: ScrollPolicy::Top
            })
        );
        model.move_cursor_end();
        assert_eq!(model.cursor_line(), 2);
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 2,
                policy: ScrollPolicy::Nearest
            })
        );
    }

    #[test]
    fn paging_moves_by_viewport_rows_and_clamps() {
        let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let mut model = model_with_text(&text);
        model.set_viewport_rows(10);
        assert_eq!(model.viewport_rows(), 10);
        model.page_down();
        assert_eq!(model.cursor_line(), 10);
        model.page_down();
        assert_eq!(model.cursor_line(), 20);
        model.page_up();
        assert_eq!(model.cursor_line(), 10);
        model.set_cursor_line(95, ScrollPolicy::None);
        model.page_down();
        assert_eq!(model.cursor_line(), 99);
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 99,
                policy: ScrollPolicy::Nearest
            })
        );
        model.page_down();
        assert_eq!(model.cursor_line(), 99);
        assert_eq!(model.take_scroll_target(), None);
        model.page_up();
        assert_eq!(model.cursor_line(), 89);
    }

    #[test]
    fn paging_on_empty_document_is_noop() {
        let mut model = model_with_text("");
        assert_eq!(model.line_count(), 0);
        assert_eq!(model.status(), &PaneStatus::Ready);
        model.page_down();
        model.page_up();
        model.move_cursor_down();
        model.move_cursor_up();
        model.move_cursor_home();
        model.move_cursor_end();
        assert_eq!(model.cursor_line(), 0);
        assert_eq!(model.take_scroll_target(), None);
        assert_eq!(model.cursor_display_line(), Some(0));
        assert_eq!(model.max_h_offset_px(), 0.0);
        assert_eq!(model.find_next(), None);
    }

    #[test]
    fn go_to_line_parsing_and_validation() {
        assert_eq!(parse_go_to_line("5", 10), Ok(4));
        assert_eq!(parse_go_to_line("  12 ", 12), Ok(11));
        assert_eq!(parse_go_to_line("007", 10), Ok(6));
        assert_eq!(parse_go_to_line("", 10), Err(GoToLineError::Empty));
        assert_eq!(parse_go_to_line("   ", 10), Err(GoToLineError::Empty));
        assert_eq!(
            parse_go_to_line("12a", 10),
            Err(GoToLineError::NotADigit("12a".to_string()))
        );
        assert_eq!(
            parse_go_to_line("-1", 10),
            Err(GoToLineError::NotADigit("-1".to_string()))
        );
        assert_eq!(
            parse_go_to_line("0", 10),
            Err(GoToLineError::OutOfRange {
                requested: 0,
                line_count: 10
            })
        );
        assert_eq!(
            parse_go_to_line("11", 10),
            Err(GoToLineError::OutOfRange {
                requested: 11,
                line_count: 10
            })
        );
        assert_eq!(
            parse_go_to_line("99999999999999999999999999", 10),
            Err(GoToLineError::OutOfRange {
                requested: u64::MAX,
                line_count: 10
            })
        );
        assert!(GoToLineError::Empty.message().contains("行号"));
        assert!(GoToLineError::NotADigit("x".into()).message().contains('x'));
        assert!(
            GoToLineError::OutOfRange {
                requested: 11,
                line_count: 10
            }
            .message()
            .contains("1..=10")
        );
    }

    #[test]
    fn go_to_line_moves_cursor_and_reports_errors() {
        let mut no_doc = PaneModel::new();
        assert_eq!(no_doc.go_to_line("1"), Err(GoToLineError::NoDocument));
        assert_eq!(no_doc.cursor_line(), 0);

        let text: String = (0..50).map(|i| format!("line {i}\n")).collect();
        let mut model = model_with_text(&text);
        model.set_cursor_line(10, ScrollPolicy::None);
        let line = model.go_to_line(" 25 ").unwrap();
        assert_eq!(line, 24);
        assert_eq!(model.cursor_line(), 24);
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 24,
                policy: ScrollPolicy::Center
            })
        );
        assert!(model.go_to_line("0").is_err());
        assert!(model.go_to_line("abc").is_err());
        assert!(model.go_to_line("51").is_err());
        assert_eq!(model.cursor_line(), 24);
    }

    #[test]
    fn find_matches_chinese_emoji_and_case() {
        let doc = TextDocument::from_text(
            "// 中文注释：验证中文查找\nlet rocket = \"🚀 发射 🚀\";\n// Version A\n",
        );
        let chinese = find_matches(&doc, "中文");
        assert_eq!(chinese.len(), 2);
        assert_eq!(chinese[0].line, 0);
        let first = &doc.line(0).unwrap()[chinese[0].byte_range()];
        assert_eq!(first, "中文");
        assert_eq!(chinese[1].line, 0);
        assert_eq!(&doc.line(0).unwrap()[chinese[1].byte_range()], "中文");

        let rocket = find_matches(&doc, "🚀");
        assert_eq!(rocket.len(), 2);
        assert_eq!(rocket[0].line, 1);
        assert_eq!(&doc.line(1).unwrap()[rocket[0].byte_range()], "🚀");
        assert_eq!(&doc.line(1).unwrap()[rocket[1].byte_range()], "🚀");

        // 大小写不敏感，但高亮范围指向原文。
        let version = find_matches(&doc, "version");
        assert_eq!(version.len(), 1);
        assert_eq!(version[0].line, 2);
        assert_eq!(&doc.line(2).unwrap()[version[0].byte_range()], "Version");
        let upper = find_matches(&doc, "VERSION");
        assert_eq!(upper, version);

        // 查询混合中文与 emoji。
        assert_eq!(find_matches(&doc, "发射 🚀").len(), 1);
        assert!(find_matches(&doc, "不存在").is_empty());
        assert!(find_matches(&doc, "").is_empty());
    }

    #[test]
    fn find_results_are_sorted_non_overlapping_and_queryable_per_line() {
        let doc = TextDocument::from_text("aaaa\nb aa\n\nbaaa\n");
        let matches = find_matches(&doc, "aa");
        assert_eq!(
            matches,
            vec![
                FindMatch {
                    line: 0,
                    start_byte: 0,
                    end_byte: 2
                },
                FindMatch {
                    line: 0,
                    start_byte: 2,
                    end_byte: 4
                },
                FindMatch {
                    line: 1,
                    start_byte: 2,
                    end_byte: 4
                },
                FindMatch {
                    line: 3,
                    start_byte: 1,
                    end_byte: 3
                },
            ]
        );
        let mut model = model_with_text("aaaa\nb aa\n\nbaaa\n");
        model.set_find_query("aa");
        assert_eq!(model.find_matches_on_line(0).len(), 2);
        assert_eq!(model.find_matches_on_line(1).len(), 1);
        assert!(model.find_matches_on_line(2).is_empty());
        assert_eq!(model.find_matches_on_line(3).len(), 1);
        assert!(model.find_matches_on_line(99).is_empty());
    }

    #[test]
    fn find_navigation_wraps_around() {
        let mut model = model_with_text("alpha\nbeta\nalpha\n\nalpha\n");
        model.set_find_query("alpha");
        assert_eq!(model.find().total(), 3);
        assert_eq!(model.find().position(), None);

        let first = model.find_next().unwrap();
        assert_eq!(first.line, 0);
        assert_eq!(model.cursor_line(), 0);
        assert_eq!(model.find().position(), Some((1, 3)));
        assert_eq!(
            model.take_scroll_target(),
            Some(ScrollRequest {
                line: 0,
                policy: ScrollPolicy::Nearest
            })
        );

        let second = model.find_next().unwrap();
        assert_eq!(second.line, 2);
        assert_eq!(model.find().position(), Some((2, 3)));
        let third = model.find_next().unwrap();
        assert_eq!(third.line, 4);
        assert_eq!(model.cursor_line(), 4);
        // 回绕到第一个。
        let wrapped = model.find_next().unwrap();
        assert_eq!(wrapped.line, 0);
        assert_eq!(model.find().position(), Some((1, 3)));
        // 反向从第一个回绕到最后一个。
        let back = model.find_previous().unwrap();
        assert_eq!(back.line, 4);
        assert_eq!(model.find().position(), Some((3, 3)));
        let back2 = model.find_previous().unwrap();
        assert_eq!(back2.line, 2);
    }

    #[test]
    fn find_starts_from_cursor_line_when_current_is_unset() {
        let mut model = model_with_text("match\nno\nmatch\nno\nmatch\n");
        model.set_cursor_line(3, ScrollPolicy::None);
        model.set_find_query("match");
        let hit = model.find_next().unwrap();
        assert_eq!(hit.line, 4);
        // 光标在最后一行之后没有其他命中时回绕到第一个。
        model.set_find_query("match");
        model.set_cursor_line(4, ScrollPolicy::None);
        let hit = model.find_next().unwrap();
        assert_eq!(hit.line, 4);
        // 反向查找从光标行向前取最近的命中。
        model.set_find_query("match");
        model.set_cursor_line(1, ScrollPolicy::None);
        let hit = model.find_previous().unwrap();
        assert_eq!(hit.line, 0);
    }

    #[test]
    fn find_without_matches_and_clear() {
        let mut model = model_with_text("hello\nworld\n");
        model.set_find_query("不存在");
        assert_eq!(model.find().total(), 0);
        assert_eq!(model.find_next(), None);
        assert_eq!(model.find_previous(), None);
        assert_eq!(model.find().position(), None);
        model.set_find_query("hello");
        assert_eq!(model.find().position(), None);
        assert!(model.find_next().is_some());
        model.clear_find();
        assert_eq!(model.find().query(), "");
        assert_eq!(model.find().total(), 0);
        assert_eq!(model.find().position(), None);
    }

    #[test]
    fn find_query_is_case_insensitive_with_ascii_byte_ranges() {
        let mut model = model_with_text("Alpha alpha ALPHA\n");
        model.set_find_query("aLpHa");
        assert_eq!(model.find().total(), 3);
        let ranges: Vec<Range<usize>> = model
            .find_matches_on_line(0)
            .iter()
            .map(FindMatch::byte_range)
            .collect();
        assert_eq!(ranges, vec![0..5, 6..11, 12..17]);
        let line = model.line_text(0).unwrap();
        assert_eq!(&line[ranges[0].clone()], "Alpha");
        assert_eq!(&line[ranges[2].clone()], "ALPHA");
    }

    #[test]
    fn font_size_clamps_and_updates_row_height() {
        let mut model = model_with_text("line\n");
        assert_eq!(model.font_size_px(), 13.0);
        assert_eq!(model.row_height_px(), 22.0);
        assert_eq!(model.increase_font_size(), 14.0);
        assert_eq!(model.increase_font_size(), 15.0);
        assert_eq!(model.row_height_px(), (15.0f32 * 1.7).round());
        assert_eq!(model.reset_font_size(), 13.0);
        assert_eq!(model.decrease_font_size(), 12.0);
        model.set_font_size_px(1.0);
        assert_eq!(model.font_size_px(), MIN_FONT_SIZE_PX);
        model.decrease_font_size();
        assert_eq!(model.font_size_px(), MIN_FONT_SIZE_PX);
        model.set_font_size_px(999.0);
        assert_eq!(model.font_size_px(), MAX_FONT_SIZE_PX);
        model.increase_font_size();
        assert_eq!(model.font_size_px(), MAX_FONT_SIZE_PX);
        model.set_font_size_px(f32::NAN);
        assert_eq!(model.font_size_px(), DEFAULT_FONT_SIZE_PX);
    }

    #[test]
    fn font_size_change_recomputes_viewport_rows() {
        let mut model = model_with_text("line\n");
        model.set_viewport_size(640.0, 440.0);
        assert_eq!(model.viewport_rows(), 20);
        model.set_font_size_px(22.0);
        let expected = (440.0 / row_height_px(22.0)).floor() as usize;
        assert_eq!(model.viewport_rows(), expected);
    }

    #[test]
    fn horizontal_extent_and_scroll_clamping() {
        let long = "x".repeat(200);
        let mut model = model_with_text(&format!("short\n{long}\n"));
        model.set_viewport_size(640.0, 440.0);
        let gutter = model.gutter_width_px();
        assert!(gutter >= GUTTER_MIN_WIDTH_PX);
        let char_w = model.char_width_px();
        let expected_content =
            gutter + CODE_LEFT_PADDING_PX + 200.0 * char_w + CODE_RIGHT_PADDING_PX;
        assert!((model.content_width_px() - expected_content).abs() < 0.01);
        let max = model.max_h_offset_px();
        assert!((max - (expected_content - 640.0)).abs() < 0.01);

        assert_eq!(model.h_offset_px(), 0.0);
        assert_eq!(model.scroll_horizontal_by(-100.0), 0.0);
        assert_eq!(model.scroll_horizontal_by(120.5), 120.5);
        assert_eq!(model.scroll_horizontal_by(1_000_000.0), max);
        assert_eq!(model.scroll_horizontal_by(f32::NAN), max);

        // 视口变宽后，原偏移被钳制到新的最大值。
        let changed = model.set_viewport_size(1200.0, 440.0);
        assert!(changed);
        let new_max = model.max_h_offset_px();
        assert!(new_max < max);
        assert_eq!(model.h_offset_px(), new_max);

        model.reset_h_offset();
        assert_eq!(model.h_offset_px(), 0.0);

        // 字号增大后字宽变大，最大偏移随之增大，原偏移不变。
        model.scroll_horizontal_by(50.0);
        model.set_font_size_px(20.0);
        assert_eq!(model.h_offset_px(), 50.0);
        assert!(model.max_h_offset_px() > new_max);
    }

    #[test]
    fn horizontal_math_on_empty_and_loading_states() {
        let mut model = PaneModel::new();
        model.set_viewport_size(640.0, 440.0);
        assert_eq!(model.max_h_offset_px(), 0.0);
        assert_eq!(model.scroll_horizontal_by(300.0), 0.0);
        model.begin_loading("big.txt");
        assert_eq!(model.status(), &PaneStatus::Loading);
        assert!(!model.has_document());
        assert_eq!(model.display_name(), "big.txt");
        model.scroll_horizontal_by(100.0);
        assert_eq!(model.h_offset_px(), 0.0);
        model.set_error("big.txt", "无法读取");
        assert_eq!(model.status(), &PaneStatus::Error("无法读取".to_string()));
        assert_eq!(model.line_count(), 0);
        model.set_empty();
        assert_eq!(model.status(), &PaneStatus::Empty);
        assert_eq!(model.display_name(), "未打开文件");
    }

    #[test]
    fn gutter_width_grows_with_line_count_digits() {
        let small = PaneModel::new();
        let mut many = PaneModel::new();
        many.set_document(TextDocument::from_text("x\n"), "many");
        // 借助一个 100000 行的文档验证行号栏随位数变宽。
        let text: String = (0..100_000).map(|_| "x\n").collect();
        let mut huge = PaneModel::new();
        huge.set_document(TextDocument::from_text(&text), "huge");
        assert!(huge.gutter_width_px() > small.gutter_width_px());
        assert!(many.gutter_width_px() <= huge.gutter_width_px());
    }

    #[test]
    fn top_row_for_offset_handles_partial_rows_and_invalid_input() {
        assert_eq!(top_row_for_offset(0.0, 22.0), 0);
        assert_eq!(top_row_for_offset(12.0, 22.0), 0);
        assert_eq!(top_row_for_offset(-10.0, 22.0), 0);
        assert_eq!(top_row_for_offset(-21.9, 22.0), 0);
        assert_eq!(top_row_for_offset(-22.0, 22.0), 1);
        assert_eq!(top_row_for_offset(-44.0, 22.0), 2);
        assert_eq!(top_row_for_offset(-45.0, 22.0), 2);
        assert_eq!(top_row_for_offset(-66.0, 22.0), 3);
        assert_eq!(top_row_for_offset(f32::NAN, 22.0), 0);
        assert_eq!(top_row_for_offset(-44.0, 0.0), 0);
        assert_eq!(top_row_for_offset(-44.0, -5.0), 0);
    }

    #[test]
    fn find_state_reset_when_document_changes() {
        let mut model = model_with_text("foo bar foo\n");
        model.set_find_query("foo");
        assert_eq!(model.find().total(), 2);
        assert!(model.find_next().is_some());
        model.set_document(TextDocument::from_text("bar\n"), "bar.txt");
        assert_eq!(model.find().query(), "");
        assert_eq!(model.find().total(), 0);
        assert_eq!(model.find().current(), None);
    }

    #[test]
    fn find_state_select_next_and_previous_wrap() {
        let document = TextDocument::from_text("alpha beta\nbeta gamma\nbeta\n");
        let mut find = FindState::default();
        find.set_query("beta", Some(&document));
        assert_eq!(find.total(), 3);
        assert_eq!(find.select_next().map(|hit| hit.line), Some(0));
        assert_eq!(find.select_next().map(|hit| hit.line), Some(1));
        assert_eq!(find.select_next().map(|hit| hit.line), Some(2));
        // 末尾回绕到第一个。
        assert_eq!(find.select_next().map(|hit| hit.line), Some(0));
        // 往前回绕到最后一个。
        assert_eq!(find.select_previous().map(|hit| hit.line), Some(2));
        assert_eq!(find.select_previous().map(|hit| hit.line), Some(1));

        let mut empty = FindState::default();
        empty.set_query("missing", Some(&document));
        assert!(empty.select_next().is_none());
        assert!(empty.select_previous().is_none());
    }
}
