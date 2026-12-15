//! 多条批注之间的关系检测（spec §7.3；docs/AI-REVIEW-POLICY.md 第 10 节）。
//!
//! 检测结果只是**建议**（带原因说明），绝不合并、修改或删除批注；最终由人工决定。
//!
//! 规则（仅比较同一版本内、同一文件／同为全局的批注对；锚点批注之间必须行范围重叠）：
//!
//! 1. **冲突**（[`RelationKind::Conflict`]）：两条批注正文出现相对立的修改指令。使用下方
//!    [`OPPOSING_DIRECTIVE_PAIRS`] 关键词表，并识别关键词前的否定（例如“不要删除”视为“保留”）。
//!    冲突优先级最高；
//! 2. **重复**（[`RelationKind::Duplicate`]）：正文相似度（[`rw_annotation::text_similarity`]）
//!    达到 [`DUPLICATE_SIMILARITY_THRESHOLD`]（0.6）；
//! 3. **依赖**（[`RelationKind::Dependency`]）：两条行锚点中一条范围严格包含另一条（且不相等），
//!    `source_id` 为范围较大（包含方）的批注，`target_id` 为被包含的批注；
//! 4. **目标相同**（[`RelationKind::SameTarget`]）：范围重叠（或同一文件级 / 全局批注）且不满足上述
//!    任何一类。
//!
//! 文件级批注与行锚点批注之间、不同文件之间、不同版本之间不产生关系。

use std::fmt;

use rw_annotation::{LineRange, text_similarity};
use rw_core::{Annotation, AnnotationId, AnnotationTarget};
use serde::{Deserialize, Serialize};

/// 判定为“重复批注”的正文相似度阈值（`0.0..=1.0`，使用 [`rw_annotation::text_similarity`]）。
pub const DUPLICATE_SIMILARITY_THRESHOLD: f64 = 0.6;

/// 相互对立的修改指令关键词表（中文按子串匹配，英文按单词边界匹配；否定词会翻转语义）。
pub const OPPOSING_DIRECTIVE_PAIRS: &[(&str, &str)] = &[
    ("同步", "异步"),
    ("删除", "保留"),
    ("添加", "移除"),
    ("增加", "减少"),
    ("启用", "禁用"),
    ("允许", "禁止"),
    ("开启", "关闭"),
    ("sync", "async"),
    ("remove", "keep"),
    ("delete", "keep"),
    ("add", "remove"),
    ("enable", "disable"),
    ("allow", "forbid"),
];

/// 英文指令词可接受的词形后缀（避免把 `add` 匹配到 `address`，同时接受 `removed` / `adding`）。
const ASCII_INFLECTIONS: &[&str] = &["s", "es", "ed", "d", "ing", "ion", "ions"];

/// 关键词前的否定标记（中英文）。
const DIRECTIVE_NEGATIONS: &[&str] = &[
    "不要",
    "不能",
    "禁止",
    "避免",
    "无需",
    "不必",
    "不应",
    "不需要",
    "不",
    "勿",
    "don't",
    "do not",
    "never",
    "not ",
    "no ",
    "without",
    "avoid",
];

/// 批注间关系的建议类型（spec §7.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    /// 重复批注：同文件范围重叠且正文高度相似。
    Duplicate,
    /// 相互冲突：范围重叠且修改指令对立。
    Conflict,
    /// 修改目标相同：范围重叠但正文不同、无直接冲突。
    SameTarget,
    /// 依赖 / 包含：一条批注的行范围严格包含另一条。
    Dependency,
}

impl RelationKind {
    /// 稳定的 snake_case 标识（与协议 `relations[].relation` 的 `depends_on` 对齐）。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::Conflict => "conflict",
            Self::SameTarget => "same_target",
            Self::Dependency => "depends_on",
        }
    }
}

impl fmt::Display for RelationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 两条批注之间的一条关系建议（不修改任何批注）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnnotationRelation {
    /// 关系类型。
    pub kind: RelationKind,
    /// 关系发起方：依赖关系中为范围较大（包含方）的批注，其余为输入顺序中较早的批注。
    pub source_id: AnnotationId,
    /// 关系关联方。
    pub target_id: AnnotationId,
    /// 中文原因说明（供 UI 与 Prompt 展示）。
    pub reason: String,
    /// 文本相似度（仅 `Duplicate` / `Conflict` 等计算了相似度时给出）。
    #[serde(default)]
    pub similarity: Option<f64>,
    /// 触发冲突的关键词对（如 `"同步/异步"`），仅 `Conflict` 非空。
    #[serde(default)]
    pub conflicting_terms: Vec<String>,
}

/// 返回批注的合法行范围（无锚点、文件级、全局或锚点范围非法时为 `None`）。
pub fn annotation_line_range(annotation: &Annotation) -> Option<LineRange> {
    let anchor = annotation.target().anchor()?;
    if !anchor.is_range_valid() {
        return None;
    }
    Some(LineRange::new(anchor.start_line, anchor.end_line))
}

/// 检测一批批注之间的全部关系建议（按输入顺序处理两两组合，结果确定）。
pub fn detect_relations(annotations: &[Annotation]) -> Vec<AnnotationRelation> {
    let mut relations = Vec::new();
    for (i, left) in annotations.iter().enumerate() {
        for right in annotations.iter().skip(i + 1) {
            if let Some(relation) = classify_pair(left, right) {
                relations.push(relation);
            }
        }
    }
    relations
}

/// 检测与指定批注相关的关系建议（等价于 [`detect_relations`] 后过滤出涉及该批注的条目）。
///
/// 若 `annotation_id` 不在 `annotations` 中，返回空列表。
pub fn detect_relations_for(
    annotation_id: AnnotationId,
    annotations: &[Annotation],
) -> Vec<AnnotationRelation> {
    detect_relations(annotations)
        .into_iter()
        .filter(|relation| {
            relation.source_id == annotation_id || relation.target_id == annotation_id
        })
        .collect()
}

/// 返回两条文本之间所有相对立的指令关键词对（如 `"同步/异步"`）。
///
/// 采用 [`OPPOSING_DIRECTIVE_PAIRS`] 表与否定翻转（“不要删除”视为“保留”）；只命中同侧或
/// 同时出现两侧词（含义不明确）时不报告冲突。
pub fn conflicting_directive_pairs(a: &str, b: &str) -> Vec<String> {
    let mut found = Vec::new();
    for pair in OPPOSING_DIRECTIVE_PAIRS {
        let side_a = directive_side(a, pair.0, pair.1);
        let side_b = directive_side(b, pair.0, pair.1);
        if let (Some(left), Some(right)) = (side_a, side_b)
            && left != right
        {
            found.push(format!("{}/{}", pair.0, pair.1));
        }
    }
    found
}

/// 某条文本在给定关键词对上的明确立场（0 = 左词，1 = 右词）；无命中或两侧同时出现返回 `None`。
fn directive_side(text: &str, left: &str, right: &str) -> Option<u8> {
    let mask = directive_mask(text, left, right);
    match mask {
        1 => Some(0),
        2 => Some(1),
        _ => None,
    }
}

fn directive_mask(text: &str, left: &str, right: &str) -> u8 {
    let mut mask = 0_u8;
    for (index, term) in [left, right].iter().enumerate() {
        let (positive, negated) = term_occurrences(text, term);
        let own = 1_u8 << index;
        let opposite = 1_u8 << (1 - index);
        if positive {
            mask |= own;
        }
        if negated {
            mask |= opposite;
        }
    }
    mask
}

/// 返回（非否定出现，否定出现）。关键词前窗口内的否定标记会翻转语义。
fn term_occurrences(text: &str, term: &str) -> (bool, bool) {
    let lower = text.to_lowercase();
    let mut positive = false;
    let mut negated = false;
    if term.is_ascii() {
        let term_lower = term.to_lowercase();
        for (index, _) in lower.match_indices(&term_lower) {
            if !has_ascii_boundaries(&lower, index, term_lower.len()) {
                continue;
            }
            mark_occurrence(&lower, index, &mut positive, &mut negated);
        }
    } else {
        for (index, _) in lower.match_indices(term) {
            mark_occurrence(&lower, index, &mut positive, &mut negated);
        }
    }
    (positive, negated)
}

fn mark_occurrence(lower: &str, index: usize, positive: &mut bool, negated: &mut bool) {
    if lookbehind_negated(lower, index) {
        *negated = true;
    } else {
        *positive = true;
    }
}

fn lookbehind_negated(lower: &str, byte_index: usize) -> bool {
    let window: String = lower[..byte_index]
        .chars()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    DIRECTIVE_NEGATIONS
        .iter()
        .any(|negation| window.contains(negation))
}

fn has_ascii_boundaries(lower: &str, start: usize, len: usize) -> bool {
    let before = lower[..start].chars().next_back();
    if before.is_some_and(is_ascii_word) {
        return false;
    }
    let rest = &lower[start + len..];
    let Some(first) = rest.chars().next() else {
        return true;
    };
    if !is_ascii_word(first) {
        return true;
    }
    ASCII_INFLECTIONS.iter().any(|suffix| {
        rest.strip_prefix(suffix)
            .is_some_and(|after| after.chars().next().is_none_or(|ch| !is_ascii_word(ch)))
    })
}

fn is_ascii_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn targets_pair(left: &Annotation, right: &Annotation) -> bool {
    if left.version_id() != right.version_id() {
        return false;
    }
    match (left.target(), right.target()) {
        (AnnotationTarget::Global, AnnotationTarget::Global) => true,
        _ => match (left.target().file(), right.target().file()) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        },
    }
}

fn describe_location(annotation: &Annotation) -> String {
    match (
        annotation.target().file(),
        annotation_line_range(annotation),
    ) {
        (Some(file), Some(range)) => format!("{file}:{range}"),
        (Some(file), None) => format!("{file}（文件级）"),
        (None, _) => "(全局)".to_owned(),
    }
}

fn classify_pair(left: &Annotation, right: &Annotation) -> Option<AnnotationRelation> {
    if !targets_pair(left, right) {
        return None;
    }
    let left_range = annotation_line_range(left);
    let right_range = annotation_line_range(right);
    match (left.target(), right.target()) {
        (AnnotationTarget::Global, AnnotationTarget::Global) => {}
        (target_l, target_r) => {
            let anchored_l = target_l.anchor().is_some();
            let anchored_r = target_r.anchor().is_some();
            if anchored_l != anchored_r {
                return None;
            }
            if anchored_l {
                let (range_l, range_r) = (left_range?, right_range?);
                if !range_l.overlaps(&range_r) {
                    return None;
                }
            }
        }
    }
    let conflicts = conflicting_directive_pairs(left.body(), right.body());
    let similarity = text_similarity(left.body(), right.body());
    if !conflicts.is_empty() {
        return Some(AnnotationRelation {
            kind: RelationKind::Conflict,
            source_id: left.id(),
            target_id: right.id(),
            reason: format!(
                "两条批注的修改指令冲突（{}），位置：{} 与 {}",
                conflicts.join("、"),
                describe_location(left),
                describe_location(right)
            ),
            similarity: Some(similarity),
            conflicting_terms: conflicts,
        });
    }
    if similarity >= DUPLICATE_SIMILARITY_THRESHOLD {
        return Some(AnnotationRelation {
            kind: RelationKind::Duplicate,
            source_id: left.id(),
            target_id: right.id(),
            reason: format!(
                "两条批注正文高度相似（相似度 {similarity:.2}）且范围重叠，可能表达相同诉求；仅为建议，不自动合并",
            ),
            similarity: Some(similarity),
            conflicting_terms: Vec::new(),
        });
    }
    if let (Some(range_l), Some(range_r)) = (left_range, right_range) {
        let left_contains = range_l != range_r && contains_range(range_l, range_r);
        let right_contains = range_l != range_r && contains_range(range_r, range_l);
        if left_contains || right_contains {
            let (source, target, outer, inner) = if left_contains {
                (left, right, range_l, range_r)
            } else {
                (right, left, range_r, range_l)
            };
            return Some(AnnotationRelation {
                kind: RelationKind::Dependency,
                source_id: source.id(),
                target_id: target.id(),
                reason: format!(
                    "批注 {} 的范围 {outer} 严格包含批注 {} 的范围 {inner}，修改包含方可能影响被包含方",
                    describe_location(source),
                    describe_location(target)
                ),
                similarity: Some(similarity),
                conflicting_terms: Vec::new(),
            });
        }
    }
    Some(AnnotationRelation {
        kind: RelationKind::SameTarget,
        source_id: left.id(),
        target_id: right.id(),
        reason: format!(
            "两条批注指向同一修改目标（{} 与 {}），但诉求不同，建议人工确认如何协同处理",
            describe_location(left),
            describe_location(right)
        ),
        similarity: Some(similarity),
        conflicting_terms: Vec::new(),
    })
}

fn contains_range(outer: LineRange, inner: LineRange) -> bool {
    outer.start_line <= inner.start_line && inner.end_line <= outer.end_line
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_annotation::create_anchor;
    use rw_core::{Actor, AnchorSide, AnnotationTarget, SessionId, Timestamp};

    fn make_annotation(
        version_id: rw_core::VersionId,
        file: &str,
        start: u32,
        end: u32,
        body: &str,
    ) -> Annotation {
        let lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        let anchor = create_anchor(
            &lines,
            AnchorSide::Version,
            start,
            end,
            version_id,
            file,
            "sha256:test",
        );
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::Range { anchor },
            body,
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation")
    }

    fn file_annotation(version_id: rw_core::VersionId, file: &str, body: &str) -> Annotation {
        Annotation::new(
            SessionId::new(),
            version_id,
            AnnotationTarget::File {
                file: file.to_owned(),
            },
            body,
            &Actor::human("reviewer"),
            Timestamp::from_unix_millis(1_000),
        )
        .expect("annotation")
    }

    #[test]
    fn detects_duplicate_similar_text_on_overlapping_range() {
        let version = rw_core::VersionId::new();
        let a = make_annotation(
            version,
            "src/network.rs",
            10,
            12,
            "这里应该改为同步调用，简化结果处理。",
        );
        let b = make_annotation(
            version,
            "src/network.rs",
            11,
            13,
            "这里应该改为同步调用，简化结果处理逻辑。",
        );
        let relations = detect_relations(&[a.clone(), b.clone()]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::Duplicate);
        assert_eq!(relations[0].source_id, a.id());
        assert_eq!(relations[0].target_id, b.id());
        assert!(relations[0].similarity.is_some_and(|value| value >= 0.6));
    }

    #[test]
    fn detects_conflict_from_opposing_directives() {
        let version = rw_core::VersionId::new();
        let a = make_annotation(version, "src/network.rs", 10, 12, "这里应该改为同步调用。");
        let b = make_annotation(version, "src/network.rs", 10, 12, "这里应该保留异步调用。");
        let relations = detect_relations(&[a, b]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::Conflict);
        assert!(
            relations[0]
                .conflicting_terms
                .iter()
                .any(|t| t == "同步/异步")
        );

        let c = make_annotation(version, "src/cache.rs", 1, 2, "删除这个锁，避免开销。");
        let d = make_annotation(
            version,
            "src/cache.rs",
            2,
            3,
            "不要删除这个锁，它保护共享状态。",
        );
        let relations = detect_relations(&[c, d]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::Conflict);
        assert!(
            relations[0]
                .conflicting_terms
                .iter()
                .any(|t| t == "删除/保留")
        );

        let e = make_annotation(
            version,
            "src/cache.rs",
            1,
            2,
            "Remove the lock to avoid overhead.",
        );
        let f = make_annotation(
            version,
            "src/cache.rs",
            1,
            2,
            "Please keep the lock; it protects shared state.",
        );
        let relations = detect_relations(&[e, f]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::Conflict);
        assert!(
            relations[0]
                .conflicting_terms
                .iter()
                .any(|t| t == "remove/keep")
        );
    }

    #[test]
    fn ascii_keywords_do_not_match_inside_other_words() {
        assert!(!conflicting_directive_pairs("use async here", "make it sync").is_empty());
        // `sync` must not match inside `async`
        assert!(conflicting_directive_pairs("use async here", "use async there").is_empty());
        // `add` must not match inside `address`
        assert!(conflicting_directive_pairs("fix the address field", "remove it").is_empty());
    }

    #[test]
    fn detects_same_target_and_dependency() {
        let version = rw_core::VersionId::new();
        let a = make_annotation(version, "src/lib.rs", 5, 5, "提取这个常量。");
        let b = make_annotation(version, "src/lib.rs", 5, 5, "为这一行补充边界检查。");
        let relations = detect_relations(&[a.clone(), b.clone()]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::SameTarget);

        let outer = make_annotation(version, "src/lib.rs", 3, 12, "重构整个函数。");
        let inner = make_annotation(version, "src/lib.rs", 5, 6, "变量名拼写错误。");
        let relations = detect_relations(&[outer.clone(), inner.clone()]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::Dependency);
        assert_eq!(relations[0].source_id, outer.id());
        assert_eq!(relations[0].target_id, inner.id());
    }

    #[test]
    fn ignores_disjoint_files_versions_and_mixed_levels() {
        let version = rw_core::VersionId::new();
        let other_version = rw_core::VersionId::new();
        let a = make_annotation(version, "src/a.rs", 1, 3, "删除这段代码。");
        let disjoint = make_annotation(version, "src/a.rs", 8, 9, "删除这段代码。");
        let other_file = make_annotation(version, "src/b.rs", 1, 3, "删除这段代码。");
        let other_ver = make_annotation(other_version, "src/a.rs", 1, 3, "保留这段代码。");
        let file_level = file_annotation(version, "src/a.rs", "整个文件需要拆分。");
        let relations = detect_relations(&[a.clone(), disjoint, other_file, other_ver, file_level]);
        assert!(relations.is_empty());
    }

    #[test]
    fn relations_for_filters_by_annotation() {
        let version = rw_core::VersionId::new();
        let a = make_annotation(version, "src/x.rs", 1, 2, "删除这个锁。");
        let b = make_annotation(version, "src/x.rs", 1, 2, "保留这个锁。");
        let c = make_annotation(version, "src/y.rs", 1, 2, "调整格式。");
        let relations = detect_relations_for(b.id(), &[a.clone(), b.clone(), c.clone()]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].kind, RelationKind::Conflict);
        assert!(detect_relations_for(c.id(), &[a, b, c]).is_empty());
    }
}
