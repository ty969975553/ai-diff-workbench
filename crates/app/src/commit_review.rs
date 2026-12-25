//! 提交后本地审核状态：已审阅标记与已查看文件集合。
//!
//! 持久化到 `<data-dir>/commit_reviews.json`，按「仓库工作区路径 → 提交 ID」隔离；
//! 只记录本机应用数据，不写入用户 Git 仓库。提交 ID 使用完整 40 位哈希。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 本地提交审核状态文件名（位于应用数据目录下）。
pub(crate) const COMMIT_REVIEWS_FILE_NAME: &str = "commit_reviews.json";
/// 当前文件格式版本。
const STORE_VERSION: u32 = 1;

/// 单个提交的本地审核状态。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommitReviewEntry {
    /// 是否已人工标记为已审阅。
    #[serde(default)]
    pub reviewed: bool,
    /// 已打开查看过的变更文件路径（仓库相对路径）。
    #[serde(default)]
    pub viewed_files: BTreeSet<String>,
}

/// 提交本地审核状态存储（可按仓库与提交查询）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommitReviewStore {
    /// 文件格式版本。
    #[serde(default = "default_version")]
    version: u32,
    /// 仓库工作区路径 → 提交 ID → 审核状态。
    #[serde(default)]
    repos: BTreeMap<String, BTreeMap<String, CommitReviewEntry>>,
}

impl Default for CommitReviewStore {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            repos: BTreeMap::new(),
        }
    }
}

fn default_version() -> u32 {
    STORE_VERSION
}

impl CommitReviewStore {
    /// 文件路径（`<data-dir>/commit_reviews.json`）。
    pub(crate) fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(COMMIT_REVIEWS_FILE_NAME)
    }

    /// 从应用数据目录读取；文件不存在返回默认且不告警，解析失败返回默认并附带说明。
    pub(crate) fn load(data_dir: &Path) -> (Self, Option<String>) {
        let path = Self::path(data_dir);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(error) => {
                return (
                    Self::default(),
                    Some(format!(
                        "无法读取 {}：{error}，已忽略本地审核记录",
                        path.display()
                    )),
                );
            }
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut store) => {
                if store.version == 0 {
                    store.version = STORE_VERSION;
                }
                (store, None)
            }
            Err(error) => (
                Self::default(),
                Some(format!(
                    "{} 无法解析（{error}），已忽略本地审核记录",
                    path.display()
                )),
            ),
        }
    }

    /// 保存到 `<data-dir>/commit_reviews.json`（写临时文件后重命名，失败不破坏旧文件）。
    pub(crate) fn save(&self, data_dir: &Path) -> io::Result<PathBuf> {
        fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let temp = data_dir.join(format!("{COMMIT_REVIEWS_FILE_NAME}.tmp"));
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| io::Error::other(format!("序列化本地审核记录失败：{error}")))?;
        fs::write(&temp, text)?;
        fs::rename(&temp, &path)?;
        Ok(path)
    }

    /// 指定仓库提交是否已标记为已审阅。
    pub(crate) fn is_reviewed(&self, repo: &str, commit: &str) -> bool {
        self.entry(repo, commit).is_some_and(|entry| entry.reviewed)
    }

    /// 设置指定提交的已审阅标记；返回标记是否发生变化。
    pub(crate) fn set_reviewed(&mut self, repo: &str, commit: &str, reviewed: bool) -> bool {
        let entry = self.entry_mut(repo, commit);
        if entry.reviewed == reviewed {
            return false;
        }
        entry.reviewed = reviewed;
        true
    }

    /// 记录某个提交文件已查看；返回是否首次记录。
    pub(crate) fn mark_file_viewed(&mut self, repo: &str, commit: &str, path: &str) -> bool {
        self.entry_mut(repo, commit)
            .viewed_files
            .insert(path.to_string())
    }

    /// 指定提交文件是否已查看过。
    pub(crate) fn is_file_viewed(&self, repo: &str, commit: &str, path: &str) -> bool {
        self.entry(repo, commit)
            .is_some_and(|entry| entry.viewed_files.contains(path))
    }

    /// 指定提交的 `paths` 中已经查看过的文件数量。
    pub(crate) fn viewed_count(&self, repo: &str, commit: &str, paths: &[String]) -> usize {
        let Some(entry) = self.entry(repo, commit) else {
            return 0;
        };
        paths
            .iter()
            .filter(|path| entry.viewed_files.contains(path.as_str()))
            .count()
    }

    fn entry(&self, repo: &str, commit: &str) -> Option<&CommitReviewEntry> {
        self.repos.get(repo)?.get(commit)
    }

    fn entry_mut(&mut self, repo: &str, commit: &str) -> &mut CommitReviewEntry {
        if self.version == 0 {
            self.version = STORE_VERSION;
        }
        self.repos
            .entry(repo.to_string())
            .or_default()
            .entry(commit.to_string())
            .or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::CommitReviewStore;

    #[test]
    fn missing_file_loads_default_without_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, warning) = CommitReviewStore::load(dir.path());
        assert_eq!(store, CommitReviewStore::default());
        assert!(warning.is_none());
    }

    #[test]
    fn save_then_load_roundtrips_review_state() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = CommitReviewStore::default();
        assert!(store.set_reviewed("C:/repo", "abc123", true));
        assert!(!store.set_reviewed("C:/repo", "abc123", true));
        assert!(store.mark_file_viewed("C:/repo", "abc123", "src/a.rs"));
        assert!(!store.mark_file_viewed("C:/repo", "abc123", "src/a.rs"));
        store.save(dir.path()).expect("save");

        let (loaded, warning) = CommitReviewStore::load(dir.path());
        assert!(warning.is_none());
        assert_eq!(loaded, store);
        assert!(loaded.is_reviewed("C:/repo", "abc123"));
        assert!(loaded.is_file_viewed("C:/repo", "abc123", "src/a.rs"));
        assert!(!loaded.is_file_viewed("C:/repo", "abc123", "src/b.rs"));
        assert!(!loaded.is_reviewed("C:/other", "abc123"));
        let paths = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];
        assert_eq!(loaded.viewed_count("C:/repo", "abc123", &paths), 1);
        assert_eq!(loaded.viewed_count("C:/other", "abc123", &paths), 0);
    }

    #[test]
    fn corrupt_file_loads_default_with_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(CommitReviewStore::path(dir.path()), "{ not json")
            .expect("write corrupt file");
        let (store, warning) = CommitReviewStore::load(dir.path());
        assert_eq!(store, CommitReviewStore::default());
        assert!(warning.is_some_and(|message| message.contains("无法解析")));
    }
}
