//! 右侧 Review 面板所在列的应用层外壳：审阅工具条、审批阶段条、校验 / 重定位提示与
//! `rw-ui-review::ReviewPanel` 实体。
//!
//! 面板主体（批注列表、AI 评估、人工决策、审批区、新建批注编辑器）由 `rw-ui-review`
//! 负责渲染并通过事件发出意图；本模块只渲染宿主提供的操作按钮与提示文本。

use gpui::{AnyElement, Context, IntoElement, ParentElement as _, Styled as _, div, px};
use gpui_kit::component::h_flex;
use rw_service::{ApprovalState, ReviewApproval};

use crate::render::{UiPalette, toolbar_button_window, v_sep};
use crate::review_model::{
    NoticeLevel, approval_state_label, approval_step_action, service_approval_action_label,
};
use crate::workbench::{SessionState, Workbench};

/// 面板提示文本的最大显示字符数（完整内容仍写入状态栏与日志）。
const MAX_NOTICE_CHARS: usize = 220;

impl Workbench {
    /// 非会话模式下右侧面板的占位提示（保持三栏宽度状态在应用会话内稳定）。
    pub(crate) fn render_review_placeholder(&self, palette: UiPalette) -> AnyElement {
        div()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .bg(palette.background)
            .border_l_1()
            .border_color(palette.border)
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(palette.foreground)
                    .child("Review 面板"),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.muted_foreground)
                    .child("打开或创建 Review 会话后在此显示批注、AI 技术评估与审批"),
            )
            .into_any_element()
    }

    /// 渲染右侧 Review 面板列（会话模式下显示）。
    pub(crate) fn render_review_column(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = div()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .bg(palette.background)
            .text_color(palette.foreground);
        column = column.child(self.render_review_toolbar(state, palette, cx));
        column = column.child(self.render_approval_strip(state, palette, cx));
        if let Some(notice) = &state.review.notice {
            column = column.child(render_notice_row(notice, palette));
        }
        column
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .w_full()
                    .child(self.review_panel.clone()),
            )
            .into_any_element()
    }

    /// 审阅工具条：导入 AI 评估、文件批注、全局批注、收起面板。
    fn render_review_toolbar(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = h_flex()
            .h(px(32.0))
            .w_full()
            .flex_none()
            .px(px(8.0))
            .gap(px(4.0))
            .items_center()
            .bg(palette.title_bar)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(palette.muted_foreground)
                    .child("审阅"),
            )
            .child(v_sep(palette))
            .child(toolbar_button_window(
                "review-import-assessment",
                "导入 AI 评估",
                false,
                true,
                palette,
                cx,
                |this, _window, cx| this.import_selected_assessment(cx),
            ))
            .child(toolbar_button_window(
                "review-file-annotation",
                "文件批注",
                state
                    .review
                    .composer
                    .as_ref()
                    .is_some_and(|context| context.file.is_some() && context.side.is_none()),
                true,
                palette,
                cx,
                |this, window, cx| this.open_file_annotation_composer(window, cx),
            ))
            .child(toolbar_button_window(
                "review-global-annotation",
                "全局批注",
                state
                    .review
                    .composer
                    .as_ref()
                    .is_some_and(|context| context.file.is_none()),
                true,
                palette,
                cx,
                |this, window, cx| this.open_global_annotation_composer(window, cx),
            ))
            .child(div().flex_1());
        if state.review.loading {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(px(10.0))
                    .text_color(palette.muted_foreground)
                    .child("读取批注…"),
            );
        }
        row = row.child(toolbar_button_window(
            "review-collapse",
            "收起",
            false,
            true,
            palette,
            cx,
            |this, _window, cx| this.toggle_review_panel(cx),
        ));
        row.into_any_element()
    }

    /// 审批阶段条：显示当前审批状态、已批准版本与可推进的下一阶段按钮。
    fn render_approval_strip(
        &self,
        state: &SessionState,
        palette: UiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let approval = state
            .review
            .snapshot
            .as_ref()
            .map(|snapshot| &snapshot.approval);
        let approval_state = approval
            .map(|approval| approval.state().clone())
            .unwrap_or(ApprovalState::Draft);
        let mut row = h_flex()
            .min_h(px(30.0))
            .w_full()
            .flex_none()
            .px(px(8.0))
            .py(px(3.0))
            .gap(px(6.0))
            .items_center()
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(palette.foreground)
                    .child(format!("审批：{}", approval_state_label(&approval_state))),
            );
        if let Some(version_id) = approval.and_then(approved_version) {
            let label = state
                .version_model
                .infos()
                .iter()
                .find(|info| info.id == version_id)
                .map(|info| info.label.clone())
                .unwrap_or_else(|| version_id.to_string().chars().take(8).collect());
            row = row.child(
                div()
                    .flex_none()
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .bg(palette.green.opacity(0.18))
                    .text_size(px(10.5))
                    .text_color(palette.green)
                    .child(format!("版本 {label} ✓")),
            );
        }
        if let Some((action, label)) = approval_step_action(&approval_state) {
            let step_tip = format!("推进审批阶段：{}", service_approval_action_label(&action));
            row = row
                .child(toolbar_button_window(
                    "review-approval-step",
                    label,
                    true,
                    true,
                    palette,
                    cx,
                    |this, _window, cx| this.start_approval_step(cx),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.0))
                        .text_color(palette.muted_foreground)
                        .child(step_tip),
                );
        } else if matches!(approval_state, ApprovalState::HumanReview) {
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(10.0))
                    .text_color(palette.muted_foreground)
                    .child("在下方审批区批准当前版本或请求修改"),
            );
        } else {
            row = row.child(div().flex_1());
        }
        row.into_any_element()
    }
}

/// 读取审批状态中已批准的版本。
fn approved_version(approval: &ReviewApproval) -> Option<rw_service::VersionId> {
    approval.approved_version()
}

/// 渲染校验报告 / 重定位结果 / 错误提示条。
fn render_notice_row(notice: &crate::review_model::ReviewNotice, palette: UiPalette) -> AnyElement {
    let (color, background) = match notice.level {
        NoticeLevel::Info => (palette.blue, palette.blue.opacity(0.12)),
        NoticeLevel::Warning => (palette.yellow, palette.yellow.opacity(0.14)),
        NoticeLevel::Error => (palette.red, palette.red.opacity(0.14)),
    };
    div()
        .w_full()
        .flex_none()
        .px(px(8.0))
        .py(px(4.0))
        .bg(background)
        .border_b_1()
        .border_color(palette.border)
        .text_size(px(10.5))
        .line_height(px(15.0))
        .text_color(color)
        .child(clip_notice(&notice.text))
        .into_any_element()
}

/// 截断提示文本到可读长度（完整内容保留在状态栏与日志中）。
fn clip_notice(text: &str) -> String {
    if text.chars().count() <= MAX_NOTICE_CHARS {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(MAX_NOTICE_CHARS).collect();
    clipped.push('…');
    clipped
}
