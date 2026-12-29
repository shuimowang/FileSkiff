//! Mapping a folder changes window references only. A request is published
//! once, after every path and every destination tab has been validated.
use super::*;
use listing::Sources;

const MAX_CHILDREN: usize = 24;

pub(super) fn duplicate() -> String {
    t(
        "此文件夹已显示在桌面上。",
        "This folder is already displayed on the desktop.",
    )
    .into()
}

// Collapse lexical aliases without touching old mappings on offline drives.
pub(super) fn key(path: &str) -> String {
    let path = crate::clean_path(Path::new(path));
    files::path_key(&Path::new(&path).components().collect::<PathBuf>())
}

impl Desktop {
    pub(super) fn map_folder(
        &mut self,
        source: &Sources,
        edit_id: Option<&str>,
        path: Option<&str>,
        title: Option<&str>,
    ) -> Result<String> {
        let prior = edit_id
            .map(|id| {
                self.groups
                    .iter()
                    .position(|g| g.id == id && source.mapped(g))
                    .ok_or_else(conflict)
            })
            .transpose()?;
        let old = prior.map(|n| &self.groups[n]);
        let path = path
            .or_else(|| old.map(|g| g.path.as_str()))
            .ok_or_else(invalid)?;
        if old.is_none_or(|g| g.path != path) {
            source.validate_mapping(path)?;
        }
        if title.is_some_and(|t| !title_ok(t)) {
            return Err(invalid());
        }
        let identity = key(path);
        let same_folder = |g: &Group| !g.path.is_empty() && key(&g.path) == identity;
        if old.is_none_or(|g| !same_folder(g)) {
            let opened = layout::opened_ids(&self.desktop.layout);
            if self
                .groups
                .iter()
                .any(|g| opened.contains(g.id.as_str()) && same_folder(g))
            {
                return Err(duplicate());
            }
        }
        let path = path.to_owned();
        if let Some(n) = prior {
            let group = &mut self.groups[n];
            if group.path != path {
                for key in ["directories", "itemOrders", "directoryOrders"] {
                    if let Some(map) = self
                        .desktop
                        .layout
                        .get_mut(key)
                        .and_then(Value::as_object_mut)
                    {
                        map.remove(&group.id);
                    }
                }
                group.path = path;
            }
            if let Some(title) = title {
                group.title = title.to_owned();
            }
            return Ok(group.id.clone());
        }
        // Closing a tab leaves its directory preferences intact. A second
        // opening reuses the ID, order and user-supplied name of that mapping.
        if let Some(group) = self.groups.iter_mut().find(|g| same_folder(g)) {
            if let Some(title) = title {
                group.title = title.to_owned();
            }
            return Ok(group.id.clone());
        }
        let title = title
            .or_else(|| Path::new(&path).file_name()?.to_str())
            .unwrap_or(&path)
            .to_owned();
        let id = new_id()?;
        self.groups.push(Group {
            search: None,
            id: id.clone(),
            title,
            path,
        });
        Ok(id)
    }

    pub(super) fn map_children(
        &mut self,
        source: &Sources,
        window_id: &str,
        group_id: &str,
    ) -> Result<()> {
        let layout = &self.desktop.layout;
        let window = layout
            .get("windows")
            .and_then(Value::as_array)
            .and_then(|list| list.iter().find(|w| w["id"] == window_id))
            .ok_or_else(conflict)?;
        let ids = window["ids"].as_array().ok_or_else(conflict)?;
        let mut mapped = self.groups.iter().filter(|g| {
            source.mapped(g) && ids.iter().any(|id| id.as_str() == Some(g.id.as_str()))
        });
        let parent = mapped
            .next()
            .filter(|g| g.id == group_id)
            .ok_or_else(conflict)?;
        if mapped.next().is_some() {
            return Err(conflict());
        }
        // Resolve the actual current folder from the validated model. Never
        // accept an arbitrary list of file paths or group IDs from a menu.
        let children = listing::child_folders(layout, parent, MAX_CHILDREN)?;
        if children.is_empty() {
            return Err(t(
                "当前文件夹没有可映射的子文件夹。",
                "There are no subfolders to map here.",
            )
            .into());
        }
        if children.len() > MAX_CHILDREN {
            return Err(t(
                "一次最多可映射 24 个子文件夹。",
                "You can map up to 24 subfolders at once.",
            )
            .into());
        }
        let mut tabs = Vec::with_capacity(children.len());
        for path in children {
            let id = self.map_folder(source, None, Some(&path), None)?;
            if tabs
                .iter()
                .any(|tab: &Value| tab.as_str() == Some(id.as_str()))
            {
                return Err(duplicate());
            }
            tabs.push(Value::String(id));
        }
        let layout = &mut self.desktop.layout;
        listing::sort_by_order(&mut tabs, layout.get("groupOrder"));
        let win = layout
            .get_mut("windows")
            .and_then(Value::as_array_mut)
            .and_then(|list| list.iter_mut().find(|w| w["id"] == window_id))
            .ok_or_else(conflict)?;
        win["selectedGroupId"] = tabs[0].clone();
        // Replace just the visible parent in situ. Old invisible entries on
        // either side are owned by the saved document, not by the current UI.
        let ids = win["ids"].as_array_mut().ok_or_else(conflict)?;
        let at = ids
            .iter()
            .position(|id| id == group_id)
            .ok_or_else(conflict)?;
        ids.splice(at..=at, tabs);
        Ok(())
    }
}
