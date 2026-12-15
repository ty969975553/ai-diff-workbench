//! 基于目录的只读代码来源，实现 `rw_ai_review::SourceProvider`。

use std::path::{Path, PathBuf};

use rw_ai_review::SourceProvider;
use rw_core::VersionId;

/// 从磁盘目录读取指定版本文件的 [`SourceProvider`]。
///
/// 仅提供 `version_id` 对应版本的文本行（按 UTF-8 读取；带 UTF-8 BOM 时去除 BOM），
/// 文件路径必须通过协议路径安全规则检查；其他版本一律返回 `None`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectorySource {
    version_id: VersionId,
    root: PathBuf,
}

impl DirectorySource {
    /// 为 `version_id` 创建根目录为 `root` 的来源。
    pub fn new(version_id: VersionId, root: impl Into<PathBuf>) -> Self {
        Self {
            version_id,
            root: root.into(),
        }
    }

    /// 返回该来源服务的版本。
    pub const fn version_id(&self) -> VersionId {
        self.version_id
    }

    /// 返回根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read_file_lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>> {
        if version_id != &self.version_id || !rw_ai_review::is_safe_relative_path(path) {
            return None;
        }
        let text = std::fs::read_to_string(self.root.join(path)).ok()?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        Some(
            rw_annotation::split_lines(text)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        )
    }
}

impl SourceProvider for DirectorySource {
    fn line_count(&self, version_id: &VersionId, path: &str) -> Option<usize> {
        self.read_file_lines(version_id, path)
            .map(|lines| lines.len())
    }

    fn read_lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>> {
        self.read_file_lines(version_id, path)
    }
}
