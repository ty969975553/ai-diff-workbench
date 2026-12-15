//! 服务句柄、应用数据目录布局、启动恢复与公共辅助方法。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rw_apply::{JOURNAL_FILE_NAME, RecoveryOutcome, recover_incomplete};
use rw_core::{Annotation, AnnotationId, ReviewSession, SessionId, Version, VersionId};
use rw_persistence::{SnapshotStore, Store};

use crate::error::{Result, ServiceError};
use crate::repo::RepoHandle;

/// 人工用户身份（用于批注作者、人工决策、审批与 Apply 审计）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanIdentity {
    /// 显示名称。
    pub name: String,
}

impl HumanIdentity {
    /// 由名称构造人工身份。
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// 长操作进度事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressEvent {
    /// 阶段标识（如 `capture_head`、`capture_index`、`capture_worktree`）。
    pub phase: &'static str,
    /// 当前进度（已完成数量；不确定时为 0）。
    pub current: usize,
    /// 总数（若已知）。
    pub total: Option<usize>,
    /// 面向用户的中文说明。
    pub message: String,
}

/// 进度回调类型。
pub type ProgressCallback<'a> = &'a dyn Fn(ProgressEvent);

/// 启动时已恢复的 Apply journal 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    /// 中断的事务已回滚，工作区恢复为 Apply 之前的状态。
    RolledBack,
    /// 中断的事务实际已完成全部替换，已补记为 Committed。
    Finished,
}

/// 启动恢复报告中的一条记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredJournal {
    /// journal 目录。
    pub directory: PathBuf,
    /// 事务 ID。
    pub tx_id: String,
    /// 恢复动作。
    pub action: RecoveryAction,
}

/// 最近一次 `ReviewService::open` 的启动恢复报告。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupRecoveryReport {
    /// 实际执行了恢复动作（回滚或补记完成）的 journal。
    pub recovered: Vec<RecoveredJournal>,
    /// 恢复失败的 journal 及错误说明（不阻止服务打开，但需要人工关注）。
    pub errors: Vec<String>,
}

/// 服务内部共享状态（通过 `Arc` 由 [`ReviewService`] 及其克隆共享）。
pub(crate) struct Inner {
    pub(crate) root: PathBuf,
    pub(crate) human: HumanIdentity,
    pub(crate) store: Store,
    pub(crate) snapshots: Mutex<SnapshotStore>,
    pub(crate) import_lock: Mutex<()>,
    pub(crate) recovery: StartupRecoveryReport,
}

/// 应用服务层句柄：`Send + Sync` 且克隆开销很小，所有方法同步执行，应由后台线程调用。
///
/// 构造时在 `app_data_root` 下建立并打开：
/// `workbench.db`（SQLite）、`store/snapshots.git`（私有快照库）、`versions/`、`packages/`、
/// `apply/`；并恢复未完成的 Apply journal。
#[derive(Clone)]
pub struct ReviewService {
    pub(crate) inner: Arc<Inner>,
}

impl ReviewService {
    /// 打开（或初始化）应用数据目录并返回服务句柄。
    ///
    /// 启动时会扫描 `apply/<tx>/journal.json` 并调用 `rw_apply::recover_incomplete`，
    /// 恢复结果可通过 [`ReviewService::startup_recovery`] 取得。
    pub fn open(app_data_root: impl AsRef<Path>, human: HumanIdentity) -> Result<Self> {
        let root = app_data_root.as_ref().to_path_buf();
        for dir in [
            root.clone(),
            root.join("store"),
            root.join("versions"),
            root.join("packages"),
            root.join("apply"),
        ] {
            fs::create_dir_all(&dir)
                .map_err(|source| ServiceError::io_path("创建应用数据目录", &dir, source))?;
        }
        let store = Store::open(root.join("workbench.db"))?;
        let snapshots_dir = root.join("store").join("snapshots.git");
        let snapshots = SnapshotStore::open_or_init(&snapshots_dir)?;
        let recovery = recover_startup(&root, &store)?;
        let inner = Inner {
            root,
            human,
            store,
            snapshots: Mutex::new(snapshots),
            import_lock: Mutex::new(()),
            recovery,
        };
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// 最近一次打开时 Apply journal 恢复的报告。
    pub fn startup_recovery(&self) -> &StartupRecoveryReport {
        &self.inner.recovery
    }

    /// 应用数据根目录。
    pub fn data_root(&self) -> &Path {
        &self.inner.root
    }

    /// 当前人工身份。
    pub fn human(&self) -> &HumanIdentity {
        &self.inner.human
    }

    /// 打开一个用户 Git 仓库的只读浏览句柄（不会写入用户仓库）。
    pub fn open_repo(&self, path: impl AsRef<Path>) -> Result<RepoHandle> {
        RepoHandle::open(path)
    }

    pub(crate) fn human_actor(&self) -> rw_core::Actor {
        rw_core::Actor::human(self.inner.human.name.clone())
    }

    pub(crate) fn snapshots(&self) -> Result<MutexGuard<'_, SnapshotStore>> {
        self.inner
            .snapshots
            .lock()
            .map_err(|_| ServiceError::LockPoisoned)
    }

    pub(crate) fn load_session(&self, session_id: SessionId) -> Result<ReviewSession> {
        self.inner
            .store
            .session(session_id)?
            .ok_or_else(|| ServiceError::not_found("会话", session_id.to_string()))
    }

    pub(crate) fn load_version(
        &self,
        session_id: SessionId,
        version_id: VersionId,
    ) -> Result<Version> {
        let version = self
            .inner
            .store
            .version(version_id)?
            .ok_or_else(|| ServiceError::not_found("版本", version_id.to_string()))?;
        if version.session_id() != session_id {
            return Err(ServiceError::invalid(format!(
                "版本 {} 不属于会话 {}",
                version.label(),
                session_id
            )));
        }
        Ok(version)
    }

    pub(crate) fn load_annotation(&self, annotation_id: AnnotationId) -> Result<Annotation> {
        self.inner
            .store
            .annotation(annotation_id)?
            .ok_or_else(|| ServiceError::not_found("批注", annotation_id.to_string()))
    }

    pub(crate) fn load_annotation_in_session(
        &self,
        session_id: SessionId,
        annotation_id: AnnotationId,
    ) -> Result<Annotation> {
        let annotation = self.load_annotation(annotation_id)?;
        if annotation.session_id() != session_id {
            return Err(ServiceError::invalid(format!(
                "批注 {annotation_id} 不属于会话 {session_id}"
            )));
        }
        Ok(annotation)
    }

    pub(crate) fn versions_root(&self) -> PathBuf {
        self.inner.root.join("versions")
    }

    pub(crate) fn version_dir(&self, session_id: SessionId, label: &str) -> PathBuf {
        self.versions_root()
            .join(session_id.to_string())
            .join(label)
    }

    pub(crate) fn packages_root(&self) -> PathBuf {
        self.inner.root.join("packages")
    }

    pub(crate) fn apply_root(&self) -> PathBuf {
        self.inner.root.join("apply")
    }

    pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            Err(ServiceError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// 扫描 `apply/` 并恢复未完成的 Apply journal；同时更新已记录的 Apply 历史状态。
fn recover_startup(root: &Path, store: &Store) -> Result<StartupRecoveryReport> {
    let apply_root = root.join("apply");
    let mut report = StartupRecoveryReport::default();
    if !apply_root.is_dir() {
        return Ok(report);
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(&apply_root)
        .map_err(|source| ServiceError::io_path("读取 apply 目录", &apply_root, source))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        if !dir.join(JOURNAL_FILE_NAME).is_file() {
            continue;
        }
        match recover_incomplete(&dir) {
            Ok(RecoveryOutcome::NoJournal | RecoveryOutcome::AlreadyComplete { .. }) => {}
            Ok(RecoveryOutcome::RolledBack { id }) => {
                tracing::info!(tx_id = %id, directory = %dir.display(), "rolled back incomplete apply journal");
                report.recovered.push(RecoveredJournal {
                    directory: dir.clone(),
                    tx_id: id,
                    action: RecoveryAction::RolledBack,
                });
                sync_history_state(store, &dir, "rolled_back")?;
            }
            Ok(RecoveryOutcome::Finished { record }) => {
                tracing::info!(tx_id = %record.id, directory = %dir.display(), "finished incomplete apply journal");
                report.recovered.push(RecoveredJournal {
                    directory: dir.clone(),
                    tx_id: record.id,
                    action: RecoveryAction::Finished,
                });
                sync_history_state(store, &dir, "committed")?;
            }
            Err(error) => {
                let message = format!("{}：{error}", dir.display());
                tracing::warn!("apply journal recovery failed: {message}");
                report.errors.push(message);
            }
        }
    }
    Ok(report)
}

/// 把恢复后的 journal 状态同步到匹配的 Apply 历史记录。
fn sync_history_state(store: &Store, directory: &Path, state: &str) -> Result<()> {
    for session in store.list_sessions()? {
        for stored in store.list_apply_history(session.id())? {
            if !same_path(Path::new(&stored.record.journal_path), directory) {
                continue;
            }
            if stored.record.state == state {
                continue;
            }
            let mut record = stored.record;
            record.state = state.to_owned();
            store.update_apply_record(stored.id, &record)?;
        }
    }
    Ok(())
}

/// 两个路径是否指向同一位置（优先规范化比较；失败时退回字符串形式比较）。
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(left), Ok(right)) => left == right,
        _ => normalize_path_text(a) == normalize_path_text(b),
    }
}

/// 归一化路径文本用于兜底比较（统一分隔符、去掉 Windows verbatim 前缀、忽略大小写）。
pub(crate) fn normalize_path_text(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text
        .strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .replace('\\', "/");
    text.trim_end_matches('/').to_ascii_lowercase()
}

/// 触发进度回调（如有）。
pub(crate) fn emit_progress(
    progress: Option<ProgressCallback<'_>>,
    phase: &'static str,
    current: usize,
    total: Option<usize>,
    message: impl Into<String>,
) {
    if let Some(callback) = progress {
        callback(ProgressEvent {
            phase,
            current,
            total,
            message: message.into(),
        });
    }
}
