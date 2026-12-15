//! 行数据来源抽象：锚点算法接收调用方已经按行切分好的源码文本，不依赖 `rw-diff-engine`。
//!
//! 行下标在 [`LineSource`] 内部从 0 开始（`0..line_count()`），而锚点与重定位结果使用
//! 1 起始的闭区间行号。调用方决定行拆分方式：空文件传入空切片（零行），
//! 需要从整段文本拆分时使用 [`split_lines`]。

/// 按行提供源码文本的只读来源。
///
/// 约定：对任意 `index < line_count()`，[`LineSource::line`] 必须返回 `Some`；
/// 返回的文本可以包含行尾 `\r`/`\n` 与行尾空白，哈希与比较前会经
/// [`crate::normalize_line`] 规范化（移除行尾空白和 EOL），因此 CRLF 与 LF 输入等价。
pub trait LineSource {
    /// 总行数；空文件为 0。
    fn line_count(&self) -> usize;

    /// 取第 `index` 行（0 起始）的原始文本。
    fn line(&self, index: usize) -> Option<&str>;
}

impl<T: AsRef<str>> LineSource for [T] {
    fn line_count(&self) -> usize {
        self.len()
    }

    fn line(&self, index: usize) -> Option<&str> {
        self.get(index).map(AsRef::as_ref)
    }
}

impl<T: AsRef<str>> LineSource for Vec<T> {
    fn line_count(&self) -> usize {
        self.len()
    }

    fn line(&self, index: usize) -> Option<&str> {
        self.get(index).map(AsRef::as_ref)
    }
}

impl<T: LineSource + ?Sized> LineSource for &T {
    fn line_count(&self) -> usize {
        (**self).line_count()
    }

    fn line(&self, index: usize) -> Option<&str> {
        (**self).line(index)
    }
}

impl<T: AsRef<str>, const N: usize> LineSource for [T; N] {
    fn line_count(&self) -> usize {
        N
    }

    fn line(&self, index: usize) -> Option<&str> {
        self.get(index).map(AsRef::as_ref)
    }
}

/// 把整段文本拆分为行（自动识别 LF / CRLF / CR）。
///
/// 规则：
/// - 空文本返回空 `Vec`（零行）；
/// - 以 `\n` 结尾的文本不产生末尾的空行（`"a\n"` 为 1 行）；
/// - 行内保留行首缩进，移除行尾 `\r`（CRLF 输入的 `\r`）。
pub fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}
