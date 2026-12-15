//! 会话 / 版本栏与对比选择的 GPUI 无关模型（spec 3.1、4.3、4.4）。
//!
//! - [`VersionInfo`] / [`VersionChip`] / [`VersionModel`]：版本芯片、说明 / 来源副标题与
//!   动作可用性（删除仅限未应用版本、复制 / 编辑说明 / 打开目录 / 回收修改需要选中版本）；
//! - [`ComparisonChoice`] / [`comparison_presets`]：左右对比端选择（Original / HEAD / 暂存区 /
//!   版本 / 当前工作区）与预设（Original↔各版本、上一轮↔当前轮、A↔B、Original↔当前工作区）。
//!
//! 本模块不依赖 GPUI，也不调用服务层，可在普通单元测试中完整验证。

use rw_service::{
    ChangedKind, Side, Version, VersionId, VersionParent, VersionSource, VersionStatus,
};

/// 版本芯片与对比选择使用的版本摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VersionInfo {
    /// 版本标识。
    pub id: VersionId,
    /// 版本标签（`A`、`A2`、`B`…）。
    pub label: String,
    /// 版本说明。
    pub description: String,
    /// 版本来源。
    pub source: VersionSource,
    /// 父级（Original 或另一版本）。
    pub parent: VersionParent,
    /// 版本状态。
    pub status: VersionStatus,
}

impl VersionInfo {
    /// 从领域版本对象提取界面所需字段。
    pub(crate) fn from_version(version: &Version) -> Self {
        Self {
            id: version.id(),
            label: version.label().to_string(),
            description: version.description().to_string(),
            source: version.source().clone(),
            parent: version.parent(),
            status: version.status(),
        }
    }
}

/// 把版本列表转换为界面模型使用的摘要列表（保持服务返回顺序）。
pub(crate) fn version_infos(versions: &[Version]) -> Vec<VersionInfo> {
    versions.iter().map(VersionInfo::from_version).collect()
}

/// 对比栏左右槽位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SideSlot {
    /// 左侧（旧）。
    Left,
    /// 右侧（新）。
    Right,
}

impl SideSlot {
    /// 槽位的中文标签。
    pub(crate) const fn label(self) -> &'static str {
        match self {
            SideSlot::Left => "左",
            SideSlot::Right => "右",
        }
    }
}

/// 对比侧的显示名称（`Original` / `HEAD` / `暂存区` / `版本 A` / `当前工作区`）。
pub(crate) fn side_label(side: Side, infos: &[VersionInfo]) -> String {
    match side {
        Side::Original => "Original".to_string(),
        Side::Head => "HEAD".to_string(),
        Side::Index => "暂存区".to_string(),
        Side::Version(id) => match info_by_id(infos, id) {
            Some(info) => format!("版本 {}", info.label),
            None => {
                let short: String = id.to_string().chars().take(8).collect();
                format!("版本 {short}")
            }
        },
        Side::CurrentWorkspace => "当前工作区".to_string(),
    }
}

/// 可选的对比侧列表（顺序：Original、HEAD、暂存区、各版本、当前工作区）。
pub(crate) fn available_sides(infos: &[VersionInfo]) -> Vec<Side> {
    let mut sides = vec![Side::Original, Side::Head, Side::Index];
    sides.extend(infos.iter().map(|info| Side::Version(info.id)));
    sides.push(Side::CurrentWorkspace);
    sides
}

/// 一个对比预设按钮。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComparisonPreset {
    /// 按钮文本（例如 `Original ↔ A`、`A ↔ B`、`A ↔ A2`、`Original ↔ 当前工作区`）。
    pub label: String,
    /// 左侧对比端。
    pub left: Side,
    /// 右侧对比端。
    pub right: Side,
}

impl ComparisonPreset {
    /// 构造预设。
    fn new(left: Side, right: Side, label: String) -> Self {
        Self { label, left, right }
    }
}

/// 根据当前版本列表生成对比预设。
///
/// 顺序：Original↔每个版本 → 上一轮↔当前轮（`A ↔ A2`）→ 各根版本方案两两对比
/// （`A ↔ B`，取各自最新轮次）→ Original↔当前工作区。
pub(crate) fn comparison_presets(infos: &[VersionInfo]) -> Vec<ComparisonPreset> {
    let mut presets = Vec::new();
    for info in infos {
        presets.push(ComparisonPreset::new(
            Side::Original,
            Side::Version(info.id),
            format!("Original ↔ {}", info.label),
        ));
    }
    for info in infos {
        if let VersionParent::Version { version_id } = info.parent
            && let Some(parent) = info_by_id(infos, version_id)
        {
            presets.push(ComparisonPreset::new(
                Side::Version(parent.id),
                Side::Version(info.id),
                format!("{} ↔ {}", parent.label, info.label),
            ));
        }
    }
    let lineages = root_lineages(infos);
    for (index, first) in lineages.iter().enumerate() {
        for second in lineages.iter().skip(index + 1) {
            presets.push(ComparisonPreset::new(
                Side::Version(first.latest),
                Side::Version(second.latest),
                format!("{} ↔ {}", first.root_label, second.root_label),
            ));
        }
    }
    presets.push(ComparisonPreset::new(
        Side::Original,
        Side::CurrentWorkspace,
        "Original ↔ 当前工作区".to_string(),
    ));
    presets
}

/// 默认对比：有版本时为 Original ↔ 最新版本，否则 Original ↔ 当前工作区。
pub(crate) fn default_comparison(infos: &[VersionInfo]) -> (Side, Side) {
    match infos.last() {
        Some(info) => (Side::Original, Side::Version(info.id)),
        None => (Side::Original, Side::CurrentWorkspace),
    }
}

/// 当前左右对比端选择。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComparisonChoice {
    left: Side,
    right: Side,
}

impl ComparisonChoice {
    /// 由左右对比端构造。
    pub(crate) fn new(left: Side, right: Side) -> Self {
        Self { left, right }
    }

    /// 以默认对比初始化。
    pub(crate) fn default_for(infos: &[VersionInfo]) -> Self {
        let (left, right) = default_comparison(infos);
        Self { left, right }
    }

    /// 左侧对比端。
    pub(crate) fn left(&self) -> Side {
        self.left
    }

    /// 右侧对比端。
    pub(crate) fn right(&self) -> Side {
        self.right
    }

    /// 设置某一侧对比端。
    pub(crate) fn set_side(&mut self, slot: SideSlot, side: Side) {
        match slot {
            SideSlot::Left => self.left = side,
            SideSlot::Right => self.right = side,
        }
    }

    /// 交换左右对比端。
    pub(crate) fn swap(&mut self) {
        std::mem::swap(&mut self.left, &mut self.right);
    }

    /// 按预设设置左右对比端。
    pub(crate) fn apply_preset(&mut self, preset: &ComparisonPreset) {
        self.left = preset.left;
        self.right = preset.right;
    }

    /// 是否与给定左右端一致。
    pub(crate) fn matches(&self, left: Side, right: Side) -> bool {
        self.left == left && self.right == right
    }

    /// 当前对比的显示文本（`Original ↔ 版本 A`）。
    pub(crate) fn label(&self, infos: &[VersionInfo]) -> String {
        format!(
            "{} ↔ {}",
            side_label(self.left, infos),
            side_label(self.right, infos)
        )
    }

    /// 版本被删除 / 列表刷新后修正无效的对比端（回退到默认对比）。
    ///
    /// 返回对比端是否发生变化。
    pub(crate) fn reconcile(&mut self, infos: &[VersionInfo]) -> bool {
        let valid = |side: Side| match side {
            Side::Version(id) => info_by_id(infos, id).is_some(),
            _ => true,
        };
        if valid(self.left) && valid(self.right) {
            return false;
        }
        let (left, right) = default_comparison(infos);
        self.left = left;
        self.right = right;
        true
    }
}

/// 版本芯片的完整显示数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VersionChip {
    /// 版本标识。
    pub id: VersionId,
    /// 版本标签。
    pub label: String,
    /// 版本说明。
    pub description: String,
    /// 来源标签（人工 / Agent 结果 / 复制自版本 A）。
    pub source_label: String,
    /// 副标题（说明 · 来源 · 父版本）。
    pub subtitle: String,
    /// 父版本标签（根版本为 `None`）。
    pub parent_label: Option<String>,
    /// 版本状态。
    pub status: VersionStatus,
    /// 是否已应用到用户工作区。
    pub applied: bool,
    /// 是否允许删除（仅未应用版本）。
    pub deletable: bool,
}

/// 由版本来源生成中文标签。
pub(crate) fn source_label(source: &VersionSource, infos: &[VersionInfo]) -> String {
    match source {
        VersionSource::Human => "人工".to_string(),
        VersionSource::AgentResult { .. } => "Agent 结果".to_string(),
        VersionSource::Copy { from } => match info_by_id(infos, *from) {
            Some(info) => format!("复制自版本 {}", info.label),
            None => "复制版本".to_string(),
        },
    }
}

/// 生成版本芯片列表。
pub(crate) fn build_version_chips(infos: &[VersionInfo]) -> Vec<VersionChip> {
    infos
        .iter()
        .map(|info| {
            let source_label = source_label(&info.source, infos);
            let parent_label = match info.parent {
                VersionParent::Base => None,
                VersionParent::Version { version_id } => {
                    info_by_id(infos, version_id).map(|parent| parent.label.clone())
                }
            };
            let description = if info.description.trim().is_empty() {
                "（无说明）".to_string()
            } else {
                info.description.clone()
            };
            let mut subtitle = format!("说明：{description} · 来源：{source_label}");
            if let Some(parent) = &parent_label {
                subtitle.push_str(&format!(" · 基于版本 {parent}"));
            }
            VersionChip {
                id: info.id,
                label: info.label.clone(),
                description: info.description.clone(),
                source_label,
                subtitle,
                parent_label,
                status: info.status,
                applied: info.status == VersionStatus::Applied,
                deletable: info.status == VersionStatus::Active,
            }
        })
        .collect()
}

/// Original 芯片的副标题。
pub(crate) const ORIGINAL_SUBTITLE: &str = "Original：创建会话时冻结的基准快照（工作区层）";

/// 版本栏模型：芯片列表与当前选中的版本（`None` 表示选中 Original）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct VersionModel {
    infos: Vec<VersionInfo>,
    chips: Vec<VersionChip>,
    selected: Option<VersionId>,
}

impl VersionModel {
    /// 由版本摘要构造模型（初始选中 Original）。
    pub(crate) fn new(infos: Vec<VersionInfo>) -> Self {
        let chips = build_version_chips(&infos);
        Self {
            infos,
            chips,
            selected: None,
        }
    }

    /// 由领域版本列表构造模型。
    pub(crate) fn from_versions(versions: &[Version]) -> Self {
        Self::new(version_infos(versions))
    }

    /// 版本摘要列表。
    pub(crate) fn infos(&self) -> &[VersionInfo] {
        &self.infos
    }

    /// 版本芯片列表。
    pub(crate) fn chips(&self) -> &[VersionChip] {
        &self.chips
    }

    /// 当前选中的版本（`None` = Original）。
    pub(crate) fn selected(&self) -> Option<VersionId> {
        self.selected
    }

    /// 当前选中版本的摘要。
    pub(crate) fn selected_info(&self) -> Option<&VersionInfo> {
        let id = self.selected?;
        info_by_id(&self.infos, id)
    }

    /// 当前选中版本的芯片。
    pub(crate) fn selected_chip(&self) -> Option<&VersionChip> {
        let id = self.selected?;
        self.chips.iter().find(|chip| chip.id == id)
    }

    /// 选择版本（`None` = Original）；未知版本返回 `false` 且不改变选择。
    ///
    /// 返回选择是否发生变化。
    pub(crate) fn select(&mut self, id: Option<VersionId>) -> bool {
        if let Some(candidate) = id
            && info_by_id(&self.infos, candidate).is_none()
        {
            return false;
        }
        if self.selected == id {
            return false;
        }
        self.selected = id;
        true
    }

    /// 用新的版本列表刷新模型；若原选中版本已不存在则回退到 Original。
    ///
    /// 返回选中项是否失效（被重置为 Original）。
    pub(crate) fn reload(&mut self, infos: Vec<VersionInfo>) -> bool {
        self.chips = build_version_chips(&infos);
        self.infos = infos;
        if let Some(id) = self.selected
            && info_by_id(&self.infos, id).is_none()
        {
            self.selected = None;
            return true;
        }
        false
    }

    /// 是否可复制（需要选中一个版本）。
    pub(crate) fn can_copy(&self) -> bool {
        self.selected_info().is_some()
    }

    /// 是否可删除（仅未应用版本）。
    pub(crate) fn can_delete(&self) -> bool {
        self.selected_chip().is_some_and(|chip| chip.deletable)
    }

    /// 是否可编辑说明（需要选中一个版本）。
    pub(crate) fn can_edit_description(&self) -> bool {
        self.selected_info().is_some()
    }

    /// 是否可打开物化目录（需要选中一个版本）。
    pub(crate) fn can_open_directory(&self) -> bool {
        self.selected_info().is_some()
    }

    /// 是否可回收目录修改（需要选中一个版本）。
    pub(crate) fn can_ingest_round(&self) -> bool {
        self.selected_info().is_some()
    }

    /// 是否可从选中版本新建版本。
    pub(crate) fn can_create_from_selected(&self) -> bool {
        self.selected_info().is_some()
    }

    /// 当前选中项的副标题（选中版本为其说明 / 来源；Original 为基准说明）。
    pub(crate) fn subtitle(&self) -> String {
        match self.selected_chip() {
            Some(chip) => format!("版本 {} · {}", chip.label, chip.subtitle),
            None => ORIGINAL_SUBTITLE.to_string(),
        }
    }

    /// 选中版本（或 Original）在对比预设与侧别选择中的标签。
    pub(crate) fn selected_label(&self) -> String {
        match self.selected_info() {
            Some(info) => format!("版本 {}", info.label),
            None => "Original".to_string(),
        }
    }
}

/// 变更类型对应的单字母徽标（`A` / `D` / `M`）。
pub(crate) fn changed_badge(kind: ChangedKind) -> &'static str {
    match kind {
        ChangedKind::Added => "A",
        ChangedKind::Deleted => "D",
        ChangedKind::Modified => "M",
    }
}

/// 一条根版本血缘：根版本标签与当前最新轮次。
struct RootLineage {
    root_label: String,
    latest: VersionId,
}

/// 计算每个根版本的谱系及其最新（最后创建的）版本。
fn root_lineages(infos: &[VersionInfo]) -> Vec<RootLineage> {
    let mut roots: Vec<RootLineage> = Vec::new();
    for info in infos {
        let Some(root_id) = root_of(infos, info.id) else {
            continue;
        };
        if let Some(existing) = roots.iter_mut().find(|lineage| lineage.latest == root_id) {
            existing.latest = info.id;
        } else if let Some(root_info) = info_by_id(infos, root_id) {
            roots.push(RootLineage {
                root_label: root_info.label.clone(),
                latest: info.id,
            });
        }
    }
    roots
}

/// 沿父版本链找到根版本（`parent = Base`）的标识。
fn root_of(infos: &[VersionInfo], id: VersionId) -> Option<VersionId> {
    let mut current = id;
    for _ in 0..=infos.len() {
        let info = info_by_id(infos, current)?;
        match info.parent {
            VersionParent::Base => return Some(info.id),
            VersionParent::Version { version_id } => current = version_id,
        }
    }
    None
}

/// 按标识查找版本摘要。
pub(crate) fn info_by_id(infos: &[VersionInfo], id: VersionId) -> Option<&VersionInfo> {
    infos.iter().find(|info| info.id == id)
}

/// 用于测试 / 调试：获取版本标签（不存在时返回短 ID）。
#[cfg(test)]
fn label_for(infos: &[VersionInfo], id: VersionId) -> String {
    side_label(Side::Version(id), infos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_service::{Actor, SessionId, Timestamp};

    fn info(
        label: &str,
        parent: VersionParent,
        source: VersionSource,
        status: VersionStatus,
        description: &str,
    ) -> VersionInfo {
        VersionInfo {
            id: VersionId::new(),
            label: label.to_string(),
            description: description.to_string(),
            source,
            parent,
            status,
        }
    }

    fn base_versions() -> Vec<VersionInfo> {
        vec![
            info(
                "A",
                VersionParent::Base,
                VersionSource::Human,
                VersionStatus::Active,
                "方案 A",
            ),
            info(
                "B",
                VersionParent::Base,
                VersionSource::Human,
                VersionStatus::Active,
                "方案 B",
            ),
        ]
    }

    #[test]
    fn side_labels_cover_all_sides_and_available_order() {
        let infos = base_versions();
        let a = infos[0].id;
        assert_eq!(side_label(Side::Original, &infos), "Original");
        assert_eq!(side_label(Side::Head, &infos), "HEAD");
        assert_eq!(side_label(Side::Index, &infos), "暂存区");
        assert_eq!(side_label(Side::CurrentWorkspace, &infos), "当前工作区");
        assert_eq!(side_label(Side::Version(a), &infos), "版本 A");
        assert_eq!(
            available_sides(&infos),
            vec![
                Side::Original,
                Side::Head,
                Side::Index,
                Side::Version(infos[0].id),
                Side::Version(infos[1].id),
                Side::CurrentWorkspace,
            ]
        );
    }

    #[test]
    fn presets_for_two_root_versions() {
        let infos = base_versions();
        let a = infos[0].id;
        let b = infos[1].id;
        let presets = comparison_presets(&infos);
        let labels: Vec<&str> = presets.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "Original ↔ A",
                "Original ↔ B",
                "A ↔ B",
                "Original ↔ 当前工作区"
            ]
        );
        assert_eq!(
            (presets[0].left, presets[0].right),
            (Side::Original, Side::Version(a))
        );
        assert_eq!(
            (presets[2].left, presets[2].right),
            (Side::Version(a), Side::Version(b))
        );
        assert_eq!(
            (presets[3].left, presets[3].right),
            (Side::Original, Side::CurrentWorkspace)
        );
        assert_eq!(
            default_comparison(&infos),
            (Side::Original, Side::Version(b))
        );
        assert_eq!(
            default_comparison(&[]),
            (Side::Original, Side::CurrentWorkspace)
        );
    }

    #[test]
    fn presets_for_multi_round_lineages() {
        let mut infos = Vec::new();
        let a = info(
            "A",
            VersionParent::Base,
            VersionSource::Human,
            VersionStatus::Active,
            "A",
        );
        let a2 = info(
            "A2",
            VersionParent::Version { version_id: a.id },
            VersionSource::Human,
            VersionStatus::Active,
            "A2",
        );
        let b = info(
            "B",
            VersionParent::Base,
            VersionSource::Human,
            VersionStatus::Active,
            "B",
        );
        let b2 = info(
            "B2",
            VersionParent::Version { version_id: b.id },
            VersionSource::Copy { from: a.id },
            VersionStatus::Active,
            "B2",
        );
        infos.extend([a.clone(), a2.clone(), b.clone(), b2.clone()]);
        let presets = comparison_presets(&infos);
        let labels: Vec<&str> = presets.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "Original ↔ A",
                "Original ↔ A2",
                "Original ↔ B",
                "Original ↔ B2",
                "A ↔ A2",
                "B ↔ B2",
                "A ↔ B",
                "Original ↔ 当前工作区",
            ]
        );
        let round = presets.iter().find(|p| p.label == "A ↔ A2").unwrap();
        assert_eq!(
            (round.left, round.right),
            (Side::Version(a.id), Side::Version(a2.id))
        );
        let schemes = presets.iter().find(|p| p.label == "A ↔ B").unwrap();
        assert_eq!(
            (schemes.left, schemes.right),
            (Side::Version(a2.id), Side::Version(b2.id))
        );
    }

    #[test]
    fn comparison_choice_selection_swap_preset_and_reconcile() {
        let infos = base_versions();
        let a = infos[0].id;
        let b = infos[1].id;
        let mut choice = ComparisonChoice::default_for(&infos);
        assert_eq!(choice.left(), Side::Original);
        assert_eq!(choice.right(), Side::Version(b));
        assert!(choice.matches(Side::Original, Side::Version(b)));
        assert_eq!(choice.label(&infos), "Original ↔ 版本 B");

        choice.set_side(SideSlot::Left, Side::Version(a));
        assert_eq!(choice.label(&infos), "版本 A ↔ 版本 B");
        choice.swap();
        assert_eq!(choice.label(&infos), "版本 B ↔ 版本 A");

        let presets = comparison_presets(&infos);
        choice.apply_preset(&presets[0]);
        assert!(choice.matches(Side::Original, Side::Version(a)));

        let mut stale = ComparisonChoice::new(Side::Version(a), Side::Version(b));
        assert!(!stale.reconcile(&infos));
        // 删除 A 后左侧失效，回退到默认对比（Original ↔ 最新版本 B）。
        let remaining = vec![infos[1].clone()];
        assert!(stale.reconcile(&remaining));
        assert_eq!(stale.left(), Side::Original);
        assert_eq!(stale.right(), Side::Version(b));
        assert_eq!(label_for(&infos, a), "版本 A");
    }

    #[test]
    fn version_chips_describe_source_parent_and_actions() {
        let a = info(
            "A",
            VersionParent::Base,
            VersionSource::Human,
            VersionStatus::Active,
            "方案 A",
        );
        let a2 = info(
            "A2",
            VersionParent::Version { version_id: a.id },
            VersionSource::AgentResult {
                package_id: "pkg-1".to_string(),
            },
            VersionStatus::Applied,
            "",
        );
        let c = info(
            "C",
            VersionParent::Base,
            VersionSource::Copy { from: a.id },
            VersionStatus::Active,
            "复制方案",
        );
        let infos = vec![a.clone(), a2.clone(), c.clone()];
        let chips = build_version_chips(&infos);
        assert_eq!(chips.len(), 3);
        assert_eq!(chips[0].source_label, "人工");
        assert_eq!(chips[0].parent_label, None);
        assert!(chips[0].subtitle.contains("方案 A"));
        assert!(chips[0].subtitle.contains("来源：人工"));
        assert!(chips[0].deletable);
        assert!(!chips[0].applied);

        assert_eq!(chips[1].source_label, "Agent 结果");
        assert_eq!(chips[1].parent_label.as_deref(), Some("A"));
        assert!(chips[1].subtitle.contains("基于版本 A"));
        assert!(chips[1].subtitle.contains("（无说明）"));
        assert_eq!(chips[1].status, VersionStatus::Applied);
        assert!(chips[1].applied);
        assert!(!chips[1].deletable);

        assert_eq!(chips[2].source_label, "复制自版本 A");
        assert!(chips[2].subtitle.contains("复制自版本 A"));
        assert!(chips[2].deletable);

        let mut model = VersionModel::new(infos);
        assert_eq!(model.selected(), None);
        assert_eq!(model.subtitle(), ORIGINAL_SUBTITLE);
        assert!(!model.can_copy());
        assert!(!model.can_delete());
        assert!(!model.can_create_from_selected());

        assert!(model.select(Some(a.id)));
        assert!(!model.select(Some(a.id)));
        assert!(model.can_copy());
        assert!(model.can_delete());
        assert!(model.can_edit_description());
        assert!(model.can_open_directory());
        assert!(model.can_ingest_round());
        assert!(model.can_create_from_selected());
        assert!(model.subtitle().starts_with("版本 A ·"));
        assert_eq!(model.selected_label(), "版本 A");

        assert!(model.select(Some(a2.id)));
        assert!(!model.can_delete(), "applied versions cannot be deleted");
        assert!(model.can_copy());
        assert!(!model.select(Some(VersionId::new())));
        assert_eq!(model.selected(), Some(a2.id));

        // 刷新后 a2 仍存在但状态改变；删除后选中项回退到 Original。
        let remaining = vec![a.clone()];
        assert!(model.reload(remaining));
        assert_eq!(model.selected(), None);
        assert!(!model.can_delete());
    }

    #[test]
    fn version_info_from_domain_version() {
        let session_id = SessionId::new();
        let actor = Actor::human("测试员");
        let version = Version::new(
            session_id,
            "A",
            VersionParent::Base,
            VersionSource::Human,
            "snapshot-ref",
            "领域版本说明",
            Timestamp::now(),
            &actor,
        );
        let converted = VersionInfo::from_version(&version);
        assert_eq!(converted.id, version.id());
        assert_eq!(converted.label, "A");
        assert_eq!(converted.description, "领域版本说明");
        assert_eq!(converted.status, VersionStatus::Active);
        assert_eq!(converted.parent, VersionParent::Base);
    }

    #[test]
    fn changed_badges_cover_all_kinds() {
        assert_eq!(changed_badge(ChangedKind::Added), "A");
        assert_eq!(changed_badge(ChangedKind::Deleted), "D");
        assert_eq!(changed_badge(ChangedKind::Modified), "M");
    }
}
