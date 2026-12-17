//! `--demo-review` 演示数据生成（与 GPUI 无关，可在单元测试中直接验证）。
//!
//! 在 `<dir>\repo` 创建一个演示用的真实 Git 仓库（三个源文件、中文注释、其中一个为 CRLF、
//! 两次提交），随后**只通过 `rw-service`** 创建 Review Session、版本 A（写入物化目录后回收
//! 为 A2 轮次）、版本 B（写入物化目录后回收为 B2 轮次）以及两条行级批注。
//!
//! 注意：创建 Git 仓库与提交需要 `git` 命令行工具；会话、版本与批注等应用数据全部经由
//! `ReviewService`，不会写入用户真实工作区。仓库内的 `user.name` 使用当前人工身份名称。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result, bail};
use rw_service::{
    AddAnnotationRequest, AnchorSide, AnnotationId, ReviewService, SessionId, ValidationIssue,
    VersionId, VersionParent,
};

/// 演示目录标记文件（位于 `<dir>` 下，用于安全地覆盖此前生成的演示仓库）。
const DEMO_MARKER: &str = ".review-workbench-demo-seed";
/// 演示仓库子目录名。
const DEMO_REPO_DIR: &str = "repo";
/// 演示会话标题。
pub(crate) const DEMO_SESSION_TITLE: &str = "演示会话：订单计价重构";
/// 演示版本 A2 的说明（在回收物化目录后覆盖默认说明）。
const DESCRIPTION_A2: &str = "方案 A 第 2 轮：调整折扣阈值并补充折扣模块";
/// 演示版本 B2 的说明。
const DESCRIPTION_B2: &str = "方案 B 第 2 轮：引入分档折扣并保留原有接口";

/// 演示用 AI 技术评估 JSON 模板（`rw.assessment/0.1`，来自明确标注的外部 Agent 演示来源）。
///
/// `__COMMENT_ID__` 在运行时替换为 pricing 批注的真实标识。评估刻意包含一条
/// `inference` 证据以触发 `rw-ai-review` 的校验警告（不阻止导入），用于验证面板展示
/// 校验警告；其余字段满足 `partially_accepted` 的必备要求。
const DEMO_ASSESSMENT_TEMPLATE: &str = r#"{
  "schema": "rw.assessment/0.1",
  "assessment_id": "demo-assessment-pricing-001",
  "comment_id": "__COMMENT_ID__",
  "assessment": "partially_accepted",
  "confidence": 0.82,
  "intent": "确认把折扣率从 5% 提升到 10% 的业务依据，并补充折扣金额的单元测试。",
  "reasoning_summary": "合理部分：discount_cents 依赖阈值常量计算折扣金额，确实缺少阈值与金额边界的单元测试。不合理部分：把基础折扣率提高到 10% 属于业务定价决策，代码上下文无法证明该依据，建议先确认业务要求再调整折扣率。",
  "evidence": [
    {
      "file": "src/pricing.rs",
      "start_line": 8,
      "end_line": 11,
      "description": "base_discount_percent 直接返回 10，未说明调整折扣率的业务依据。",
      "kind": "fact"
    },
    {
      "file": "src/pricing.rs",
      "start_line": 14,
      "end_line": 21,
      "description": "discount_cents 依据 DISCOUNT_THRESHOLD_CENTS 计算折扣金额，可能是本次修改影响的边界。",
      "kind": "inference"
    }
  ],
  "risks": [
    "折扣率提高会改变既有订单的应付金额",
    "缺少阈值与折扣金额的单元测试时，边界回归可能不被发现"
  ],
  "alternative": "保留现有折扣率并先向业务方确认，再补充 discount_cents 的阈值与金额单元测试（与原始批注的区别：不直接修改折扣率，而是以测试与业务确认替代）。",
  "requires_human_decision": true,
  "planned_changes": [
    "为 discount_cents 补充覆盖 120 元阈值与折扣金额的单元测试",
    "在折扣率常量注释中记录业务确认结论"
  ],
  "clarification_questions": [],
  "inferences": [
    {
      "statement": "折扣率调整可能缺乏业务依据",
      "basis": "版本 A 的差异只显示常量从 5 改为 10，没有对应的需求记录",
      "verified": false
    }
  ],
  "relations": [],
  "assessor": {
    "kind": "external_agent",
    "name": "demo-review-agent"
  },
  "assessed_at": "2026-12-15T10:05:00Z"
}"#;

/// 订单模块原始内容（LF）。
const ORDER_ORIGINAL: &str = "//! 订单模块：演示 AI Code Review Workbench 的原始代码。\n\
//! 中文注释用于验证 DirectWrite 字体回退与 Diff 行的可读性。\n\
\n\
/// 订单中的单个商品条目。\n\
pub struct OrderItem {\n\
    /// 商品名称。\n\
    pub name: String,\n\
    /// 单价（单位：分，避免浮点误差）。\n\
    pub unit_price_cents: i64,\n\
    /// 购买数量。\n\
    pub quantity: u32,\n\
}\n\
\n\
/// 计算订单小计（未含折扣与运费）。\n\
pub fn order_subtotal(items: &[OrderItem]) -> i64 {\n\
    let mut total = 0i64;\n\
    for item in items {\n\
        // 小计 = 单价 * 数量\n\
        total += item.unit_price_cents * i64::from(item.quantity);\n\
    }\n\
    total\n\
}\n\
\n\
/// 判断订单是否需要人工复核：金额超过 10000 分时返回 true。\n\
pub fn needs_manual_review(items: &[OrderItem]) -> bool {\n\
    order_subtotal(items) > 10_000\n\
}\n";

/// 版本 A 的订单模块（迭代器累加 + 饱和乘法，含可批注位置）。
const ORDER_A2: &str = "//! 订单模块：版本 A 改为迭代器累加并使用饱和乘法。\n\
//! 中文注释用于验证 DirectWrite 字体回退与 Diff 行的可读性。\n\
\n\
/// 订单中的单个商品条目。\n\
pub struct OrderItem {\n\
    /// 商品名称。\n\
    pub name: String,\n\
    /// 单价（单位：分，避免浮点误差）。\n\
    pub unit_price_cents: i64,\n\
    /// 购买数量。\n\
    pub quantity: u32,\n\
}\n\
\n\
/// 计算订单小计（未含折扣与运费）。\n\
pub fn order_subtotal(items: &[OrderItem]) -> i64 {\n\
    // 使用迭代器累加，避免可变变量带来的分支\n\
    items\n\
        .iter()\n\
        .map(|item| item.unit_price_cents.saturating_mul(i64::from(item.quantity)))\n\
        .sum()\n\
}\n\
\n\
/// 统计订单中的商品总件数。\n\
pub fn items_count(items: &[OrderItem]) -> u32 {\n\
    items.iter().map(|item| item.quantity).sum()\n\
}\n\
\n\
/// 判断订单是否需要人工复核：金额超过 10000 分时返回 true。\n\
pub fn needs_manual_review(items: &[OrderItem]) -> bool {\n\
    order_subtotal(items) > 10_000\n\
}\n";

/// 计价模块原始内容（CRLF）。
const PRICING_ORIGINAL: &str = "//! 计价模块：演示 CRLF 换行文件与折扣规则。\r\n\
//! 注意：本文件的换行符为 CRLF，用于验证编码 / EOL 元数据。\r\n\
\r\n\
/// 基础折扣率（百分数）：订单满 100 元打 95 折。\r\n\
pub fn base_discount_percent() -> i64 {\r\n\
    // 当前固定为 5% 折扣\r\n\
    5\r\n\
}\r\n\
\r\n\
/// 根据小计计算折扣金额（单位：分）。\r\n\
pub fn discount_cents(subtotal_cents: i64) -> i64 {\r\n\
    if subtotal_cents >= 10_000 {\r\n\
        // 满 100 元以上才享受折扣\r\n\
        subtotal_cents * base_discount_percent() / 100\r\n\
    } else {\r\n\
        0\r\n\
    }\r\n\
}\r\n\
\r\n\
/// 计算应付金额（小计 - 折扣）。\r\n\
pub fn payable_cents(subtotal_cents: i64) -> i64 {\r\n\
    subtotal_cents - discount_cents(subtotal_cents)\r\n\
}\r\n";

/// 版本 A 的计价模块（CRLF；调整阈值与折扣率，含可批注位置）。
const PRICING_A2: &str = "//! 计价模块：版本 A 调整折扣阈值与折扣率。\r\n\
//! 注意：本文件的换行符为 CRLF，用于验证编码 / EOL 元数据。\r\n\
\r\n\
/// 享受折扣的最低订单金额（单位：分）。\r\n\
pub const DISCOUNT_THRESHOLD_CENTS: i64 = 12_000;\r\n\
\r\n\
/// 基础折扣率（百分数）：订单满 120 元打 9 折。\r\n\
pub fn base_discount_percent() -> i64 {\r\n\
    // 版本 A：折扣率从 5% 调整为 10%\r\n\
    10\r\n\
}\r\n\
\r\n\
/// 根据小计计算折扣金额（单位：分）。\r\n\
pub fn discount_cents(subtotal_cents: i64) -> i64 {\r\n\
    if subtotal_cents >= DISCOUNT_THRESHOLD_CENTS {\r\n\
        // 使用常量阈值，便于测试覆盖\r\n\
        subtotal_cents * base_discount_percent() / 100\r\n\
    } else {\r\n\
        0\r\n\
    }\r\n\
}\r\n\
\r\n\
/// 计算应付金额（小计 - 折扣），最低为 0。\r\n\
pub fn payable_cents(subtotal_cents: i64) -> i64 {\r\n\
    (subtotal_cents - discount_cents(subtotal_cents)).max(0)\r\n\
}\r\n";

/// 版本 B 的计价模块（CRLF；分档折扣方案）。
const PRICING_B2: &str = "//! 计价模块：版本 B 引入分档折扣并保持接口兼容。\r\n\
//! 注意：本文件的换行符为 CRLF，用于验证编码 / EOL 元数据。\r\n\
\r\n\
/// 分档折扣率（百分数）：满 300 元 85 折，否则满 100 元 95 折。\r\n\
pub fn tiered_discount_percent(subtotal_cents: i64) -> i64 {\r\n\
    if subtotal_cents >= 30_000 {\r\n\
        // 大额订单享受更高折扣\r\n\
        15\r\n\
    } else if subtotal_cents >= 10_000 {\r\n\
        5\r\n\
    } else {\r\n\
        0\r\n\
    }\r\n\
}\r\n\
\r\n\
/// 根据小计计算折扣金额（单位：分）。\r\n\
pub fn discount_cents(subtotal_cents: i64) -> i64 {\r\n\
    // 版本 B：按分档折扣率计算\r\n\
    subtotal_cents * tiered_discount_percent(subtotal_cents) / 100\r\n\
}\r\n\
\r\n\
/// 计算应付金额（小计 - 折扣）。\r\n\
pub fn payable_cents(subtotal_cents: i64) -> i64 {\r\n\
    subtotal_cents - discount_cents(subtotal_cents)\r\n\
}\r\n";

/// 版本 B 的订单模块（引入复核阈值常量）。
const ORDER_B2: &str = "//! 订单模块：版本 B 提取人工复核阈值常量。\n\
//! 中文注释用于验证 DirectWrite 字体回退与 Diff 行的可读性。\n\
\n\
/// 超过该金额（单位：分）的订单需要人工复核。\n\
pub const MANUAL_REVIEW_THRESHOLD_CENTS: i64 = 10_000;\n\
\n\
/// 订单中的单个商品条目。\n\
pub struct OrderItem {\n\
    /// 商品名称。\n\
    pub name: String,\n\
    /// 单价（单位：分，避免浮点误差）。\n\
    pub unit_price_cents: i64,\n\
    /// 购买数量。\n\
    pub quantity: u32,\n\
}\n\
\n\
/// 计算订单小计（未含折扣与运费）。\n\
pub fn order_subtotal(items: &[OrderItem]) -> i64 {\n\
    let mut total = 0i64;\n\
    for item in items {\n\
        // 小计 = 单价 * 数量\n\
        total += item.unit_price_cents * i64::from(item.quantity);\n\
    }\n\
    total\n\
}\n\
\n\
/// 判断订单是否需要人工复核：金额超过阈值时返回 true。\n\
pub fn needs_manual_review(items: &[OrderItem]) -> bool {\n\
    order_subtotal(items) > MANUAL_REVIEW_THRESHOLD_CENTS\n\
}\n";

/// 库入口（第一次提交）。
const LIB_ORIGINAL: &str = "//! 演示仓库的库入口：导出订单与计价模块。\n\
//! 这些中文注释用于验证 Diff 文本渲染。\n\
\n\
pub mod order;\n\
pub mod pricing;\n\
\n\
/// 返回演示库的版本标签。\n\
pub fn library_tag() -> &'static str {\n\
    \"demo-original\"\n\
}\n";

/// 库入口（第二次提交：补充标签与模块计数）。
const LIB_SECOND_COMMIT: &str = "//! 演示仓库的库入口：导出订单与计价模块。\n\
//! 这些中文注释用于验证 Diff 文本渲染。\n\
\n\
pub mod order;\n\
pub mod pricing;\n\
\n\
/// 返回演示库的版本标签。\n\
pub fn library_tag() -> &'static str {\n\
    \"demo-v1\"\n\
}\n\
\n\
/// 返回演示库导出的模块数量。\n\
pub fn module_count() -> usize {\n\
    2\n\
}\n";

/// 版本 A 的库入口（新增折扣策略模块）。
const LIB_A2: &str = "//! 演示仓库的库入口：版本 A 增加折扣策略模块。\n\
//! 这些中文注释用于验证 Diff 文本渲染。\n\
\n\
pub mod discount;\n\
pub mod order;\n\
pub mod pricing;\n\
\n\
/// 返回演示库的版本标签。\n\
pub fn library_tag() -> &'static str {\n\
    \"demo-a2\"\n\
}\n\
\n\
/// 返回演示库导出的模块数量。\n\
pub fn module_count() -> usize {\n\
    3\n\
}\n";

/// 版本 A 新增的折扣策略模块。
const DISCOUNT_A2: &str = "//! 版本 A 新增：独立的折扣策略模块。\n\
\n\
/// 折扣策略：当前为满减与百分比折扣的组合入口。\n\
pub fn describe_policy() -> &'static str {\n\
    // 中文注释：便于在 Diff 中查看新增文件\n\
    \"满 120 元享 9 折\"\n\
}\n";

/// 版本 B 的库入口（新增分档折扣入口）。
const LIB_B2: &str = "//! 演示仓库的库入口：版本 B 引入分档折扣入口。\n\
//! 这些中文注释用于验证 Diff 文本渲染。\n\
\n\
pub mod order;\n\
pub mod pricing;\n\
\n\
/// 返回演示库的版本标签。\n\
pub fn library_tag() -> &'static str {\n\
    \"demo-b2\"\n\
}\n\
\n\
/// 返回演示库导出的模块数量。\n\
pub fn module_count() -> usize {\n\
    2\n\
}\n";

/// 演示数据生成结果（供界面打开会话并选择初始对比）。
#[derive(Debug, Clone)]
pub(crate) struct DemoSeedReport {
    /// 生成的演示仓库根目录。
    pub repo_root: PathBuf,
    /// 演示会话标识。
    pub session_id: SessionId,
    /// 版本 A（根版本，快照等于 Original）。
    pub version_a: VersionId,
    /// 版本 A 的第 2 轮（写入修改后的物化目录导入），包含实际修改。
    pub version_a_round: VersionId,
    /// 版本 B（根版本）。
    pub version_b: VersionId,
    /// 版本 B 的第 2 轮，包含另一套修改方案。
    pub version_b_round: VersionId,
    /// 已创建的批注数量。
    pub annotation_count: usize,
    /// 已导入演示 AI 评估的批注（pricing 批注）。
    pub pricing_annotation: AnnotationId,
    /// 演示会话建议优先打开的文件。
    pub preferred_file: Option<String>,
    /// 演示 AI 评估导入时产生的校验警告（供面板展示）。
    pub assessment_warnings: Vec<(AnnotationId, Vec<ValidationIssue>)>,
}

/// 在 `<dir>\repo` 生成演示仓库与会话数据；所有应用数据只经 `ReviewService` 写入。
///
/// `progress` 在后台线程被调用以汇报当前阶段（供界面显示）。
pub(crate) fn seed_demo_review(
    service: &ReviewService,
    dir: &Path,
    progress: &dyn Fn(&str),
) -> Result<DemoSeedReport> {
    let repo_dir = prepare_demo_dir(dir)?;
    progress("初始化演示 Git 仓库…");
    init_demo_repo(&repo_dir, &service.human().name)?;
    progress("创建演示会话与基准快照…");
    let session = service
        .create_session(
            &repo_dir,
            DEMO_SESSION_TITLE,
            &AtomicBool::new(false),
            Some(&|event| progress(&event.message)),
        )
        .context("创建演示会话失败")?;
    let session_id = session.id();
    let version_a = seed_version_a(service, session_id, progress)?;
    let (version_b, version_b_round) = seed_version_b(service, session_id, progress)?;
    progress("添加演示批注…");
    let seeded = seed_annotations(service, session_id, version_a.1, progress)?;
    fs::write(dir.join(DEMO_MARKER), "generated by --demo-review\n")
        .with_context(|| format!("写入演示标记文件失败：{}", dir.display()))?;
    progress("演示数据已就绪");
    Ok(DemoSeedReport {
        repo_root: repo_dir,
        session_id,
        version_a: version_a.0,
        version_a_round: version_a.1,
        version_b,
        version_b_round,
        annotation_count: 2,
        pricing_annotation: seeded.pricing_annotation,
        preferred_file: Some("src/pricing.rs".to_string()),
        assessment_warnings: seeded.assessment_warnings,
    })
}

/// 演示批注生成结果：pricing 批注标识与导入 AI 评估得到的校验警告。
struct SeedAnnotations {
    /// 被导入 AI 评估的 pricing 批注。
    pricing_annotation: AnnotationId,
    /// 导入评估时产生的校验警告。
    assessment_warnings: Vec<(AnnotationId, Vec<ValidationIssue>)>,
}

/// 准备 `<dir>` 与 `<dir>\repo`：仅覆盖此前由本工具生成且带标记的演示仓库。
fn prepare_demo_dir(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("创建演示目录失败：{}", dir.display()))?;
    let repo_dir = dir.join(DEMO_REPO_DIR);
    if repo_dir.exists() {
        let marker = dir.join(DEMO_MARKER);
        if marker.is_file() {
            fs::remove_dir_all(&repo_dir)
                .with_context(|| format!("清理旧演示仓库失败：{}", repo_dir.display()))?;
        } else {
            let has_entries = fs::read_dir(&repo_dir)
                .with_context(|| format!("读取演示目录失败：{}", repo_dir.display()))?
                .next()
                .is_some();
            if has_entries {
                bail!(
                    "演示仓库目录已存在且不是本工具生成：{}（请换一个目录或先手动清理）",
                    repo_dir.display()
                );
            }
        }
    }
    fs::create_dir_all(&repo_dir)
        .with_context(|| format!("创建演示仓库目录失败：{}", repo_dir.display()))?;
    Ok(repo_dir)
}

/// 初始化演示 Git 仓库并写入两次提交。
///
/// 为减少 Windows 上多次启动 `git` 的开销，两次提交用单个 `git fast-import` 进程写入
/// 对象库与分支引用，随后写入工作区文件并用 `git read-tree HEAD` 建立索引。
fn init_demo_repo(repo_dir: &Path, human_name: &str) -> Result<()> {
    run_git(repo_dir, &["init", "--quiet", "-b", "main"])?;
    append_repo_config(repo_dir, human_name)?;
    write_repo_file(repo_dir, "src/order.rs", ORDER_ORIGINAL)?;
    write_repo_file(repo_dir, "src/pricing.rs", PRICING_ORIGINAL)?;
    write_repo_file(repo_dir, "src/lib.rs", LIB_SECOND_COMMIT)?;
    let stream = build_fast_import_stream(human_name);
    run_git_with_input(repo_dir, &["fast-import", "--quiet"], &stream)?;
    run_git(repo_dir, &["read-tree", "HEAD"])?;
    Ok(())
}

/// 向 `.git/config` 追加本地配置（用户身份、关闭 autocrlf 与签名）。
fn append_repo_config(repo_dir: &Path, human_name: &str) -> Result<()> {
    let name = sanitize_git_name(human_name);
    let config_path = repo_dir.join(".git").join("config");
    let mut existing = fs::read_to_string(&config_path)
        .with_context(|| format!("读取仓库配置失败：{}", config_path.display()))?;
    if !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push_str(&format!(
        "[user]\n\tname = {name}\n\temail = demo@review-workbench.local\n\
[core]\n\tautocrlf = false\n\tsafecrlf = false\n\
[commit]\n\tgpgsign = false\n"
    ));
    fs::write(&config_path, existing)
        .with_context(|| format!("写入仓库配置失败：{}", config_path.display()))?;
    Ok(())
}

/// 清理作者名称中的换行与尖括号，保证 fast-import 身份行合法。
fn sanitize_git_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '\r' | '\n' | '<' | '>' => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Demo Reviewer".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 构造两提交的 `git fast-import` 数据流（对象库与 `refs/heads/main`）。
fn build_fast_import_stream(human_name: &str) -> Vec<u8> {
    let name = sanitize_git_name(human_name);
    let email = "demo@review-workbench.local";
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let second_timestamp = timestamp.saturating_add(1);
    let mut out: Vec<u8> = Vec::new();
    push_commit_header(
        &mut out,
        1,
        &name,
        email,
        timestamp,
        "初始提交：订单与计价模块",
    );
    push_inline_file(&mut out, "src/order.rs", ORDER_ORIGINAL.as_bytes());
    push_inline_file(&mut out, "src/pricing.rs", PRICING_ORIGINAL.as_bytes());
    push_inline_file(&mut out, "src/lib.rs", LIB_ORIGINAL.as_bytes());
    push_commit_header(
        &mut out,
        2,
        &name,
        email,
        second_timestamp,
        "补充库标签与模块计数",
    );
    out.extend_from_slice(b"from :1\n");
    push_inline_file(&mut out, "src/lib.rs", LIB_SECOND_COMMIT.as_bytes());
    out.extend_from_slice(b"done\n");
    out
}

/// 向 fast-import 流追加一个提交头部（`commit refs/heads/main`、mark、身份与消息）。
fn push_commit_header(
    out: &mut Vec<u8>,
    mark: u32,
    name: &str,
    email: &str,
    timestamp: u64,
    message: &str,
) {
    out.extend_from_slice(b"commit refs/heads/main\n");
    out.extend_from_slice(format!("mark :{mark}\n").as_bytes());
    let identity = format!("{name} <{email}> {timestamp} +0000");
    out.extend_from_slice(format!("author {identity}\ncommitter {identity}\n").as_bytes());
    push_data(out, message.as_bytes());
}

/// 向 fast-import 流追加 `data <len>` 段。
fn push_data(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(format!("data {}\n", bytes.len()).as_bytes());
    out.extend_from_slice(bytes);
    out.push(b'\n');
}

/// 向 fast-import 流追加一个内联文件修改。
fn push_inline_file(out: &mut Vec<u8>, path: &str, bytes: &[u8]) {
    out.extend_from_slice(format!("M 100644 inline {path}\n").as_bytes());
    push_data(out, bytes);
}

/// 创建版本 A 根版本，把修改写入其物化目录并回收为下一轮（A2）。
fn seed_version_a(
    service: &ReviewService,
    session_id: SessionId,
    progress: &dyn Fn(&str),
) -> Result<(VersionId, VersionId)> {
    progress("生成版本 A…");
    let version_a = service
        .create_version(
            session_id,
            VersionParent::Base,
            "方案 A：统一折扣阈值与迭代器累加",
        )
        .context("创建版本 A 失败")?;
    let dir_a = service
        .version_directory(session_id, version_a.id())
        .context("读取版本 A 物化目录失败")?;
    write_repo_file(&dir_a, "src/order.rs", ORDER_A2)?;
    write_repo_file(&dir_a, "src/pricing.rs", PRICING_A2)?;
    write_repo_file(&dir_a, "src/lib.rs", LIB_A2)?;
    write_repo_file(&dir_a, "src/discount.rs", DISCOUNT_A2)?;
    progress("导入版本 A 的物化目录修改…");
    let round = service
        .ingest_version_round(session_id, version_a.id())
        .context("导入版本 A 物化目录失败")?;
    let round = service
        .describe(session_id, round.id(), DESCRIPTION_A2)
        .context("更新版本 A 轮次说明失败")?;
    Ok((version_a.id(), round.id()))
}

/// 创建版本 B 根版本，把另一套修改写入其物化目录并回收为下一轮（B2）。
fn seed_version_b(
    service: &ReviewService,
    session_id: SessionId,
    progress: &dyn Fn(&str),
) -> Result<(VersionId, VersionId)> {
    progress("生成版本 B…");
    let version_b = service
        .create_version(
            session_id,
            VersionParent::Base,
            "方案 B：引入分档折扣并提取阈值常量",
        )
        .context("创建版本 B 失败")?;
    let dir_b = service
        .version_directory(session_id, version_b.id())
        .context("读取版本 B 物化目录失败")?;
    write_repo_file(&dir_b, "src/order.rs", ORDER_B2)?;
    write_repo_file(&dir_b, "src/pricing.rs", PRICING_B2)?;
    write_repo_file(&dir_b, "src/lib.rs", LIB_B2)?;
    progress("导入版本 B 的物化目录修改…");
    let round = service
        .ingest_version_round(session_id, version_b.id())
        .context("导入版本 B 物化目录失败")?;
    let round = service
        .describe(session_id, round.id(), DESCRIPTION_B2)
        .context("更新版本 B 轮次说明失败")?;
    Ok((version_b.id(), round.id()))
}

/// 在 A2 轮次上创建两条行级演示批注，并为 pricing 批注导入一份演示 AI 评估。
fn seed_annotations(
    service: &ReviewService,
    session_id: SessionId,
    version_id: VersionId,
    progress: &dyn Fn(&str),
) -> Result<SeedAnnotations> {
    let pricing_line = line_of(PRICING_A2, "pub fn discount_cents").unwrap_or(1);
    let pricing_annotation = service
        .add_annotation(
            session_id,
            AddAnnotationRequest::line(
                version_id,
                "src/pricing.rs",
                AnchorSide::Version,
                pricing_line,
                "折扣率从 5% 提升到 10% 会改变既有订单的应付金额：请确认业务依据，并补充针对折扣金额的单元测试。",
            ),
        )
        .context("创建定价演示批注失败")?;
    progress("已添加 1/2 条演示批注");
    let order_line = line_of(ORDER_A2, "saturating_mul").unwrap_or(1);
    service
        .add_annotation(
            session_id,
            AddAnnotationRequest::line(
                version_id,
                "src/order.rs",
                AnchorSide::Version,
                order_line,
                "金额乘法使用饱和运算会掩盖溢出问题，建议改为 checked_mul 并在溢出时返回明确错误。",
            ),
        )
        .context("创建订单演示批注失败")?;
    progress("已添加 2/2 条演示批注");
    progress("导入演示 AI 评估…");
    let report = import_demo_assessment(service, session_id, pricing_annotation.id())?;
    let assessment_warnings = if report.warnings.is_empty() {
        Vec::new()
    } else {
        vec![(pricing_annotation.id(), report.warnings)]
    };
    Ok(SeedAnnotations {
        pricing_annotation: pricing_annotation.id(),
        assessment_warnings,
    })
}

/// 通过 `rw-service` 导入演示 AI 评估并返回校验报告（校验失败时中止演示生成）。
fn import_demo_assessment(
    service: &ReviewService,
    session_id: SessionId,
    annotation_id: AnnotationId,
) -> Result<rw_service::ValidationReport> {
    let json = DEMO_ASSESSMENT_TEMPLATE.replace("__COMMENT_ID__", &annotation_id.to_string());
    let report = service
        .import_assessment(session_id, annotation_id, &json)
        .context("导入演示 AI 评估失败")?;
    if !report.is_valid() {
        let messages: Vec<&str> = report
            .errors
            .iter()
            .map(|issue| issue.message.as_str())
            .collect();
        bail!("演示 AI 评估未通过校验：{}", messages.join("；"));
    }
    Ok(report)
}

/// 在内容中查找第一处包含 `needle` 的 1 开始行号。
fn line_of(content: &str, needle: &str) -> Option<u32> {
    let index = content.lines().position(|line| line.contains(needle))?;
    u32::try_from(index + 1).ok()
}

/// 写入文件（自动创建父目录）。
fn write_repo_file(root: &Path, relative: &str, content: &str) -> Result<()> {
    let path = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建目录失败：{}", parent.display()))?;
    }
    fs::write(&path, content).with_context(|| format!("写入文件失败：{}", path.display()))?;
    Ok(())
}

/// 运行仓库内的 `git` 命令（失败时附带 stderr）。
fn run_git(repo_dir: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command.current_dir(repo_dir).args(args);
    crate::app_env::hide_console_window(&mut command);
    let output = command
        .output()
        .with_context(|| format!("无法执行 git {:?}（请确认已安装 Git 并在 PATH 中）", args))?;
    if !output.status.success() {
        bail!(
            "git {:?} 失败：{}",
            args,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 运行仓库内的 `git` 命令并把 `input` 写入其标准输入。
fn run_git_with_input(repo_dir: &Path, args: &[&str], input: &[u8]) -> Result<String> {
    use std::io::Write as _;
    use std::process::Stdio;

    let mut command = Command::new("git");
    command
        .current_dir(repo_dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::app_env::hide_console_window(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("无法执行 git {:?}（请确认已安装 Git 并在 PATH 中）", args))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input)
            .with_context(|| format!("向 git {:?} 写入输入失败", args))?;
    }
    let output = child
        .wait_with_output()
        .with_context(|| format!("等待 git {:?} 失败", args))?;
    if !output.status.success() {
        bail!(
            "git {:?} 失败：{}",
            args,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use rw_service::{ChangedKind, HumanIdentity, Side};

    #[test]
    fn demo_seed_creates_expected_session_versions_and_annotations() {
        let temp = tempfile::tempdir().expect("tempdir");
        let data_dir = temp.path().join("data");
        let demo_dir = temp.path().join("demo");
        let service =
            ReviewService::open(&data_dir, HumanIdentity::new("测试评审员")).expect("open");
        let report = seed_demo_review(&service, &demo_dir, &|_| {}).expect("seed demo");

        assert_eq!(report.repo_root, demo_dir.join("repo"));
        assert!(report.repo_root.join(".git").exists());
        assert_eq!(report.annotation_count, 2);

        let repo = service.open_repo(&report.repo_root).expect("open repo");
        let commits = repo.log(None, 10).expect("log");
        assert_eq!(commits.len(), 2, "demo repo should have two commits");
        let pricing_bytes =
            fs::read(report.repo_root.join("src").join("pricing.rs")).expect("read pricing");
        assert!(
            pricing_bytes.windows(2).any(|pair| pair == b"\r\n"),
            "pricing.rs must keep CRLF"
        );

        let sessions = service
            .list_sessions(Some(&report.repo_root))
            .expect("list sessions");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title(), DEMO_SESSION_TITLE);
        assert_eq!(sessions[0].id(), report.session_id);

        let versions = service.list_versions(report.session_id).expect("versions");
        let labels: Vec<&str> = versions.iter().map(|v| v.label()).collect();
        assert_eq!(labels, vec!["A", "A2", "B", "B2"]);
        assert_eq!(report.version_a, versions[0].id());
        assert_eq!(report.version_a_round, versions[1].id());
        assert_eq!(report.version_b, versions[2].id());
        assert_eq!(report.version_b_round, versions[3].id());
        let described = versions
            .iter()
            .find(|v| v.id() == report.version_a_round)
            .expect("A2");
        assert_eq!(described.description(), DESCRIPTION_A2);

        let changed = service
            .compare(
                report.session_id,
                Side::Original,
                Side::Version(report.version_a_round),
            )
            .expect("compare original vs A2");
        let paths: BTreeSet<&str> = changed.iter().map(|c| c.path.as_str()).collect();
        assert!(paths.contains("src/order.rs"));
        assert!(paths.contains("src/pricing.rs"));
        assert!(paths.contains("src/lib.rs"));
        assert!(paths.contains("src/discount.rs"));
        let kinds: Vec<(String, ChangedKind)> =
            changed.iter().map(|c| (c.path.clone(), c.kind)).collect();
        assert!(
            kinds
                .iter()
                .any(|(path, kind)| path == "src/discount.rs" && *kind == ChangedKind::Added),
            "new discount module should be reported as Added"
        );

        let ab = service
            .compare(
                report.session_id,
                Side::Version(report.version_a_round),
                Side::Version(report.version_b_round),
            )
            .expect("compare A2 vs B2");
        assert!(!ab.is_empty());

        let annotations = service
            .list_annotations(report.session_id, None)
            .expect("annotations");
        assert_eq!(annotations.len(), 2);
        assert!(
            annotations
                .iter()
                .all(|a| a.version_id() == report.version_a_round)
        );
        let assessed = annotations
            .iter()
            .find(|annotation| annotation.id() == report.pricing_annotation)
            .expect("pricing annotation");
        assert_eq!(assessed.assessments().len(), 1);
        assert_eq!(
            assessed.latest_assessment().map(|a| a.verdict),
            Some(rw_service::AssessmentVerdict::PartiallyAccepted)
        );
        assert_eq!(report.assessment_warnings.len(), 1);
        assert_eq!(report.assessment_warnings[0].0, report.pricing_annotation);
        assert!(
            report.assessment_warnings[0]
                .1
                .iter()
                .any(|w| w.code == rw_service::ValidationCode::InferenceInEvidence),
            "demo assessment should surface the inference-in-evidence warning"
        );
        assert_eq!(report.preferred_file.as_deref(), Some("src/pricing.rs"));

        let a2_dir = service
            .version_directory(report.session_id, report.version_a_round)
            .expect("A2 dir");
        assert!(a2_dir.join("src").join("discount.rs").is_file());

        // 重新运行同一演示目录应覆盖自己生成的仓库，而不是报错。
        let report_again = seed_demo_review(&service, &demo_dir, &|_| {}).expect("re-seed");
        assert_ne!(report_again.session_id, report.session_id);
    }
}
