//! AI Code Review Workbench 主程序（`review-workbench.exe`）。
//!
//! Phase 0：原生 Windows 11 窗口（GPUI 0.3.0 经 GPUI Kit 1.0.0）、深色主题、
//! 左右两个独立虚拟化的代码面板、键盘 / 鼠标交互、后台加载与日志。
//! Release 构建使用 Windows GUI 子系统，不弹出控制台窗口（DECISIONS D-019）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod about_ui;
mod agent_actions;
mod agent_job;
mod agent_model;
mod agent_ui;
mod app_env;
mod apply_actions;
mod apply_job;
mod apply_model;
mod apply_ui;
mod cli;
mod commit_review;
mod demo_seed;
mod dialog_ui;
mod diff_job;
mod external_editor;
mod feedback;
mod feedback_ui;
mod frame_stats;
mod github_like;
mod input_bar;
mod logging;
mod palette_actions;
mod palette_model;
mod palette_ui;
mod render;
mod repo_files;
mod repo_job;
mod repo_model;
mod review_actions;
mod review_job;
mod review_model;
mod review_ui;
mod samples;
mod session_actions;
mod session_job;
mod session_model;
mod session_ui;
mod settings;
mod settings_ui;
mod shell_integration;
mod status;
mod syntax_job;
mod update_actions;
mod updater;
mod version_actions;
mod workbench;

use std::io::{self, Write};
use std::time::Instant;

use gpui::{AppContext as _, QuitMode, WindowBounds, WindowOptions, px, size};
use gpui_kit::TaskExt as _;
use gpui_kit::component::TitleBar;

fn main() {
    frame_stats::mark_launch();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::parse_args(args) {
        Ok(cli::CliAction::Help) => {
            write_stdout(cli::USAGE);
        }
        Ok(cli::CliAction::Run(options)) => run_app(options),
        Err(error) => {
            write_stderr(&format!("error: {}\n\n{}", error.message(), cli::USAGE));
            std::process::exit(2);
        }
    }
}

/// 写 stdout（`--help`）；GUI 子系统下仅在 stdout 被重定向时可见。
fn write_stdout(text: &str) {
    let mut stdout = io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

/// 写 stderr（命令行解析错误）。
fn write_stderr(text: &str) {
    let mut stderr = io::stderr();
    let _ = stderr.write_all(text.as_bytes());
    let _ = stderr.flush();
}

/// 启动日志与 GUI。
fn run_app(options: cli::CliOptions) {
    let config = app_env::startup_config(&options);
    let log_handle = logging::init(&config.data_dir);
    let started = Instant::now();
    let pid = std::process::id();
    tracing::info!(
        target: "workbench",
        "review-workbench starting: pid={} version={} exe={} data_dir={} human={}",
        pid,
        env!("CARGO_PKG_VERSION"),
        std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "unknown".to_string()),
        config.data_dir.display(),
        config.human_name
    );
    match log_handle.log_path() {
        Some(path) => tracing::info!(target: "workbench", "log file: {}", path.display()),
        None => tracing::warn!(target: "workbench", "log file unavailable"),
    }

    let gpu_slot = log_handle.gpu_slot();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            workbench::bind_keys(cx);
            rw_ui_diff::bind_keys(cx);
            // 无框窗口：隐藏系统标题栏，由工作台自绘标题栏（GPUI Kit 的 TitleBar，
            // 提供拖动 / 双击最大化 / 最小化 / 最大化 / 关闭按钮与命中测试）。
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    None,
                    size(px(1400.0), px(900.0)),
                    cx,
                )),
                ..TitleBar::window_options()
            };
            let gpu_for_window = gpu_slot.clone();
            let startup = config.clone();
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let view = cx.new(|cx| {
                    workbench::Workbench::new(window, cx, startup.clone(), gpu_for_window)
                });
                window.on_next_frame(move |window, _cx| {
                    tracing::info!(
                        target: "workbench",
                        "first frame rendered: elapsed_ms={:.1} scale_factor={:.2}",
                        started.elapsed().as_secs_f64() * 1000.0,
                        window.scale_factor()
                    );
                });
                frame_stats::start_frame_loop(window);
                view
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
