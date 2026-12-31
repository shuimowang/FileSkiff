//! Per-profile list of references. The UI selects IDs, never replacement
//! paths. Only an explicit refresh may adopt a different item at an old path.
mod storage;
pub(crate) use storage::{FILE_NAME, owns, set_storage};

use crate::{
    files::{
        self, Entry,
        identity::{self, Identity},
    },
    i18n::t,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    os::windows::fs::MetadataExt,
    path::{Component, Path},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
};

const LIMIT: usize = 500;
type Result<T> = std::result::Result<T, String>;

pub(crate) fn stale() -> String {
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

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: u64,
    entry: Entry,
    parent: Identity,
    source: Identity,
    change_time: i64,
    write_time: u64,
    #[serde(skip)]
    issue: Option<Issue>,
}

impl Item {
    fn capture(path: &str, id: u64, guard: Option<&mut Guard>) -> std::result::Result<Self, Issue> {
        Self::inspect(path, id, guard, false)
    }
    fn inspect(
        path: &str,
        id: u64,
        guard: Option<&mut Guard>,
        picker_only: bool,
    ) -> std::result::Result<Self, Issue> {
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
        let (access, sharing) = match &guard {
            // A move must allow the Shell to rename/delete the source. Still
            // deny writers and keep its parent pinned throughout the transfer.
            Some(g) if g.moving => (0, FILE_SHARE_READ | FILE_SHARE_DELETE),
            Some(_) => (FILE_READ_DATA, FILE_SHARE_READ),
            None => (0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE),
        };
        let file = identity::open(path, access, sharing).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Issue::Missing,
            _ => Issue::Unavailable,
        })?;
        let source = if picker_only && guard.is_none() {
            identity::picker_id(&file)
        } else {
            identity::stable(&file)
        }
        .ok_or(Issue::Unsupported)?;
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
        self.compare(Self::capture(&self.entry.path, self.id, guard))
    }
    fn compare(&self, now: std::result::Result<Self, Issue>) -> Option<Issue> {
        match now {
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
        if let Some(issue) = self.issue {
            value["reviewable"] = matches!(issue, Issue::Edited | Issue::Replaced).into();
            value["missing"] = (issue == Issue::Missing).into();
        }
        value
    }
}

/// A reference owned by one picker. Reuse the shelf identity checks, but
/// never read or mutate the persistent shelf from this value.
pub(crate) struct PickerFile(Item);

impl PickerFile {
    pub(crate) fn capture(path: &str) -> Result<Self> {
        let item = Item::inspect(path, 0, None, true).map_err(|issue| message(path, issue))?;
        if item.entry.is_dir {
            return Err(t(
                "请选择文件，或双击进入文件夹。",
                "Select a file or double-click a folder to browse.",
            )
            .into());
        }
        Ok(Self(item))
    }
    pub(crate) fn key(&self) -> [u8; 32] {
        self.0.source.fingerprint()
    }
    pub(crate) fn entry(&self) -> &Entry {
        &self.0.entry
    }
    pub(crate) fn verify(&self) -> Result<()> {
        match self
            .0
            .compare(Item::inspect(&self.0.entry.path, 0, None, true))
        {
            Some(issue) => Err(message(&self.0.entry.path, issue)),
            None => Ok(()),
        }
    }
}

// A review is a transient, single-use authorization. Nothing is pinned while
// the user reads the two versions and no identity is sent to another process.
pub(crate) struct Review {
    revision: u64,
    prior: Identity,
    replacement: Item,
}
impl Review {
    pub(crate) fn entry(&self) -> &Entry {
        &self.replacement.entry
    }
    pub(crate) fn confirm(self) -> Result<Value> {
        let mut guard = Guard::default();
        if self.replacement.verify(Some(&mut guard)).is_some() {
            return Err(t(
                "项目再次变化，请重新核对后再收录。",
                "The item changed again. Review it before updating.",
            )
            .into());
        }
        storage::access(true, |shelf| {
            if shelf.revision != self.revision {
                return Err(stale());
            }
            let old = shelf
                .items
                .iter_mut()
                .find(|item| item.id == self.replacement.id)
                .ok_or_else(stale)?;
            if old.source != self.prior
                || old.parent != self.replacement.parent
                || old.entry.path != self.replacement.entry.path
                || old.entry.is_dir != self.replacement.entry.is_dir
            {
                return Err(stale());
            }
            *old = self.replacement;
            shelf.revision += 1;
            Ok(shelf.view())
        })
    }
}
pub(crate) fn review(revision: u64, id: u64, path: &str) -> Result<Review> {
    let (parent, prior, dir) = storage::access(false, |shelf| {
        if shelf.revision != revision {
            return Err(stale());
        }
        let old = shelf
            .items
            .iter()
            .find(|item| item.id == id && item.entry.path == path)
            .ok_or_else(stale)?;
        Ok((old.parent, old.source, old.entry.is_dir))
    })?;
    let replacement = Item::capture(path, id, None).map_err(|reason| message(path, reason))?;
    if replacement.parent != parent
        || replacement.entry.is_dir != dir
        || replacement.entry.path != path
    {
        return Err(t(
            "来源目录或项目类型已变化，请从原位置重新添加。",
            "The folder or item type changed. Add the item again from its source.",
        )
        .into());
    }
    Ok(Review {
        revision,
        prior,
        replacement,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shelf {
    format: String,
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

    fn guard(&mut self, indices: &[usize], moving: bool) -> Result<Guard> {
        let mut guard = Guard {
            moving,
            handles: Vec::new(),
        };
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
    moving: bool,
}

pub(crate) fn hold(args: &Value, paths: &[String]) -> Result<Guard> {
    let Some(ticket) = args.get("shelf") else {
        return Ok(Guard::default());
    };
    storage::access(false, |shelf| {
        let selected = shelf.selected(ticket)?;
        if selected.len() != paths.len()
            || selected
                .iter()
                .zip(paths)
                .any(|(&index, path)| shelf.items[index].entry.path != *path)
        {
            return Err(stale());
        }
        shelf.guard(&selected, false)
    })
}

fn transfer(args: &Value, action: &str) -> Result<Value> {
    let moving = action == "move";
    let target = if action == "clipboard" {
        None
    } else {
        Some(crate::text(args, "path")?)
    };
    let folder = |p: &Path| files::path_key(Path::new(&crate::clean_path(p)));
    let requested = target.map(|p| folder(Path::new(p)));
    let resolved = target
        .and_then(|p| fs::canonicalize(p).ok())
        .as_deref()
        .map(folder);
    let in_target = |path: &str| {
        Path::new(path).parent().is_some_and(|parent| {
            let key = folder(parent);
            requested.as_ref() == Some(&key) || resolved.as_ref() == Some(&key)
        })
    };
    let (guard, mut paths, mut moved) = storage::access(false, |shelf| {
        let mut selected = shelf.selected(args)?;
        if moving {
            // Dropping a mixed selection into one of its source directories
            // leaves those already there checked, available and untouched.
            selected.retain(|&i| !in_target(&shelf.items[i].entry.path));
        }
        let guard = shelf.guard(&selected, moving)?;
        let mut paths = Vec::with_capacity(selected.len());
        let mut moved = std::collections::HashMap::new();
        for i in selected {
            let item = &shelf.items[i];
            paths.push(item.entry.path.clone());
            if moving {
                moved.insert(item.id, (item.source, item.entry.path.clone()));
            }
        }
        Ok((guard, paths, moved))
    })?;
    let Some(target) = target else {
        files::copy_file_paths(&paths, false)?;
        return Ok(json!({"copied":paths.len()}));
    };
    // Shell may report descendants as well as the selected roots. Only pass
    // actual top-level results (including collision names) back to the UI.
    let mut outputs = if paths.is_empty() {
        vec![]
    } else {
        files::transfer(&paths, target, moving)?
    };
    drop(guard);
    // A user-selected Skip retires neither the source nor its shelf ticket.
    // An unexpected partial Shell result must still fail the checks below.
    paths.retain(|path| !files::transfer_skipped(path));
    moved.retain(|_, (_, path)| !files::transfer_skipped(path));
    let mut seen = HashSet::new();
    outputs.retain(|p| in_target(p) && seen.insert(folder(Path::new(p))));
    let missing = |p: &String| matches!(fs::symlink_metadata(p), Err(e) if e.kind() == io::ErrorKind::NotFound);
    if outputs.len() != paths.len()
        || (moving
            && (!paths.iter().all(missing) || outputs.iter().any(|p| !Path::new(p).exists())))
    {
        return Err(if moving {
            t("操作已取消或未全部完成。", "The operation was cancelled or only partially completed.")
        } else {
            t(
                "未收到全部复制结果，请先核对目标文件夹。暂存项已保留。",
                "Some copies could not be confirmed. Check the destination before retrying. The shelf was kept.",
            )
        }.into());
    }
    // Another window may have edited the list during the Shell operation.
    // Retire only the successfully moved references with the same identity.
    let mut view = storage::access(!moved.is_empty(), |shelf| {
        let before = shelf.items.len();
        shelf
            .items
            .retain(|item| moved.get(&item.id).map(|(source, _)| source) != Some(&item.source));
        if before != shelf.items.len() {
            shelf.revision += 1;
        }
        Ok(shelf.view())
    })
    .unwrap_or_else(|warning| json!({"warning":warning}));
    view["outputs"] = json!(outputs);
    view["moved"] = moved.len().into();
    Ok(view)
}

pub(crate) fn request(args: &Value) -> Result<Value> {
    request_at(None, args)
}

/// The desktop checks for commits on a timer. Check the revision and build
/// the view from a single snapshot, without opening out-of-scope sources.
pub(crate) fn desktop_snapshot(
    profile: &Path,
    known: Option<u64>,
    visible: impl Fn(&str) -> bool,
) -> Result<Option<(u64, Vec<Value>)>> {
    storage::access_at(Some(profile), false, |shelf| {
        if known == Some(shelf.revision) {
            return Ok(None);
        }
        let rows = shelf
            .items
            .iter_mut()
            .filter(|item| visible(&item.entry.path))
            .map(|item| {
                item.issue = item.verify(None);
                item.value()
            })
            .collect();
        Ok(Some((shelf.revision, rows)))
    })
}

/// Reference-only requests. A desktop worker is tied to one profile for its
/// entire lifetime, including while its final queued mutations drain.
pub(crate) fn request_at(profile: Option<&Path>, args: &Value) -> Result<Value> {
    let action = crate::text(args, "action")?;
    if profile.is_none() && matches!(action, "copy" | "move" | "clipboard") {
        return transfer(args, action);
    }
    let write = matches!(action, "add" | "clear" | "remove");
    storage::access_at(profile, write, |shelf| {
        match action {
            "status" if args["revision"].as_u64() == Some(shelf.revision) => {
                return Ok(json!({"unchanged":true,"revision":shelf.revision}));
            }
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
            _ => return Err(t("未知暂存操作。", "Unknown shelf action.").into()),
        }
        Ok(shelf.view())
    })
}

#[cfg(test)]
pub(crate) struct TestGuard {
    _guard: std::sync::MutexGuard<'static, ()>,
    root: tempfile::TempDir,
}
#[cfg(test)]
pub(crate) fn fixture() -> TestGuard {
    use std::sync::Mutex;
    static TEST: Mutex<()> = Mutex::new(());
    let guard = TEST.lock().unwrap_or_else(|p| p.into_inner());
    let root = tempfile::tempdir().unwrap();
    set_storage(root.path());
    TestGuard {
        _guard: guard,
        root,
    }
}
#[cfg(test)]
impl Drop for TestGuard {
    fn drop(&mut self) {
        storage::reset();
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
    fn persists_original_identity_across_restarts_and_isolates_profiles() {
        let session = fixture();
        let profile = session.root.path();
        let files = tempdir().unwrap();
        let document = files.path().join("示例 文档 🏝.txt");
        fs::write(&document, b"origin").unwrap();
        let initial = request(&json!({"action":"add","paths":[document]})).unwrap();
        assert_eq!(
            request(&json!({"action":"status","revision":initial["revision"]})).unwrap(),
            json!({"unchanged":true,"revision":initial["revision"]})
        );
        assert!(owns(&File::open(profile.join(FILE_NAME)).unwrap()));
        let alternate = tempdir().unwrap();
        set_storage(alternate.path());
        assert_eq!(call("status")["items"], json!([]));
        assert!(!alternate.path().join(FILE_NAME).exists());
        fs::rename(&document, files.path().join("retained")).unwrap();
        fs::write(&document, b"newer!").unwrap();
        set_storage(profile);
        assert_eq!(
            call("status"),
            json!({"revision":initial["revision"],"items":initial["items"]})
        );
        assert_eq!(call("check")["items"][0]["issue"], Issue::Replaced.text());
        assert!(hold(&json!({"shelf":ticket(&initial)}), &paths(&initial)).is_err());
        request(&json!({"action":"clear", "revision":initial["revision"]})).unwrap();
        set_storage(profile);
        assert_eq!(call("status")["items"], json!([]));
        assert_eq!(fs::read(&document).unwrap(), b"newer!");
        assert_eq!(fs::read(files.path().join("retained")).unwrap(), b"origin");
        let after = request(&json!({"action":"add","paths":[document]})).unwrap();
        assert_ne!(after["items"][0]["id"], initial["items"][0]["id"]);
        assert!(request(&json!({"action":"clear","revision":initial["revision"]})).is_err());
        assert_eq!(call("status")["items"], after["items"]);
    }

    #[test]
    fn stale_windows_reject_destructive_commands_and_merge_additions() {
        let session = fixture();
        let dir = tempdir().unwrap();
        let first = dir.path().join("one");
        fs::write(&first, b"a").unwrap();
        let original = request(&json!({"action":"add","paths":[first]})).unwrap();
        let before = fs::read(session.root.path().join(FILE_NAME)).unwrap();
        let mut jobs = vec![];
        for i in 0..8 {
            let p = dir.path().join(format!("file-{i}"));
            fs::write(&p, b"b").unwrap();
            jobs.push(std::thread::spawn(move || {
                request(&json!({"action":"add","paths":[p]}))
            }));
        }
        for job in jobs {
            job.join().unwrap().unwrap();
        }
        let latest = request(&json!({"action":"status","revision": original["revision"]})).unwrap();
        assert_eq!(latest["items"].as_array().unwrap().len(), 9);
        assert!(request(&json!({"action":"remove","revision":original["revision"],"ids":[original["items"][0]["id"]]})).is_err());
        let path = session.root.path().join(FILE_NAME);
        let after = fs::read(&path).unwrap();
        // Stand in for an atomic replacement by another window.
        set_storage(session.root.path());
        fs::write(&path, before).unwrap();
        assert_eq!(call("status")["items"], original["items"]);
        let pending = tempfile::NamedTempFile::new_in(session.root.path()).unwrap();
        fs::write(pending.path(), after).unwrap();
        pending.persist(path).unwrap();
        assert_eq!(call("status"), latest);
    }

    #[test]
    fn failed_publication_rolls_back_the_in_memory_mutation() {
        use std::os::windows::fs::OpenOptionsExt;
        let session = fixture();
        let input = tempdir().unwrap();
        let file = input.path().join("retain");
        fs::write(&file, b"unchanged").unwrap();
        let before = request(&json!({"action":"add","paths":[file]})).unwrap();
        let snapshot = session.root.path().join(FILE_NAME);
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&snapshot)
            .unwrap();
        let clear = json!({"action":"clear","revision":before["revision"]});
        assert!(request(&clear).is_err());
        drop(lock);
        assert_eq!(fs::read_dir(session.root.path()).unwrap().count(), 1);
        assert_eq!(call("status")["items"], before["items"]);
        assert_eq!(request(&clear).unwrap()["items"], json!([]));
        assert_eq!(fs::read(file).unwrap(), b"unchanged");
    }

    #[test]
    fn malformed_shelf_cannot_replace_sources_or_be_claimed_as_ours() {
        let session = fixture();
        let path = session.root.path().join(FILE_NAME);
        let input = tempdir().unwrap();
        let file = input.path().join("other");
        fs::write(&file, b"protected").unwrap();
        let initial = request(&json!({"action":"add","paths":[file]})).unwrap();
        let mut document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        document["items"][0]["entry"]["path"] = json!(r"\\server.invalid\share\other");
        for bytes in [serde_json::to_vec(&document).unwrap(), b"broken".to_vec()] {
            fs::write(&path, &bytes).unwrap();
            assert!(!owns(&File::open(&path).unwrap()));
            assert!(request(&json!({"action":"status"})).is_err());
            assert!(request(&json!({"action":"clear","revision":initial["revision"]})).is_err());
            assert!(request(&json!({"action":"add","paths":[file]})).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(fs::read(&file).unwrap(), b"protected");
        }
    }

    #[test]
    fn moving_skips_same_directory_retains_collisions_and_uses_history() {
        let session = fixture();
        let _history = files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = tempdir().unwrap();
        let out = root.path().join("dest");
        fs::create_dir(&out).unwrap();
        let file = root.path().join("keep.txt");
        let existing = out.join("keep.txt");
        fs::write(&file, b"source").unwrap();
        fs::write(&existing, b"destination").unwrap();
        let view = request(&json!({"action":"add","paths":[existing,file]})).unwrap();
        let mut batch = ticket(&view);
        batch["action"] = json!("move");
        batch["path"] = json!(out);
        let result = request(&batch).unwrap();
        assert_eq!(result["moved"], 1);
        assert_eq!(
            fs::read(result["outputs"][0].as_str().unwrap()).unwrap(),
            b"source"
        );
        assert_eq!(fs::read(&existing).unwrap(), b"destination");
        assert!(!file.exists());
        assert_eq!(result["items"], json!([view["items"][0]]));
        set_storage(session.root.path());
        assert_eq!(call("status")["items"], result["items"]);
        let history = files::operations(&json!({"action":"status"})).unwrap();
        assert_eq!(history["items"][0]["kind"], "move");
        assert_eq!(history["items"][0]["completed"], 1);
        assert!(request(&batch).is_err());
        let mut same = ticket(&result);
        same["action"] = json!("move");
        same["path"] = json!(out);
        let unchanged = request(&same).unwrap();
        assert_eq!(unchanged["moved"], 0);
        assert_eq!(unchanged["revision"], result["revision"]);
        assert_eq!(fs::read(&existing).unwrap(), b"destination");
    }

    #[test]
    fn folder_move_rejects_a_descendant_and_preserves_the_tree() {
        let _session = fixture();
        let _history = files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = tempdir().unwrap();
        let folder = root.path().join("tree");
        let child = folder.join("nested");
        let out = root.path().join("out");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir(&out).unwrap();
        fs::write(child.join("payload.txt"), b"payload").unwrap();
        let view = request(&json!({"action":"add","paths":[folder]})).unwrap();
        let mut batch = ticket(&view);
        batch["action"] = json!("move");
        batch["path"] = json!(child);
        assert!(request(&batch).is_err());
        assert_eq!(call("status")["items"], view["items"]);
        batch["path"] = json!(out);
        let result = request(&batch).unwrap();
        assert_eq!(result["moved"], 1);
        assert_eq!(result["items"], json!([]));
        assert!(!folder.exists());
        assert_eq!(
            fs::read(out.join("tree/nested/payload.txt")).unwrap(),
            b"payload"
        );
    }

    #[test]
    fn move_rejects_changed_source_without_partial_effects() {
        let _session = fixture();
        let root = tempdir().unwrap();
        let out = root.path().join("out");
        fs::create_dir(&out).unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let view = request(&json!({"action":"add","paths":[a,b]})).unwrap();
        let mut batch = ticket(&view);
        batch["action"] = json!("move");
        batch["path"] = json!(out);
        fs::write(&b, b"edited").unwrap();
        assert!(request(&batch).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        assert_eq!(fs::read(a).unwrap(), b"a");
        assert_eq!(fs::read(b).unwrap(), b"edited");
        assert_eq!(call("status")["revision"], view["revision"]);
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
    fn confirmation_refuses_another_replacement_and_a_changed_list() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let file = root.path().join("report.txt");
        let other = root.path().join("other.txt");
        fs::write(&file, b"A").unwrap();
        let info = request(&json!({"action":"add","paths":[file]})).unwrap();
        let revision = info["revision"].as_u64().unwrap();
        let id = info["items"][0]["id"].as_u64().unwrap();
        fs::rename(&file, root.path().join("original")).unwrap();
        fs::write(&file, b"B").unwrap();
        let candidate = review(revision, id, file.to_str().unwrap()).unwrap();
        assert_eq!(candidate.entry().size, Some(1));
        fs::rename(&file, root.path().join("reviewed")).unwrap();
        fs::write(&file, b"C").unwrap();
        assert!(candidate.confirm().is_err());
        assert_eq!(call("check")["revision"], revision);
        assert_eq!(call("check")["items"][0]["issue"], Issue::Replaced.text());
        let candidate = review(revision, id, file.to_str().unwrap()).unwrap();
        fs::write(&other, b"other").unwrap();
        request(&json!({"action":"add","paths":[other]})).unwrap();
        assert!(candidate.confirm().is_err());
        assert_eq!(call("check")["items"][0]["issue"], Issue::Replaced.text());
        let r = call("check")["revision"].as_u64().unwrap();
        review(r, id, file.to_str().unwrap())
            .unwrap()
            .confirm()
            .unwrap();
        assert_eq!(call("check")["items"][0]["issue"], "");
        assert_eq!(fs::read(&file).unwrap(), b"C");
        assert_eq!(fs::read(root.path().join("reviewed")).unwrap(), b"B");
        assert_eq!(fs::read(root.path().join("original")).unwrap(), b"A");
    }
    #[test]
    fn missing_or_different_kind_must_be_added_manually() {
        let _test = fixture();
        let root = tempdir().unwrap();
        let file = root.path().join("sample.txt");
        fs::write(&file, b"prior").unwrap();
        let info = request(&json!({"action":"add","paths":[file]})).unwrap();
        let revision = info["revision"].as_u64().unwrap();
        let id = info["items"][0]["id"].as_u64().unwrap();
        fs::rename(&file, root.path().join("moved")).unwrap();
        assert!(review(revision, id, file.to_str().unwrap()).is_err());
        fs::create_dir(&file).unwrap();
        assert!(review(revision, id, file.to_str().unwrap()).is_err());
        assert!(review(revision, id, root.path().join("moved").to_str().unwrap()).is_err());
        assert_eq!(call("check")["revision"], revision);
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
        let id = view["items"][1]["id"].as_u64().unwrap();
        let revision = view["revision"].as_u64().unwrap();
        let refreshed = review(revision, id, b.to_str().unwrap())
            .unwrap()
            .confirm()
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
