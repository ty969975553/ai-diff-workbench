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

/// 把整段文本拆分为行（与 `rw-diff-engine` 的 `TextDocument` 一致，支持 CRLF / LF / 单独 CR）。
///
/// 规则：
/// - 空文本返回空 `Vec`（零行）；
/// - `\r\n`、`\n` 与单独的 `\r` 都视为行终止符，终止符不属于行内容；
/// - 以行终止符结尾的文本不产生末尾的空行（`"a\n"`、`"a\r"` 均为 1 行，`"\n"` 为 1 行空内容）；
/// - 行内保留行首缩进与除终止符外的全部字符。
pub fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => {
                lines.push(&text[start..index]);
                index += 1;
                start = index;
            }
            b'\r' => {
                lines.push(&text[start..index]);
                if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                    index += 2;
                } else {
                    index += 1;
                }
                start = index;
            }
            _ => index += 1,
        }
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::split_lines;

    /// RS-10 / RC-09：单独的 CR 必须与 diff-engine 一样作为换行符。
    #[test]
    fn rs_10_split_lines_treats_lone_cr_as_eol() {
        assert_eq!(
            split_lines("line1\rline2\rline3\r"),
            vec!["line1", "line2", "line3"]
        );
        assert_eq!(split_lines("a\rb\r"), vec!["a", "b"]);
        assert_eq!(split_lines("a\rb"), vec!["a", "b"]);
        assert_eq!(split_lines("\r"), vec![""]);
    }

    /// RC-09：混合 LF / CRLF / CR 与 diff-engine 的切分语义一致。
    #[test]
    fn rc_09_split_lines_matches_mixed_eol_semantics() {
        assert_eq!(
            split_lines("mixed\r\nlf\ncr\rend"),
            vec!["mixed", "lf", "cr", "end"]
        );
        assert_eq!(split_lines("a\r\nb"), vec!["a", "b"]);
        assert_eq!(split_lines("a\rb\r\n"), vec!["a", "b"]);
        assert!(split_lines("").is_empty());
        assert_eq!(split_lines("\n"), vec![""]);
        assert_eq!(split_lines("\r\n"), vec![""]);
        assert_eq!(split_lines("a\n\nb"), vec!["a", "", "b"]);
    }
}
