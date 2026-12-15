//! `rw-service` 性能基准（用 release 配置运行）。
//!
//! 用法：
//! `cargo run -p rw-service --release --example bench_service [-- <repo> ...]`
//! `cargo run -p rw-service --release --example bench_service -- --diagnose [<repo> ...]`
//!
//! 默认对两个只读数据源运行：
//! - `e:\codex_ws\ai-diff-rs`（本仓库）
//! - `e:\codex_ws\_upstream\lenz`（上游 clone，约 1.1k 文件，只作只读数据）
//!
//! 每个仓库使用独立的临时应用数据目录（`tempfile::tempdir`，结束后删除），
//! 不触碰真实 `%LOCALAPPDATA%\ReviewWorkbench`，也不写入被测仓库。测量：
//! - `ReviewService::open`
//! - `create_session`（3 次，含各捕获阶段耗时；快照体积与文件统计）
//! - `compare`（Original ↔ Head、Original ↔ CurrentWorkspace，各 3 次）
//! - `load_pair`（会话中每个 Original 文件 Original ↔ Head，一次遍历的分布）
//!
//! `--diagnose` 只运行底层分解测量（git-backend 三层只读读取 + 私有快照库写入 / 读取），
//! 用于定位 `create_session` 与 `load_pair` 的耗时来源。
//!
//! 输出为逐行 `key=value` 文本，便于保存到 `docs/reports/perf/` 作为证据。

use std::cell::RefCell;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use rw_git_backend::GitRepo;
use rw_persistence::{SnapshotFile, SnapshotStore};
use rw_service::{
    ChangedKind, ChangedPath, HumanIdentity, ProgressEvent, ReviewService, ReviewSession, Side,
};

type BenchResult = Result<(), Box<dyn Error>>;

/// 默认被测仓库。
const DEFAULT_REPOS: [&str; 2] = [r"e:\codex_ws\ai-diff-rs", r"e:\codex_ws\_upstream\lenz"];
/// `create_session` 重复次数（取中位数；首次会话用于统计与后续对比）。
const SESSION_RUNS: usize = 3;
/// `compare` 重复次数。
const COMPARE_RUNS: usize = 3;

fn main() -> BenchResult {
    let mut diagnose = false;
    let mut repos: Vec<PathBuf> = Vec::new();
    for arg in std::env::args().skip(1) {
        if arg == "--diagnose" {
            diagnose = true;
        } else {
            repos.push(PathBuf::from(arg));
        }
    }
    if repos.is_empty() {
        repos = DEFAULT_REPOS.iter().map(PathBuf::from).collect();
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "service-bench: start os={} arch={} session_runs={SESSION_RUNS} compare_runs={COMPARE_RUNS} diagnose={diagnose}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )?;
    for repo in &repos {
        if diagnose {
            diagnose_repo(&mut out, repo)?;
        } else {
            bench_repo(&mut out, repo)?;
        }
    }
    writeln!(out, "service-bench: done")?;
    out.flush()?;
    Ok(())
}

/// 底层分解：分别测量 git-backend 只读读取与会话私有快照库写入 / 读取。
fn diagnose_repo(out: &mut dyn Write, repo: &Path) -> BenchResult {
    let repo = fs::canonicalize(repo)
        .map_err(|error| format!("cannot resolve repo {}: {error}", repo.display()))?;
    let label = label_for(&repo);
    writeln!(
        out,
        "service-diag: repo label={label} path={}",
        repo.display()
    )?;
    let temp = tempfile::tempdir().map_err(|error| format!("tempdir: {error}"))?;
    let store_dir = temp.path().join("data").join("store").join("snapshots.git");

    let start = Instant::now();
    let git = GitRepo::open(&repo)?;
    writeln!(
        out,
        "service-diag: git_open label={label} ms={:.2}",
        elapsed_ms(start)
    )?;

    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let head = git.head_tree_files(&cancel)?;
    let head_ms = elapsed_ms(start);
    let head_bytes: usize = head.iter().map(|file| file.bytes.len()).sum();
    let head_count = head.len();
    let largest_path = head
        .iter()
        .max_by_key(|file| file.bytes.len())
        .map(|file| file.path.clone());
    writeln!(
        out,
        "service-diag: git_head_tree_files label={label} ms={head_ms:.2} files={head_count} bytes={head_bytes}"
    )?;

    let start = Instant::now();
    let index = git.index_files(&cancel)?;
    let index_ms = elapsed_ms(start);
    let index_bytes: usize = index.iter().map(|file| file.bytes.len()).sum();
    writeln!(
        out,
        "service-diag: git_index_files label={label} ms={index_ms:.2} files={} bytes={index_bytes}",
        index.len()
    )?;

    let start = Instant::now();
    let listing = git.worktree_snapshot_files(&cancel)?;
    let worktree_ms = elapsed_ms(start);
    let worktree_bytes: usize = listing.files.iter().map(|file| file.bytes.len()).sum();
    writeln!(
        out,
        "service-diag: git_worktree_snapshot_files label={label} ms={worktree_ms:.2} files={} untracked={} bytes={worktree_bytes}",
        listing.files.len(),
        listing.untracked_paths.len()
    )?;

    let start = Instant::now();
    let store = SnapshotStore::open_or_init(&store_dir)?;
    writeln!(
        out,
        "service-diag: snapshot_store_open label={label} ms={:.2}",
        elapsed_ms(start)
    )?;

    let snapshot_files: Vec<SnapshotFile> = head
        .into_iter()
        .map(|file| SnapshotFile::new(file.path, file.executable, file.bytes))
        .collect();
    let start = Instant::now();
    let tree = store.write_tree_from_files(snapshot_files)?;
    let write_ms = elapsed_ms(start);
    let (store_bytes, store_files) = dir_stats(&store_dir);
    writeln!(
        out,
        "service-diag: snapshot_write_tree_from_files label={label} files={head_count} ms={write_ms:.2} store_bytes={store_bytes} store_files={store_files}"
    )?;

    let start = Instant::now();
    let commit = store.commit(&tree, &[], "diag")?;
    writeln!(
        out,
        "service-diag: snapshot_commit label={label} ms={:.3}",
        elapsed_ms(start)
    )?;

    if let Some(path) = largest_path {
        let mut times_ms = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let _bytes = store.read_file(&commit, &path)?;
            times_ms.push(elapsed_ms(start));
        }
        let min = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
        let max = times_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let med = median(&mut times_ms);
        writeln!(
            out,
            "service-diag: snapshot_read_file_repeat label={label} path=\"{path}\" runs=5 median_ms={med:.3} min_ms={min:.3} max_ms={max:.3}"
        )?;
    }
    Ok(())
}

/// 取路径的最后一段作为标签。
fn label_for(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("repo")
        .to_string()
}

/// 在独立临时数据目录中对单个仓库运行全部服务层基准。
fn bench_repo(out: &mut dyn Write, repo: &Path) -> BenchResult {
    let repo = fs::canonicalize(repo)
        .map_err(|error| format!("cannot resolve repo {}: {error}", repo.display()))?;
    let label = label_for(&repo);
    writeln!(
        out,
        "service-bench: repo label={label} path={}",
        repo.display()
    )?;

    let temp = tempfile::tempdir().map_err(|error| format!("tempdir: {error}"))?;
    let data_root = temp.path().join("data");
    let human = HumanIdentity::new("perf-bench");

    let open_start = Instant::now();
    let service = ReviewService::open(&data_root, human)?;
    let open_ms = elapsed_ms(open_start);
    writeln!(
        out,
        "service-bench: open label={label} ms={open_ms:.2} data_root={}",
        data_root.display()
    )?;

    let cancel = AtomicBool::new(false);
    let title = format!("perf bench {label}");
    let mut first_session: Option<ReviewSession> = None;
    let mut create_times_ms = Vec::with_capacity(SESSION_RUNS);
    for run in 1..=SESSION_RUNS {
        let phases = RefCell::new(Vec::new());
        let start = Instant::now();
        let progress = |event: ProgressEvent| {
            phases.borrow_mut().push((event.phase, elapsed_ms(start)));
        };
        let session = service.create_session(&repo, &title, &cancel, Some(&progress))?;
        let total_ms = elapsed_ms(start);
        let phase_log = phases.into_inner();
        create_times_ms.push(total_ms);
        let done_at = phase_at(&phase_log, "capture_done");
        // 事件顺序（crates/service/src/session.rs）：capture_start 在 GitRepo::open + head 之后；
        // capture_head 在读取 HEAD blob 前；capture_index 在 HEAD 写入后；capture_worktree 在
        // Index 写入后；capture_done 在工作区写入、元数据与 SQLite 落库之后。
        writeln!(
            out,
            "service-bench: create_session label={label} run={run} total_ms={total_ms:.2} pre_open_head_ms={:.2} head_capture_ms={:.2} index_capture_ms={:.2} worktree_finalize_ms={:.2} trailing_ms={:.2}",
            phase_at(&phase_log, "capture_start"),
            phase_delta(&phase_log, "capture_index", "capture_head"),
            phase_delta(&phase_log, "capture_worktree", "capture_index"),
            phase_delta(&phase_log, "capture_done", "capture_worktree"),
            (total_ms - done_at).max(0.0)
        )?;
        if run == 1 {
            report_session_snapshot(out, &label, &session, &data_root)?;
            first_session = Some(session);
        }
    }
    report_times(out, &label, "create_session", &mut create_times_ms)?;

    let Some(session) = first_session else {
        return Err(format!("{label}: no session created").into());
    };
    let session_id = session.id();
    let comparisons: [(&str, Side, Side); 2] = [
        ("compare_original_head", Side::Original, Side::Head),
        (
            "compare_original_current_workspace",
            Side::Original,
            Side::CurrentWorkspace,
        ),
    ];
    for (name, left, right) in comparisons {
        bench_compare(out, &service, &label, name, session_id, left, right)?;
    }
    bench_load_pair(out, &service, &label, &session)?;
    Ok(())
}

/// 打印首次会话的文件统计与快照体积。
fn report_session_snapshot(
    out: &mut dyn Write,
    label: &str,
    session: &ReviewSession,
    data_root: &Path,
) -> BenchResult {
    let base = session.base();
    let files = base.files();
    let original_bytes: u64 = files.iter().map(|meta| meta.size).sum();
    let layers = base.layers();
    writeln!(
        out,
        "service-bench: session label={label} files={} untracked_paths={} original_bytes={original_bytes} head_layer={} index_layer={} original_layer=present",
        files.len(),
        base.untracked_paths().len(),
        layers.head.is_some(),
        layers.index.is_some()
    )?;
    let store_dir = data_root.join("store").join("snapshots.git");
    let (store_bytes, store_files) = dir_stats(&store_dir);
    let (root_bytes, root_files) = dir_stats(data_root);
    let db_bytes = file_len(&data_root.join("workbench.db"))
        + file_len(&data_root.join("workbench.db-wal"))
        + file_len(&data_root.join("workbench.db-shm"));
    writeln!(
        out,
        "service-bench: snapshot_sizes label={label} store_snapshots_bytes={store_bytes} store_snapshots_files={store_files} workbench_db_bytes={db_bytes} data_root_bytes={root_bytes} data_root_files={root_files}"
    )?;
    Ok(())
}

/// 对一次 `compare` 运行多次并输出路径数量与耗时。
fn bench_compare(
    out: &mut dyn Write,
    service: &ReviewService,
    label: &str,
    name: &str,
    session_id: rw_service::SessionId,
    left: Side,
    right: Side,
) -> BenchResult {
    let mut times_ms = Vec::with_capacity(COMPARE_RUNS);
    let mut last_paths: Vec<ChangedPath> = Vec::new();
    for _ in 0..COMPARE_RUNS {
        let start = Instant::now();
        last_paths = service.compare(session_id, left, right)?;
        times_ms.push(elapsed_ms(start));
    }
    let median_ms = median(&mut times_ms);
    let (added, deleted, modified) = count_kinds(&last_paths);
    let preview = preview_paths(&last_paths, 6);
    writeln!(
        out,
        "service-bench: {name} label={label} runs={COMPARE_RUNS} median_ms={median_ms:.2} min_ms={:.2} max_ms={:.2} changed={} added={added} deleted={deleted} modified={modified} preview=\"{preview}\"",
        times_ms.iter().copied().fold(f64::INFINITY, f64::min),
        times_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        last_paths.len()
    )?;
    Ok(())
}

/// 对会话中每个 Original 文件测量一次 `load_pair(Original, Head)`。
fn bench_load_pair(
    out: &mut dyn Write,
    service: &ReviewService,
    label: &str,
    session: &ReviewSession,
) -> BenchResult {
    struct Row {
        path: String,
        size: u64,
        ms: f64,
        left_present: bool,
        right_present: bool,
        left_len: usize,
        right_len: usize,
    }
    let files = session.base().files().to_vec();
    let session_id = session.id();
    let wall_start = Instant::now();
    let mut rows = Vec::with_capacity(files.len());
    for meta in &files {
        let start = Instant::now();
        let pair = service.load_pair(session_id, Side::Original, Side::Head, &meta.path)?;
        let ms = elapsed_ms(start);
        rows.push(Row {
            path: meta.path.clone(),
            size: meta.size,
            ms,
            left_present: pair.left.is_some(),
            right_present: pair.right.is_some(),
            left_len: pair.left.as_ref().map_or(0, Vec::len),
            right_len: pair.right.as_ref().map_or(0, Vec::len),
        });
    }
    let wall_ms = elapsed_ms(wall_start);
    let mut per_file_ms: Vec<f64> = rows.iter().map(|row| row.ms).collect();
    let median_ms = median(&mut per_file_ms);
    let p95_ms = percentile(&mut per_file_ms, 0.95);
    let max_ms = per_file_ms.iter().copied().fold(0.0_f64, f64::max);
    let both_sides = rows
        .iter()
        .filter(|row| row.left_present && row.right_present)
        .count();
    let total_left: usize = rows.iter().map(|row| row.left_len).sum();
    let total_right: usize = rows.iter().map(|row| row.right_len).sum();
    writeln!(
        out,
        "service-bench: load_pair label={label} files={} both_sides={both_sides} wall_ms={wall_ms:.2} median_ms={median_ms:.3} p95_ms={p95_ms:.3} max_ms={max_ms:.3} left_bytes={total_left} right_bytes={total_right}",
        rows.len()
    )?;

    rows.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    for row in rows.iter().take(3) {
        writeln!(
            out,
            "service-bench: load_pair_largest label={label} path=\"{}\" file_bytes={} ms={:.3} left_bytes={} right_bytes={}",
            row.path, row.size, row.ms, row.left_len, row.right_len
        )?;
    }
    if let Some(largest) = rows.first() {
        bench_repeat_load(out, service, label, session_id, &largest.path, "largest", 5)?;
    }
    if let Some(smallest) = rows.iter().rev().find(|row| row.size > 0) {
        bench_repeat_load(
            out,
            service,
            label,
            session_id,
            &smallest.path,
            "smallest",
            5,
        )?;
    }
    bench_repeat_load(
        out,
        service,
        label,
        session_id,
        "__perf_missing_file__",
        "missing_path",
        5,
    )?;
    bench_session_load(out, service, label, session_id, 5)?;
    Ok(())
}

/// 重复调用 `get_session`，测量从 SQLite 读取并解析会话记录本身的固定开销。
fn bench_session_load(
    out: &mut dyn Write,
    service: &ReviewService,
    label: &str,
    session_id: rw_service::SessionId,
    runs: usize,
) -> BenchResult {
    let mut times_ms = Vec::with_capacity(runs);
    for _ in 0..runs {
        let start = Instant::now();
        let _session = service.get_session(session_id)?;
        times_ms.push(elapsed_ms(start));
    }
    let min = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let max = times_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let med = median(&mut times_ms);
    writeln!(
        out,
        "service-bench: session_load label={label} runs={runs} median_ms={med:.3} min_ms={min:.3} max_ms={max:.3}"
    )?;
    Ok(())
}

/// 对单个文件重复调用 `load_pair`（区分固定开销与文件大小相关开销）。
fn bench_repeat_load(
    out: &mut dyn Write,
    service: &ReviewService,
    label: &str,
    session_id: rw_service::SessionId,
    path: &str,
    kind: &str,
    runs: usize,
) -> BenchResult {
    let mut times_ms = Vec::with_capacity(runs);
    for _ in 0..runs {
        let start = Instant::now();
        let _pair = service.load_pair(session_id, Side::Original, Side::Head, path)?;
        times_ms.push(elapsed_ms(start));
    }
    let min = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let max = times_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let med = median(&mut times_ms);
    writeln!(
        out,
        "service-bench: load_pair_repeat label={label} kind={kind} path=\"{path}\" runs={runs} median_ms={med:.3} min_ms={min:.3} max_ms={max:.3}"
    )?;
    Ok(())
}

/// 统计变化路径的 Added / Deleted / Modified 数量。
fn count_kinds(paths: &[ChangedPath]) -> (usize, usize, usize) {
    let mut added = 0usize;
    let mut deleted = 0usize;
    let mut modified = 0usize;
    for path in paths {
        match path.kind {
            ChangedKind::Added => added += 1,
            ChangedKind::Deleted => deleted += 1,
            ChangedKind::Modified => modified += 1,
        }
    }
    (added, deleted, modified)
}

/// 只保留前 `limit` 条变化路径的简短预览。
fn preview_paths(paths: &[ChangedPath], limit: usize) -> String {
    let mut parts: Vec<String> = paths
        .iter()
        .take(limit)
        .map(|path| format!("{}:{}", path.kind.as_str(), path.path))
        .collect();
    if paths.len() > limit {
        parts.push(format!("...(+{})", paths.len() - limit));
    }
    parts.join(", ")
}

/// 读取阶段日志中某阶段发生的时刻（毫秒）；缺失时为 0。
fn phase_at(log: &[(&'static str, f64)], phase: &str) -> f64 {
    log.iter()
        .find(|(name, _)| *name == phase)
        .map_or(0.0, |(_, ms)| *ms)
}

/// 两个阶段之间的耗时差值；缺失阶段时为 0。
fn phase_delta(log: &[(&'static str, f64)], later: &str, earlier: &str) -> f64 {
    (phase_at(log, later) - phase_at(log, earlier)).max(0.0)
}

/// 汇总多次运行的中位数 / 最小 / 最大值。
fn report_times(out: &mut dyn Write, label: &str, name: &str, times_ms: &mut [f64]) -> BenchResult {
    if times_ms.is_empty() {
        return Ok(());
    }
    let min = times_ms.iter().copied().fold(f64::INFINITY, f64::min);
    let max = times_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let med = median(times_ms);
    writeln!(
        out,
        "service-bench: {name}_summary label={label} runs={} median_ms={med:.2} min_ms={min:.2} max_ms={max:.2}",
        times_ms.len()
    )?;
    Ok(())
}

/// 递归统计目录下普通文件数量与字节数（失败项忽略）。
fn dir_stats(root: &Path) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                files += 1;
                bytes += metadata.len();
            }
        }
    }
    (bytes, files)
}

/// 单个文件大小（不存在时为 0）。
fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |meta| meta.len())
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

/// 已排序切片的第 `p` 分位（`p` 在 0..=1）。
fn percentile(sorted: &mut [f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let last = sorted.len() - 1;
    let index = ((last as f64) * p).round().clamp(0.0, last as f64) as usize;
    sorted[index]
}

/// 耗时毫秒。
fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}
