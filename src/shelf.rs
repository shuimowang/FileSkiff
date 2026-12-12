//! A session-only list of references. The UI selects IDs, never replacement
//! paths. Only an explicit refresh may adopt a different item at an old path.
use crate::{
    files::{
        self, Entry,
        identity::{self, Identity},
    },
    i18n::t,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    os::windows::fs::MetadataExt,
    path::{Component, Path},
    sync::{Mutex, MutexGuard},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
};

const LIMIT: usize = 500;
type Result<T> = std::result::Result<T, String>;
static SHELF: Mutex<Shelf> = Mutex::new(Shelf {
    revision: 0,
    next: 1,
    items: Vec::new(),
});

fn lock() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(|p| p.into_inner())
}

fn stale() -> String {
    t(
        "暂存清单已变化，请刷新后重试。",
        "The shelf changed. Refresh it and try again.",
    )
    .into()
}

fn limit() -> String {
    t(
        "暂存清单最多保留 500 项。",
        "The shelf can hold up to 500 items.",
    )
    .into()
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Issue {
    Missing,
    Parent,
    Replaced,
    Edited,
    Unavailable,
    Unsupported,
}
impl Issue {
    fn text(self) -> &'static str {
        match self {
            Self::Missing => t(
                "原位置找不到此项目。",
                "The item is missing from its original location.",
            ),
            Self::Parent => t(
                "来源目录已变化或无法访问。",
                "The source folder changed or is unavailable.",
            ),
            Self::Replaced => t("原项目已被替换。", "The original item was replaced."),
            Self::Edited => t(
                "项目内容或修改时间已变化。",
                "The item contents or modification time changed.",
            ),
            Self::Unavailable => t(
                "项目被占用或无法读取。",
                "The item is busy or inaccessible.",
            ),
            Self::Unsupported => t(
                "请选择本机 NTFS 或 ReFS 上的普通文件或文件夹，暂不支持链接。",
                "Select a regular file or folder on local NTFS or ReFS. Links are not supported.",
            ),
        }
    }
}

fn message(path: &str, issue: Issue) -> String {
    let name = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path);
    format!("“{name}” · {}", issue.text())
}

struct Item {
    id: u64,
    entry: Entry,
    parent: Identity,
    source: Identity,
    change_time: i64,
    write_time: u64,
    issue: Option<Issue>,
}

impl Item {
    fn capture(path: &str, id: u64, guard: Option<&mut Guard>) -> std::result::Result<Self, Issue> {
        let path = Path::new(path);
        if !path.is_absolute()
            || !identity::local(path)
            || path.components().any(|c| matches!(c, Component::ParentDir))
        {
            return Err(Issue::Unsupported);
        }
        let parent = path.parent().ok_or(Issue::Unsupported)?;
        let leaf = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(Issue::Unsupported)?;
        files::child_path(parent, leaf).map_err(|_| Issue::Unsupported)?;
        let parent_path = identity::canonical(parent).ok_or(Issue::Parent)?;
        let directory = identity::open(
            &parent_path,
            FILE_TRAVERSE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )
        .map_err(|_| Issue::Parent)?;
        let parent = identity::identify(&directory).ok_or(Issue::Parent)?;
        let (access, sharing) = if guard.is_some() {
            (FILE_READ_DATA, FILE_SHARE_READ)
        } else {
            (0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        };
        let file = identity::open(path, access, sharing).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Issue::Missing,
            _ => Issue::Unavailable,
        })?;
        let source = identity::stable(&file).ok_or(Issue::Unsupported)?;
        let full = identity::canonical(path).ok_or(Issue::Unsupported)?;
        if full.parent() != Some(&parent_path) || source.volume != parent.volume {
            return Err(Issue::Parent);
        }
        let metadata = file.metadata().map_err(|_| Issue::Unavailable)?;
        let change_time = identity::change_time(&file).ok_or(Issue::Unavailable)?;
        let entry = Entry {
            name: full
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or(Issue::Unsupported)?
                .to_owned(),
            path: full.to_str().ok_or(Issue::Unsupported)?.to_owned(),
            is_dir: metadata.is_dir(),
            size: metadata.is_file().then_some(metadata.len()),
            modified: metadata.modified().ok().and_then(files::timestamp_millis),
            extension: if metadata.is_dir() {
                String::new()
            } else {
                full.extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_lowercase()
            },
            attributes: metadata.file_attributes(),
        };
        if let Some(guard) = guard {
            guard.handles.extend([directory, file]);
        }
        Ok(Self {
            id,
            entry,
            parent,
            source,
            change_time,
            write_time: metadata.last_write_time(),
            issue: None,
        })
    }

    fn verify(&self, guard: Option<&mut Guard>) -> Option<Issue> {
        match Self::capture(&self.entry.path, self.id, guard) {
            Err(issue) => Some(issue),
            Ok(now) if now.parent != self.parent => Some(Issue::Parent),
            Ok(now) if now.source != self.source || now.entry.path != self.entry.path => {
                Some(Issue::Replaced)
            }
            Ok(now)
                if now.change_time != self.change_time
                    || now.write_time != self.write_time
                    || now.entry.size != self.entry.size =>
            {
                Some(Issue::Edited)
            }
            _ => None,
        }
    }

    fn value(&self) -> Value {
        let mut value = json!(self.entry);
        value["id"] = self.id.into();
        value["issue"] = self.issue.map(Issue::text).unwrap_or_default().into();
        value
    }
}

struct Shelf {
    revision: u64,
    next: u64,
    items: Vec<Item>,
}

impl Shelf {
    fn view(&self) -> Value {
        json!({"revision":self.revision,"items":self.items.iter().map(Item::value).collect::<Vec<_>>()})
    }

    fn validate(&self, args: &Value) -> Result<()> {
        if args["revision"].as_u64() != Some(self.revision) {
            return Err(stale());
        }
        Ok(())
    }

    fn selected(&self, args: &Value) -> Result<Vec<usize>> {
        self.validate(args)?;
        let ids = args["ids"]
            .as_array()
            .filter(|ids| !ids.is_empty() && ids.len() <= LIMIT)
            .ok_or(t("请先选择暂存项。", "Select items on the shelf."))?;
        let mut seen = HashSet::new();
        ids.iter()
            .map(|v| {
                let id = v.as_u64().filter(|n| seen.insert(*n)).ok_or_else(stale)?;
                self.items.iter().position(|r| r.id == id).ok_or_else(stale)
            })
            .collect()
    }

    fn add(&mut self, paths: Vec<String>) -> Result<Value> {
        if paths.is_empty() {
            return Err(t("请先选择项目。", "Select items first.").into());
        }
        if paths.len() > LIMIT {
            return Err(limit());
        }
        // Plan the whole addition before changing any references. A child of
        // an included folder would otherwise be copied or archived twice.
        let mut known: std::collections::HashMap<_, _> = self
            .items
            .iter()
            .map(|r| {
                (
                    files::path_key(Path::new(&r.entry.path)),
                    (r.entry.path.clone(), r.source),
                )
            })
            .collect();
        let mut added = Vec::new();
        let mut duplicates = 0;
        for path in paths {
            let item = Item::capture(&path, self.next + added.len() as u64, None)
                .map_err(|e| message(&path, e))?;
            let key = files::path_key(Path::new(&item.entry.path));
            if let Some((original, source)) = known.get(&key) {
                if original != &item.entry.path && *source != item.source {
                    return Err(files::ambiguous_selection());
                }
                duplicates += 1;
                continue;
            }
            known.insert(key, (item.entry.path.clone(), item.source));
            added.push(item);
        }
        // Do not fold a child into a different case-sensitive parent.
        for item in self.items.iter().chain(&added) {
            for parent in Path::new(&item.entry.path).ancestors().skip(1) {
                if let Some((original, source)) = known.get(&files::path_key(parent))
                    && parent != Path::new(original)
                    && identity::inspect(parent) != Some(*source)
                {
                    return Err(files::ambiguous_selection());
                }
            }
        }
        let covered = |item: &Item| {
            Path::new(&item.entry.path)
                .ancestors()
                .skip(1)
                .any(|p| known.contains_key(&files::path_key(p)))
        };
        let merged = self.items.iter().filter(|r| covered(r)).count();
        let next = self.next + added.len() as u64;
        let total = added.len();
        added.retain(|r| !covered(r));
        duplicates += total - added.len();
        if self.items.len() - merged + added.len() > LIMIT {
            return Err(limit());
        }
        let count = added.len();
        if count != 0 {
            self.items.retain(|r| !covered(r));
            self.items.extend(added);
            self.next = next;
            self.revision += 1;
        }
        let mut result = self.view();
        result["added"] = count.into();
        result["duplicates"] = duplicates.into();
        result["merged"] = merged.into();
        Ok(result)
    }

    fn guard(&mut self, indices: &[usize]) -> Result<Guard> {
        let mut guard = Guard::default();
        let mut first = None;
        for &i in indices {
            let item = &mut self.items[i];
            item.issue = item.verify(Some(&mut guard));
            if let Some(issue) = item.issue
                && first.is_none()
            {
                first = Some(message(&item.entry.path, issue));
            }
        }
        if let Some(error) = first {
            return Err(error);
        }
        Ok(guard)
    }
}

// Held only while a consumer opens or copies the approved items. No list
// mutex is held across a Shell dialog, archive job or LAN negotiation.
#[derive(Debug, Default)]
pub(crate) struct Guard {
    handles: Vec<File>,
}

pub(crate) fn hold(args: &Value, paths: &[String]) -> Result<Guard> {
    let Some(ticket) = args.get("shelf") else {
        return Ok(Guard::default());
    };
    let mut shelf = lock();
    let selected = shelf.selected(ticket)?;
    if selected.len() != paths.len()
        || selected
            .iter()
            .zip(paths)
            .any(|(&index, path)| shelf.items[index].entry.path != *path)
    {
        return Err(stale());
    }
    shelf.guard(&selected)
}

pub(crate) fn request(args: &Value) -> Result<Value> {
    let mut shelf = lock();
    match crate::text(args, "action")? {
        "status" => {}
        "add" => {
            if args.get("revision").is_some() {
                shelf.validate(args)?;
            }
            return shelf.add(crate::strings(args, "paths")?);
        }
        "check" => {
            if args.get("revision").is_some() {
                shelf.validate(args)?;
            }
            for item in &mut shelf.items {
                item.issue = item.verify(None);
            }
        }
        "clear" => {
            shelf.validate(args)?;
            shelf.items.clear();
            shelf.revision += 1;
        }
        "remove" => {
            let indices = shelf.selected(args)?;
            let ids = indices
                .into_iter()
                .map(|i| shelf.items[i].id)
                .collect::<HashSet<_>>();
            shelf.items.retain(|r| !ids.contains(&r.id));
            shelf.revision += 1;
        }
        "refresh" => {
            let selected = shelf.selected(args)?;
            for i in selected {
                let item = &mut shelf.items[i];
                match Item::capture(&item.entry.path, item.id, None) {
                    Ok(fresh) => *item = fresh,
                    Err(issue) => item.issue = Some(issue),
                }
            }
            shelf.revision += 1;
        }
        "copy" => {
            let selected = shelf.selected(args)?;
            let target = crate::text(args, "path")?;
            let _guard = shelf.guard(&selected)?;
            let paths = selected
                .iter()
                .map(|&i| shelf.items[i].entry.path.clone())
                .collect::<Vec<_>>();
            drop(shelf);
            // Shell reports descendants as well as the selected roots. Only
            // expose the actual top-level copies (including collision names).
            let folder = |p: &Path| files::path_key(Path::new(&crate::clean_path(p)));
            let requested = folder(Path::new(target));
            let resolved = fs::canonicalize(target).ok().as_deref().map(folder);
            let mut outputs = files::transfer(&paths, target, false)?;
            let mut seen = HashSet::new();
            outputs.retain(|output| {
                let path = Path::new(output);
                path.parent().is_some_and(|parent| {
                    let key = folder(parent);
                    key == requested || resolved.as_ref() == Some(&key)
                }) && seen.insert(folder(path))
            });
            if outputs.len() != paths.len() {
                return Err(t(
                    "未收到全部复制结果，请先核对目标文件夹。暂存项已保留。",
                    "Some copies could not be confirmed. Check the destination before retrying. The shelf was kept.",
                ).into());
            }
            let mut view = lock().view();
            view["outputs"] = json!(outputs);
            return Ok(view);
        }
        _ => return Err(t("未知暂存操作。", "Unknown shelf action.").into()),
    }
    Ok(shelf.view())
}

#[cfg(test)]
pub(crate) struct TestGuard {
    _guard: std::sync::MutexGuard<'static, ()>,
}
#[cfg(test)]
pub(crate) fn fixture() -> TestGuard {
    static TEST: Mutex<()> = Mutex::new(());
    let guard = TEST.lock().unwrap_or_else(|p| p.into_inner());
    *lock() = Shelf {
        revision: 0,
        next: 1,
        items: Vec::new(),
    };
    TestGuard { _guard: guard }
}
#[cfg(test)]
impl Drop for TestGuard {
    fn drop(&mut self) {
        lock().items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn call(action: &str) -> Value {
        request(&json!({"action":action})).unwrap()
    }

    fn ticket(view: &Value) -> Value {
        let ids: Vec<_> = view["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["id"])
            .collect();
        json!({"ids":ids, "revision":view["revision"]})
    }

    fn paths(view: &Value) -> Vec<String> {
        view["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["path"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn copy_two_same_names_without_overwrite_and_record_the_batch() {
        let _test = fixture();
        let _log = files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = tempdir().unwrap();
        let dir = |s: &str| root.path().join(s);
        for (folder, content) in [("一", "left"), ("二", "right"), ("out", "keep")] {
            fs::create_dir(dir(folder)).unwrap();
            fs::write(dir(folder).join("工作 文档.txt"), content).unwrap();
        }
        let left = dir("一").join("工作 文档.txt");
        let right = dir("二").join("工作 文档.txt");
        let view = request(&json!({"action":"add","paths":[left,right,left]})).unwrap();
        assert_eq!(view["added"], 2);
        assert_eq!(view["duplicates"], 1);
        assert_eq!(view["items"][1]["isDir"], false);
        assert_eq!(view["items"][1]["extension"], "txt");
        let mut copy = ticket(&view);
        copy["action"] = "copy".into();
        copy["path"] = json!(dir("out"));
        let result = request(&copy).unwrap();
        assert_eq!(result["items"], view["items"]);
        assert_eq!(result["outputs"].as_array().unwrap().len(), 2);
        let mut data = fs::read_dir(dir("out"))
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
            .collect::<Vec<_>>();
        data.sort();
        assert_eq!(data, ["keep", "left", "right"]);
        assert_eq!(
            fs::read_to_string(dir("out").join("工作 文档.txt")).unwrap(),
            "keep"
        );
        let history = files::operations(&json!({"action":"status"})).unwrap();
        assert_eq!(history["items"][0]["kind"], "copy");
        assert_eq!(history["items"][0]["completed"], 2);
        copy["action"] = "remove".into();
        assert_eq!(request(&copy).unwrap()["items"], json!([]));
        assert_eq!(fs::read_to_string(left).unwrap(), "left");
        assert_eq!(fs::read_to_string(right).unwrap(), "right");
        assert!(request(&copy).is_err());
    }

    #[test]
    fn equal_length_edits_with_preserved_modified_date_require_refresh() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let path = root.path().join("preserve.txt");
        fs::write(&path, "before").unwrap();
        let stamp = fs::metadata(&path).unwrap().modified().unwrap();
        let state = request(&json!({"action":"add","paths":[path]})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&path, "change").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), stamp);
        assert_eq!(call("check")["items"][0]["issue"], Issue::Edited.text());
        assert!(hold(&json!({"shelf":ticket(&state)}), &paths(&state)).is_err());
    }

    #[test]
    fn copying_same_named_trees_keeps_existing_directory_and_all_sources() {
        let _test = fixture();
        let _log = files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = tempdir().unwrap();
        let path = |parent: &str| root.path().join(parent).join("Folder");
        for parent in ["source-a", "source-b", "out"] {
            fs::create_dir_all(path(parent)).unwrap();
            fs::write(path(parent).join("readme"), parent).unwrap();
        }
        let view =
            request(&json!({"action":"add","paths":[path("source-a"),path("source-b")]})).unwrap();
        let out = root.path().join("out");
        let mut args = ticket(&view);
        args["action"] = "copy".into();
        args["path"] = json!(out);
        let receipt = request(&args).unwrap();
        assert_eq!(receipt["outputs"].as_array().unwrap().len(), 2);
        assert_eq!(
            fs::read_to_string(path("out").join("readme")).unwrap(),
            "out"
        );
        let mut copies = fs::read_dir(&out)
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path().join("readme")).unwrap())
            .collect::<Vec<_>>();
        copies.sort();
        assert_eq!(copies, ["out", "source-a", "source-b"]);
        for parent in ["source-a", "source-b"] {
            assert_eq!(
                fs::read_to_string(path(parent).join("readme")).unwrap(),
                parent
            );
        }
        assert_eq!(call("check")["items"], view["items"]);
    }

    #[test]
    fn no_partial_copy_until_explicit_refresh() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let dir = root.path().join("out");
        fs::create_dir(&dir).unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::write(&a, "first").unwrap();
        fs::write(&b, "second").unwrap();
        let view = request(&json!({"action":"add","paths":[a,b]})).unwrap();
        let mut copy = ticket(&view);
        copy["action"] = "copy".into();
        copy["path"] = json!(dir);
        fs::write(&b, "updated").unwrap();
        assert!(request(&copy).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let checked = call("check");
        assert_eq!(checked["items"][0]["issue"], "");
        assert_eq!(checked["items"][1]["issue"], Issue::Edited.text());
        let refreshed = request(
            &json!({"action":"refresh","ids":[view["items"][1]["id"]],"revision":view["revision"]}),
        )
        .unwrap();
        assert_eq!(refreshed["items"][1]["issue"], "");
        assert_eq!(refreshed["items"][1]["size"], 7);
        assert!(request(&copy).is_err());
        assert!(hold(&json!({"shelf":ticket(&refreshed)}), &paths(&refreshed)).is_ok());
        fs::rename(&b, root.path().join("saved")).unwrap();
        assert_eq!(call("check")["items"][1]["issue"], Issue::Missing.text());
        fs::write(&b, "changed").unwrap();
        assert_eq!(call("check")["items"][1]["issue"], Issue::Replaced.text());
        assert!(hold(&json!({"shelf":ticket(&refreshed)}), &paths(&refreshed)).is_err());
    }

    #[test]
    fn pinned_source_is_readable_and_parent_replacement_is_detected() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let dir = root.path().join("src");
        let parked = root.path().join("parked");
        fs::create_dir(&dir).unwrap();
        let p = dir.join("source");
        fs::write(&p, "retained").unwrap();
        let view = request(&json!({"action":"add","paths":[p]})).unwrap();
        let args = json!({"shelf":ticket(&view)});
        let source = paths(&view);
        let held = hold(&args, &source).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "retained");
        assert!(fs::OpenOptions::new().write(true).open(&p).is_err());
        assert!(fs::rename(&p, dir.join("other")).is_err());
        assert!(fs::rename(&dir, &parked).is_err());
        drop(held);
        fs::rename(&dir, &parked).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::rename(parked.join("source"), &p).unwrap();
        assert_eq!(call("check")["items"][0]["issue"], Issue::Parent.text());
        assert!(hold(&args, &source).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "retained");
    }

    #[test]
    fn directory_merge_and_ticket_binding() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let dir = root.path().join("tree");
        let child = dir.join("child");
        let peer = root.path().join("peer");
        fs::create_dir(&dir).unwrap();
        fs::write(&child, "child").unwrap();
        fs::write(&peer, "peer").unwrap();
        let first = request(&json!({"action":"add","paths":[child,peer]})).unwrap();
        let second = request(&json!({"action":"add","paths":[dir]})).unwrap();
        assert_eq!(second["merged"], 1);
        assert_eq!(second["items"][1]["isDir"], true);
        let duplicate = request(&json!({"action":"add","paths":[child]})).unwrap();
        assert_eq!(duplicate["duplicates"], 1);
        assert_eq!(duplicate["revision"], second["revision"]);
        let args = json!({"shelf":ticket(&second)});
        let mut paths = paths(&second);
        assert!(hold(&args, &paths).is_ok());
        assert!(hold(&args, &paths[..1]).is_err());
        paths.reverse();
        assert!(hold(&args, &paths).is_err());
        assert!(hold(&json!({}), &paths).is_ok());
        assert!(hold(&json!({"shelf":null}), &paths).is_err());
        assert!(hold(&json!({"shelf":ticket(&first)}), &paths).is_err());
        assert!(request(&json!({"action":"clear"})).is_err());
        assert!(request(&json!({"action":"remove","revision":second["revision"],"ids":[second["items"][0]["id"],second["items"][0]["id"]]})).is_err());
        request(&json!({"action":"clear","revision":second["revision"]})).unwrap();
        assert!(child.is_file() && peer.is_file());
    }

    #[test]
    fn limit_and_invalid_batches_are_atomic() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let files: Vec<_> = (0..=LIMIT)
            .map(|i| root.path().join(format!("{i}.txt")))
            .collect();
        for p in &files {
            fs::write(p, "test").unwrap();
        }
        assert!(
            request(&json!({"action":"add","paths":[files[0],root.path().join("unknown")]}))
                .is_err()
        );
        assert_eq!(call("status")["items"], json!([]));
        let full = request(&json!({"action":"add","paths":files[..LIMIT]})).unwrap();
        assert_eq!(full["added"], LIMIT);
        assert!(request(&json!({"action":"add","paths":[files[LIMIT]]})).is_err());
        assert_eq!(call("status")["items"], full["items"]);
    }
}
