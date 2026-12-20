use super::{Group, Item, Path, PathBuf, Set, Value, files, json, t};
use std::collections::HashSet;

pub(super) fn label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or(path)
        .to_owned()
}
pub(super) fn same(a: &str, b: &str) -> bool {
    files::path_key(Path::new(a)) == files::path_key(Path::new(b))
}
pub(super) fn allowed(path: &str, root: &str) -> bool {
    if !Path::new(path).is_absolute() || !Path::new(root).is_absolute() {
        return false;
    }
    if same(path, root) {
        return true;
    }
    if !Path::new(&files::path_key(Path::new(path))).starts_with(files::path_key(Path::new(root))) {
        return false;
    }
    match (std::fs::canonicalize(path), std::fs::canonicalize(root)) {
        (Ok(child), Ok(parent)) => child.starts_with(parent),
        _ => false,
    }
}
pub(super) fn in_scope(path: &str, roots: &[String]) -> bool {
    Path::new(path).is_absolute() && (roots.is_empty() || roots.iter().any(|r| allowed(path, r)))
}
pub(super) struct Seed {
    id: String,
    root: String,
    path: String,
    title: String,
    saved: bool,
}
impl Seed {
    fn new(root: String) -> Self {
        Self {
            title: label(&root),
            path: root.clone(),
            root,
            id: String::new(),
            saved: false,
        }
    }
}
pub(super) fn bind(s: Set<Seed>) -> Set {
    Set {
        id: s.id,
        active: s.active,
        title: s.title,
        mode: s.mode,
        groups: s
            .groups
            .into_iter()
            .map(|seed| {
                let mut g = Group::temporary(seed.root);
                if seed.saved {
                    g.id = seed.id;
                    g.title = seed.title;
                    g.path = seed.path;
                    g.saved = true;
                }
                g
            })
            .collect(),
    }
}
pub(super) fn definitions(
    storage: &Path,
    roots: &[String],
    paths: Vec<String>,
) -> Result<Vec<Set<Seed>>, String> {
    if !paths.is_empty() {
        let mut groups = Vec::new();
        for path in paths {
            if !in_scope(&path, roots) || !Path::new(&path).is_dir() {
                return Err(t("请选择有效的文件夹。", "Choose an existing folder.").into());
            }
            if !groups.iter().any(|g: &Seed| same(&g.root, &path)) {
                groups.push(Seed::new(path));
            }
        }
        return Ok(vec![Set {
            id: String::new(),
            title: t("临时映射", "Temporary board").into(),
            mode: 0,
            active: 0,
            groups,
        }]);
    }
    let mut sets = vec![];
    for window in crate::desktop_data::mapping_windows(storage)? {
        let Some(tabs) = window["tabs"].as_array() else {
            continue;
        };
        let mut groups = vec![];
        for tab in tabs {
            let (Some(root), Some(id)) = (tab["root"].as_str(), tab["id"].as_str()) else {
                continue;
            };
            if !in_scope(root, roots) {
                continue;
            }
            let mut group = Seed::new(root.to_owned());
            group.saved = true;
            group.id = id.to_owned();
            if let Some(title) = tab["title"].as_str().filter(|s| !s.is_empty()) {
                group.title = title.into();
            }
            if let Some(path) = tab["path"].as_str().filter(|path| allowed(path, root)) {
                group.path = path.into();
            }
            groups.push(group);
        }
        if groups.is_empty() {
            continue;
        }
        let active = groups
            .iter()
            .position(|g| window["active"] == g.id)
            .unwrap_or(0);
        let title = crate::desktop_data::widget_title(
            window["title"].as_str(),
            match groups.as_slice() {
                [only] => Some(only.title.as_str()),
                _ => None,
            },
        )
        .to_owned();
        let mode = match window["view"].as_str() {
            Some("list") => 2,
            Some("small" | "compact") => 1,
            _ => 0,
        };
        sets.push(Set {
            id: window["id"].as_str().unwrap_or_default().into(),
            title,
            mode,
            active,
            groups,
        });
    }
    Ok(sets)
}
pub(super) fn entries(
    storage: PathBuf,
    roots: Vec<String>,
    id: Option<String>,
    root: String,
    path: String,
) -> Result<Vec<Item>, String> {
    if !in_scope(&path, &roots) || !allowed(&path, &root) {
        return Err(t(
            "此文件夹不在映射范围内。",
            "The folder is outside this mapping.",
        )
        .into());
    }
    if let Some(id) = id {
        let listing = crate::desktop_data::request(
            &storage,
            &json!({"action":"browse","groupId":id,"path":path}),
        )?;
        if !listing["root"].as_str().is_some_and(|r| same(r, &root)) {
            return Err(t(
                "文件夹映射已变化，请重新打开窗口。",
                "Folder mappings changed. Reopen the window.",
            )
            .into());
        }
        if let Some(error) = listing["error"].as_str().filter(|s| !s.is_empty()) {
            return Err(error.into());
        }
        return Ok(listing["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(from_value)
            .collect());
    }
    let rows = files::list_directory(&path, false, false, &HashSet::new())?;
    Ok(rows
        .entries
        .into_iter()
        .filter(|e| {
            e.attributes & 6 == 0
                && !e.name.eq_ignore_ascii_case("desktop.ini")
                && !files::staging::writing(&e.path)
        })
        .map(|e| {
            let title = if !e.is_dir
                && matches!(
                    e.extension
                        .trim_start_matches('.')
                        .to_ascii_lowercase()
                        .as_str(),
                    "lnk" | "url"
                ) {
                Path::new(&e.name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&e.name)
                    .to_string()
            } else {
                e.name.clone()
            };
            Item {
                path: e.path,
                name: e.name,
                title,
                dir: e.is_dir,
                size: e.size.unwrap_or_default(),
                attrs: e.attributes,
                modified: e.modified.unwrap_or_default(),
            }
        })
        .collect())
}
fn from_value(v: &Value) -> Option<Item> {
    let path = v["path"].as_str()?;
    if files::staging::writing(path) {
        return None;
    }
    let name = v["name"].as_str()?;
    Some(Item {
        path: path.to_owned(),
        dir: v["isDir"].as_bool()?,
        name: name.into(),
        title: v["title"].as_str().unwrap_or(name).into(),
        size: v["size"].as_u64().unwrap_or(0),
        modified: v["modified"].as_i64().unwrap_or(0),
        attrs: v["attributes"].as_u64().unwrap_or(0) as u32,
    })
}
pub(super) fn matching(items: &[Item], q: &str) -> Vec<usize> {
    let words = q
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if words.is_empty() {
        return (0..items.len()).collect();
    }
    items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let name = item.name.to_lowercase();
            words.iter().all(|s| name.contains(s)).then_some(i)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Item, allowed, in_scope, matching};
    #[test]
    fn navigation_does_not_escape_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("One");
        let sibling = dir.path().join("OneOther");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        let inner = root.join("sub");
        std::fs::create_dir(&inner).unwrap();
        let parent = root.to_str().unwrap();
        assert!(allowed(inner.to_str().unwrap(), parent));
        assert!(!allowed(sibling.to_str().unwrap(), parent));
        assert!(!in_scope(dir.path().to_str().unwrap(), &[parent.into()]));
        assert!(!in_scope("../folder", &[]));
    }
    #[test]
    fn matching_is_literal_and_in_display_order() {
        let make = |n: &str| Item {
            path: n.into(),
            title: n.into(),
            name: n.into(),
            dir: false,
            modified: 0,
            size: 0,
            attrs: 0,
        };
        let items = [
            make("示例 One.txt"),
            make("示例 Two.jpg"),
            make("One 示例.docx"),
        ];
        assert_eq!(matching(&items, "ONE 示例"), vec![0, 2]);
        assert_eq!(matching(&items, ".jpg"), vec![1]);
    }
}
