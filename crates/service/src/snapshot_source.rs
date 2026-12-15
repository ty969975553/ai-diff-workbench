//! 私有快照库读取辅助与实现 `rw_ai_review::SourceProvider` 的代码来源。

use std::collections::BTreeMap;

use rw_ai_review::SourceProvider;
use rw_core::{EolStyle, Version, VersionId};
use rw_diff_engine::text::{DecodeResult, decode_bytes};
use rw_persistence::{SnapshotFile, SnapshotStore};

use crate::error::Result;

/// 用一组文件写入私有快照库并创建根提交，返回提交 ID。
pub(crate) fn write_commit_from_files(
    snapshots: &SnapshotStore,
    files: Vec<SnapshotFile>,
    message: &str,
) -> Result<String> {
    let tree = snapshots.write_tree_from_files(files)?;
    Ok(snapshots.commit(&tree, &[], message)?)
}

/// 解码文件字节为**编码标签与 EOL 风格**（二进制文件返回 `"binary"` 与 `None`）。
pub(crate) fn decode_metadata(bytes: &[u8]) -> (String, EolStyle) {
    match decode_bytes(bytes) {
        DecodeResult::Text(decoded) => {
            let eol = match decoded.eol.style {
                rw_diff_engine::text::EolStyle::Lf => EolStyle::Lf,
                rw_diff_engine::text::EolStyle::CrLf => EolStyle::CrLf,
                rw_diff_engine::text::EolStyle::Cr => EolStyle::Cr,
                rw_diff_engine::text::EolStyle::Mixed => EolStyle::Mixed,
                rw_diff_engine::text::EolStyle::None => EolStyle::None,
            };
            (decoded.encoding.label().to_owned(), eol)
        }
        DecodeResult::Binary => ("binary".to_owned(), EolStyle::None),
    }
}

/// 把原始字节按 `rw-diff-engine` 文本规则解码并切分为行（0 起始；二进制返回 `None`）。
pub(crate) fn snapshot_lines(bytes: &[u8]) -> Option<Vec<String>> {
    match decode_bytes(bytes) {
        DecodeResult::Text(decoded) => Some(
            rw_annotation::split_lines(&decoded.text)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ),
        DecodeResult::Binary => None,
    }
}

/// 读取快照文件字节与其 blob ID；文件不存在返回 `Ok(None)`。
pub(crate) fn read_snapshot_file_with_blob(
    snapshots: &SnapshotStore,
    commit: &str,
    path: &str,
) -> Result<Option<(Vec<u8>, String)>> {
    let Some(bytes) = snapshots.read_file(commit, path)? else {
        return Ok(None);
    };
    let blob_id = snapshots
        .list_files(commit)?
        .into_iter()
        .find(|(file_path, _, _, _)| file_path == path)
        .map(|(_, _, blob_id, _)| blob_id)
        .unwrap_or_default();
    Ok(Some((bytes, blob_id)))
}

/// 读取快照中每个文件的可执行位映射。
pub(crate) fn snapshot_executables(
    snapshots: &SnapshotStore,
    commit: &str,
) -> Result<BTreeMap<String, bool>> {
    let mut out = BTreeMap::new();
    for (path, executable, _, _) in snapshots.list_files(commit)? {
        out.insert(path, executable);
    }
    Ok(out)
}

/// 由版本列表构造 `version_id -> snapshot_ref` 映射。
pub(crate) fn refs_for_versions(versions: &[Version]) -> BTreeMap<VersionId, String> {
    versions
        .iter()
        .map(|version| (version.id(), version.snapshot_ref().to_owned()))
        .collect()
}

/// 基于私有快照库的只读代码来源，实现 `rw_ai_review::SourceProvider`。
///
/// `refs` 把版本 ID 映射到快照引用（提交 ID）；读取时用 `rw-diff-engine` 文本规则解码后切分为行。
pub(crate) struct SnapshotSource<'a> {
    snapshots: &'a SnapshotStore,
    refs: BTreeMap<VersionId, String>,
}

impl<'a> SnapshotSource<'a> {
    /// 为给定快照库与版本快照映射创建来源。
    pub(crate) fn new(snapshots: &'a SnapshotStore, refs: BTreeMap<VersionId, String>) -> Self {
        Self { snapshots, refs }
    }

    fn lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>> {
        if !rw_ai_review::is_safe_relative_path(path) {
            return None;
        }
        let commit = self.refs.get(version_id)?;
        let bytes = self.snapshots.read_file(commit, path).ok()??;
        snapshot_lines(&bytes)
    }
}

impl SourceProvider for SnapshotSource<'_> {
    fn line_count(&self, version_id: &VersionId, path: &str) -> Option<usize> {
        self.lines(version_id, path).map(|lines| lines.len())
    }

    fn read_lines(&self, version_id: &VersionId, path: &str) -> Option<Vec<String>> {
        self.lines(version_id, path)
    }
}
