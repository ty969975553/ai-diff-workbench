//! 私有快照库的底层对象写入（先按内容哈希判断私有库中是否已存在，不存在时通过
//! `write_buf_with_known_id` 写入主库；不经过 alternates）与 tree 遍历/查找。

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gix::ObjectId;
use gix::objs::tree::EntryKind;
use gix::objs::{Kind, Write as _};

use crate::error::{PersistenceError, Result};

/// 树中的一条文件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeFile {
    /// `/` 分隔的相对路径。
    pub(crate) path: String,
    /// 条目类型（Blob / BlobExecutable / Link / Commit）。
    pub(crate) kind: EntryKind,
    /// 对象 ID。
    pub(crate) oid: ObjectId,
}

/// Windows 保留设备名（大小写不敏感；`NUL.txt`、`con.foo` 等带扩展名形式同样保留）。
const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5",
    "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
    "LPT9",
];

/// 判断路径组件是否为 Windows 保留设备名（取首个 `.` 之前的部分，忽略大小写与尾部空格）。
fn is_windows_reserved_name(segment: &str) -> bool {
    let base = segment.split('.').next().unwrap_or(segment);
    let base = base.trim_end_matches([' ', '.']);
    if base.is_empty() {
        return false;
    }
    RESERVED_DEVICE_NAMES
        .iter()
        .any(|reserved| base.eq_ignore_ascii_case(reserved))
}

/// 校验相对路径：禁止绝对路径、反斜杠、空段、`.`/`..`、`.git`（大小写不敏感）、Windows
/// 非法字符（`< > : " | ? *` 与控制字符）、保留设备名（含带扩展名形式）、超长组件（>255
/// UTF-16 码元）与尾随点/空格。
pub(crate) fn validate_rel_path(path: &str) -> Result<()> {
    let invalid = |reason: &str| PersistenceError::InvalidPath(format!("{path}: {reason}"));
    if path.is_empty() {
        return Err(invalid("empty path"));
    }
    if path.len() > 4096 {
        return Err(invalid("path longer than 4096 bytes"));
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(invalid("absolute path or trailing separator"));
    }
    if path.contains('\\') {
        return Err(invalid("backslash separator not allowed"));
    }
    if path.contains('\0') {
        return Err(invalid("NUL byte not allowed"));
    }
    for segment in path.split('/') {
        if segment.is_empty() {
            return Err(invalid("empty path component"));
        }
        if segment == "." || segment == ".." {
            return Err(invalid("`.` or `..` component not allowed"));
        }
        if segment.eq_ignore_ascii_case(".git") {
            return Err(invalid("`.git` component not allowed"));
        }
        if segment.encode_utf16().count() > 255 {
            return Err(invalid("component longer than 255 UTF-16 code units"));
        }
        if segment.ends_with(' ') || segment.ends_with('.') {
            return Err(invalid("component must not end with dot or space"));
        }
        if segment.contains(':') {
            return Err(invalid("colon / ADS not allowed"));
        }
        if segment.chars().any(char::is_control) {
            return Err(invalid("control character not allowed"));
        }
        if segment
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(invalid("Windows illegal character"));
        }
        if is_windows_reserved_name(segment) {
            return Err(invalid("Windows reserved device name"));
        }
    }
    Ok(())
}

/// 校验一组相对路径：逐条校验、拒绝重复、大小写不敏感冲突以及文件/目录前缀冲突。
///
/// 用于写入 tree、物化与目录回写前的统一预校验，保证不会有两个在不同大小写文件系统上
/// 合并为同一物理路径的条目（RS-7）。
pub(crate) fn validate_path_set<'a, I>(paths: I) -> Result<()>
where
    I: IntoIterator<Item = &'a str>,
{
    let paths: Vec<&str> = paths.into_iter().collect();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for path in &paths {
        validate_rel_path(path)?;
        let lower = path.to_lowercase();
        if let Some(existing) = seen.get(&lower) {
            if existing == path {
                return Err(PersistenceError::InvalidPath(format!(
                    "duplicate path: {path}"
                )));
            }
            return Err(PersistenceError::InvalidPath(format!(
                "case-insensitive path collision: `{existing}` conflicts with `{path}`"
            )));
        }
        seen.insert(lower, (*path).to_owned());
    }
    let mut directories: BTreeMap<String, String> = BTreeMap::new();
    for path in &paths {
        let mut start = 0usize;
        while let Some(offset) = path[start..].find('/') {
            let slash = start + offset;
            let ancestor = &path[..slash];
            let lower = ancestor.to_lowercase();
            if let Some(existing) = seen.get(&lower) {
                return Err(PersistenceError::InvalidPath(format!(
                    "case-insensitive file/directory path conflict: `{existing}` conflicts with `{path}`"
                )));
            }
            if let Some(existing) = directories.get(&lower) {
                if existing != ancestor {
                    return Err(PersistenceError::InvalidPath(format!(
                        "case-insensitive directory collision: `{existing}` conflicts with `{ancestor}` in `{path}`"
                    )));
                }
            } else {
                directories.insert(lower, ancestor.to_owned());
            }
            start = slash + 1;
        }
    }
    Ok(())
}

/// 解析 40 位十六进制对象 ID。
pub(crate) fn parse_oid(hex: &str) -> Result<ObjectId> {
    ObjectId::from_hex(hex.as_bytes())
        .map_err(|_| PersistenceError::InvalidObjectId(hex.to_owned()))
}

/// 把对象写入私有主对象库；若同一对象已存在（例如多个层共享相同 blob）则直接复用。
///
/// 对象 ID 由内容确定性计算，因此重复内容只压缩/写入一次（PF-3）。
pub(crate) fn write_object_private(
    repo: &gix::Repository,
    kind: Kind,
    data: &[u8],
) -> Result<ObjectId> {
    let oid = gix::objs::compute_hash(repo.object_hash(), kind, data)?;
    if repo.objects.exists_without_refresh(&oid) {
        return Ok(oid);
    }
    repo.objects.write_buf_with_known_id(kind, data, oid)?;
    Ok(oid)
}

/// 写入 blob（私有主对象库）。
pub(crate) fn write_blob_private(repo: &gix::Repository, data: &[u8]) -> Result<ObjectId> {
    write_object_private(repo, Kind::Blob, data)
}

/// 写入一个 commit 对象（私有主对象库），时间取当前 UTC 秒。
pub(crate) fn write_commit_private(
    repo: &gix::Repository,
    tree: ObjectId,
    parents: &[ObjectId],
    message: &str,
) -> Result<ObjectId> {
    use gix::objs::WriteTo as _;
    let signature = gix::actor::Signature {
        name: "AI Review Workbench".into(),
        email: "workbench@local".into(),
        time: gix::date::Time {
            seconds: now_unix_secs(),
            offset: 0,
        },
    };
    let commit = gix::objs::Commit {
        tree,
        parents: parents.iter().copied().collect(),
        author: signature.clone(),
        committer: signature,
        encoding: None,
        message: message.into(),
        extra_headers: Vec::new(),
    };
    let mut buffer = Vec::new();
    commit.write_to(&mut buffer)?;
    write_object_private(repo, Kind::Commit, &buffer)
}

/// 由 `path -> (entry kind, oid)` 构造并写入全部 tree 对象，返回根 tree ID。
pub(crate) fn write_tree_private(
    repo: &gix::Repository,
    entries: &BTreeMap<String, (EntryKind, ObjectId)>,
) -> Result<ObjectId> {
    validate_path_set(entries.keys().map(String::as_str))?;
    let mut root: BTreeMap<String, TreeNode> = BTreeMap::new();
    for (path, (kind, oid)) in entries {
        let components: Vec<&str> = path.split('/').collect();
        insert_node(&mut root, &components, *kind, *oid, path)?;
    }
    write_tree_node(repo, &root)
}

enum TreeNode {
    Leaf(EntryKind, ObjectId),
    Dir(BTreeMap<String, TreeNode>),
}

fn insert_node(
    map: &mut BTreeMap<String, TreeNode>,
    components: &[&str],
    kind: EntryKind,
    oid: ObjectId,
    full_path: &str,
) -> Result<()> {
    let conflict =
        || PersistenceError::InvalidPath(format!("path conflict or duplicate: {full_path}"));
    let Some((first, rest)) = components.split_first() else {
        return Err(conflict());
    };
    if rest.is_empty() {
        if map.contains_key(*first) {
            return Err(conflict());
        }
        map.insert((*first).to_owned(), TreeNode::Leaf(kind, oid));
        return Ok(());
    }
    let entry = map
        .entry((*first).to_owned())
        .or_insert_with(|| TreeNode::Dir(BTreeMap::new()));
    match entry {
        TreeNode::Dir(children) => insert_node(children, rest, kind, oid, full_path),
        TreeNode::Leaf(_, _) => Err(conflict()),
    }
}

fn mode_bytes(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Tree => "40000",
        EntryKind::Blob => "100644",
        EntryKind::BlobExecutable => "100755",
        EntryKind::Link => "120000",
        EntryKind::Commit => "160000",
    }
}

fn write_tree_node(repo: &gix::Repository, map: &BTreeMap<String, TreeNode>) -> Result<ObjectId> {
    let mut items: Vec<(String, bool, EntryKind, ObjectId)> = Vec::with_capacity(map.len());
    for (name, node) in map {
        match node {
            TreeNode::Leaf(kind, oid) => items.push((name.clone(), false, *kind, *oid)),
            TreeNode::Dir(children) => {
                let oid = write_tree_node(repo, children)?;
                items.push((name.clone(), true, EntryKind::Tree, oid));
            }
        }
    }
    items.sort_by(|a, b| gix::objs::tree::name_order(a.0.as_bytes(), a.1, b.0.as_bytes(), b.1));
    let mut data = Vec::new();
    for (name, _is_tree, kind, oid) in items {
        data.extend_from_slice(mode_bytes(kind).as_bytes());
        data.push(b' ');
        data.extend_from_slice(name.as_bytes());
        data.push(0);
        data.extend_from_slice(oid.as_bytes());
    }
    write_object_private(repo, Kind::Tree, &data)
}

/// 递归遍历 tree，返回按路径排序的全部非 tree 条目（含 gitlink）。
pub(crate) fn walk_tree(repo: &gix::Repository, tree_id: ObjectId) -> Result<Vec<TreeFile>> {
    let mut out = Vec::new();
    walk_tree_inner(repo, tree_id, "", &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn walk_tree_inner(
    repo: &gix::Repository,
    tree_id: ObjectId,
    prefix: &str,
    out: &mut Vec<TreeFile>,
) -> Result<()> {
    let tree = repo.find_tree(tree_id)?;
    for entry in tree.iter() {
        let entry = entry?;
        let name = entry.filename().to_string();
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.kind();
        if kind == EntryKind::Tree {
            walk_tree_inner(repo, entry.oid().to_owned(), &path, out)?;
        } else {
            out.push(TreeFile {
                path,
                kind,
                oid: entry.oid().to_owned(),
            });
        }
    }
    Ok(())
}

/// 在 tree 中查找指定相对路径的条目。
pub(crate) fn lookup_entry(
    repo: &gix::Repository,
    tree_id: ObjectId,
    path: &str,
) -> Result<Option<(EntryKind, ObjectId)>> {
    let components: Vec<&str> = path.split('/').collect();
    let mut current = tree_id;
    for (index, component) in components.iter().enumerate() {
        let is_last = index + 1 == components.len();
        let tree = repo.find_tree(current)?;
        let mut found: Option<(EntryKind, ObjectId)> = None;
        for entry in tree.iter() {
            let entry = entry?;
            let name: &[u8] = entry.filename().as_ref();
            if name == component.as_bytes() {
                found = Some((entry.kind(), entry.oid().to_owned()));
                break;
            }
        }
        match found {
            None => return Ok(None),
            Some((kind, oid)) => {
                if is_last {
                    return Ok(Some((kind, oid)));
                }
                if kind != EntryKind::Tree {
                    return Ok(None);
                }
                current = oid;
            }
        }
    }
    Ok(None)
}

/// 解析 commit ID 并返回其 tree ID。
pub(crate) fn commit_tree(
    repo: &gix::Repository,
    commit_hex: &str,
) -> Result<(ObjectId, ObjectId)> {
    let commit_oid = parse_oid(commit_hex)?;
    let commit = repo.find_commit(commit_oid)?;
    let tree = commit.tree_id()?.detach();
    Ok((commit_oid, tree))
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// 判断是否为可执行 blob。
pub(crate) fn is_executable(kind: EntryKind) -> bool {
    kind == EntryKind::BlobExecutable
}
