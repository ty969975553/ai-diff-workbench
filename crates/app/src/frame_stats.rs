//! 可选的帧时间统计（仅当环境变量 `RW_FRAME_STATS=1` 时启用）。
//!
//! 未设置该环境变量时本模块不做任何事：不注册帧回调、不写日志、不改变行为（除每次
//! `render` 读取一次缓存的布尔值）。设置为 `1` 时：
//!
//! - 在 UI 线程用 [`Window::on_next_frame`] 连续采样相邻帧的间隔（上一帧回调结束到
//!   本帧回调开始，等于 GPUI 一帧周期：绘制 + 提交 + vsync 等待；统计回调自身的日志
//!   写入时间不计入样本），按窗口（120 帧或约 2 秒）把 `frames / avg / p50 / p95 /
//!   p99 / min / max / over33ms / over100ms` 写入 `target=workbench` 日志（落在
//!   `<data-dir>\logs\workbench.log`）；
//! - 单帧间隔超过 100 ms 时立即记录一行 `slow frame`，用于定位 UI 卡顿；
//! - 记录启动（进程入口）到第一帧回到帧循环、以及到首个 Diff 真正进入渲染的耗时
//!   （由 [`note_diff_rendered`] 在 `Workbench::render` 中打点，下一帧回调输出）。
//!
//! 注意：启用后 `on_next_frame` 会持续请求帧，因此空闲时也会按显示器刷新率出帧；
//! 这只影响启用统计的基准运行，不影响正常使用。

use std::sync::OnceLock;
use std::time::Instant;

use gpui::{App, Window};

/// 环境变量名：仅值等于 `1` 时启用。
const ENV_VAR: &str = "RW_FRAME_STATS";
/// 一个统计窗口包含的帧数。
const WINDOW_FRAMES: usize = 120;
/// 统计窗口的最长时间（毫秒）：超过且已有足够样本时提前汇总。
const WINDOW_MAX_MS: f64 = 2000.0;
/// 提前汇总所需的最少样本数。
const MIN_WINDOW_FRAMES: usize = 5;
/// 超过该间隔（毫秒）的帧立即记录为慢帧。
const SLOW_FRAME_MS: f64 = 100.0;

/// 是否启用（首次读取环境变量后缓存）。
static ENABLED: OnceLock<bool> = OnceLock::new();
/// 进程启动时刻（仅启用时记录）。
static LAUNCH: OnceLock<Instant> = OnceLock::new();
/// 首个 Diff 进入渲染时的启动耗时（毫秒）；只记录一次。
static FIRST_DIFF_RENDER_MS: OnceLock<f64> = OnceLock::new();

/// 是否启用帧时间统计（`RW_FRAME_STATS=1`）。
pub(crate) fn enabled() -> bool {
    *ENABLED
        .get_or_init(|| std::env::var_os(ENV_VAR).is_some_and(|value| value.to_str() == Some("1")))
}

/// 在 `main` 入口尽早调用，记录启动时刻（未启用时立即返回）。
pub(crate) fn mark_launch() {
    if !enabled() {
        return;
    }
    let _ = LAUNCH.set(Instant::now());
}

/// 在首个 Diff 进入渲染时调用（`Workbench::render`）；只记录第一次且仅在启用时生效。
pub(crate) fn note_diff_rendered() {
    if !enabled() || FIRST_DIFF_RENDER_MS.get().is_some() {
        return;
    }
    let _ = FIRST_DIFF_RENDER_MS.set(elapsed_ms());
}

/// 在窗口创建后调用，注册逐帧统计循环（未启用时立即返回，不改变任何行为）。
pub(crate) fn start_frame_loop(window: &mut Window) {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    tracing::info!(
        target: "workbench",
        "frame stats: enabled ({ENV_VAR}=1) window_frames={WINDOW_FRAMES} window_max_ms={WINDOW_MAX_MS:.0} slow_frame_ms={SLOW_FRAME_MS:.0} launch_elapsed_ms={:.1}",
        elapsed_ms()
    );
    let state = FrameLoop {
        loop_start: now,
        window_start: now,
        last_frame: None,
        samples: Vec::with_capacity(WINDOW_FRAMES),
        window_index: 1,
        samples_total: 0,
        first_diff_logged: false,
    };
    window.on_next_frame(move |window, cx| on_frame(window, cx, state));
}

/// 逐帧采样状态（随回调按值传递，不使用可变的全局状态）。
struct FrameLoop {
    /// 统计循环注册时刻。
    loop_start: Instant,
    /// 当前统计窗口的起始时刻（首帧或上一窗口汇总回调结束时刻）。
    window_start: Instant,
    /// 上一帧回调时刻。
    last_frame: Option<Instant>,
    /// 当前窗口的帧间隔样本（毫秒）。
    samples: Vec<f64>,
    /// 窗口序号（从 1 开始）。
    window_index: u64,
    /// 已采样的总帧数。
    samples_total: u64,
    /// 是否已输出首个 Diff 渲染日志。
    first_diff_logged: bool,
}

/// 帧回调：采样间隔、检测慢帧与首个 Diff、按窗口输出统计，然后预约下一帧。
fn on_frame(window: &mut Window, _cx: &mut App, mut state: FrameLoop) {
    let now = Instant::now();
    let mut reset_window = state.last_frame.is_none();
    if let Some(last) = state.last_frame {
        let delta_ms = now.duration_since(last).as_secs_f64() * 1000.0;
        state.samples.push(delta_ms);
        state.samples_total += 1;
        if delta_ms > SLOW_FRAME_MS {
            tracing::info!(
                target: "workbench",
                "frame stats: slow frame gap_ms={delta_ms:.1} elapsed_ms={:.1} sample={}",
                elapsed_ms(),
                state.samples_total
            );
        }
        let window_ms = now.duration_since(state.window_start).as_secs_f64() * 1000.0;
        let full = state.samples.len() >= WINDOW_FRAMES;
        let timed_out = state.samples.len() >= MIN_WINDOW_FRAMES && window_ms >= WINDOW_MAX_MS;
        if full || timed_out {
            // span_ms 取各样本之和：样本区间为「上一回调结束 → 下一次回调开始」，
            // 不把统计回调自身的日志写入时间算进帧间隔（仅 RW_FRAME_STATS=1 时存在）。
            let span_ms: f64 = state.samples.iter().sum();
            if let Some(summary) = FrameSummary::from_samples(&state.samples, span_ms) {
                let line = summary.log_line(state.window_index);
                tracing::info!(target: "workbench", "{line}");
            }
            state.window_index += 1;
            state.samples.clear();
            reset_window = true;
        }
    } else {
        tracing::info!(
            target: "workbench",
            "frame stats: first frame callback elapsed_ms={:.1} since_loop_start_ms={:.1}",
            elapsed_ms(),
            now.duration_since(state.loop_start).as_secs_f64() * 1000.0
        );
    }
    if !state.first_diff_logged
        && let Some(render_ms) = FIRST_DIFF_RENDER_MS.get().copied()
    {
        tracing::info!(
            target: "workbench",
            "frame stats: first diff rendered: render_elapsed_ms={render_ms:.1} next_frame_callback_elapsed_ms={:.1} frames_since_launch={}",
            elapsed_ms(),
            state.samples_total
        );
        state.first_diff_logged = true;
    }
    // 以回调（含统计日志）结束时刻作为下一帧间隔的起点，避免把统计自身开销计入帧时间。
    let mark = Instant::now();
    if reset_window {
        state.window_start = mark;
    }
    state.last_frame = Some(mark);
    window.on_next_frame(move |window, cx| on_frame(window, cx, state));
}

/// 单个统计窗口的汇总结果。
#[derive(Clone, Debug, PartialEq)]
struct FrameSummary {
    /// 样本数（帧数）。
    frames: usize,
    /// 窗口时间跨度（毫秒，各帧间隔样本之和）。
    span_ms: f64,
    /// 平均帧间隔（毫秒）。
    avg_ms: f64,
    /// 中位数（p50）。
    p50_ms: f64,
    /// 95 分位。
    p95_ms: f64,
    /// 99 分位。
    p99_ms: f64,
    /// 最小帧间隔。
    min_ms: f64,
    /// 最大帧间隔。
    max_ms: f64,
    /// 超过 33.3 ms（低于 30 fps）的帧数。
    over_33_ms: usize,
    /// 超过 100 ms 的帧数。
    over_100_ms: usize,
}

impl FrameSummary {
    /// 由帧间隔样本与时间跨度计算汇总；空样本返回 `None`。
    fn from_samples(samples: &[f64], span_ms: f64) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        let mut sorted = samples.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let n = sorted.len();
        let sum: f64 = sorted.iter().sum();
        let avg_ms = sum / n as f64;
        let p50_ms = percentile(&sorted, 0.50);
        let p95_ms = percentile(&sorted, 0.95);
        let p99_ms = percentile(&sorted, 0.99);
        let min_ms = sorted.first().copied().unwrap_or(0.0);
        let max_ms = sorted.last().copied().unwrap_or(0.0);
        let over_33_ms = sorted.iter().filter(|value| **value > 33.3).count();
        let over_100_ms = sorted.iter().filter(|value| **value > 100.0).count();
        Some(Self {
            frames: n,
            span_ms,
            avg_ms,
            p50_ms,
            p95_ms,
            p99_ms,
            min_ms,
            max_ms,
            over_33_ms,
            over_100_ms,
        })
    }

    /// 平均帧率（帧数 / 窗口时间跨度）。
    fn avg_fps(&self) -> f64 {
        if self.span_ms <= 0.0 {
            0.0
        } else {
            self.frames as f64 / (self.span_ms / 1000.0)
        }
    }

    /// 格式化为单行日志（`frames / avg / p50 / p95 / p99 / max` 等字段）。
    fn log_line(&self, window_index: u64) -> String {
        format!(
            "frame stats: window={window_index} frames={} span_ms={:.1} avg_fps={:.1} avg_ms={:.2} p50_ms={:.2} p95_ms={:.2} p99_ms={:.2} min_ms={:.2} max_ms={:.2} over33ms={} over100ms={}",
            self.frames,
            self.span_ms,
            self.avg_fps(),
            self.avg_ms,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.min_ms,
            self.max_ms,
            self.over_33_ms,
            self.over_100_ms
        )
    }
}

/// 已排序样本的最近秩分位数（`p` 在 0..=1；空切片返回 0）。
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let last = (sorted.len() - 1) as f64;
    let index = (last * p).round().clamp(0.0, last) as usize;
    sorted.get(index).copied().unwrap_or(0.0)
}

/// 自启动以来的毫秒数（未记录启动时刻时为 0）。
fn elapsed_ms() -> f64 {
    LAUNCH
        .get()
        .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_computes_percentiles_and_thresholds() {
        let samples = [10.0, 50.0, 20.0, 40.0, 30.0];
        let summary = FrameSummary::from_samples(&samples, 100.0).expect("summary available");
        assert_eq!(summary.frames, 5);
        assert!((summary.avg_ms - 30.0).abs() < 1e-9);
        assert!((summary.p50_ms - 30.0).abs() < 1e-9);
        assert!((summary.p95_ms - 50.0).abs() < 1e-9);
        assert!((summary.p99_ms - 50.0).abs() < 1e-9);
        assert!((summary.min_ms - 10.0).abs() < 1e-9);
        assert!((summary.max_ms - 50.0).abs() < 1e-9);
        assert_eq!(summary.over_33_ms, 2);
        assert_eq!(summary.over_100_ms, 0);
        assert!((summary.avg_fps() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn summary_handles_slow_frames_and_empty_samples() {
        assert_eq!(FrameSummary::from_samples(&[], 10.0), None);
        let samples = [16.0, 16.5, 120.0];
        let summary = FrameSummary::from_samples(&samples, 200.0).expect("summary available");
        assert_eq!(summary.frames, 3);
        assert_eq!(summary.over_33_ms, 1);
        assert_eq!(summary.over_100_ms, 1);
        assert!((summary.max_ms - 120.0).abs() < 1e-9);
        let line = summary.log_line(7);
        assert!(line.contains("window=7"));
        assert!(line.contains("frames=3"));
        assert!(line.contains("p95_ms=120.00"));
        assert!(line.contains("max_ms=120.00"));
    }
}
