//! 换行符（EOL）检测与按行切分。
//!
//! 支持 `\r\n`、`\n` 与单独的 `\r` 三种终止符，并保持每一行的原始切片可无损还原。

/// 换行风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EolStyle {
    /// 文本中没有任何换行符。
    None,
    /// 只出现 LF（`\n`）。
    Lf,
    /// 只出现 CRLF（`\r\n`）。
    CrLf,
    /// 只出现 CR（`\r`）。
    Cr,
    /// 多种换行符混合出现。
    Mixed,
}

/// 解码后文本的换行统计与元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EolInfo {
    /// 检测到的换行风格。
    pub style: EolStyle,
    /// 文本是否以换行符结尾。
    pub trailing_newline: bool,
    /// 独立 LF（不属于 CRLF）的数量。
    pub lf_count: u32,
    /// CRLF 的数量。
    pub crlf_count: u32,
    /// 独立 CR 的数量。
    pub cr_count: u32,
}

impl EolInfo {
    /// 新增行应使用的终止符：出现次数最多的一种；文件没有任何换行符时默认为 `"\n"`。
    ///
    /// 计数相同时按 CRLF、LF、CR 的顺序优先。
    pub fn dominant(&self) -> &'static str {
        if self.crlf_count >= self.lf_count
            && self.crlf_count >= self.cr_count
            && self.crlf_count > 0
        {
            "\r\n"
        } else if self.lf_count >= self.cr_count && self.lf_count > 0 {
            "\n"
        } else if self.cr_count > 0 {
            "\r"
        } else {
            "\n"
        }
    }
}

/// 一行文本：去掉终止符的内容、终止符本身以及原始切片。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSlice<'a> {
    /// 行内容，不含行终止符。
    pub content: &'a str,
    /// 行终止符：`"\r\n"`、`"\n"`、`"\r"`，或最后一行没有终止符时的 `""`。
    pub eol: &'a str,
    /// `content` 后接 `eol`，与输入文本中的原始切片完全一致。
    pub raw: &'a str,
}

/// 检测换行风格、统计各类终止符数量并判断是否以换行符结尾。
pub fn detect_eol(text: &str) -> EolInfo {
    let bytes = text.as_bytes();
    let mut crlf_count = 0u32;
    let mut lf_count = 0u32;
    let mut cr_count = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    crlf_count += 1;
                    i += 2;
                } else {
                    cr_count += 1;
                    i += 1;
                }
            }
            b'\n' => {
                lf_count += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let kinds = u8::from(crlf_count > 0) + u8::from(lf_count > 0) + u8::from(cr_count > 0);
    let style = if kinds == 0 {
        EolStyle::None
    } else if kinds > 1 {
        EolStyle::Mixed
    } else if crlf_count > 0 {
        EolStyle::CrLf
    } else if lf_count > 0 {
        EolStyle::Lf
    } else {
        EolStyle::Cr
    };
    let trailing_newline = matches!(bytes.last(), Some(b'\n' | b'\r'));
    EolInfo {
        style,
        trailing_newline,
        lf_count,
        crlf_count,
        cr_count,
    }
}

/// 按 `\r\n`、`\n` 或单独的 `\r` 把文本切分为行。
///
/// 末尾的终止符不会额外产生一个空行：`"a\n"` 只有一行，`"\n"` 有一行空内容，
/// 空文本没有任何行（零行）。
pub fn split_lines(text: &str) -> Vec<LineSlice<'_>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(text.bytes().filter(|&c| c == b'\n').count() + 1);
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(LineSlice {
                    content: &text[start..i],
                    eol: "\n",
                    raw: &text[start..i + 1],
                });
                i += 1;
                start = i;
            }
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    out.push(LineSlice {
                        content: &text[start..i],
                        eol: "\r\n",
                        raw: &text[start..i + 2],
                    });
                    i += 2;
                    start = i;
                } else {
                    out.push(LineSlice {
                        content: &text[start..i],
                        eol: "\r",
                        raw: &text[start..i + 1],
                    });
                    i += 1;
                    start = i;
                }
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        out.push(LineSlice {
            content: &text[start..],
            eol: "",
            raw: &text[start..],
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eol_detection_covers_every_style() {
        let lf = detect_eol("a\nb\n");
        assert_eq!(lf.style, EolStyle::Lf);
        assert!(lf.trailing_newline);
        assert_eq!((lf.lf_count, lf.crlf_count, lf.cr_count), (2, 0, 0));

        let crlf = detect_eol("a\r\nb\r\n");
        assert_eq!(crlf.style, EolStyle::CrLf);
        assert!(crlf.trailing_newline);
        assert_eq!((crlf.lf_count, crlf.crlf_count, crlf.cr_count), (0, 2, 0));

        let cr = detect_eol("a\rb\r");
        assert_eq!(cr.style, EolStyle::Cr);
        assert!(cr.trailing_newline);
        assert_eq!((cr.lf_count, cr.crlf_count, cr.cr_count), (0, 0, 2));

        let mixed = detect_eol("a\r\nb\nc\r");
        assert_eq!(mixed.style, EolStyle::Mixed);
        assert!(mixed.trailing_newline);
        assert_eq!(
            (mixed.lf_count, mixed.crlf_count, mixed.cr_count),
            (1, 1, 1)
        );
        assert_eq!(mixed.dominant(), "\r\n");

        let none = detect_eol("single line");
        assert_eq!(none.style, EolStyle::None);
        assert!(!none.trailing_newline);
        assert_eq!(none.dominant(), "\n");
    }

    #[test]
    fn split_lines_and_raw_roundtrip() {
        for text in [
            "",
            "a",
            "a\n",
            "a\nb",
            "a\nb\n",
            "\n",
            "\n\n",
            "a\r\nb\r\n",
            "a\rb\r",
            "mixed\r\nlf\ncr\rend",
            "中文\r\nemoji 🚀\n",
        ] {
            let lines = split_lines(text);
            let rebuilt: String = lines.iter().map(|l| l.raw).collect();
            assert_eq!(rebuilt, text, "raw roundtrip for {text:?}");
            for l in &lines {
                assert_eq!(l.raw, format!("{}{}", l.content, l.eol));
                assert!(!l.content.contains('\n') && !l.content.contains('\r'));
            }
        }
        let l = split_lines("a\nb\n");
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].content, l[0].eol), ("a", "\n"));
        assert_eq!((l[1].content, l[1].eol), ("b", "\n"));
        let empty = split_lines("");
        assert!(empty.is_empty());
        let blank = split_lines("\n");
        assert_eq!(blank.len(), 1);
        assert_eq!((blank[0].content, blank[0].eol), ("", "\n"));
    }
}
