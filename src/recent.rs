//! Per-profile navigation history. Paths are data only. Neither recording
//! nor displaying, removing or clearing a reference opens its target.
use crate::{files, i18n::t, preferences::WriteLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, Prefix},
    time::SystemTime,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

pub(crate) const FILE_NAME: &str = "recent.json";
const FORMAT: &str = "FileSkiff.Recent/1";
const LIMIT: usize = 100;
const MAX_BYTES: usize = 512 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    path: String,
    is_dir: bool,
    time: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    format: String,
    enabled: bool,
    items: Vec<Entry>,
}

fn valid(path: &str) -> bool {
    let p = Path::new(path);
    if !p.is_absolute()
        || path.chars().any(char::is_control)
        || path.encode_utf16().count() > 32_767
    {
        return false;
    }
    let mut parts = p.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let valid_name = |s: &std::ffi::OsStr| {
        !s.is_empty()
            && !s
                .to_string_lossy()
                .contains([':', '*', '?', '<', '>', '"', '|'])
    };
    match prefix.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share)
            if valid_name(server)
                && valid_name(share)
                && server != "."
                && server != ".."
                && share != ".." => {}
        _ => return false,
    }
    parts.all(|part| match part {
        Component::Normal(name) => valid_name(name),
        Component::RootDir => true,
        _ => false,
    })
}

fn read(file: &File) -> io::Result<History> {
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > MAX_BYTES as u64
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut data)?;
    if data.len() > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let history: History = serde_json::from_slice(&data)?;
    if history.format != FORMAT
        || history.items.len() > LIMIT
        || !history
            .items
            .iter()
            .all(|item| valid(&item.path) && item.time >= 0)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(history)
}

pub(crate) fn owns(file: &File) -> bool {
    read(file).is_ok()
}

fn load(path: &Path) -> io::Result<History> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => read(&file),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(History {
            format: FORMAT.into(),
            enabled: true,
            items: vec![],
        }),
        Err(e) => Err(e),
    }
}

fn publish(storage: &Path, history: &mut History) -> io::Result<()> {
    history.items.truncate(LIMIT);
    let mut bytes = serde_json::to_vec(&history)?;
    // One very long path may displace several older entries. Avoid splitting
    // a UTF-8 path or publishing a history that cannot be read on next start.
    if bytes.len() > MAX_BYTES {
        let mut used =
            serde_json::to_vec(&json!({"format": FORMAT, "enabled":false, "items":[]}))?.len();
        let mut keep = 0;
        for item in &history.items {
            used += serde_json::to_vec(item)?.len() + 1;
            if used > MAX_BYTES {
                break;
            }
            keep += 1;
        }
        history.items.truncate(keep);
        bytes = serde_json::to_vec(&history)?;
    }
    let mut tmp = tempfile::Builder::new()
        .prefix(".recent-")
        .suffix(".tmp")
        .tempfile_in(storage)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(storage.join(FILE_NAME)).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn request(storage: &Path, args: &Value) -> Result<Value, String> {
    let invalid = || t("请求格式无效。", "Invalid request.");
    let action = args["action"].as_str().ok_or_else(invalid)?;
    let path = storage.join(FILE_NAME);
    // Resolve each mutation against the latest committed state from all
    // windows. Readers can use the last complete snapshot without waiting.
    let _lock = (action != "list")
        .then(|| WriteLock::acquire(&path))
        .transpose()?;
    let mut history = load(&path).map_err(|e| {
        let name = FILE_NAME;
        crate::i18n::fmt!("无法读取“{name}”：{e}", "Could not read “{name}”: {e}"; name,e)
    })?;
    let changed = match action {
        "list" => false,
        "clear" => {
            let changed = !history.items.is_empty();
            history.items.clear();
            changed
        }
        "enable" => {
            let value = args["enabled"].as_bool().ok_or_else(invalid)?;
            let changed = history.enabled != value;
            history.enabled = value;
            changed
        }
        "forget" => {
            // Clear the references the user reviewed. A new visit from
            // another window (even at the same path) must survive.
            let items = args["items"]
                .as_array()
                .filter(|v| !v.is_empty() && v.len() <= LIMIT)
                .ok_or_else(invalid)?;
            let mut wanted = std::collections::HashMap::with_capacity(items.len());
            for item in items {
                let path = item["path"]
                    .as_str()
                    .filter(|s| valid(s))
                    .ok_or_else(invalid)?;
                let time = item["time"]
                    .as_i64()
                    .filter(|t| *t >= 0)
                    .ok_or_else(invalid)?;
                wanted.insert(files::path_key(Path::new(path)), time);
            }
            let before = history.items.len();
            history.items.retain(|item| {
                wanted.get(&files::path_key(Path::new(&item.path))) != Some(&item.time)
            });
            before != history.items.len()
        }
        "record" | "remove" => {
            let name = args["path"]
                .as_str()
                .filter(|s| valid(s))
                .ok_or_else(|| t("文件路径无效。", "Invalid file path."))?;
            if action == "record" && !history.enabled {
                return Ok(Value::Null);
            }
            let key = files::path_key(Path::new(name));
            let before = history.items.len();
            history
                .items
                .retain(|item| files::path_key(Path::new(&item.path)) != key);
            if action == "record" {
                history.items.insert(
                    0,
                    Entry {
                        path: name.to_owned(),
                        is_dir: args["isDir"].as_bool().ok_or_else(invalid)?,
                        time: files::timestamp_millis(SystemTime::now()).unwrap_or_default(),
                    },
                );
                true
            } else {
                before != history.items.len()
            }
        }
        _ => return Err(invalid().into()),
    };
    if changed {
        publish(storage, &mut history)
            .map_err(|e| crate::i18n::fmt!("保存失败：{e}", "Could not save changes: {e}"; e))?;
    }
    if action == "record" {
        return Ok(Value::Null);
    }
    Ok(json!({"items":history.items,"enabled":history.enabled}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread};

    fn entries(root: &Path) -> Value {
        request(root, &json!({"action":"list"})).unwrap()
    }

    fn add(root: &Path, p: &str, folder: bool) {
        let result = request(root, &json!({"action":"record","path":p,"isDir":folder})).unwrap();
        assert!(result.is_null());
    }

    #[test]
    fn normalizes_duplicates_and_never_probes_paths() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let root = one.path();
        assert_eq!(entries(root), json!({"enabled":true,"items":[]}));
        assert!(!root.join(FILE_NAME).exists());
        add(root, r"D:\演示\Pictures\", true);
        add(root, r"\\fileskiff.invalid\示例\报价单 😊.xlsx", false);
        add(root, "d:/演示/pictures", true);
        let list = entries(root);
        assert_eq!(list["items"].as_array().unwrap().len(), 2);
        assert_eq!(list["items"][0]["path"], "d:/演示/pictures");
        assert_eq!(list["items"][0]["isDir"], true);
        assert_eq!(list["items"][1]["isDir"], false);
        assert!(list["items"][0]["time"].as_i64().unwrap() > 0);
        assert!(entries(two.path())["items"].as_array().unwrap().is_empty());
        assert!(owns(&File::open(root.join(FILE_NAME)).unwrap()));
    }

    #[test]
    fn forget_only_removes_reviewed_references_and_cannot_delete_real_items() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("未改动.txt");
        fs::write(&original, "original").unwrap();
        let root = dir.path();
        add(root, original.to_str().unwrap(), false);
        add(root, r"F:\others", true);
        let mut old = entries(root)["items"].clone();
        let previous = old[0]["time"].as_i64().unwrap();
        old[0]["time"] = json!(previous - 1);
        add(root, r"E:\new", true);
        let snapshot = entries(root);
        let mut bad = old.clone();
        bad[0]["path"] = json!("invalid");
        assert!(request(root, &json!({"action":"forget","items":bad})).is_err());
        assert_eq!(entries(root), snapshot);
        let after = request(root, &json!({"action":"forget","items":old})).unwrap();
        assert_eq!(after["items"].as_array().unwrap().len(), 2);
        assert_eq!(after["items"][0]["path"], r"E:\new");
        assert_eq!(after["items"][1]["path"], r"F:\others");
        assert_eq!(fs::read_to_string(&original).unwrap(), "original");
    }

    #[test]
    fn pause_remove_and_clear_never_change_originals() {
        let profile = tempfile::tempdir().unwrap();
        let root = profile.path();
        let original = root.join("样本.txt");
        fs::write(&original, b"keep").unwrap();
        add(root, original.to_str().unwrap(), false);
        add(root, root.to_str().unwrap(), true);
        let paused = request(root, &json!({"action":"enable","enabled":false})).unwrap();
        add(root, r"C:\ignored", true);
        assert_eq!(entries(root), paused);
        let next = request(root, &json!({"action":"remove","path":original})).unwrap();
        assert_eq!(next["items"].as_array().unwrap().len(), 1);
        request(root, &json!({"action":"clear"})).unwrap();
        assert_eq!(entries(root), json!({"items":[],"enabled":false}));
        assert_eq!(fs::read(&original).unwrap(), b"keep");
        request(root, &json!({"action":"enable","enabled":true})).unwrap();
        add(root, r"C:\new", true);
        assert_eq!(entries(root)["items"][0]["path"], r"C:\new");
    }

    #[test]
    fn invalid_inputs_and_unknown_files_are_not_adopted() {
        let profile = tempfile::tempdir().unwrap();
        let root = profile.path();
        for path in [
            "",
            r"relative\file",
            r"C:file",
            r"\file",
            r"C:\a\..\b",
            r"\\.\pipe\private",
            r"\\?\GLOBALROOT\Device",
            "C:\\a\0b",
            r"C:\file:stream",
            "https://example.invalid",
        ] {
            assert!(
                request(root, &json!({"action":"record","path":path,"isDir":false})).is_err(),
                "{path}"
            );
        }
        assert!(!root.join(FILE_NAME).exists());
        let other = br#"{"format":"other","enabled":true,"items":[]}"#;
        let file = root.join(FILE_NAME);
        fs::write(&file, other).unwrap();
        assert!(!owns(&File::open(&file).unwrap()));
        assert!(request(root, &json!({"action":"clear"})).is_err());
        assert_eq!(fs::read(&file).unwrap(), other);
    }

    #[test]
    fn concurrent_writers_merge_and_retention_is_bounded() {
        let profile = tempfile::tempdir().unwrap();
        let root = profile.path();
        thread::scope(|s| {
            for id in 0..6 {
                s.spawn(move || add(root, &format!(r"C:\{id}"), false));
            }
        });
        assert_eq!(entries(root)["items"].as_array().unwrap().len(), 6);
        let mut history = load(&root.join(FILE_NAME)).unwrap();
        history.items = (0..LIMIT + 1)
            .map(|i| Entry {
                path: format!(r"C:\{i}"),
                is_dir: false,
                time: 1,
            })
            .collect();
        publish(root, &mut history).unwrap();
        assert_eq!(history.items.len(), LIMIT);
        for item in &mut history.items {
            item.path.push_str(&"文".repeat(2_000));
        }
        publish(root, &mut history).unwrap();
        assert!(!history.items.is_empty() && history.items.len() < LIMIT);
        assert!(owns(&File::open(root.join(FILE_NAME)).unwrap()));
    }
}
