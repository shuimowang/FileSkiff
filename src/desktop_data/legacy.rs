//! Read another application's published JSON content only on request.
//! No dependency on its executable, COM server or action bridge.
use super::*;

fn read(folder: &Path, name: &str) -> Result<Option<Value>> {
    let Some(bytes) = read_json(&folder.join(name)).map_err(|e| read_error(name, e))? else {
        return Ok(None);
    };
    let input = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    serde_json::from_slice(input)
        .map(Some)
        .map_err(|e| read_error(name, e))
}

fn id(raw: &str) -> String {
    format!("legacy-{}", raw.to_ascii_lowercase())
}
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn view(value: &str) -> &'static str {
    match value {
        "LargeIcons" => "large",
        "List" => "list",
        _ => "icons",
    }
}
fn array(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}
fn fields(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn order(paths: &Value) -> Value {
    Value::Array(
        array(paths)
            .filter(|s| valid_path(s))
            .map(|s| Value::String(listing::file_id(s)))
            .collect(),
    )
}

// Window files are optional. Import only the current, explicitly identified
// presentation format, never older layout fields mixed into content.
fn layout(folder: &Path, name: &str, groups: &[Group]) -> Result<Layout> {
    let Some(raw) = read(folder, name)? else {
        return Ok(Layout::new());
    };
    if raw["Format"] != "KkjDesktopAssistant.WindowState" || raw["Version"] != 1 {
        return Ok(Layout::new());
    }
    let pres = &raw["Presentation"];
    let known = |v: &str| groups.iter().any(|g| g.id == id(v));
    let mut group_order = vec![Value::from(DESKTOP)];
    group_order.extend(
        array(&pres["GroupOrder"])
            .filter(|v| known(v))
            .map(|v| Value::String(id(v))),
    );
    let mut orders = Layout::new();
    let mut dirs = Layout::new();
    let mut sub = Layout::new();
    let mut views = Layout::new();
    for (k, v) in fields(&pres["ItemOrders"]).filter(|(k, _)| known(k)) {
        let ids = array(v)
            .filter(|s| guid(s))
            .map(|s| Value::String(id(s)))
            .collect();
        orders.insert(id(k), Value::Array(ids));
    }
    for (k, v) in fields(&pres["MappedItemOrders"]).filter(|(k, _)| known(k)) {
        orders.insert(id(k), order(v));
    }
    for (k, v) in fields(&pres["MappedDirectoryOrders"]).filter(|(k, _)| known(k)) {
        let paths = fields(v)
            .filter(|(path, _)| valid_path(path))
            .map(|(path, ids)| (path.clone(), order(ids)))
            .collect();
        sub.insert(id(k), Value::Object(paths));
    }
    for (k, v) in fields(&raw["MappedDirectories"]).filter(|(k, _)| known(k)) {
        if let Some(path) = v.as_str().filter(|p| valid_path(p)) {
            dirs.insert(id(k), Value::from(path));
        }
    }
    for (k, v) in fields(&pres["GroupViewModes"]).filter(|(k, _)| known(k)) {
        if let Some(m) = v.as_str() {
            views.insert(id(k), Value::from(view(m)));
        }
    }
    let collapsed = array(&raw["CollapsedGroupIds"])
        .filter(|key| known(key))
        .map(id)
        .collect::<Vec<_>>();
    let selected = text(&raw, "SelectedGroupId");
    let values = json!({
        "view":view(text(&raw,"ViewMode")),
        "groupLayout":if raw["GroupLayout"]=="Tabs"{"tabs"}else{"stacked"},
        "density":match text(&raw,"DisplayDensity"){"Compact"=>"compact","Comfortable"=>"comfortable",_=>"standard"},
        "opacity":raw["BackgroundOpacity"].as_f64().unwrap_or(0.6).clamp(0.1,1.0),
        "windowLocked":raw["IsWindowLocked"]==true,
        "itemOrderLocked":raw["IsItemOrderLocked"]==true,
        "contentCollapsed":raw["IsContentCollapsed"]==true,
        "selectedGroupId":if known(selected){id(selected)}else{DESKTOP.into()},
        "groupOrder":group_order, "itemOrders":orders, "directoryOrders":sub, "views":views,
        "directories":dirs, "collapsed":collapsed,
    });
    Ok(values.as_object().unwrap().clone())
}

// Desktop Assistant's v2 coordinates are work-area-relative DIPs. The
// DisplayKey stores the monitor size, work area pixels and DPI separately.
// Retain proportions only; device names and external paths are not persisted.
fn board(placements: &Value, state_file: &str) -> Option<Value> {
    if placements["Version"] != 2 {
        return None;
    }
    let p = placements["Placements"]
        .as_array()?
        .iter()
        .filter(|p| {
            Path::new(text(p, "StateFilePath"))
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(state_file))
        })
        .max_by_key(|p| text(p, "UpdatedUtc"))?;
    let pair = |s: &str| -> Option<(f64, f64)> {
        let (a, b) = s.split_once('x')?;
        let (x, y) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
        (x.is_finite() && y.is_finite() && x > 0. && y > 0.).then_some((x, y))
    };
    let mut values = text(p, "DisplayKey").rsplit('|');
    let (dpi_x, dpi_y) = pair(values.next()?)?;
    let (px_w, px_h) = pair(values.next()?)?;
    let (sx, sy) = (dpi_x / (96. * px_w), dpi_y / (96. * px_h));
    let (width, height) = (p["Width"].as_f64()? * sx, p["Height"].as_f64()? * sy);
    if !(width > 0. && height > 0.) {
        return None;
    }
    let (w, h) = (width.min(1.), height.min(1.));
    let x = (p["Left"].as_f64()? * sx).clamp(0., 1. - w);
    let y = (p["Top"].as_f64()? * sy).clamp(0., 1. - h);
    (x.is_finite() && y.is_finite()).then(|| json!({"x":x,"y":y,"w":w,"h":h}))
}

fn apply(target: &mut Layout, incoming: Layout) {
    for (key, value) in incoming {
        match (target.get_mut(&key), value) {
            (Some(Value::Array(old)), Value::Array(items)) => {
                for item in items {
                    if !old.contains(&item) {
                        old.push(item);
                    }
                }
            }
            (Some(Value::Object(old)), Value::Object(fields)) => old.extend(fields),
            (None, value) => {
                target.insert(key, value);
            }
            _ => (),
        }
    }
}

pub(super) fn merge(doc: &mut Desktop, folder: &Path) -> Result<()> {
    let Some(source) = read(folder, "data.json")? else {
        return Err(read_error(
            "data.json",
            io::Error::from(io::ErrorKind::NotFound),
        ));
    };
    let mut groups = vec![];
    for old in source["Groups"].as_array().ok_or_else(invalid)? {
        groups.push(Group {
            search: None,
            id: id(text(old, "Id")),
            title: text(old, "Title").trim().into(),
            path: text(old, "MappedFolderPath").trim().into(),
        });
    }
    let mut items = vec![];
    for old in source["Items"].as_array().ok_or_else(invalid)? {
        items.push(Shortcut {
            id: id(text(old, "Id")),
            group_id: id(text(old, "GroupId")),
            title: text(old, "Title").trim().into(),
            kind: text(old, "Kind").to_ascii_lowercase(),
            data: text(old, "Data").into(),
            icon: text(old, "Icon").into(),
            description: text(old, "Description").into(),
        });
    }
    let snapshot = Desktop {
        format: FORMAT.into(),
        groups,
        items,
        ..Default::default()
    };
    if !snapshot.valid() || snapshot.groups.is_empty() {
        return Err(read_error("data.json", bad_file()));
    }
    let mut desktop = layout(folder, "desktop-window.json", &snapshot.groups)?;
    if let Some(positions) = read(folder, "desktop-layouts.json")?
        && let Some(rect) = board(&positions, "desktop-window.json")
    {
        desktop.insert("board".into(), rect);
    }
    apply(&mut doc.desktop.layout, desktop);
    doc.imported = Some([snapshot.groups.len(), snapshot.items.len()]);
    doc.groups.extend(snapshot.groups);
    doc.items.extend(snapshot.items);
    Ok(())
}
