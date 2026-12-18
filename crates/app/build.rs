//! 构建脚本：在 Windows 上把版本信息与发布者元数据嵌入 `review-workbench.exe`，
//! 并把当前 Git commit 短哈希写入编译期环境变量 `RW_GIT_COMMIT_HASH`。

#![allow(clippy::print_stdout)]

use std::process::Command;

/// 解析当前 Git commit 短哈希（优先 `GITHUB_SHA`，其次 `git rev-parse --short HEAD`）。
fn git_commit_hash() -> String {
    if let Ok(sha) = std::env::var("GITHUB_SHA") {
        let trimmed = sha.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().take(7).collect();
        }
    }
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output();
    if let Ok(output) = output
        && output.status.success()
    {
        let hash = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !hash.is_empty() {
            return hash;
        }
    }
    "unknown".to_string()
}

fn main() {
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rustc-env=RW_GIT_COMMIT_HASH={}", git_commit_hash());

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=review-workbench.rc");
        // 资源编译失败不阻断构建（例如缺少 Windows SDK），但会在可执行文件属性中体现。
        if let Err(error) =
            embed_resource::compile("review-workbench.rc", embed_resource::NONE).manifest_optional()
        {
            println!("cargo:warning=embed Windows resources failed: {error:?}");
        }
    }
}
