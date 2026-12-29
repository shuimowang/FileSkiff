//! Merge known folders at read time. Paths and item identities are never
//! derived from a translated title or an Explorer display name.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_PublicDesktop, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0.cast()));
        path
    }
}

pub(super) struct Sources {
    pub folders: Vec<PathBuf>,
    #[cfg(test)]
    pub legacy: PathBuf,
}
impl Sources {
    pub(super) fn visible(&self, group: &Group) -> bool {
        group.search.is_some() || self.mapped(group)
    }
    fn desktop_root(&self, path: &Path) -> bool {
        let key = files::path_key(path);
        self.folders.iter().any(|p| files::path_key(p) == key)
    }

    pub(super) fn mapped(&self, group: &Group) -> bool {
        !group.path.is_empty() && !self.desktop_root(Path::new(&group.path))
    }

    pub(super) fn validate_mapping(&self, path: &str) -> Result<()> {
        if !valid_path(path) || !Path::new(path).is_dir() {
            return Err(t("请选择有效的文件夹。", "Choose an existing folder.").into());
        }
        // Check identity on creation or retargeting, not while saving icon
        // positions. A junction or short path can resolve to a desktop root.
        if self.desktop_root(Path::new(path))
            || fs::canonicalize(path).is_ok_and(|resolved| {
                let key = files::path_key(&resolved);
                self.folders
                    .iter()
                    .any(|dir| fs::canonicalize(dir).is_ok_and(|p| files::path_key(&p) == key))
            })
        {
            return Err(t(
                "桌面文件已直接显示，请选择其他文件夹。",
                "Desktop files are already shown. Choose another folder.",
            )
            .into());
        }
        Ok(())
    }

    pub fn new(storage: &Path) -> Self {
        if storage
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|s| s == "Scopes")
        {
            return Self {
                folders: vec![storage.join("Desktop"), storage.join("PublicDesktop")],
                #[cfg(test)]
                legacy: storage.join("KkjDesktopAssistant"),
            };
        }
        let mut folders = vec![];
        for key in [FOLDERID_Desktop, FOLDERID_PublicDesktop] {
            if let Some(dir) = known(&key)
                && !folders
                    .iter()
                    .any(|p: &PathBuf| files::path_key(p) == files::path_key(&dir))
            {
                folders.push(dir);
            }
        }
        #[cfg(test)]
        let roaming = known(&windows::Win32::UI::Shell::FOLDERID_RoamingAppData)
            .unwrap_or_else(|| storage.to_owned());
        Self {
            folders,
            #[cfg(test)]
            legacy: roaming.join("KkjDesktopAssistant"),
        }
    }
}

pub(super) fn file_id(path: &str) -> String {
    let key = files::path_key(Path::new(path));
    let hash = Sha256::digest(key.as_bytes());
    format!("fs-{:x}", hash)
}

fn label(name: &str) -> &str {
    if name.len() > 4
        && name.get(name.len() - 4..).is_some_and(|tail| {
            tail.eq_ignore_ascii_case(".lnk") || tail.eq_ignore_ascii_case(".url")
        })
    {
        &name[..name.len() - 4]
    } else {
        name
    }
}

fn file_item(entry: files::Entry) -> Value {
    let title = if entry.is_dir {
        &entry.name
    } else {
        label(&entry.name)
    };
    json!({
        "id":file_id(&entry.path), "name":entry.name, "title":title,
        "kind":if entry.is_dir{"folder"}else{"file"},
        "path":entry.path, "data":entry.path, "isDir":entry.is_dir, "extension":entry.extension,
        "size":entry.size,"modified":entry.modified,"attributes":entry.attributes
    })
}

pub(super) fn sort_by_order(items: &mut [Value], order: Option<&Value>) {
    let Some(ranks) = order.and_then(Value::as_array) else {
        return;
    };
    let indexed: HashMap<_, _> = ranks
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.as_str().map(|s| (s, i)))
        .collect();
    items.sort_by_key(|item| {
        indexed
            .get(item.as_str().or_else(|| item["id"].as_str()).unwrap_or(""))
            .copied()
            .unwrap_or(usize::MAX)
    });
}

// Check the filesystem path as well as the string. A junction pointing
// outside a mapped root must not turn "open a child" into arbitrary browsing.
fn inside(root: &str, path: &str) -> bool {
    if !valid_path(root) || !valid_path(path) {
        return false;
    }
    let root = Path::new(root);
    let path = Path::new(path);
    if files::path_key(root) == files::path_key(path) {
        return true;
    }
    if !path.starts_with(root) {
        return false;
    }
    let (Ok(a), Ok(b)) = (fs::canonicalize(root), fs::canonicalize(path)) else {
        return false;
    };
    b.starts_with(a) && b.is_dir()
}

fn items_in(path: &str) -> Result<Vec<Value>> {
    let entries = files::list_directory(path, false, false, &HashSet::new())?.entries;
    Ok(entries
        .into_iter()
        .filter(|e| e.attributes & 6 == 0 && !e.name.eq_ignore_ascii_case("desktop.ini"))
        .map(file_item)
        .collect())
}

// A hover never navigates the mapping or enumerates a whole drive. Skip
// links to other directories and cloud recall points until explicit open.
pub(crate) fn hover_folder(args: &Value) -> Result<Value> {
    let root = crate::text(args, "root")?;
    let path = crate::text(args, "path")?;
    if !inside(root, path)
        || !fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x441400 == 0)
    {
        return Err(t(
            "请打开此文件夹查看内容。",
            "Open this folder to view its contents.",
        )
        .into());
    }
    let mut entries = Vec::new();
    let mut more = false;
    let dir = fs::read_dir(path).map_err(|e| read_error(path, e))?;
    for (pos, row) in dir.enumerate() {
        if pos >= 1024 || entries.len() >= 256 {
            more = true;
            break;
        }
        let Ok(row) = row else {
            more = true;
            continue;
        };
        let Ok(meta) = row.metadata() else {
            more = true;
            continue;
        };
        let flags = meta.file_attributes();
        if flags & 6 != 0 {
            continue;
        }
        let Ok(name) = row.file_name().into_string() else {
            continue;
        };
        if name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let Ok(full) = row.path().into_os_string().into_string() else {
            continue;
        };
        let folder = meta.is_dir();
        entries.push((
            !folder,
            name.to_lowercase(),
            file_item(files::Entry {
                name,
                path: full,
                is_dir: folder,
                size: (!folder).then_some(meta.len()),
                attributes: flags,
                modified: meta.modified().ok().and_then(files::timestamp_millis),
                extension: String::new(),
            }),
        ));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| files::natural(&a.1, &b.1)));
    Ok(json!({"more":more,"items":entries.into_iter().map(|v|v.2).collect::<Vec<_>>()}))
}

pub(super) fn current_path<'a>(layout: &'a Layout, group: &'a Group) -> &'a str {
    layout
        .get("directories")
        .and_then(|v| v.get(&group.id))
        .and_then(Value::as_str)
        .filter(|path| inside(&group.path, path))
        .unwrap_or(&group.path)
}

fn item_order<'a>(layout: &'a Layout, group: &Group, path: &str) -> Option<&'a Value> {
    if path == group.path || group.id == DESKTOP {
        layout.get("itemOrders").and_then(|v| v.get(&group.id))
    } else {
        layout
            .get("directoryOrders")
            .and_then(|v| v.get(&group.id))
            .and_then(|v| v.get(path))
    }
}

pub(super) fn child_folders(layout: &Layout, group: &Group, limit: usize) -> Result<Vec<String>> {
    let parent = current_path(layout, group);
    let rows = files::list_directory(parent, false, false, &HashSet::new())?;
    if rows.omitted != 0 {
        return Err(t(
            "无法读取所有项目，请刷新后重试。",
            "Some items could not be read. Refresh and try again.",
        )
        .into());
    }
    let mut children = rows
        .entries
        .into_iter()
        .filter(|e| {
            e.is_dir && e.attributes & 6 == 0 && !e.name.eq_ignore_ascii_case("desktop.ini")
        })
        .take(limit + 1)
        .map(file_item)
        .collect::<Vec<_>>();
    sort_by_order(&mut children, item_order(layout, group, parent));
    children
        .into_iter()
        .map(|mut row| {
            let path = row["path"].take();
            let path = path.as_str().ok_or_else(invalid)?;
            if !inside(&group.path, path) {
                return Err(t("请选择有效的文件夹。", "Choose an existing folder.").into());
            }
            Ok(path.to_owned())
        })
        .collect()
}

fn render(layout: &Layout, group: &Group, dirs: &[PathBuf], path: &str, opened: bool) -> Value {
    let key = &group.id;
    let home = key == DESKTOP;
    let view = layout
        .get("views")
        .and_then(|v| v.get(key.as_str()))
        .or_else(|| layout.get("view"))
        .and_then(Value::as_str)
        .unwrap_or("icons");
    let collapsed = !home
        && layout
            .get("collapsed")
            .and_then(Value::as_array)
            .is_some_and(|v| v.iter().any(|s| s == key.as_str()));
    let mut items = vec![];
    let mut error = String::new();
    let mut read = |p: &str| match items_in(p) {
        Ok(mut entries) => items.append(&mut entries),
        Err(e) => {
            if error.is_empty() {
                error = e;
            }
        }
    };
    if home {
        for folder in dirs {
            if let Some(p) = folder.to_str() {
                read(p);
            }
        }
        // The user's Desktop takes precedence over a public item of the
        // same filesystem name. Never hide two distinct equal display names.
        let mut seen = HashSet::new();
        items.retain(|v| seen.insert(v["name"].as_str().unwrap_or("").to_lowercase()));
    } else if opened {
        read(path);
    }
    sort_by_order(&mut items, item_order(layout, group, path));
    json!({"id":group.id,"title":group.title,"kind":if home{"desktop"}else{"mapped"},
        "root":group.path,"path":path,"view":view,"collapsed":collapsed,
        "items":items,"error":error})
}

pub(super) fn browse(doc: &Desktop, source: &Sources, args: &Value) -> Result<Value> {
    let id = crate::text(args, "groupId")?;
    let group = doc
        .groups
        .iter()
        .find(|g| g.id == id && source.mapped(g))
        .ok_or_else(conflict)?;
    let path = crate::text(args, "path")?;
    if !inside(&group.path, path) {
        return Err(t("请选择有效的文件夹。", "Choose an existing folder.").into());
    }
    Ok(render(&doc.desktop.layout, group, &[], path, true))
}

pub(super) fn groups(doc: &Desktop, source: &Sources, layout: &Layout) -> Value {
    let directory = source
        .folders
        .first()
        .and_then(|d| d.to_str())
        .unwrap_or("");
    let desktop = Group {
        search: None,
        id: DESKTOP.into(),
        title: t("桌面", "Desktop").into(),
        path: directory.into(),
    };
    let mut groups = vec![render(layout, &desktop, &source.folders, directory, true)];
    let opened = layout::opened_ids(layout);
    for group in doc.groups.iter().filter(|g| source.visible(g)) {
        if let Some(search) = &group.search {
            if opened.contains(group.id.as_str()) {
                groups.push(json!({"id":group.id,"title":group.title,"kind":"search","root":"","path":"","view":"list",
                    "items":[],"search":search,"error":t("正在搜索…","Searching…")}));
            }
            continue;
        }
        // An old mapping might be on an offline drive. Never touch the
        // filesystem for an unopened window, even to validate its subfolder.
        let open = opened.contains(group.id.as_str());
        let path = if open {
            current_path(layout, group)
        } else {
            ""
        };
        groups.push(render(layout, group, &[], path, open));
    }
    sort_by_order(&mut groups[1..], layout.get("groupOrder"));
    Value::Array(groups)
}
