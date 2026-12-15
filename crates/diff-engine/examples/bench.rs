//! `rw-diff-engine` 性能基准（用 release 配置运行）。
//!
//! 用法：`cargo run -p rw-diff-engine --release --example bench [-- --runs N]`
//!
//! 覆盖：
//! - `diff_documents`：10,000 行与 100,000 行的生成文档，约 5% 分散修改；
//! - 行内高亮（`highlight_inline`）：每个修改行的 Word / Char 成本；
//! - 语法高亮吞吐（`SyntaxHighlighter::highlight_document`）：10,000 行；
//! - 解码吞吐（`decode_bytes` 与 `TextDocument::from_bytes`）。
//!
//! 所有场景取多次运行的中位数（首轮预热不计入）。输出为逐行 `key=value` 文本，
//! 便于保存到 `docs/reports/perf/` 作为证据。

use std::error::Error;
use std::io::{self, Write};
use std::time::Instant;

use rw_diff_engine::{
    DecodeResult, DiffOptions, DiffRowKind, FileDiff, InlineMode, InlineOptions,
    MAX_SYNTAX_LINE_LIMIT, SyntaxHighlighter, TextDocument, decode_bytes, diff_documents,
    highlight_inline,
};

/// 生成文档的虚拟文件名（决定语法高亮选择 Rust 语法）。
const DOC_NAME: &str = "bench_generated.rs";
/// 每 100 行中发生修改的行号偏移（5% 分散修改，间隔 11–28 行 -> 每个修改独立成 hunk）。
const CHANGED_OFFSETS: [usize; 5] = [3, 14, 37, 65, 88];
/// 行内高亮重复次数（每轮跑完全部修改行，取每轮总时长中位数）。
const INLINE_REPEATS: usize = 20;
/// 语法高亮测量轮数。
const SYNTAX_RUNS: usize = 3;
/// 解码吞吐测量轮数。
const DECODE_RUNS: usize = 5;

type BenchResult = Result<(), Box<dyn Error>>;

fn main() -> BenchResult {
    let mut args = std::env::args().skip(1);
    let mut diff_runs = 5usize;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => {
                let value = args.next().ok_or("--runs requires a value")?;
                diff_runs = value
                    .parse::<usize>()
                    .map_err(|error| format!("invalid --runs value {value:?}: {error}"))?;
            }
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    if diff_runs == 0 {
        return Err("--runs must be at least 1".into());
    }

    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "engine-bench: start os={} arch={} diff_runs={diff_runs} syntax_runs={SYNTAX_RUNS} decode_runs={DECODE_RUNS} inline_repeats={INLINE_REPEATS}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )?;

    bench_document_set(&mut out, 10_000, diff_runs)?;
    bench_document_set(&mut out, 100_000, diff_runs)?;
    bench_syntax_and_decode(&mut out)?;

    writeln!(out, "engine-bench: done")?;
    out.flush()?;
    Ok(())
}

/// 运行单个文档规模的全部测量：文本生成、Diff（含 inline 成本）、行内逐行成本。
fn bench_document_set(out: &mut dyn Write, lines: usize, runs: usize) -> BenchResult {
    let generation_start = Instant::now();
    let (old_text, new_text) = generate_pair(lines);
    let generation_ms = elapsed_ms(generation_start);
    let old_doc = TextDocument::from_text(&old_text);
    let new_doc = TextDocument::from_text(&new_text);
    if old_doc.line_count() != lines || new_doc.line_count() != lines {
        return Err(format!(
            "generated line count mismatch: expected {lines}, old={} new={}",
            old_doc.line_count(),
            new_doc.line_count()
        )
        .into());
    }
    let changed = count_changed_lines(lines);
    writeln!(
        out,
        "engine-bench: generated lines={lines} changed_lines={changed} old_bytes={} new_bytes={} generation_ms={generation_ms:.2}",
        old_text.len(),
        new_text.len()
    )?;

    let options = DiffOptions::default();
    let diff = bench_diff(
        out,
        lines,
        &old_doc,
        &new_doc,
        &options,
        runs,
        "diff_inline_word",
    )?;

    if lines == 10_000 {
        let mut off_options = DiffOptions::default();
        off_options.inline.mode = InlineMode::Off;
        let _off = bench_diff(
            out,
            lines,
            &old_doc,
            &new_doc,
            &off_options,
            runs,
            "diff_inline_off",
        )?;
        let pairs = collect_modified_pairs(&old_doc, &new_doc, &diff);
        bench_inline(out, &pairs, InlineMode::Word, "word")?;
        bench_inline(out, &pairs, InlineMode::Char, "char")?;
    }
    Ok(())
}

/// 测量 `diff_documents` 多次运行的耗时与结果统计，返回最后一次的 `FileDiff`。
fn bench_diff(
    out: &mut dyn Write,
    lines: usize,
    old_doc: &TextDocument,
    new_doc: &TextDocument,
    options: &DiffOptions,
    runs: usize,
    label: &str,
) -> Result<FileDiff, Box<dyn Error>> {
    let warmup_start = Instant::now();
    let _warmup = diff_documents(old_doc, new_doc, options);
    let warmup_ms = elapsed_ms(warmup_start);

    let mut times_ms = Vec::with_capacity(runs);
    let mut last = None;
    for _ in 0..runs {
        let start = Instant::now();
        let diff = diff_documents(old_doc, new_doc, options);
        times_ms.push(elapsed_ms(start));
        last = Some(diff);
    }
    let Some(diff) = last else {
        return Err("no diff run recorded".into());
    };
    let median_ms = median(&mut times_ms);
    let min_ms = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let max_ms = times_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !min_ms.is_finite() || !max_ms.is_finite() {
        return Err("invalid diff timing".into());
    }
    let stats = diff.stats;
    writeln!(
        out,
        "engine-bench: {label} lines={lines} runs={runs} warmup_ms={warmup_ms:.2} median_ms={median_ms:.2} min_ms={min_ms:.2} max_ms={max_ms:.2} rows={} hunks={} added={} deleted={} modified={} hunk_row_range_entries={}",
        diff.rows.len(),
        stats.hunks,
        stats.added,
        stats.deleted,
        stats.modified,
        diff.hunk_row_ranges.len()
    )?;
    Ok(diff)
}

/// 从 Diff 结果中提取所有 `Modified` 行的左右原文，用于单独测量行内高亮成本。
fn collect_modified_pairs<'a>(
    old_doc: &'a TextDocument,
    new_doc: &'a TextDocument,
    diff: &FileDiff,
) -> Vec<(&'a str, &'a str)> {
    let mut pairs = Vec::with_capacity(diff.stats.modified);
    for row in &diff.rows {
        if row.kind != DiffRowKind::Modified {
            continue;
        }
        let (Some(left), Some(right)) = (row.left, row.right) else {
            continue;
        };
        if let (Some(old_line), Some(new_line)) = (old_doc.line(left), new_doc.line(right)) {
            pairs.push((old_line, new_line));
        }
    }
    pairs
}

/// 测量 `highlight_inline` 对每个修改行的平均成本（取每轮总时长的中位数）。
fn bench_inline(
    out: &mut dyn Write,
    pairs: &[(&str, &str)],
    mode: InlineMode,
    label: &str,
) -> BenchResult {
    if pairs.is_empty() {
        writeln!(
            out,
            "engine-bench: inline mode={label} skipped=no_modified_rows"
        )?;
        return Ok(());
    }
    let options = InlineOptions {
        mode,
        ..Default::default()
    };
    let mut checksum = 0usize;
    for (old_line, new_line) in pairs {
        let pair = highlight_inline(old_line, new_line, &options);
        checksum = checksum.wrapping_add(pair.old_ranges.len() + pair.new_ranges.len());
    }
    let mut times_ms = Vec::with_capacity(INLINE_REPEATS);
    for _ in 0..INLINE_REPEATS {
        let start = Instant::now();
        for (old_line, new_line) in pairs {
            let pair = highlight_inline(old_line, new_line, &options);
            checksum = checksum.wrapping_add(pair.old_ranges.len() + pair.new_ranges.len());
        }
        times_ms.push(elapsed_ms(start));
    }
    let median_ms = median(&mut times_ms);
    let per_row_us = median_ms * 1000.0 / pairs.len() as f64;
    writeln!(
        out,
        "engine-bench: inline mode={label} modified_rows={} repeats={INLINE_REPEATS} median_ms={median_ms:.4} us_per_row={per_row_us:.3} checksum={checksum}",
        pairs.len()
    )?;
    Ok(())
}

/// 语法高亮（10,000 行 / 100,000 行）与解码吞吐。
fn bench_syntax_and_decode(out: &mut dyn Write) -> BenchResult {
    let (old_10k, _new_10k) = generate_pair(10_000);
    let doc_10k = TextDocument::from_text(&old_10k);
    let (old_100k, _new_100k) = generate_pair(100_000);
    let doc_100k = TextDocument::from_text(&old_100k);

    let init_start = Instant::now();
    let highlighter = SyntaxHighlighter::new()?;
    let init_ms = elapsed_ms(init_start);
    let syntax = highlighter.syntax_for_path(DOC_NAME);
    writeln!(
        out,
        "engine-bench: syntax_init ms={init_ms:.2} syntax_name=\"{}\" scope={} default_theme={}",
        syntax.name,
        syntax.scope,
        highlighter.theme_name()
    )?;

    bench_syntax_document(out, &highlighter, &doc_10k, SYNTAX_RUNS, "syntax_10k")?;
    bench_syntax_document(out, &highlighter, &doc_100k, 1, "syntax_100k")?;

    bench_decode(out, old_10k.as_bytes(), "decode_10k", DECODE_RUNS)?;
    bench_decode(out, old_100k.as_bytes(), "decode_100k", DECODE_RUNS)?;
    Ok(())
}

/// 测量单份文档的语法高亮吞吐（首轮预热不计入）。
fn bench_syntax_document(
    out: &mut dyn Write,
    highlighter: &SyntaxHighlighter,
    doc: &TextDocument,
    runs: usize,
    label: &str,
) -> BenchResult {
    let _warmup = highlighter.highlight_document(DOC_NAME, doc, MAX_SYNTAX_LINE_LIMIT)?;
    let mut times_ms = Vec::with_capacity(runs);
    let mut spans_total = 0usize;
    let mut skipped = true;
    let mut truncated = true;
    for _ in 0..runs {
        let start = Instant::now();
        let highlighted = highlighter.highlight_document(DOC_NAME, doc, MAX_SYNTAX_LINE_LIMIT)?;
        times_ms.push(elapsed_ms(start));
        spans_total = highlighted.spans.iter().map(Vec::len).sum();
        skipped = highlighted.skipped;
        truncated = highlighted.truncated;
    }
    let median_ms = median(&mut times_ms);
    let lines = doc.line_count();
    if skipped {
        writeln!(
            out,
            "engine-bench: {label} lines={lines} bytes={} runs={runs} median_ms={median_ms:.2} spans={spans_total} skipped=true truncated={truncated} note=skipped_by_max_syntax_line_limit_{MAX_SYNTAX_LINE_LIMIT}",
            doc.byte_len()
        )?;
    } else {
        let lines_per_s = throughput(lines as f64, median_ms);
        let mib_per_s = throughput(doc.byte_len() as f64 / 1_048_576.0, median_ms);
        writeln!(
            out,
            "engine-bench: {label} lines={lines} bytes={} runs={runs} median_ms={median_ms:.2} lines_per_s={lines_per_s:.0} mib_per_s={mib_per_s:.2} spans={spans_total} skipped=false truncated={truncated}",
            doc.byte_len()
        )?;
    }
    Ok(())
}

/// 测量 `decode_bytes` 与 `TextDocument::from_bytes` 的解码吞吐（UTF-8 输入）。
fn bench_decode(out: &mut dyn Write, bytes: &[u8], label: &str, runs: usize) -> BenchResult {
    let expected_len = match decode_bytes(bytes) {
        DecodeResult::Text(decoded) => decoded.text.len(),
        DecodeResult::Binary => {
            return Err(format!("{label}: generated bytes classified binary").into());
        }
    };
    let mut bytes_times = Vec::with_capacity(runs);
    let mut checksum = 0usize;
    for _ in 0..runs {
        let start = Instant::now();
        match decode_bytes(bytes) {
            DecodeResult::Text(decoded) => {
                if decoded.text.len() != expected_len {
                    return Err(format!("{label}: decoded length mismatch").into());
                }
                checksum = checksum.wrapping_add(decoded.text.len());
            }
            DecodeResult::Binary => {
                return Err(format!("{label}: decode_bytes returned binary").into());
            }
        }
        bytes_times.push(elapsed_ms(start));
    }
    let mut doc_times = Vec::with_capacity(runs);
    let mut lines = 0usize;
    for _ in 0..runs {
        let start = Instant::now();
        let doc = TextDocument::from_bytes(bytes)?;
        doc_times.push(elapsed_ms(start));
        checksum = checksum.wrapping_add(doc.byte_len() + doc.line_count());
        lines = doc.line_count();
    }
    let bytes_median = median(&mut bytes_times);
    let doc_median = median(&mut doc_times);
    let mib = bytes.len() as f64 / 1_048_576.0;
    writeln!(
        out,
        "engine-bench: {label} input_bytes={} lines={lines} runs={runs} decode_bytes_median_ms={bytes_median:.3} decode_bytes_mib_per_s={:.1} document_median_ms={doc_median:.3} document_mib_per_s={:.1} document_lines_per_s={:.0} checksum={checksum}",
        bytes.len(),
        throughput(mib, bytes_median),
        throughput(mib, doc_median),
        throughput(lines as f64, doc_median)
    )?;
    Ok(())
}

/// 生成一对文档：旧文本与含约 5% 分散修改的新文本（每行以 `\n` 结尾）。
fn generate_pair(lines: usize) -> (String, String) {
    let mut old = String::with_capacity(lines * 64);
    let mut new = String::with_capacity(lines * 64);
    for index in 0..lines {
        let base = base_line(index);
        old.push_str(&base);
        old.push('\n');
        if is_changed_line(index) {
            new.push_str(&modified_line(&base, index));
        } else {
            new.push_str(&base);
        }
        new.push('\n');
    }
    (old, new)
}

/// 第 `index` 行是否有意修改。
fn is_changed_line(index: usize) -> bool {
    CHANGED_OFFSETS.contains(&(index % 100))
}

/// 修改行数（用于核对生成数量）。
fn count_changed_lines(lines: usize) -> usize {
    (0..lines).filter(|index| is_changed_line(*index)).count()
}

/// 生成第 `index` 行的原始文本（接近真实 Rust 代码，含中文注释、emoji 与不同长度）。
fn base_line(index: usize) -> String {
    match index % 10 {
        0 => format!("fn item_{index:06}(value: u64) -> u64 {{"),
        1 => format!("    let mut acc_{index:06} = value.wrapping_add({index});"),
        2 => format!("    // 计算第 {index} 行的校验和"),
        3 => format!(
            "    acc_{index:06} = acc_{index:06}.wrapping_mul(3).wrapping_add(0x{:04x});",
            index % 65_536
        ),
        4 => format!("    if acc_{index:06} % 7 == 0 {{ acc_{index:06} ^= 0x5a5a; }}"),
        5 => format!("    let note_{index:06} = \"item {index} ✅\";"),
        6 => format!("    acc_{index:06}.rotate_left({})", (index % 31) as u32),
        7 => "}".to_string(),
        8 => String::new(),
        _ => format!("// ---- 分隔 {index} ----"),
    }
}

/// 对第 `index` 行应用一个局部修改（尽量产生有意义的行内高亮）。
fn modified_line(base: &str, index: usize) -> String {
    if base.contains("wrapping_mul(3)") {
        base.replacen("wrapping_mul(3)", "wrapping_mul(5)", 1)
    } else if base.contains("% 7 == 0") {
        base.replacen("% 7 == 0", "% 11 == 0", 1)
    } else if base == "}" {
        format!("}} // end {index}")
    } else if base.is_empty() {
        format!("    // changed line {index}")
    } else {
        format!("{base} // changed {index}")
    }
}

/// 中位数（空切片返回 0）。
fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

/// 耗时毫秒。
fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// 数量 / 毫秒 -> 每秒数量。
fn throughput(count: f64, ms: f64) -> f64 {
    if ms <= 0.0 {
        0.0
    } else {
        count / (ms / 1000.0)
    }
}
