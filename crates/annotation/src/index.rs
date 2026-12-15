//! 内存批注索引（供 UI 按版本 / 文件 / 行快速查询批注与 gutter 标记）。
//!
//! 索引只保存批注的轻量投影（[`IndexedAnnotation`]），不持有 [`Annotation`] 本体；
//! 批注状态变化后以相同 ID 重新调用 [`AnnotationIndex::insert`] 即可更新。
//! 顺序约定：每个（版本，文件）桶内先按锚点 `start_line` / `end_line` 升序，
//! 文件级批注（无锚点）排在其后并按 `AnnotationId` 排序；全局批注单独存放。

use std::collections::HashMap;

use rw_core::{
    Annotation, AnnotationId, AnnotationStatus, AnnotationTarget, CodeAnchor, VersionId,
};
use serde::{Deserialize, Serialize};

use crate::relocate::LineRange;

/// 索引中的批注轻量投影。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedAnnotation {
    /// 批注标识。
    pub annotation_id: AnnotationId,
    /// 批注所属版本。
    pub version_id: VersionId,
    /// 批注目标（行 / 范围 / 选区 / 文件 / 全局）。
    pub target: AnnotationTarget,
    /// 批注生命周期状态。
    pub status: AnnotationStatus,
    /// 锚点是否已失效（Stale）。
    pub stale: bool,
}

impl IndexedAnnotation {
    /// 从批注生成索引条目。
    pub fn from_annotation(annotation: &Annotation) -> Self {
        Self {
            annotation_id: annotation.id(),
            version_id: annotation.version_id(),
            target: annotation.target().clone(),
            status: annotation.status(),
            stale: annotation.is_stale(),
        }
    }

    /// 目标文件（全局批注为 `None`）。
    pub fn file(&self) -> Option<&str> {
        self.target.file()
    }

    /// 代码锚点（文件级 / 全局批注为 `None`）。
    pub fn anchor(&self) -> Option<&CodeAnchor> {
        self.target.anchor()
    }

    /// 合法行范围（无锚点或锚点范围非法时为 `None`）。
    pub fn line_range(&self) -> Option<LineRange> {
        let anchor = self.anchor()?;
        if !anchor.is_range_valid() {
            return None;
        }
        Some(LineRange::new(anchor.start_line, anchor.end_line))
    }

    /// 批注是否已由人工解决。
    pub const fn is_resolved(&self) -> bool {
        matches!(self.status, AnnotationStatus::Resolved)
    }

    /// 行锚点是否覆盖指定行（无锚点 / 非法锚点 / 文件级 / 全局批注返回 `false`）。
    pub fn covers_line(&self, line: u32) -> bool {
        self.line_range().is_some_and(|range| range.contains(line))
    }

    /// 行锚点是否与给定范围重叠（无锚点 / 非法锚点返回 `false`）。
    pub fn overlaps(&self, range: LineRange) -> bool {
        self.line_range().is_some_and(|own| own.overlaps(&range))
    }
}

/// gutter 标记：把重叠的行锚点批注合并为一个连续标记。
///
/// 只合并真正重叠的范围（`next.start_line <= current.end_line`）；相邻但不重叠的范围保持分离。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GutterMarker {
    /// 标记覆盖的起始行号（1 起始，取合并区间最小值）。
    pub start_line: u32,
    /// 标记覆盖的结束行号（1 起始，包含，取合并区间最大值）。
    pub end_line: u32,
    /// 落入该标记的批注 ID（按起止行与 ID 升序）。
    pub annotation_ids: Vec<AnnotationId>,
    /// 其中已标记 Stale 的批注数量。
    pub stale_count: usize,
    /// 其中已由人工解决的批注数量。
    pub resolved_count: usize,
}

impl GutterMarker {
    /// 标记范围。
    pub const fn range(&self) -> LineRange {
        LineRange::new(self.start_line, self.end_line)
    }
}

/// 忽略顺序的桶排序键：合法行锚点在前按起止行排序，其余（文件级 / 非法锚点）排在后按 ID 排序。
fn bucket_order(entry: &IndexedAnnotation) -> (u8, u32, u32, AnnotationId) {
    match entry.line_range() {
        Some(range) => (0, range.start_line, range.end_line, entry.annotation_id),
        None => (1, 0, 0, entry.annotation_id),
    }
}

/// 内存批注索引：按 `(VersionId, file)` 组织行锚点与文件级批注，另存全局批注。
///
/// 以批注 ID 去重；同一 ID 再次插入会替换旧条目并重新分桶。
#[derive(Debug, Clone, Default)]
pub struct AnnotationIndex {
    files: HashMap<VersionId, HashMap<String, Vec<IndexedAnnotation>>>,
    globals: Vec<IndexedAnnotation>,
    locations: HashMap<AnnotationId, (VersionId, Option<String>)>,
}

impl AnnotationIndex {
    /// 创建空索引。
    pub fn new() -> Self {
        Self::default()
    }

    /// 从一批批注构建索引。
    pub fn from_annotations(annotations: &[Annotation]) -> Self {
        let mut index = Self::new();
        for annotation in annotations {
            index.insert(annotation);
        }
        index
    }

    /// 索引中的批注数量。
    pub fn len(&self) -> usize {
        self.locations.len()
    }

    /// 索引是否为空。
    pub fn is_empty(&self) -> bool {
        self.locations.is_empty()
    }

    /// 清空索引。
    pub fn clear(&mut self) {
        self.files.clear();
        self.globals.clear();
        self.locations.clear();
    }

    /// 按批注 ID 查询条目。
    pub fn get(&self, annotation_id: AnnotationId) -> Option<&IndexedAnnotation> {
        let (version_id, file) = self.locations.get(&annotation_id)?;
        match file {
            Some(file) => self
                .files
                .get(version_id)?
                .get(file)?
                .iter()
                .find(|entry| entry.annotation_id == annotation_id),
            None => self
                .globals
                .iter()
                .find(|entry| entry.annotation_id == annotation_id),
        }
    }

    /// 索引中是否包含该批注。
    pub fn contains(&self, annotation_id: AnnotationId) -> bool {
        self.locations.contains_key(&annotation_id)
    }

    /// 插入或替换一条批注；返回被替换的旧条目（若有）。
    pub fn insert(&mut self, annotation: &Annotation) -> Option<IndexedAnnotation> {
        self.insert_indexed(IndexedAnnotation::from_annotation(annotation))
    }

    /// 直接插入或替换一个索引条目（以 `annotation_id` 去重）；返回被替换的旧条目（若有）。
    pub fn insert_indexed(&mut self, entry: IndexedAnnotation) -> Option<IndexedAnnotation> {
        let annotation_id = entry.annotation_id;
        let version_id = entry.version_id;
        let previous = self.remove(annotation_id);
        let location = match entry.file() {
            Some(file) => {
                let file = file.to_owned();
                let bucket = self
                    .files
                    .entry(version_id)
                    .or_default()
                    .entry(file.clone())
                    .or_default();
                bucket.push(entry);
                bucket.sort_by_key(bucket_order);
                Some(file)
            }
            None => {
                self.globals.push(entry);
                self.globals.sort_by_key(|item| item.annotation_id);
                None
            }
        };
        self.locations.insert(annotation_id, (version_id, location));
        previous
    }

    /// 移除一条批注并返回旧条目；不存在时返回 `None`。
    pub fn remove(&mut self, annotation_id: AnnotationId) -> Option<IndexedAnnotation> {
        let (version_id, file) = self.locations.remove(&annotation_id)?;
        match file {
            Some(file) => self.remove_from_file(version_id, &file, annotation_id),
            None => {
                let position = self
                    .globals
                    .iter()
                    .position(|entry| entry.annotation_id == annotation_id)?;
                Some(self.globals.remove(position))
            }
        }
    }

    fn remove_from_file(
        &mut self,
        version_id: VersionId,
        file: &str,
        annotation_id: AnnotationId,
    ) -> Option<IndexedAnnotation> {
        let versions = self.files.get_mut(&version_id)?;
        let bucket = versions.get_mut(file)?;
        let position = bucket
            .iter()
            .position(|entry| entry.annotation_id == annotation_id)?;
        let removed = bucket.remove(position);
        if bucket.is_empty() {
            versions.remove(file);
            if versions.is_empty() {
                self.files.remove(&version_id);
            }
        }
        Some(removed)
    }

    /// 某个（版本，文件）桶内全部条目：锚点批注按行号升序，其后是文件级批注。
    pub fn query_file(&self, version_id: VersionId, file: &str) -> Vec<&IndexedAnnotation> {
        self.files
            .get(&version_id)
            .and_then(|versions| versions.get(file))
            .map(|bucket| bucket.iter().collect())
            .unwrap_or_default()
    }

    /// 某个（版本，文件）内所有文件级（无锚点）批注。
    pub fn file_level(&self, version_id: VersionId, file: &str) -> Vec<&IndexedAnnotation> {
        self.query_file(version_id, file)
            .into_iter()
            .filter(|entry| entry.anchor().is_none())
            .collect()
    }

    /// 覆盖指定行的行锚点批注（不含文件级 / 全局批注）；按起始行升序。
    pub fn query_line(
        &self,
        version_id: VersionId,
        file: &str,
        line: u32,
    ) -> Vec<&IndexedAnnotation> {
        self.query_file(version_id, file)
            .into_iter()
            .filter(|entry| entry.covers_line(line))
            .collect()
    }

    /// 与给定行范围重叠的行锚点批注（含端点重合）；按起始行升序。
    pub fn query_range(
        &self,
        version_id: VersionId,
        file: &str,
        range: LineRange,
    ) -> Vec<&IndexedAnnotation> {
        if !range.is_valid() {
            return Vec::new();
        }
        self.query_file(version_id, file)
            .into_iter()
            .filter(|entry| entry.overlaps(range))
            .collect()
    }

    /// 与指定批注锚点范围重叠的其他行锚点批注（不含自身）。
    ///
    /// 未知批注、文件级 / 全局批注或非法锚点返回空列表。
    pub fn overlapping(&self, annotation_id: AnnotationId) -> Vec<&IndexedAnnotation> {
        let Some(entry) = self.get(annotation_id) else {
            return Vec::new();
        };
        let Some(range) = entry.line_range() else {
            return Vec::new();
        };
        let Some(file) = entry.file() else {
            return Vec::new();
        };
        self.query_range(entry.version_id, file, range)
            .into_iter()
            .filter(|other| other.annotation_id != annotation_id)
            .collect()
    }

    /// 生成某个（版本，文件）的 gutter 标记：重叠的行锚点批注合并为一个标记。
    pub fn gutter_markers(&self, version_id: VersionId, file: &str) -> Vec<GutterMarker> {
        let mut markers: Vec<GutterMarker> = Vec::new();
        for entry in self.query_file(version_id, file) {
            let Some(range) = entry.line_range() else {
                continue;
            };
            let stale = usize::from(entry.stale);
            let resolved = usize::from(entry.is_resolved());
            match markers.last_mut() {
                Some(marker) if range.start_line <= marker.end_line => {
                    marker.end_line = marker.end_line.max(range.end_line);
                    marker.annotation_ids.push(entry.annotation_id);
                    marker.stale_count += stale;
                    marker.resolved_count += resolved;
                }
                _ => markers.push(GutterMarker {
                    start_line: range.start_line,
                    end_line: range.end_line,
                    annotation_ids: vec![entry.annotation_id],
                    stale_count: stale,
                    resolved_count: resolved,
                }),
            }
        }
        markers
    }

    /// 某个版本下所有有批注的文件路径（字典序）。
    pub fn files(&self, version_id: VersionId) -> Vec<&str> {
        let Some(versions) = self.files.get(&version_id) else {
            return Vec::new();
        };
        let mut files: Vec<&str> = versions.keys().map(String::as_str).collect();
        files.sort_unstable();
        files
    }

    /// 某个版本的全局批注（按批注 ID 排序）。
    pub fn globals(&self, version_id: VersionId) -> Vec<&IndexedAnnotation> {
        self.globals
            .iter()
            .filter(|entry| entry.version_id == version_id)
            .collect()
    }
}
