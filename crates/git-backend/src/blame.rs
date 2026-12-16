//! 文件逐行 blame：由 `rw-git-backend` 集中执行只读 `git blame --porcelain`。
//!
//! 说明：gix 0.91 自带的 blame 只接受提交版本，无法把工作区未提交改动标注为「未提交」；
//! 这里调用只读的 `git blame --porcelain`（不写 index / refs / 工作区），工作区有未提交
//! 修改时对应行的 `commit` 为 `None`。工作区文件缺失（已删除）时回退为 HEAD 版本。

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::error::GitError;
use crate::repo::GitRepo;
use crate::types::{BlameLine, FileBlame};
use crate::util::validate_rel_path;

/// blame 解析出的单行信息。
struct RawBlameLine {
    line: u32,
    sha: String,
    author: String,
    author_time: i64,
    summary: String,
}

/// `--porcelain` 元数据（首次出现某个提交时输出，后续同提交的行不再重复）。
#[derive(Default, Clone)]
struct BlameMeta {
    author: String,
    author_time: i64,
    summary: String,
}

impl GitRepo {
    /// 计算文件的逐行 blame（工作区内容，含未提交改动）。
    ///
    /// - 工作区文件存在：`git blame -M --porcelain -- <path>`；
    /// - 工作区文件缺失（已删除）：回退 `git blame -M --porcelain HEAD -- <path>`；
    /// - bare 仓库：`git --git-dir=<git_dir> blame -M --porcelain HEAD -- <path>`；
    /// - 未跟踪文件 / git 不可用 / 命令失败返回 [`GitError::Blame`]；
    /// - `cancel` 置位时终止 git 子进程并返回 [`GitError::Cancelled`]。
    pub fn blame_file(&self, path: &str, cancel: &AtomicBool) -> Result<FileBlame, GitError> {
        let rel = validate_rel_path(path)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(GitError::Cancelled);
        }
        let bytes = match &self.workdir {
            Some(workdir) => {
                let worktree_args = blame_args(workdir, None, &rel);
                match run_git_blame(&worktree_args, &rel, cancel) {
                    Ok(bytes) => bytes,
                    Err(GitError::Cancelled) => return Err(GitError::Cancelled),
                    Err(worktree_error) => {
                        // 工作区文件不存在（已删除）时回退为 HEAD 版本。
                        let head_args = blame_args(workdir, Some("HEAD"), &rel);
                        match run_git_blame(&head_args, &rel, cancel) {
                            Ok(bytes) => bytes,
                            Err(GitError::Cancelled) => return Err(GitError::Cancelled),
                            Err(_) => return Err(worktree_error),
                        }
                    }
                }
            }
            None => {
                let bare_args = bare_blame_args(&self.git_dir, &rel);
                run_git_blame(&bare_args, &rel, cancel)?
            }
        };
        let raw = parse_porcelain(&bytes);
        // 同一提交可能有很多行，缩写 ID 每个提交只解析一次。
        let repo = self.local();
        let mut short_ids: HashMap<String, String> = HashMap::new();
        let mut lines = Vec::with_capacity(raw.len());
        for entry in raw {
            let uncommitted = is_null_sha(&entry.sha);
            let (commit, short_commit) = if uncommitted {
                (None, String::new())
            } else {
                let short = short_ids
                    .entry(entry.sha.clone())
                    .or_insert_with(|| commit_short_id(&repo, &entry.sha))
                    .clone();
                (Some(entry.sha.clone()), short)
            };
            lines.push(BlameLine {
                line: entry.line,
                commit,
                short_commit,
                author: entry.author,
                author_time: entry.author_time,
                summary: entry.summary,
            });
        }
        lines.sort_by_key(|line| line.line);
        Ok(FileBlame { path: rel, lines })
    }
}

/// 工作区 blame 的参数（`git -C <workdir> blame -M --porcelain [<rev>] -- <path>`）。
fn blame_args(workdir: &Path, revision: Option<&str>, path: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "-C".into(),
        workdir.as_os_str().to_os_string(),
        "blame".into(),
        "-M".into(),
        "--porcelain".into(),
    ];
    if let Some(revision) = revision {
        args.push(revision.into());
    }
    args.push("--".into());
    args.push(path.into());
    args
}

/// bare 仓库 blame 的参数（`git --git-dir=<git_dir> blame -M --porcelain HEAD -- <path>`）。
fn bare_blame_args(git_dir: &Path, path: &str) -> Vec<OsString> {
    let mut git_dir_arg = OsString::from("--git-dir=");
    git_dir_arg.push(git_dir.as_os_str());
    vec![
        git_dir_arg,
        "blame".into(),
        "-M".into(),
        "--porcelain".into(),
        "HEAD".into(),
        "--".into(),
        path.into(),
    ]
}

/// 运行 `git` 并读取全部 stdout；按 `cancel` 轮询，可中止子进程。
fn run_git_blame(args: &[OsString], path: &str, cancel: &AtomicBool) -> Result<Vec<u8>, GitError> {
    let fail = |message: String| GitError::Blame {
        path: path.to_owned(),
        message,
    };
    let mut command = Command::new("git");
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // GUI 子系统可执行文件启动控制台程序时不希望弹出黑色窗口。
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| fail(format!("无法启动 git：{error}")))?;
    // 独立线程读取 stdout / stderr，避免大输出填满管道导致子进程阻塞。
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| fail("无法读取 git stdout".to_string()))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| fail("无法读取 git stderr".to_string()))?;
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return Err(GitError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(fail(format!("等待 git 进程失败：{error}")));
            }
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
        let message = if message.is_empty() {
            format!("git blame 退出码 {:?}", status.code())
        } else {
            message
        };
        return Err(fail(message));
    }
    Ok(stdout)
}

/// 解析 `git blame --porcelain` 输出为逐行条目（按输出顺序）。
///
/// 格式：每条被 blame 的行以 `<40 位 sha> <原行号> <目标行号> [<组行数>]` 开头，首次出现
/// 某提交时跟随 `author` / `author-time` / `summary` 等元数据行，再跟一行以 `\t` 开头的
/// 原始行内容；同一提交后续行只重复头行与内容行。
fn parse_porcelain(bytes: &[u8]) -> Vec<RawBlameLine> {
    let mut metas: HashMap<String, BlameMeta> = HashMap::new();
    let mut out = Vec::new();
    let mut pending: Option<(String, u32)> = None;
    for raw in bytes.split(|&b| b == b'\n') {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        if raw.strip_prefix(b"\t").is_some() {
            if let Some((sha, line)) = pending.take()
                && line > 0
            {
                let meta = metas.get(&sha).cloned().unwrap_or_default();
                out.push(RawBlameLine {
                    line,
                    sha,
                    author: meta.author,
                    author_time: meta.author_time,
                    summary: meta.summary,
                });
            }
            continue;
        }
        if raw.len() > 41 && raw[40] == b' ' && raw[..40].iter().all(u8::is_ascii_hexdigit) {
            let sha = String::from_utf8_lossy(&raw[..40]).to_ascii_lowercase();
            let rest = String::from_utf8_lossy(&raw[41..]);
            let mut parts = rest.split_whitespace();
            let _original_line = parts.next();
            let final_line: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            pending = Some((sha, final_line));
            continue;
        }
        if let Some(rest) = raw.strip_prefix(b"author ")
            && let Some((sha, _)) = &pending
        {
            metas.entry(sha.clone()).or_default().author =
                String::from_utf8_lossy(rest).into_owned();
        } else if let Some(rest) = raw.strip_prefix(b"author-time ")
            && let Some((sha, _)) = &pending
        {
            metas.entry(sha.clone()).or_default().author_time =
                String::from_utf8_lossy(rest).trim().parse().unwrap_or(0);
        } else if let Some(rest) = raw.strip_prefix(b"summary ")
            && let Some((sha, _)) = &pending
        {
            metas.entry(sha.clone()).or_default().summary =
                String::from_utf8_lossy(rest).into_owned();
        }
    }
    out
}

/// 是否为「未提交」的占位提交 ID（40 个 0）。
fn is_null_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b == b'0')
}

/// 计算缩写提交 ID（与提交日志相同的 `shorten_or_id` 规则，至少 7 位）。
///
/// 解析不到提交对象（例如极端情况下提交不在本地对象库）时退回前 7 位十六进制。
fn commit_short_id(repo: &gix::Repository, sha: &str) -> String {
    gix::ObjectId::from_hex(sha.as_bytes())
        .ok()
        .and_then(|id| repo.find_commit(id).ok())
        .map(|commit| commit.id().shorten_or_id().to_string())
        .unwrap_or_else(|| sha.chars().take(7).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repeated_commit_headers_and_uncommitted_lines() {
        let sample = concat!(
            "1111111111111111111111111111111111111111 1 1 2\n",
            "author Alice\n",
            "author-mail <a@example.com>\n",
            "author-time 1700000000\n",
            "author-tz +0800\n",
            "summary init commit\n",
            "boundary\n",
            "filename f.txt\n",
            "\tline1\n",
            "1111111111111111111111111111111111111111 2 2\n",
            "\tline2\n",
            "0000000000000000000000000000000000000000 3 3 1\n",
            "author Not Committed Yet\n",
            "author-time 1700000099\n",
            "summary Version of f.txt from f.txt\n",
            "\tlocal change\n"
        );
        let lines = parse_porcelain(sample.as_bytes());
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].line, 1);
        assert_eq!(lines[0].author, "Alice");
        assert_eq!(lines[0].author_time, 1_700_000_000);
        assert_eq!(lines[0].summary, "init commit");
        assert_eq!(lines[1].line, 2);
        assert_eq!(lines[1].author, "Alice");
        assert_eq!(lines[2].line, 3);
        assert!(is_null_sha(&lines[2].sha));
    }

    #[test]
    fn null_sha_is_recognised() {
        assert!(is_null_sha(&"0".repeat(40)));
        assert!(!is_null_sha("1111111111111111111111111111111111111111"));
        assert!(!is_null_sha("short"));
    }
}
