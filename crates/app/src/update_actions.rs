//! 自动更新动作：启动检查、后台下载、安装脚本启动与重启。
//!
//! 与 GPUI 无关的网络 / 解析逻辑在 [`crate::updater`]；这里负责把同步阻塞任务交给
//! `cx.background_spawn`，并用 generation 丢弃过期结果，更新界面状态与状态栏。

use std::path::PathBuf;

use gpui::{AppContext as _, Context};

use crate::updater::{self, ReleaseInfo, UpdateCheckState};
use crate::workbench::Workbench;

/// 设置页「更新」小节展示的更新状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdateUiState {
    /// 尚未检查。
    Idle,
    /// 正在查询 GitHub 最新 Release。
    Checking,
    /// 正在下载新版 EXE。
    Downloading {
        /// 新版本号（例如 `0.2.0`）。
        version: String,
    },
    /// 已是最新版本。
    UpToDate {
        /// 当前 / 最新版本号。
        version: String,
    },
    /// 新版本已下载完成，等待重启安装。
    Ready {
        /// 新版本号（例如 `0.2.0`）。
        version: String,
        /// Release 标签（例如 `v0.2.0`）。
        tag: String,
        /// 已下载的 EXE 本地路径。
        path: PathBuf,
    },
    /// 检查或下载失败。
    Failed(String),
}

impl UpdateUiState {
    /// 是否正在检查或下载（期间禁用重复触发）。
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading { .. })
    }
}

impl Workbench {
    /// 每日首次启动检查：开启自动更新且今天尚未检查过时，记录日期并开始后台检查。
    pub(crate) fn maybe_schedule_daily_update_check(&mut self, cx: &mut Context<Self>) {
        if !self.settings.auto_update {
            tracing::info!(target: "workbench", "auto update disabled; skip daily check");
            return;
        }
        let today = updater::today_utc_date();
        let mut state = UpdateCheckState::load(&self.app.data_dir);
        if !state.needs_daily_check(&today) {
            tracing::info!(
                target: "workbench",
                "daily update check already done: last={:?} today={today}",
                state.last_check_date
            );
            return;
        }
        state.last_check_date = Some(today.clone());
        if let Err(error) = state.save(&self.app.data_dir) {
            tracing::warn!(target: "workbench", "update state save failed: {error}");
        }
        tracing::info!(
            target: "workbench",
            "daily update check started: date={today} current={}",
            updater::CURRENT_VERSION
        );
        self.start_update_check(true, cx);
    }

    /// 立即开始一次更新检查（手动按钮或每日自动检查）。
    pub(crate) fn start_update_check(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if self.update_state.is_busy() {
            tracing::info!(target: "workbench", "update check ignored: already busy");
            return;
        }
        self.update_generation = self.update_generation.wrapping_add(1);
        let generation = self.update_generation;
        self.update_state = UpdateUiState::Checking;
        self.set_status("正在检查更新…", false, cx);
        tracing::info!(
            target: "workbench",
            "update check started: gen={generation} automatic={automatic} current={}",
            updater::CURRENT_VERSION
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let mut release = updater::fetch_latest_release()?;
                    if updater::is_release_newer(&release, &updater::current_version())
                        && release.body.is_none()
                    {
                        release.body = updater::fetch_release_notes(&release.tag);
                    }
                    Ok::<ReleaseInfo, String>(release)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_update_check_finished(generation, result, cx);
            });
        })
        .detach();
    }

    /// 后台检查完成：比较版本，需要时自动开始下载。
    fn on_update_check_finished(
        &mut self,
        generation: u64,
        result: Result<ReleaseInfo, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.update_generation {
            tracing::info!(
                target: "workbench",
                "update check result dropped (stale generation): gen={generation} current={}",
                self.update_generation
            );
            return;
        }
        let release = match result {
            Ok(release) => release,
            Err(message) => {
                tracing::warn!(target: "workbench", "update check failed: {message}");
                self.update_state = UpdateUiState::Failed(message.clone());
                self.set_status(format!("检查更新失败：{message}"), true, cx);
                cx.notify();
                return;
            }
        };
        self.update_latest_version = Some(release.version.display());
        self.update_release_notes = release.body.clone();
        let current = updater::current_version();
        if updater::is_release_newer(&release, &current) {
            if release.asset.is_none() {
                let message = format!("新版本 {} 未提供可下载的 EXE", release.tag);
                tracing::warn!(target: "workbench", "update check: {message}");
                self.update_state = UpdateUiState::Failed(message.clone());
                self.set_status(message, true, cx);
                cx.notify();
                return;
            }
            tracing::info!(
                target: "workbench",
                "update available: current={} latest={} tag={}",
                current.display(),
                release.version.display(),
                release.tag
            );
            self.start_update_download(generation, release, cx);
            return;
        }
        tracing::info!(
            target: "workbench",
            "update check: already up to date (current={} latest={})",
            current.display(),
            release.version.display()
        );
        self.update_state = UpdateUiState::UpToDate {
            version: current.display(),
        };
        self.set_status(format!("已是最新版本 v{}", current.display()), false, cx);
        cx.notify();
    }

    /// 开始后台下载新版 EXE。
    fn start_update_download(
        &mut self,
        generation: u64,
        release: ReleaseInfo,
        cx: &mut Context<Self>,
    ) {
        let version_text = release.version.display();
        let tag = release.tag.clone();
        self.update_state = UpdateUiState::Downloading {
            version: version_text.clone(),
        };
        self.set_status(format!("发现新版本 v{version_text}，正在下载…"), false, cx);
        tracing::info!(
            target: "workbench",
            "update download started: gen={generation} version={version_text} tag={tag}"
        );
        let data_dir = self.app.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { updater::download_update(&release, &data_dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.on_update_download_finished(generation, version_text, tag, result, cx);
            });
        })
        .detach();
    }

    /// 后台下载完成：进入「等待重启安装」或记录失败原因。
    fn on_update_download_finished(
        &mut self,
        generation: u64,
        version: String,
        tag: String,
        result: Result<PathBuf, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.update_generation {
            tracing::info!(
                target: "workbench",
                "update download result dropped (stale generation): gen={generation} current={}",
                self.update_generation
            );
            return;
        }
        match result {
            Ok(path) => {
                tracing::info!(
                    target: "workbench",
                    "update downloaded: version={version} tag={tag} path={}",
                    path.display()
                );
                self.update_state = UpdateUiState::Ready {
                    version: version.clone(),
                    tag,
                    path,
                };
                self.set_status(
                    format!("新版本 v{version} 已下载，可在设置中点击「重启并更新」"),
                    false,
                    cx,
                );
            }
            Err(message) => {
                tracing::warn!(target: "workbench", "update download failed: {message}");
                self.update_state = UpdateUiState::Failed(message.clone());
                self.set_status(format!("下载更新失败：{message}"), true, cx);
            }
        }
        cx.notify();
    }

    /// 切换「自动检查更新」开关（立即保存）。
    pub(crate) fn set_auto_update(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.settings.auto_update == enabled {
            return;
        }
        self.settings.auto_update = enabled;
        self.persist_settings(cx);
        tracing::info!(target: "workbench", "auto update changed: {enabled}");
        self.set_status(
            format!(
                "设置已保存：自动检查更新 {}",
                if enabled { "已开启" } else { "已关闭" }
            ),
            false,
            cx,
        );
        if enabled {
            self.maybe_schedule_daily_update_check(cx);
        }
    }

    /// 启动自替换脚本并退出当前进程，由脚本替换 EXE 后重启新版本。
    pub(crate) fn install_update_and_restart(&mut self, cx: &mut Context<Self>) {
        let UpdateUiState::Ready { version, path, .. } = &self.update_state else {
            return;
        };
        let version = version.clone();
        let new_exe = path.clone();
        let target_exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(error) => {
                let message = format!("无法获取当前可执行文件路径：{error}");
                tracing::warn!(target: "workbench", "update install failed: {message}");
                self.set_status(message, true, cx);
                return;
            }
        };
        if let Err(message) = updater::check_install_dir_writable(&target_exe) {
            tracing::warn!(target: "workbench", "update install failed: {message}");
            self.update_state = UpdateUiState::Failed(message.clone());
            self.set_status(format!("无法安装更新：{message}"), true, cx);
            cx.notify();
            return;
        }
        let pid = std::process::id();
        let script =
            match updater::write_install_script(&self.app.data_dir, pid, &new_exe, &target_exe) {
                Ok(path) => path,
                Err(message) => {
                    tracing::warn!(target: "workbench", "update install failed: {message}");
                    self.update_state = UpdateUiState::Failed(message.clone());
                    self.set_status(format!("无法安装更新：{message}"), true, cx);
                    cx.notify();
                    return;
                }
            };
        if let Err(message) = updater::spawn_install_script(&script) {
            tracing::warn!(target: "workbench", "update install failed: {message}");
            self.update_state = UpdateUiState::Failed(message.clone());
            self.set_status(format!("无法安装更新：{message}"), true, cx);
            cx.notify();
            return;
        }
        tracing::info!(
            target: "workbench",
            "update install started: version={version} pid={pid} script={} target={}",
            script.display(),
            target_exe.display()
        );
        self.set_status(format!("正在重启并更新到 v{version}…"), false, cx);
        cx.notify();
        cx.quit();
    }
}
