//! 私有快照库的底层对象写入（强制写入主库 `repo.objects.write_buf`，不经过 alternates）
//! 与 tree 遍历/查找。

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

/// 校验相对路径：禁止绝对路径、反斜杠、空段、`.`/`..`、`.git`、冒号、控制字符与尾随点/空格。
pub(crate) fn validate_rel_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > 4096
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains('\0')
    {
        return Err(PersistenceError::InvalidPath(path.to_owned()));
    }
    for segment in path.split('/') {
        let invalid = segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment == ".git"
            || segment.contains(':')
            || segment.chars().any(char::is_control)
            || segment.ends_with(' ')
            || segment.ends_with('.');
        if invalid {
            return Err(PersistenceError::InvalidPath(path.to_owned()));
        }
    }
    Ok(())
}

/// 解析 40 位十六进制对象 ID。
pub(crate) fn parse_oid(hex: &str) -> Result<ObjectId> {
    ObjectId::from_hex(hex.as_bytes())
        .map_err(|_| PersistenceError::InvalidObjectId(hex.to_owned()))
}

/// 强制把一个对象写入私有主对象库（`write_buf` 不检查 alternate 是否已有该对象）。
pub(crate) fn write_object_private(
    repo: &gix::Repository,
    kind: Kind,
    data: &[u8],
) -> Result<ObjectId> {
    Ok(repo.objects.write_buf(kind, data)?)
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
    let mut root: BTreeMap<String, TreeNode> = BTreeMap::new();
    for (path, (kind, oid)) in entries {
        validate_rel_path(path)?;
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
