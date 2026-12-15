//! 内部工具：路径校验与规范化、字节转字符串、模式分类。

use std::path::{Path, PathBuf};

use crate::error::GitError;

/// 将字节序列按 UTF-8 有损转换为字符串（git 路径 / 提交消息可能是任意字节）。
pub(crate) fn lossy(bytes: impl AsRef<[u8]>) -> String {
    String::from_utf8_lossy(bytes.as_ref()).into_owned()
}

/// 把路径分隔符统一为 `/`。
pub(crate) fn to_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// 校验并规范化调用方传入的仓库相对路径。
///
/// 规则：拒绝空路径、绝对路径、`.` / `..` 组件、空组件（重复或首尾 `/`）以及包含 `:` 的组件
/// （Windows 盘符与 ADS）。反斜杠被转换为 `/`。返回规范化后的 `/` 分隔路径。
pub(crate) fn validate_rel_path(path: &str) -> Result<String, GitError> {
    let invalid = |reason: &str| GitError::InvalidPath {
        path: path.to_owned(),
        reason: reason.to_owned(),
    };
    let normalized = to_slashes(path);
    if normalized.is_empty() {
        return Err(invalid("路径为空"));
    }
    if normalized.starts_with('/') {
        return Err(invalid("不允许绝对路径"));
    }
    for component in normalized.split('/') {
        if component.is_empty() {
            return Err(invalid("包含空的路径组件"));
        }
        if component == "." || component == ".." {
            return Err(invalid("不允许 `.` 或 `..` 路径组件"));
        }
        if component.contains(':') {
            return Err(invalid("路径组件包含非法字符 `:`"));
        }
    }
    Ok(normalized)
}

/// 去掉 Windows verbatim 前缀（`\\?\` 或 `\\?\UNC\`），得到普通路径形式。
pub(crate) fn normalize_fs_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// 把 gix index 模式归为粗粒度类别，用于区分 TypeChange 与普通 Modified。
pub(crate) fn index_mode_category(mode: gix::index::entry::Mode) -> u8 {
    use gix::index::entry::Mode;
    if mode == Mode::SYMLINK {
        1
    } else if mode == Mode::COMMIT {
        2
    } else if mode == Mode::DIR {
        3
    } else {
        0
    }
}

/// 把 tree 条目模式归为粗粒度类别，用于区分 TypeChange 与普通 Modified。
pub(crate) fn entry_mode_category(mode: gix::object::tree::EntryMode) -> u8 {
    if mode.is_link() {
        1
    } else if mode.is_commit() {
        2
    } else if mode.is_tree() {
        3
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rel_path_accepts_and_normalizes() {
        assert_eq!(validate_rel_path("a/b.txt").unwrap(), "a/b.txt");
        assert_eq!(validate_rel_path("dir\\file.txt").unwrap(), "dir/file.txt");
    }

    #[test]
    fn validate_rel_path_rejects_unsafe_paths() {
        for bad in [
            "", "/abs", "a//b", "a/./b", "../x", "a/../b", "C:/x", "a/b:c", "a/",
        ] {
            assert!(validate_rel_path(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        let p = Path::new(r"\\?\E:\code\repo\.git");
        assert_eq!(normalize_fs_path(p), PathBuf::from(r"E:\code\repo\.git"));
        let unc = Path::new(r"\\?\UNC\server\share\repo");
        assert_eq!(
            normalize_fs_path(unc),
            PathBuf::from(r"\\server\share\repo")
        );
    }
}
