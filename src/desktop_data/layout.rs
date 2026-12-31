//! One visible desktop. Preserve unrendered user groups and shortcut data
//! when an older installation is opened and the new surface saves changes.
use super::*;

// Only old files take this path. Keep the field whitelist on the live model.
pub(super) fn migrate(bytes: &[u8]) -> io::Result<Desktop> {
    let mut raw: Value = serde_json::from_slice(bytes)?;
    let fields = raw.as_object_mut().ok_or_else(bad_file)?;
    let old = fields
        .remove("panel")
        .map(serde_json::from_value::<Presentation>)
        .transpose()?;
    let mut migrated = old.is_some();
    for group in fields
        .get_mut("groups")
        .and_then(Value::as_array_mut)
        .ok_or_else(bad_file)?
    {
        if let Some(scope) = group.as_object_mut().ok_or_else(bad_file)?.remove("scope") {
            if !matches!(scope.as_str(), Some("both" | "desktop" | "panel")) {
                return Err(bad_file());
            }
            migrated = true;
        }
    }
    if !migrated {
        return Err(bad_file());
    }
    let mut doc: Desktop = serde_json::from_value(raw)?;
    if let Some(mut old) = old {
        // Previously a folder could appear only in the alternate view.
        // Retain its sorting and navigation, with desktop preferences winning.
        for key in ["views", "directories", "directoryOrders", "itemOrders"] {
            if let Some(Value::Object(map)) = old.layout.remove(key)
                && let Some(dest) = doc
                    .desktop
                    .layout
                    .entry(key)
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
            {
                for (id, value) in map {
                    dest.entry(id).or_insert(value);
                }
            }
        }
    }
    Ok(doc)
}

pub(super) fn opened_ids(layout: &Layout) -> HashSet<&str> {
    layout
        .get("windows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|w| w["ids"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn windows(layout: &mut Layout, allowed: &HashSet<&str>) {
    let Some(value) = layout.get_mut("windows") else {
        return;
    };
    let Some(windows) = value.as_array_mut() else {
        layout.remove("windows");
        return;
    };
    let mut seen_windows = HashSet::new();
    let mut weather_count = 0;
    windows.retain_mut(|window| {
        if window["kind"] == "clock" {
            return false;
        }
        let Some(id) = window["id"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        let id = id.to_owned();
        if utility_card(window) {
            if !seen_windows.insert(id) {
                return false;
            }
            window["ids"] = json!([]);
            if let Some(map) = window.as_object_mut() {
                map.remove("selectedGroupId");
            }
            return true;
        }
        if window["kind"] == "weather" {
            // A weather card is a layout object, never a directory, item,
            // file operation target, or watch/search root.
            if crate::weather::Place::from(&window["place"]).is_none()
                || weather_count >= crate::weather::MAX_PLACES
                || !seen_windows.insert(id)
            {
                return false;
            }
            weather_count += 1;
            window["ids"] = json!([]);
            if let Some(map) = window.as_object_mut() {
                map.remove("selectedGroupId");
            }
            return true;
        }
        let mut seen = HashSet::new();
        let Some(ids) = window["ids"].as_array_mut() else {
            return false;
        };
        ids.retain(|entry| {
            entry
                .as_str()
                .is_some_and(|key| allowed.contains(key) && seen.insert(key.to_owned()))
        });
        if ids.is_empty() || !seen_windows.insert(id) {
            return false;
        }
        if !window["selectedGroupId"]
            .as_str()
            .is_some_and(|id| seen.contains(id))
        {
            window["selectedGroupId"] = window["ids"][0].clone();
        }
        true
    });
}

fn valid_spot(id: &str, pos: &Value) -> bool {
    let file = id
        .strip_prefix("fs-")
        .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()));
    (file || id == "recycle-bin")
        && pos.as_object().is_some_and(|obj| obj.len() == 3)
        && ["screen", "col", "row"]
            .iter()
            .all(|k| pos[*k].as_u64().is_some_and(|n| n <= u32::MAX as u64))
}

fn size(value: &Value) -> bool {
    matches!(value.as_str(), Some("small" | "medium" | "large"))
}

pub(super) fn normalize(doc: &mut Desktop) {
    // The built-in desktop never belongs to a floating window.
    let ids = doc.groups.iter().map(|g| g.id.as_str()).collect();
    let layout = &mut doc.desktop.layout;
    windows(layout, &ids);
    if layout.get("widgetShortcut").is_some_and(|v| {
        !v.as_str()
            .is_some_and(|s| crate::widget_shortcut::parse(s).is_ok())
    }) {
        layout.remove("widgetShortcut");
    }
    if layout.get("desktopSize").is_some_and(|v| !size(v)) {
        layout.remove("desktopSize");
    }
    for key in ["hideOnDoubleClick", "wallpaperInput"] {
        if layout.get(key).is_some_and(|v| !v.is_boolean()) {
            layout.remove(key);
        }
    }
    if let Some(spots) = layout.get_mut("spots") {
        if let Some(map) = spots.as_object_mut() {
            map.retain(|key, value| valid_spot(key, value));
        } else {
            layout.remove("spots");
        }
    }
}

pub(super) fn take_visible(doc: &mut Desktop, source: &listing::Sources) -> Layout {
    let mut layout = std::mem::take(&mut doc.desktop.layout);
    let mapped = doc
        .groups
        .iter()
        .filter(|g| source.visible(g))
        .map(|g| g.id.as_str())
        .collect();
    windows(&mut layout, &mapped);
    layout
}

// Edits from the visible surface cannot erase hidden group memberships.
// Restore them into the corresponding window on disk only.
fn retain_other_groups(current: &Layout, patch: &mut Layout, mapped: &HashSet<&str>) {
    let Some(new) = patch.get_mut("windows").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(existing) = current.get("windows").and_then(Value::as_array) else {
        return;
    };
    let ids = existing
        .iter()
        .filter_map(|w| w["ids"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !mapped.contains(id))
        .collect::<HashSet<_>>();
    if ids.is_empty() {
        return;
    }
    let mut hidden = Layout::new();
    hidden.insert(
        "windows".into(),
        Value::Array(
            existing
                .iter()
                .filter(|w| w["kind"] != "weather" && !utility_card(w))
                .cloned()
                .collect(),
        ),
    );
    windows(&mut hidden, &ids);
    if let Some(Value::Array(old)) = hidden.remove("windows") {
        for w in old {
            if let Some(target) = new.iter_mut().find(|other| other["id"] == w["id"]) {
                if let (Some(ids), Some(extra)) =
                    (target["ids"].as_array_mut(), w["ids"].as_array())
                {
                    ids.extend_from_slice(extra);
                }
            } else {
                new.push(w);
            }
        }
    }
}

pub(super) fn apply(doc: &mut Desktop, source: &listing::Sources, incoming: &Layout) -> Result<()> {
    if let Some(value) = incoming.get("widgetShortcut") {
        crate::widget_shortcut::parse(value.as_str().ok_or_else(invalid)?)?;
    }
    if incoming.get("desktopSize").is_some_and(|v| !size(v))
        || incoming
            .get("wallpaperInput")
            .is_some_and(|v| !v.is_boolean())
        || incoming
            .get("hideOnDoubleClick")
            .is_some_and(|v| !v.is_boolean())
        || incoming.get("spots").is_some_and(|v| {
            !v.as_object()
                .is_some_and(|map| map.iter().all(|(key, v)| valid_spot(key, v)))
        })
        || incoming.get("windows").is_some_and(|v| !v.is_array())
    {
        return Err(invalid());
    }
    let mut patch = incoming.clone();
    if patch.contains_key("windows") {
        if let Some(wins) = patch.get("windows").and_then(Value::as_array) {
            let mut n = 0;
            for card in wins.iter().filter(|w| utility_card(w)) {
                if !card["ids"].as_array().is_some_and(Vec::is_empty)
                    || card.get("selectedGroupId").is_some()
                {
                    return Err(invalid());
                }
            }
            for card in wins.iter().filter(|w| w["kind"] == "weather") {
                n += 1;
                if n > crate::weather::MAX_PLACES
                    || crate::weather::Place::from(&card["place"]).is_none()
                    || !card["ids"].as_array().is_some_and(Vec::is_empty)
                {
                    return Err(invalid());
                }
            }
        }
        let mapped = doc
            .groups
            .iter()
            .filter(|g| source.visible(g))
            .map(|g| g.id.as_str())
            .collect();
        windows(&mut patch, &mapped);
        // A direct windows patch cannot bypass the duplicate-folder guard
        // used by the add/edit commands. Keep invisible legacy IDs out of it.
        if let Some(tabs) = patch.get("windows").and_then(Value::as_array) {
            let roots = doc
                .groups
                .iter()
                .map(|g| (g.id.as_str(), g.path.as_str()))
                .collect::<std::collections::HashMap<_, _>>();
            let mut seen = HashSet::new();
            for id in tabs
                .iter()
                .filter_map(|w| w["ids"].as_array())
                .flatten()
                .filter_map(Value::as_str)
            {
                let identity = if roots[id].is_empty() {
                    format!("search:{id}")
                } else {
                    mapping::key(roots[id])
                };
                if !seen.insert(identity) {
                    return Err(mapping::duplicate());
                }
            }
        }
        retain_other_groups(&doc.desktop.layout, &mut patch, &mapped);
        // Closing a search forgets only its rule. There is no filesystem
        // target to delete and no result path is ever stored in desktop.json.
        let open = opened_ids(&patch);
        doc.groups
            .retain(|g| g.search.is_none() || open.contains(g.id.as_str()));
    }
    doc.desktop.layout.extend(patch);
    Ok(())
}
