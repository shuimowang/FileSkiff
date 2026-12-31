//! The live Windows desktop and folder-backed windows.
//! Nothing in this module launches an item, changes the user's desktop files
//! or writes to another application's settings.
mod layout;
#[cfg(test)]
mod legacy;
mod listing;
mod mapping;
mod pins;
pub(crate) use listing::hover_folder;
pub(crate) use pins::{MAX_RESULTS, SavedSearch, pin_search};
#[cfg(test)]
mod tests;

use crate::{files, i18n::t, preferences::WriteLock};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

pub(crate) const FILE_NAME: &str = "desktop.json";
/// Layout-only cards never own mapping groups or writable directories.
pub(crate) fn utility_card(window: &Value) -> bool {
    matches!(
        window["kind"].as_str(),
        Some("activity" | "shelf" | "countdown")
    )
}
pub(crate) fn path_id(path: &str) -> String {
    listing::file_id(path)
}
const FORMAT: &str = "FileSkiff.Desktop/1";
const MAX_BYTES: u64 = 8 << 20;
const DESKTOP: &str = "desktop";
type Result<T> = std::result::Result<T, String>;
type Layout = Map<String, Value>;

// Resolve the display name at render time. Never write the translated
// fallback into the layout or mistake a user-supplied name for a default.
pub(crate) fn widget_title<'a>(custom: Option<&'a str>, single_tab: Option<&'a str>) -> &'a str {
    custom
        .filter(|s| !s.trim().is_empty())
        .or_else(|| single_tab.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| t("文件夹组件", "Folder widget"))
}

fn invalid() -> String {
    t("请求格式无效。", "Invalid request.").into()
}

fn conflict() -> String {
    t(
        "视图已变化，请刷新文件夹。",
        "The folder view has changed. Refresh the folder.",
    )
    .into()
}

fn read_error(name: &str, e: impl std::fmt::Display) -> String {
    crate::i18n::fmt!("无法读取“{name}”：{e}", "Could not read “{name}”: {e}"; name,e)
}

fn bad_file() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn valid_path(value: &str) -> bool {
    let path = Path::new(value);
    if !path.is_absolute()
        || value.encode_utf16().count() > 32767
        || value.chars().any(char::is_control)
    {
        return false;
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => (),
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share)
            if !host.is_empty()
                && !share.is_empty()
                && host != "."
                && host != ".."
                && share != ".." => {}
        _ => return false,
    }
    parts.all(|part| match part {
        Component::RootDir => true,
        Component::Normal(s) => s
            .to_str()
            .is_some_and(|name| files::child_path(Path::new(""), name).is_ok()),
        _ => false,
    })
}

fn guid(value: &str) -> bool {
    value.len() == 36
        && value != "00000000-0000-0000-0000-000000000000"
        && value.bytes().enumerate().all(|(n, b)| {
            if matches!(n, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn valid_id(s: &str) -> bool {
    s.strip_prefix("legacy-").is_some_and(guid)
        || s.strip_prefix("local-")
            .is_some_and(|key| key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn new_id() -> Result<String> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| e.to_string())?;
    Ok(format!("local-{:032x}", u128::from_be_bytes(buf)))
}
fn title_ok(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 4096 && !name.contains('\0')
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Group {
    id: String,
    title: String,
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<SavedSearch>,
}
impl Group {
    fn valid(&self) -> bool {
        valid_id(&self.id)
            && title_ok(&self.title)
            && (self.path.is_empty() || (self.search.is_none() && valid_path(&self.path)))
    }
}

// Older profiles may contain user-authored shortcuts. Keep their data opaque
// to the surface and round-trip it without exposing an invocation or edit API.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Shortcut {
    id: String,
    group_id: String,
    title: String,
    kind: String,
    data: String,
    icon: String,
    description: String,
}
impl Shortcut {
    fn valid(&self) -> bool {
        if !valid_id(&self.id)
            || !title_ok(&self.title)
            || self.data.contains('\0')
            || self.data.trim().is_empty()
        {
            return false;
        }
        match self.kind.as_str() {
            "file" | "folder" => valid_path(&self.data),
            "text" => true,
            "url" => self.data.split_once("://").is_some_and(|(scheme, rest)| {
                (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
                    && !rest.starts_with(['/', '?', '#'])
                    && !rest.is_empty()
                    && !rest.contains('\\')
                    && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
            }),
            "action" => guid(&self.data),
            _ => false,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Presentation {
    hidden: bool,
    layout: Layout,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Desktop {
    format: String,
    revision: u64,
    groups: Vec<Group>,
    items: Vec<Shortcut>,
    desktop: Presentation,
    imported: Option<[usize; 2]>,
}

impl Desktop {
    fn valid(&self) -> bool {
        if self.format != FORMAT || self.revision >= (1u64 << 53) {
            return false;
        }
        let mut ids = HashSet::new();
        let mut parents = HashSet::from([DESKTOP]);
        for g in &self.groups {
            if !g.valid() || !ids.insert(&g.id) {
                return false;
            }
            if g.path.is_empty() && g.search.is_none() {
                parents.insert(&g.id);
            }
        }
        self.items
            .iter()
            .all(|i| i.valid() && ids.insert(&i.id) && parents.contains(i.group_id.as_str()))
    }

    fn change(
        &mut self,
        action: &str,
        args: &Value,
        source: &listing::Sources,
    ) -> Result<Option<String>> {
        let read = |key: &str| crate::text(args, key).map(str::trim);
        match action {
            "selectTab" => {
                let id = read("windowId")?;
                let key = read("groupId")?;
                if !self.groups.iter().any(|g| g.id == key && source.visible(g)) {
                    return Err(invalid());
                }
                let win = self
                    .desktop
                    .layout
                    .get_mut("windows")
                    .and_then(Value::as_array_mut)
                    .and_then(|wins| wins.iter_mut().find(|w| w["id"] == id))
                    .filter(|w| {
                        w["ids"]
                            .as_array()
                            .is_some_and(|ids| ids.iter().any(|g| g == key))
                    })
                    .ok_or_else(invalid)?;
                win["selectedGroupId"] = key.into();
            }
            "save" | "nativeLayout" => {
                if let Some(hidden) = args.get("hidden") {
                    self.desktop.hidden = hidden.as_bool().ok_or_else(invalid)?;
                }
                if let Some(layout) = args.get("layout") {
                    let patch = layout.as_object().ok_or_else(invalid)?;
                    layout::apply(self, source, patch)?;
                }
            }
            "addGroup" | "editGroup" => {
                let id = (action == "editGroup").then(|| read("id")).transpose()?;
                let path = args.get("path").map(|_| read("path")).transpose()?;
                let title = args.get("title").map(|_| read("title")).transpose()?;
                let mapped = self.map_folder(source, id, path, title)?;
                return Ok(id.is_none().then_some(mapped));
            }
            "mapChildren" => {
                self.map_children(source, read("windowId")?, read("groupId")?)?;
            }
            "removeGroup" => {
                let key = read("id")?;
                let at = self
                    .groups
                    .iter()
                    .position(|g| g.id == key && source.mapped(g))
                    .ok_or_else(conflict)?;
                self.groups.remove(at);
                let layout = &mut self.desktop.layout;
                for entry in layout.values_mut() {
                    if let Some(map) = entry.as_object_mut() {
                        map.remove(key);
                    }
                    if let Some(arr) = entry.as_array_mut() {
                        arr.retain(|v| v != key);
                    }
                }
                if layout.get("selectedGroupId").and_then(Value::as_str) == Some(key) {
                    layout.remove("selectedGroupId");
                }
            }
            _ => return Err(invalid()),
        }
        Ok(None)
    }
}

fn read_json(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => read_bytes(&file).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_bytes(file: &File) -> io::Result<Vec<u8>> {
    let info = file.metadata()?;
    if !info.is_file()
        || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.len() > MAX_BYTES
    {
        return Err(bad_file());
    }
    let mut bytes = vec![];
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(bad_file());
    }
    Ok(bytes)
}

fn decode(buf: &[u8]) -> io::Result<Desktop> {
    let mut record = match serde_json::from_slice::<Desktop>(buf) {
        Ok(current) => current,
        Err(_) => layout::migrate(buf)?,
    };
    if !record.valid() || record.revision == 0 {
        return Err(bad_file());
    }
    layout::normalize(&mut record);
    Ok(record)
}

pub(crate) fn owns(file: &File) -> bool {
    read_bytes(file).and_then(|buf| decode(&buf)).is_ok()
}

fn load(path: &Path) -> io::Result<Desktop> {
    match read_json(path)? {
        None => Ok(Desktop {
            format: FORMAT.into(),
            ..Default::default()
        }),
        Some(data) => decode(&data),
    }
}

// Remove just the retired clock on the first native desktop start.
// Keep the remaining layout opaque; a read-only profile still omits clocks
// through layout::normalize without making desktop startup depend on a write.
pub(crate) fn retire_clock(storage: &Path) -> io::Result<()> {
    let path = storage.join(FILE_NAME);
    let Some(bytes) = read_json(&path)? else {
        return Ok(());
    };
    if !bytes.windows(7).any(|w| w == br#""clock""#) {
        return Ok(());
    }
    let _lock = WriteLock::acquire(&path).map_err(io::Error::other)?;
    let Some(bytes) = read_json(&path)? else {
        return Ok(());
    };
    let mut desktop: Desktop = serde_json::from_slice(&bytes)?;
    if !desktop.valid() || desktop.revision == 0 {
        return Err(bad_file());
    }
    let Some(cards) = desktop
        .desktop
        .layout
        .get_mut("windows")
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };
    let count = cards.len();
    cards.retain(|card| card["kind"] != "clock");
    if count != cards.len() {
        desktop.revision += 1;
        if !desktop.valid() {
            return Err(bad_file());
        }
        publish(storage, &desktop)?;
    }
    Ok(())
}

fn publish(storage: &Path, desktop: &Desktop) -> io::Result<()> {
    let bytes = serde_json::to_vec(desktop)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(bad_file());
    }
    let mut tmp = tempfile::Builder::new()
        .prefix(".desktop-")
        .suffix(".tmp")
        .tempfile_in(storage)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(storage.join(FILE_NAME)).map_err(|e| e.error)?;
    Ok(())
}

// Both the desktop surface and Settings edit the same revision under the
// same lock. Project the response only after the transaction is complete.
fn transact(
    storage: &Path,
    context: &listing::Sources,
    action: &str,
    args: &Value,
) -> Result<(Desktop, Option<String>)> {
    let path = storage.join(FILE_NAME);
    let writable = match action {
        "list" | "status" | "browse" => false,
        "nativeLayout" | "selectTab" | "save" | "addGroup" | "editGroup" | "removeGroup"
        | "mapChildren" => true,
        _ => return Err(invalid()),
    };
    let lock = if writable {
        Some(WriteLock::acquire(&path)?)
    } else {
        None
    };
    let mut desktop = load(&path).map_err(|e| read_error(FILE_NAME, e))?;
    let mut added = None;
    if writable {
        if args["revision"].as_u64() != Some(desktop.revision) {
            return Err(conflict());
        }
        added = desktop.change(action, args, context)?;
        layout::normalize(&mut desktop);
        desktop.revision += 1;
        if !desktop.valid() {
            return Err(invalid());
        }
        publish(storage, &desktop)
            .map_err(|e| crate::i18n::fmt!("保存失败：{e}", "Could not save changes: {e}"; e))?;
    }
    drop(lock);
    Ok((desktop, added))
}

// Settings can patch only the whitelisted fields. Do not enumerate folders or
// send their contents, paths or icon positions to the settings window.
pub(crate) fn preferences(storage: &Path, args: &Value) -> Result<Value> {
    let context = listing::Sources::new(storage);
    let fields = args.as_object().ok_or_else(invalid)?;
    let (mut desktop, _) = match crate::text(args, "action")? {
        "status" if fields.len() == 1 => transact(storage, &context, "status", args)?,
        "set" if fields.len() > 2 && args["revision"].is_u64() => {
            let mut patch = json!({"revision":args["revision"],"layout":{}});
            for (key, value) in fields {
                match key.as_str() {
                    "action" | "revision" => (),
                    "hidden" => patch["hidden"] = value.clone(),
                    "widgetShortcut" => {
                        let raw = value.as_str().ok_or_else(invalid)?;
                        crate::widget_shortcut::parse(raw)?;
                        patch["layout"][key] = raw.into();
                    }
                    "desktopSize" | "hideOnDoubleClick" | "wallpaperInput" => {
                        patch["layout"][key] = value.clone()
                    }
                    _ => return Err(invalid()),
                }
            }
            transact(storage, &context, "save", &patch)?
        }
        _ => return Err(invalid()),
    };
    let layout = layout::take_visible(&mut desktop, &context);
    let mut status = json!({
        "revision": desktop.revision,
        "desktopSize": layout.get("desktopSize").and_then(Value::as_str).unwrap_or("medium"),
        "hidden": desktop.desktop.hidden,
        "hideOnDoubleClick": layout.get("hideOnDoubleClick").and_then(Value::as_bool).unwrap_or(true),
        "wallpaperInput":layout.get("wallpaperInput").and_then(Value::as_bool).unwrap_or(true),
        "windowCount": layout.get("windows").and_then(Value::as_array).map_or(0, Vec::len),
    });
    if let Some(key) = layout.get("widgetShortcut").and_then(Value::as_str) {
        status["widgetShortcut"] = key.into();
    }
    Ok(status)
}

// The GPUI mapping host needs layout only. Avoid enumerating the user's
// Desktop or reading all mapped directories on the UI thread.
pub(crate) fn mapping_windows(storage: &Path) -> Result<Vec<Value>> {
    let context = listing::Sources::new(storage);
    let (mut doc, _) = transact(storage, &context, "status", &Value::Null)?;
    let layout = layout::take_visible(&mut doc, &context);
    let mut result = Vec::new();
    for win in layout
        .get("windows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let tabs:Vec<_>=win["ids"].as_array().into_iter().flatten().filter_map(|id|{
            let g=doc.groups.iter().find(|g|g.search.is_none() && id.as_str()==Some(&g.id))?;
            Some(json!({"id":g.id,"title":g.title,"root":g.path,"path":listing::current_path(&layout,g)}))
        }).collect();
        if !tabs.is_empty() {
            result.push(json!({"id":win["id"],"title":win["title"],"active":win["selectedGroupId"],"view":win["view"],"tabs":tabs}));
        }
    }
    Ok(result)
}

pub(crate) fn request(storage: &Path, args: &Value) -> Result<Value> {
    let context = listing::Sources::new(storage);
    let action = crate::text(args, "action")?;
    let (mut desktop, added) = transact(storage, &context, action, args)?;
    // Tab activation has no effect on watch roots, layout or listings. Send
    // an acknowledgement only, not a second copy of every folder's contents.
    if matches!(action, "selectTab" | "nativeLayout") {
        return Ok(json!({"revision":desktop.revision}));
    }
    if action == "browse" {
        return listing::browse(&desktop, &context, args);
    }
    let layout = layout::take_visible(&mut desktop, &context);
    let mut response = json!({"revision":desktop.revision, "hidden":desktop.desktop.hidden});
    if action != "status" {
        response["desktopPaths"] = json!(context.folders);
        response["groups"] = listing::groups(&desktop, &context, &layout);
    }
    if let Some(key) = added {
        response["addedId"] = key.into();
    }
    response["layout"] = Value::Object(layout);
    Ok(response)
}
