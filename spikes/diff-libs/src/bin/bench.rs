//! Release-mode benchmark binary for Topic E (diff & highlighting libraries).
//!
//! Usage:
//!   cargo run --release --bin bench
//!   cargo run --release --bin bench -- --phase decode|syntect|inline|line
//!
//! Each phase prints timings in milliseconds and derived throughput numbers.

use std::hint::black_box;
use std::time::Instant;

use diff_libs::compat::{gix_imara_raw_hunks, imara_raw_hunks};
use diff_libs::model::{
    DiffAlgorithm, DiffOptions, InlineMode, InlineOptions, PairingHeuristic, SideBySideRowKind,
};
use diff_libs::syntax::{HighlightSpan, SyntaxEngine, SyntaxSetKind};
use diff_libs::testgen::{
    add_trailing_spaces, apply_scattered_edits, generate_rust_lines, join_lines,
};
use diff_libs::text::{decode_bytes, split_lines, DecodeResult};
use diff_libs::{diff_text, highlight_inline};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let phase = args
        .iter()
        .position(|a| a == "--phase")
        .and_then(|i| args.get(i + 1))
        .cloned();
    match phase.as_deref() {
        Some("decode") => phase_decode(),
        Some("syntect") => phase_syntect(),
        Some("inline") => phase_inline(),
        Some("line") => phase_line(),
        Some(other) => {
            eprintln!("unknown phase: {other}");
            std::process::exit(2);
        }
        None => {
            phase_decode();
            phase_syntect();
            phase_inline();
            phase_line();
        }
    }
}

/// Warm-up once, then take the median of `runs` timed invocations.
/// Returns `(median_ms, warmup_result)`.
fn bench_fn<T, F: FnMut() -> T>(runs: usize, mut f: F) -> (f64, T) {
    let first = f();
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let start = Instant::now();
        let out = f();
        let elapsed = start.elapsed();
        black_box(&out);
        drop(out);
        samples.push(elapsed.as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = samples[samples.len() / 2];
    (median, first)
}

fn phase_line() {
    println!("== line diff ==");
    println!(
        "machine: {} threads={} (process RSS/peak: {:.1}/{:.1} MiB)",
        std::env::consts::OS,
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        rss_mib().0,
        rss_mib().1
    );

    for (n, runs) in [(10_000usize, 5usize), (100_000usize, 3usize)] {
        let base = generate_rust_lines(n);
        let edited = apply_scattered_edits(&base, 5, 0xABCD_1234);
        let changed_lines = base.iter().zip(&edited).filter(|(a, b)| a != b).count();
        let old = join_lines(&base);
        let new = join_lines(&edited);
        println!(
            "\n-- {n} lines, {changed_lines} changed (~{:.1}%), old {} KiB / new {} KiB --",
            changed_lines as f64 * 100.0 / n as f64,
            old.len() / 1024,
            new.len() / 1024
        );

        let (gix_hist_ms, gix_hist) = bench_fn(runs, || {
            gix_imara_raw_hunks(&old, &new, DiffAlgorithm::Histogram, true)
        });
        let (gix_myers_ms, gix_myers) = bench_fn(runs, || {
            gix_imara_raw_hunks(&old, &new, DiffAlgorithm::Myers, true)
        });
        let (imara_hist_ms, imara_hist) = bench_fn(runs, || {
            imara_raw_hunks(&old, &new, DiffAlgorithm::Histogram, true)
        });
        println!(
            "  raw core diff (line tokens incl. \\n + postprocess_lines/indent):\n    gix-imara-diff Histogram: {:8.2} ms  ({} hunks)\n    gix-imara-diff Myers:     {:8.2} ms  ({} hunks)\n    imara-diff 0.2 Histogram: {:8.2} ms  ({} hunks)",
            gix_hist_ms, gix_hist.len(), gix_myers_ms, gix_myers.len(), imara_hist_ms, imara_hist.len()
        );

        let opts_exact = DiffOptions {
            inline: InlineOptions {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let (engine_exact_ms, file_exact) = bench_fn(runs, || diff_text("src/bench.rs", &old, &new, &opts_exact));
        let opts_ws = DiffOptions {
            ignore_whitespace: true,
            ..opts_exact.clone()
        };
        let (engine_ws_ms, file_ws) = bench_fn(runs, || diff_text("src/bench.rs", &old, &new, &opts_ws));
        let overhead = (engine_ws_ms - engine_exact_ms) / engine_exact_ms * 100.0;
        println!(
            "  our engine, no inline (split+intern+diff+postprocess+context+alignment+hunk ids):\n    exact:              {:8.2} ms  ({} hunks, {} lines)\n    ignore_whitespace:  {:8.2} ms  ({:+.1}% vs exact, {} hunks)",
            engine_exact_ms,
            file_exact.hunks.len(),
            file_exact.hunks.iter().map(|h| h.lines.len()).sum::<usize>(),
            engine_ws_ms,
            overhead,
            file_ws.hunks.len()
        );

        let opts_full = DiffOptions::default();
        let full_runs = if n <= 10_000 { 3 } else { 1 };
        let (engine_full_ms, file_full) = bench_fn(full_runs, || diff_text("src/bench.rs", &old, &new, &opts_full));
        let total_lines: usize = file_full.hunks.iter().map(|h| h.lines.len()).sum();
        let highlighted: usize = file_full
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter(|l| !l.highlights.is_empty())
            .count();
        let sbs_rows: usize = file_full.hunks.iter().map(|h| h.alignment.len()).sum();
        let modified_rows: usize = file_full
            .hunks
            .iter()
            .flat_map(|h| h.alignment.iter())
            .filter(|a| a.kind == SideBySideRowKind::Modified)
            .count();
        println!(
            "  our engine, full default options (Word inline, similarity pairing):\n    full:               {:8.2} ms  ({} hunks, {} hunk lines, {} sbs rows, {} modified rows, {} lines with inline hits)",
            engine_full_ms, file_full.hunks.len(), total_lines, sbs_rows, modified_rows, highlighted
        );

        // Whitespace-only change demonstration: every line gets trailing spaces.
        let spaced = add_trailing_spaces(&edited);
        let spaced_text = join_lines(&spaced);
        let exact_ws_file = diff_text("src/bench.rs", &new, &spaced_text, &opts_exact);
        let ignored_ws_file = diff_text(
            "src/bench.rs",
            &new,
            &spaced_text,
            &DiffOptions {
                ignore_whitespace: true,
                ..opts_exact.clone()
            },
        );
        println!(
            "  whitespace-only stress (trailing spaces on every line): exact hunks={}, ignore_whitespace hunks={}",
            exact_ws_file.hunks.len(),
            ignored_ws_file.hunks.len()
        );
    }
    let (ws, peak) = rss_mib();
    println!("\nprocess memory after line phase: RSS {ws:.1} MiB, peak {peak:.1} MiB");
}

fn phase_inline() {
    println!("== inline diff ==");
    let base = generate_rust_lines(10_000);
    let edited = apply_scattered_edits(&base, 5, 0xABCD_1234);
    let old = join_lines(&base);
    let new = join_lines(&edited);

    let opts = DiffOptions {
        inline: InlineOptions {
            enabled: false,
            ..Default::default()
        },
        pairing: PairingHeuristic::Similarity { min_similarity: 0.4 },
        ..Default::default()
    };
    let file = diff_text("src/bench.rs", &old, &new, &opts);
    let mut pairs: Vec<(String, String)> = Vec::new();
    for hunk in &file.hunks {
        for row in hunk.side_by_side_rows() {
            if row.kind == SideBySideRowKind::Modified {
                let left = &hunk.lines[row.left.unwrap().line_index].content;
                let right = &hunk.lines[row.right.unwrap().line_index].content;
                pairs.push((left.clone(), right.clone()));
            }
        }
    }
    println!("modified line pairs from 10k-line fixture: {}", pairs.len());

    for mode in [InlineMode::Word, InlineMode::Char, InlineMode::Grapheme] {
        let options = InlineOptions {
            enabled: true,
            mode,
            min_similarity: 0.4,
        };
        let (ms, stats) = bench_fn(5, || {
            let mut highlighted = 0usize;
            let mut suppressed = 0usize;
            let mut ranges = 0usize;
            let mut bytes = 0usize;
            for (old_line, new_line) in &pairs {
                let pair = highlight_inline(old_line, new_line, &options);
                if pair.suppressed {
                    suppressed += 1;
                }
                let n_ranges = pair.old_ranges.len() + pair.new_ranges.len();
                if n_ranges > 0 {
                    highlighted += 1;
                }
                ranges += n_ranges;
                bytes += old_line.len() + new_line.len();
            }
            black_box((highlighted, suppressed, ranges, bytes))
        });
        let (highlighted, suppressed, ranges, bytes) = stats;
        let per_row_us = if pairs.is_empty() { 0.0 } else { ms * 1000.0 / pairs.len() as f64 };
        let rows_per_s = if ms > 0.0 { pairs.len() as f64 / (ms / 1000.0) } else { 0.0 };
        println!(
            "  {mode:?}: total {:8.3} ms for {} rows => {:.2} us/row, {:.0} rows/s | highlighted={}, suppressed={}, ranges={}, text={:.2} MiB, {:.1} MiB/s",
            ms,
            pairs.len(),
            per_row_us,
            rows_per_s,
            highlighted,
            suppressed,
            ranges,
            bytes as f64 / (1024.0 * 1024.0),
            if ms > 0.0 { bytes as f64 / (1024.0 * 1024.0) / (ms / 1000.0) } else { 0.0 }
        );
    }
}

fn phase_syntect() {
    println!("== syntect ==");
    let base = generate_rust_lines(10_000);
    let text = join_lines(&base);
    let line_slices = split_lines(&text);
    let lines: Vec<&str> = line_slices.iter().map(|l| l.content).collect();
    let total_bytes: usize = lines.iter().map(|l| l.len()).sum();
    println!(
        "input: 10,000 Rust lines, {:.1} KiB (process RSS/peak before: {:.1}/{:.1} MiB)",
        total_bytes as f64 / 1024.0,
        rss_mib().0,
        rss_mib().1
    );

    for kind in [SyntaxSetKind::Default, SyntaxSetKind::TwoFace] {
        let label = match kind {
            SyntaxSetKind::Default => "Default (syntect bundled)",
            SyntaxSetKind::TwoFace => "TwoFace (bat extra set)",
        };
        let (load_ms, engine) = bench_fn(3, || SyntaxEngine::new(kind, "base16-ocean.dark").unwrap());
        let syntax_count = engine.syntax_set().syntaxes().len();
        let (hl_ms, total_spans) = bench_fn(5, || {
            let mut hl = engine.highlighter_for_path("bench.rs");
            let mut spans = 0usize;
            for line in &lines {
                spans += hl.highlight_line(line).unwrap().len();
            }
            black_box(spans);
            spans
        });
        let lines_per_s = lines.len() as f64 / (hl_ms / 1000.0);
        let us_per_line = hl_ms * 1000.0 / lines.len() as f64;
        let mb_per_s = (total_bytes as f64 / (1024.0 * 1024.0)) / (hl_ms / 1000.0);
        println!(
            "  {label}: syntaxes={syntax_count}, load={load_ms:.2} ms\n    highlight 10k lines: {hl_ms:.2} ms => {lines_per_s:.0} lines/s, {us_per_line:.3} us/line, {mb_per_s:.1} MiB/s, {total_spans} spans ({:.2} spans/line)",
            total_spans as f64 / lines.len() as f64
        );

        // Retain the span vectors to get a meaningful working-set reading.
        let mut hl = engine.highlighter_for_path("bench.rs");
        let mut stored: Vec<Vec<HighlightSpan>> = Vec::with_capacity(lines.len());
        for line in &lines {
            stored.push(hl.highlight_line(line).unwrap());
        }
        let (ws, peak) = rss_mib();
        println!(
            "    memory after loading engine + retaining 10k lines of spans: RSS {ws:.1} MiB, peak {peak:.1} MiB ({} stored span vecs)",
            stored.len()
        );
        drop(stored);
        drop(engine);
    }
}

fn phase_decode() {
    println!("== decoding ==");

    // UTF-8 mixed ASCII + CJK + emoji, ~8 MiB.
    let base = generate_rust_lines(1_000);
    let mut mixed = String::new();
    while mixed.len() < 8 * 1024 * 1024 {
        for line in &base {
            mixed.push_str(line);
            mixed.push('\n');
        }
        mixed.push_str("// 中文注释：这是编码测试 🚀\n");
    }
    let utf8_bytes = mixed.into_bytes();
    let (decode_ms, decoded) = bench_fn(5, || match decode_bytes(&utf8_bytes) {
        DecodeResult::Text(t) => t,
        DecodeResult::Binary => panic!("unexpected binary"),
    });
    let (encode_ms, reencoded) = bench_fn(5, || decoded.encode().unwrap());
    assert_eq!(reencoded, utf8_bytes);
    println!(
        "  UTF-8 mixed (CJK+emoji): {:.2} MiB, encoding={:?}, fallback={} | decode {:.2} ms ({:.0} MiB/s), re-encode {:.2} ms ({:.0} MiB/s)",
        utf8_bytes.len() as f64 / (1024.0 * 1024.0),
        decoded.encoding,
        decoded.fallback_used,
        decode_ms,
        utf8_bytes.len() as f64 / (1024.0 * 1024.0) / (decode_ms / 1000.0),
        encode_ms,
        utf8_bytes.len() as f64 / (1024.0 * 1024.0) / (encode_ms / 1000.0)
    );

    // GB18030 / GBK Chinese text with CRLF, ~2 MiB.
    let sentence = "这是一个用于测试 GB18030 与 GBK 解码吞吐的中文代码注释。\r\n";
    let mut gb_text = String::new();
    while gb_text.len() < 2 * 1024 * 1024 {
        gb_text.push_str(sentence);
    }
    let (gb_cow, _, had_errors) = encoding_rs::GB18030.encode(&gb_text);
    assert!(!had_errors);
    let gb_bytes = gb_cow.into_owned();
    let (gb_decode_ms, gb_decoded) = bench_fn(5, || match decode_bytes(&gb_bytes) {
        DecodeResult::Text(t) => t,
        DecodeResult::Binary => panic!("unexpected binary"),
    });
    let (gb_encode_ms, gb_reencoded) = bench_fn(5, || gb_decoded.encode().unwrap());
    assert_eq!(gb_reencoded, gb_bytes);
    assert_eq!(gb_decoded.text, gb_text);
    println!(
        "  GB18030/GBK Chinese+CRLF: {:.2} MiB, encoding={:?}, fallback={} | decode+detect+verify {:.2} ms ({:.1} MiB/s), re-encode {:.2} ms ({:.1} MiB/s)",
        gb_bytes.len() as f64 / (1024.0 * 1024.0),
        gb_decoded.encoding,
        gb_decoded.fallback_used,
        gb_decode_ms,
        gb_bytes.len() as f64 / (1024.0 * 1024.0) / (gb_decode_ms / 1000.0),
        gb_encode_ms,
        gb_bytes.len() as f64 / (1024.0 * 1024.0) / (gb_encode_ms / 1000.0)
    );

    // UTF-16LE with BOM, ~2 MiB.
    let mut utf16_bytes = vec![0xFF, 0xFE];
    let mut utf16_units = 0usize;
    while utf16_bytes.len() < 2 * 1024 * 1024 {
        for unit in sentence.encode_utf16() {
            utf16_bytes.extend_from_slice(&unit.to_le_bytes());
            utf16_units += 1;
        }
    }
    let _ = utf16_units;
    let (u16_decode_ms, u16_decoded) = bench_fn(5, || match decode_bytes(&utf16_bytes) {
        DecodeResult::Text(t) => t,
        DecodeResult::Binary => panic!("unexpected binary"),
    });
    let (u16_encode_ms, u16_reencoded) = bench_fn(5, || u16_decoded.encode().unwrap());
    assert_eq!(u16_reencoded, utf16_bytes);
    println!(
        "  UTF-16LE with BOM: {:.2} MiB, encoding={:?}, fallback={} | decode {:.2} ms ({:.1} MiB/s), re-encode {:.2} ms ({:.1} MiB/s)",
        utf16_bytes.len() as f64 / (1024.0 * 1024.0),
        u16_decoded.encoding,
        u16_decoded.fallback_used,
        u16_decode_ms,
        utf16_bytes.len() as f64 / (1024.0 * 1024.0) / (u16_decode_ms / 1000.0),
        u16_encode_ms,
        utf16_bytes.len() as f64 / (1024.0 * 1024.0) / (u16_encode_ms / 1000.0)
    );
}

// ---------------------------------------------------------------------------
// Minimal Win32 memory query (no extra crate): process working set / peak.
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn rss_mib() -> (f64, f64) {
    use std::ffi::c_void;

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    unsafe {
        let mut counters: ProcessMemoryCounters = std::mem::zeroed();
        counters.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        let ok = GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
        if ok == 0 {
            return (0.0, 0.0);
        }
        let mib = 1024.0 * 1024.0;
        (
            counters.working_set_size as f64 / mib,
            counters.peak_working_set_size as f64 / mib,
        )
    }
}

#[cfg(not(windows))]
fn rss_mib() -> (f64, f64) {
    (0.0, 0.0)
}
