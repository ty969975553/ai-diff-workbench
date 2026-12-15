//! Hunk 人工决策状态机（接受 / 拒绝 / 未决）与撤销 / 重做。
//!
//! 决策只按稳定 Hunk ID（`rw_diff_engine::hunk_fingerprint` 生成）记录，与行号无关；
//! 这些是**审查决策**，不会写入磁盘（Apply 属于后续阶段，spec §3.2 第 13–14 项）。

use std::collections::BTreeMap;

/// 单个 hunk 的人工审查决策。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HunkDecision {
    /// 尚未决定。
    #[default]
    Undecided,
    /// 接受该 hunk 的修改。
    Accepted,
    /// 拒绝该 hunk 的修改。
    Rejected,
}

impl HunkDecision {
    /// 是否已有决定（非 `Undecided`）。
    pub fn is_decided(self) -> bool {
        self != HunkDecision::Undecided
    }
}

/// 一次 hunk 决策变更的结果，用于事件通知与撤销 / 重做返回值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HunkDecisionChange {
    /// 被修改的 hunk 稳定 ID。
    pub hunk_id: String,
    /// 变更后该 hunk 的决策状态。
    pub decision: HunkDecision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DecisionEntry {
    hunk_id: String,
    before: HunkDecision,
    after: HunkDecision,
}

/// 以稳定 hunk ID 为键的决策集合，内置线性撤销 / 重做栈。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HunkDecisionSet {
    decisions: BTreeMap<String, HunkDecision>,
    undo_stack: Vec<DecisionEntry>,
    redo_stack: Vec<DecisionEntry>,
}

impl HunkDecisionSet {
    /// 创建空集合。
    pub fn new() -> Self {
        Self::default()
    }

    /// 查询某个 hunk 的决策；未记录时返回 [`HunkDecision::Undecided`]。
    pub fn decision(&self, hunk_id: &str) -> HunkDecision {
        self.decisions
            .get(hunk_id)
            .copied()
            .unwrap_or(HunkDecision::Undecided)
    }

    /// 设置某个 hunk 的决策；状态确实变化时记录撤销项并清空重做栈。
    ///
    /// 返回 `None` 表示决策未发生变化（不产生历史项）。
    pub fn set(&mut self, hunk_id: &str, decision: HunkDecision) -> Option<HunkDecisionChange> {
        let before = self.decision(hunk_id);
        if before == decision {
            return None;
        }
        self.undo_stack.push(DecisionEntry {
            hunk_id: hunk_id.to_string(),
            before,
            after: decision,
        });
        self.redo_stack.clear();
        self.apply(hunk_id, decision);
        Some(HunkDecisionChange {
            hunk_id: hunk_id.to_string(),
            decision,
        })
    }

    /// 接受某个 hunk；返回变更结果（无变化时为 `None`）。
    pub fn accept(&mut self, hunk_id: &str) -> Option<HunkDecisionChange> {
        self.set(hunk_id, HunkDecision::Accepted)
    }

    /// 拒绝某个 hunk；返回变更结果（无变化时为 `None`）。
    pub fn reject(&mut self, hunk_id: &str) -> Option<HunkDecisionChange> {
        self.set(hunk_id, HunkDecision::Rejected)
    }

    /// 撤销最近一次决策；返回被撤销到的决策状态。
    pub fn undo(&mut self) -> Option<HunkDecisionChange> {
        let entry = self.undo_stack.pop()?;
        self.apply(&entry.hunk_id, entry.before);
        let change = HunkDecisionChange {
            hunk_id: entry.hunk_id.clone(),
            decision: entry.before,
        };
        self.redo_stack.push(entry);
        Some(change)
    }

    /// 重做最近一次被撤销的决策；返回重做后的决策状态。
    pub fn redo(&mut self) -> Option<HunkDecisionChange> {
        let entry = self.redo_stack.pop()?;
        self.apply(&entry.hunk_id, entry.after);
        let change = HunkDecisionChange {
            hunk_id: entry.hunk_id.clone(),
            decision: entry.after,
        };
        self.undo_stack.push(entry);
        Some(change)
    }

    /// 是否可以撤销。
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// 是否可以重做。
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// 清空全部决策与撤销 / 重做历史。
    pub fn clear(&mut self) {
        self.decisions.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    /// 已决定的 hunk 数量（接受 + 拒绝）。
    pub fn decided_count(&self) -> usize {
        self.decisions.len()
    }

    /// 已接受的 hunk 数量。
    pub fn accepted_count(&self) -> usize {
        self.count(HunkDecision::Accepted)
    }

    /// 已拒绝的 hunk 数量。
    pub fn rejected_count(&self) -> usize {
        self.count(HunkDecision::Rejected)
    }

    /// 遍历所有已决定的 `(hunk_id, decision)`（按 ID 字典序）。
    pub fn iter(&self) -> impl Iterator<Item = (&str, HunkDecision)> {
        self.decisions.iter().map(|(id, d)| (id.as_str(), *d))
    }

    /// 仅保留满足 `keep` 的 hunk 决策，并丢弃涉及被移除 hunk 的撤销 / 重做历史。
    ///
    /// 用于切换版本 / 重算 Diff 后清理当前 Diff 中不存在的 Hunk 决策，防止过期决策
    /// 被渲染或进入 Apply 范围。返回被移除的 `(hunk_id, 原决策)`（按 ID 字典序）。
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) -> Vec<(String, HunkDecision)> {
        let removed: Vec<(String, HunkDecision)> = self
            .decisions
            .iter()
            .filter(|(id, _)| !keep(id.as_str()))
            .map(|(id, decision)| (id.clone(), *decision))
            .collect();
        for (id, _) in &removed {
            self.decisions.remove(id);
        }
        self.undo_stack.retain(|entry| keep(&entry.hunk_id));
        self.redo_stack.retain(|entry| keep(&entry.hunk_id));
        removed
    }

    /// 以给定决策列表覆盖当前集合（清空撤销 / 重做历史）。
    ///
    /// `Undecided` 或重复 ID 会被忽略；用于从按作用域保存的决策恢复。
    pub fn replace_entries(&mut self, entries: &[(String, HunkDecision)]) {
        self.decisions.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        for (hunk_id, decision) in entries {
            if decision.is_decided() {
                self.decisions.insert(hunk_id.clone(), *decision);
            }
        }
    }

    fn count(&self, decision: HunkDecision) -> usize {
        self.decisions.values().filter(|d| **d == decision).count()
    }

    fn apply(&mut self, hunk_id: &str, decision: HunkDecision) {
        if decision == HunkDecision::Undecided {
            self.decisions.remove(hunk_id);
        } else {
            self.decisions.insert(hunk_id.to_string(), decision);
        }
    }
}

/// 按调用方提供的作用域键隔离的 hunk 决策存储。
///
/// 作用域键应包含对比标识、版本 ID 与文件路径（例如 `comparison:Original<->B|version:B|path:src/lib.rs`），
/// 使同一路径在不同版本 / 对比下的决策互不泄漏（spec §3.2 第 13–14 项、§11、§20.8）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedHunkDecisionStore {
    scopes: BTreeMap<String, HunkDecisionSet>,
}

impl ScopedHunkDecisionStore {
    /// 创建空存储。
    pub fn new() -> Self {
        Self::default()
    }

    /// 查询某作用域下某个 hunk 的决策；未记录时返回 [`HunkDecision::Undecided`]。
    pub fn decision(&self, scope: &str, hunk_id: &str) -> HunkDecision {
        self.scopes
            .get(scope)
            .map_or(HunkDecision::Undecided, |set| set.decision(hunk_id))
    }

    /// 设置某作用域下某个 hunk 的决策；状态确实变化时返回变更结果。
    pub fn set(
        &mut self,
        scope: &str,
        hunk_id: &str,
        decision: HunkDecision,
    ) -> Option<HunkDecisionChange> {
        self.scopes
            .entry(scope.to_string())
            .or_default()
            .set(hunk_id, decision)
    }

    /// 接受某作用域下某个 hunk；无变化时返回 `None`。
    pub fn accept(&mut self, scope: &str, hunk_id: &str) -> Option<HunkDecisionChange> {
        self.set(scope, hunk_id, HunkDecision::Accepted)
    }

    /// 拒绝某作用域下某个 hunk；无变化时返回 `None`。
    pub fn reject(&mut self, scope: &str, hunk_id: &str) -> Option<HunkDecisionChange> {
        self.set(scope, hunk_id, HunkDecision::Rejected)
    }

    /// 某作用域的完整决策集合（未记录时为 `None`）。
    pub fn decisions(&self, scope: &str) -> Option<&HunkDecisionSet> {
        self.scopes.get(scope)
    }

    /// 某作用域的已决定条目副本（按 hunk ID 字典序）；未记录时为空。
    pub fn entries(&self, scope: &str) -> Vec<(String, HunkDecision)> {
        self.scopes.get(scope).map_or_else(Vec::new, |set| {
            set.iter()
                .map(|(id, decision)| (id.to_string(), decision))
                .collect()
        })
    }

    /// 用给定条目覆盖某作用域的决策（清空该作用域的撤销 / 重做历史）。
    pub fn replace_scope(&mut self, scope: &str, entries: &[(String, HunkDecision)]) {
        if entries.iter().all(|(_, decision)| !decision.is_decided()) {
            self.scopes.remove(scope);
            return;
        }
        self.scopes
            .entry(scope.to_string())
            .or_default()
            .replace_entries(entries);
    }

    /// 移除某作用域的全部决策。
    pub fn remove_scope(&mut self, scope: &str) -> Option<HunkDecisionSet> {
        self.scopes.remove(scope)
    }

    /// 清空全部作用域的决策。
    pub fn clear(&mut self) {
        self.scopes.clear();
    }

    /// 已记录的作用域数量。
    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_and_query_decisions() {
        let mut set = HunkDecisionSet::new();
        assert_eq!(set.decision("a"), HunkDecision::Undecided);
        assert!(!set.decision("a").is_decided());
        let change = set.accept("a").expect("accepted");
        assert_eq!(change.hunk_id, "a");
        assert_eq!(change.decision, HunkDecision::Accepted);
        assert_eq!(set.accepted_count(), 1);
        // 相同决策为无操作
        assert!(set.set("a", HunkDecision::Accepted).is_none());
        let change = set.reject("a").expect("rejected");
        assert_eq!(change.decision, HunkDecision::Rejected);
        assert_eq!(set.rejected_count(), 1);
        assert_eq!(set.accepted_count(), 0);
        assert_eq!(set.decided_count(), 1);
    }

    #[test]
    fn undo_and_redo_restore_previous_state() {
        let mut set = HunkDecisionSet::new();
        set.accept("a").expect("accept a");
        set.reject("b").expect("reject b");
        set.accept("b").expect("accept b");

        let undone = set.undo().expect("undo accept b");
        assert_eq!(undone.hunk_id, "b");
        assert_eq!(undone.decision, HunkDecision::Rejected);

        let undone = set.undo().expect("undo reject b");
        assert_eq!(undone.decision, HunkDecision::Undecided);
        assert_eq!(set.decision("b"), HunkDecision::Undecided);

        let undone = set.undo().expect("undo accept a");
        assert_eq!(undone.decision, HunkDecision::Undecided);
        assert!(!set.can_undo());
        assert!(set.can_redo());

        let redone = set.redo().expect("redo apply a");
        assert_eq!(redone.hunk_id, "a");
        assert_eq!(redone.decision, HunkDecision::Accepted);
        assert_eq!(set.decision("a"), HunkDecision::Accepted);

        // 新的决策会清空重做栈
        set.reject("c").expect("reject c");
        assert!(!set.can_redo());
        assert!(set.redo().is_none());
    }

    #[test]
    fn clear_resets_everything() {
        let mut set = HunkDecisionSet::new();
        set.accept("a").expect("accept");
        set.clear();
        assert_eq!(set.decision("a"), HunkDecision::Undecided);
        assert!(!set.can_undo());
        assert!(!set.can_redo());
        assert_eq!(set.decided_count(), 0);
    }

    #[test]
    fn retain_drops_absent_hunks_and_their_history() {
        let mut set = HunkDecisionSet::new();
        set.accept("keep").expect("accept keep");
        set.accept("gone").expect("accept gone");
        let removed = set.retain(|id| id == "keep");
        assert_eq!(removed, vec![("gone".to_string(), HunkDecision::Accepted)]);
        assert_eq!(set.decision("gone"), HunkDecision::Undecided);
        assert_eq!(set.decision("keep"), HunkDecision::Accepted);
        // 撤销历史中涉及已移除 hunk 的项也被丢弃
        assert_eq!(set.undo().map(|change| change.hunk_id), Some("keep".into()));
        assert!(!set.can_undo());
    }

    #[test]
    fn rq_03_scoped_store_isolates_versions_and_comparisons() {
        let scope_a = "comparison:Original<->A|version:A|path:src/lib.rs";
        let scope_b = "comparison:Original<->B|version:B|path:src/lib.rs";
        let scope_other_path = "comparison:Original<->A|version:A|path:src/other.rs";
        let mut store = ScopedHunkDecisionStore::new();
        store.accept(scope_a, "hunk-same").expect("accept in A");
        store.reject(scope_b, "hunk-same").expect("reject in B");
        assert_eq!(store.decision(scope_a, "hunk-same"), HunkDecision::Accepted);
        assert_eq!(store.decision(scope_b, "hunk-same"), HunkDecision::Rejected);
        assert_eq!(
            store.decision(scope_other_path, "hunk-same"),
            HunkDecision::Undecided
        );
        assert!(store.entries(scope_other_path).is_empty());
        assert_eq!(store.scope_count(), 2);

        store.replace_scope(scope_b, &[]);
        assert!(store.decisions(scope_b).is_none());
        assert_eq!(store.decision(scope_a, "hunk-same"), HunkDecision::Accepted);
        store.remove_scope(scope_a);
        assert_eq!(store.scope_count(), 0);
    }
}
