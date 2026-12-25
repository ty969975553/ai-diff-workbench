//! 「关于」里的点赞：在 GitHub 上 Star 仓库并关注作者。
//!
//! GitHub 不允许匿名 Star / Follow，因此自动操作需要用户自己的 GitHub Token
//! （不内置、不写磁盘，仅保存在本次运行内存，或读取 `GH_TOKEN` / `GITHUB_TOKEN` 环境变量）。
//! 没有 Token 时仍可在 GitHub 页面手动 Star / Follow。

use std::time::Duration;

use serde_json::Value;

use crate::updater::CURRENT_VERSION;

/// 仓库所有者（同时是作者用户名）。
pub(crate) const REPO_OWNER: &str = "ty969975553";
/// 仓库名。
pub(crate) const REPO_NAME: &str = "ai-diff-workbench";
/// 仓库主页。
pub(crate) const REPO_URL: &str = "https://github.com/ty969975553/ai-diff-workbench";
/// 作者 GitHub 主页。
pub(crate) const AUTHOR_URL: &str = "https://github.com/ty969975553";

/// 点赞结果（Star 与 Follow 分别报告成功 / 失败）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LikeOutcome {
    /// 当前 Token 对应的 GitHub 登录名。
    pub login: String,
    /// Star 仓库是否成功。
    pub star_ok: bool,
    /// 关注作者是否成功。
    pub follow_ok: bool,
    /// 当前登录用户就是作者本人，跳过关注。
    pub follow_skipped_self: bool,
    /// 失败原因列表（可能为部分失败）。
    pub errors: Vec<String>,
}

impl LikeOutcome {
    /// 生成给界面显示的一句话结果与是否属于错误 / 部分失败。
    pub(crate) fn summary(&self) -> (String, bool) {
        let star = if self.star_ok {
            "已 Star 仓库"
        } else {
            "Star 仓库未成功"
        };
        let follow = if self.follow_ok {
            "已关注作者"
        } else if self.follow_skipped_self {
            "当前登录为作者本人，无需关注"
        } else {
            "关注作者未成功"
        };
        let all_ok = self.star_ok && (self.follow_ok || self.follow_skipped_self);
        let mut message = format!("GitHub 账号 @{}：{star}，{follow}", self.login);
        if !self.errors.is_empty() {
            message.push('；');
            message.push_str(&self.errors.join("；"));
        }
        (message, !all_ok)
    }
}

/// 读取环境变量里的 GitHub Token（`GH_TOKEN` 优先，其次 `GITHUB_TOKEN`）。
pub(crate) fn env_token() -> Option<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .find_map(|key| std::env::var(key).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 使用 Token 执行：读取登录用户 → Star 仓库 → 关注作者（作者本人账号跳过关注）。
///
/// 网络 / Token 无效等无法继续时返回 `Err`；Star / Follow 的单步失败记录在
/// [`LikeOutcome::errors`] 中，便于提示用户缺少哪些 scope。
pub(crate) fn like_repo_and_follow(token: &str) -> Result<LikeOutcome, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(format!("ai-diff-workbench/{CURRENT_VERSION}"))
        .build()
        .map_err(|error| format!("无法创建 GitHub 请求：{error}"))?;

    let user_resp = auth_request(client.get("https://api.github.com/user"), token)
        .send()
        .map_err(|error| format!("无法连接 GitHub API：{error}"))?;
    let status = user_resp.status();
    let body = user_resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(describe_error("读取 GitHub 账号", status.as_u16(), &body));
    }
    let login = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("login")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    if login.is_empty() {
        return Err("GitHub API 未返回登录用户名".to_string());
    }

    let mut outcome = LikeOutcome {
        login: login.clone(),
        star_ok: false,
        follow_ok: false,
        follow_skipped_self: false,
        errors: Vec::new(),
    };

    // Star 仓库。
    let star_url = format!("https://api.github.com/user/starred/{REPO_OWNER}/{REPO_NAME}");
    match auth_request(client.put(star_url), token).send() {
        Ok(response) => {
            let status = response.status();
            if status.is_success() {
                outcome.star_ok = true;
            } else {
                let body = response.text().unwrap_or_default();
                outcome
                    .errors
                    .push(describe_error("Star 仓库", status.as_u16(), &body));
            }
        }
        Err(error) => outcome.errors.push(format!("Star 仓库请求失败：{error}")),
    }

    // 关注作者（当前账号就是作者本人时跳过，GitHub 不允许关注自己）。
    if login.eq_ignore_ascii_case(REPO_OWNER) {
        outcome.follow_skipped_self = true;
    } else {
        let follow_url = format!("https://api.github.com/user/following/{REPO_OWNER}");
        match auth_request(client.put(follow_url), token).send() {
            Ok(response) => {
                let status = response.status();
                if status.is_success() {
                    outcome.follow_ok = true;
                } else {
                    let body = response.text().unwrap_or_default();
                    outcome
                        .errors
                        .push(describe_error("关注作者", status.as_u16(), &body));
                }
            }
            Err(error) => outcome.errors.push(format!("关注作者请求失败：{error}")),
        }
    }

    Ok(outcome)
}

/// 给请求加上 GitHub API 认证与推荐请求头。
fn auth_request(
    builder: reqwest::blocking::RequestBuilder,
    token: &str,
) -> reqwest::blocking::RequestBuilder {
    builder
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
}

/// 把 GitHub API 错误状态转换为用户可操作的中文说明。
fn describe_error(step: &str, status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .map(|message| {
            let mut chars = message.chars();
            let short: String = chars.by_ref().take(80).collect();
            short
        });
    let suffix = detail.map_or_else(String::new, |message| format!("（{message}）"));
    match status {
        401 => format!("{step}失败：Token 无效或已过期（401），请重新生成 Token{suffix}"),
        403 => format!(
            "{step}失败：权限不足或被限流（403），Classic PAT 需勾选 public_repo 与 user:follow{suffix}"
        ),
        404 => format!("{step}失败：未找到目标或 Token 无权访问（404）{suffix}"),
        422 => format!("{step}失败：请求无法处理（422）{suffix}"),
        other => format!("{step}失败（HTTP {other}）{suffix}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{LikeOutcome, describe_error, env_token};

    fn outcome(star_ok: bool, follow_ok: bool, skip_self: bool) -> LikeOutcome {
        LikeOutcome {
            login: "alice".to_string(),
            star_ok,
            follow_ok,
            follow_skipped_self: skip_self,
            errors: Vec::new(),
        }
    }

    #[test]
    fn summary_reports_full_and_partial_success() {
        let (message, is_error) = outcome(true, true, false).summary();
        assert_eq!(message, "GitHub 账号 @alice：已 Star 仓库，已关注作者");
        assert!(!is_error);

        let (message, is_error) = outcome(true, false, true).summary();
        assert_eq!(
            message,
            "GitHub 账号 @alice：已 Star 仓库，当前登录为作者本人，无需关注"
        );
        assert!(!is_error);

        let mut partial = outcome(true, false, false);
        partial.errors.push("关注作者失败：权限不足".to_string());
        let (message, is_error) = partial.summary();
        assert!(message.contains("关注作者未成功"));
        assert!(message.contains("权限不足"));
        assert!(is_error);
    }

    #[test]
    fn error_messages_map_statuses_and_include_api_message() {
        assert!(describe_error("Star 仓库", 401, "{}").contains("Token 无效或已过期"));
        assert!(
            describe_error("关注作者", 403, r#"{"message":"Resource not accessible"}"#)
                .contains("public_repo 与 user:follow")
        );
        assert!(
            describe_error("关注作者", 403, r#"{"message":"Resource not accessible"}"#)
                .contains("Resource not accessible")
        );
        assert!(describe_error("Star 仓库", 500, "{}").contains("HTTP 500"));
    }

    #[test]
    fn env_token_trims_blank_values() {
        // 不依赖外部环境：只验证返回值的形状（None 或非空字符串）。
        if let Some(token) = env_token() {
            assert!(!token.is_empty());
            assert_eq!(token.trim(), token);
        }
    }
}
