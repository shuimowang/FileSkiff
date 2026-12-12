//! Session-local history. A successful shell call is not enough to make an
//! operation reversible. Replays always move the verified handle, never delete.
use super::{ATTR_DIRECTORY, child_path, move_handle_no_replace, path_key};
use crate::i18n::t;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
};

const LIMIT: usize = 100;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Identity {
    volume: u64,
    id: [u8; 16],
    created: u64,
    directory: bool,
}

fn changed() -> String {
    t(
        "项目或所在目录已变化，已停止操作。",
        "The item or its folder changed. No action taken.",
    )
    .into()
}

fn occupied() -> String {
    t(
        "目标位置已有同名项目，未覆盖。",
        "An item already occupies the destination. Nothing was replaced.",
    )
    .into()
}

fn identify(file: &File) -> Option<Identity> {
    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    let mut info = FILE_ID_INFO::default();
    let handle = file.as_raw_handle();
    if unsafe { GetFileInformationByHandle(handle, &mut basic) } == 0
        || basic.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || basic.nNumberOfLinks != 1
        || unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        || info.VolumeSerialNumber == 0
        || info.FileId.Identifier == [0; 16]
    {
        return None;
    }
    Some(Identity {
        volume: info.VolumeSerialNumber,
        id: info.FileId.Identifier,
        created: ((basic.ftCreationTime.dwHighDateTime as u64) << 32)
            | basic.ftCreationTime.dwLowDateTime as u64,
        directory: basic.dwFileAttributes & ATTR_DIRECTORY != 0,
    })
}

fn open(path: &Path, access: u32, share: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn inspect(path: &Path) -> Option<Identity> {
    identify(
        &open(
            path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok()?,
    )
}

fn local(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, 58, 92, 0];
    matches!(unsafe { super::GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}

fn canonical(path: &Path) -> Option<PathBuf> {
    let actual = fs::canonicalize(path).ok()?;
    let plain = PathBuf::from(crate::clean_path(&actual));
    (local(&plain) && path_key(&plain) == path_key(path)).then_some(plain)
}

#[derive(Clone)]
struct Step {
    from: PathBuf,
    to: PathBuf,
    item: Identity,
    old_parent: Identity,
    new_parent: Identity,
}

impl Step {
    fn capture(source: &Path, target: &Path) -> Option<Self> {
        if !local(source) || !local(target) || !missing(target) {
            return None;
        }
        let from = canonical(source)?;
        let parent = canonical(target.parent()?)?;
        let to = child_path(&parent, target.file_name()?.to_str()?).ok()?;
        let file = open(
            &from,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok()?;
        // Avoid volumes whose file IDs are derived from directory slots.
        let mut fs_name = [0u16; 32];
        if unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        } == 0
        {
            return None;
        }
        let fs_name = String::from_utf16(&fs_name[..fs_name.iter().position(|v| *v == 0)?]).ok()?;
        if !matches!(fs_name.as_str(), "NTFS" | "ReFS") {
            return None;
        }
        let item = identify(&file)?;
        let old_parent = inspect(from.parent()?)?;
        let new_parent = inspect(&parent)?;
        if old_parent.volume != item.volume || new_parent.volume != item.volume {
            return None;
        }
        Some(Self {
            from,
            to,
            item,
            old_parent,
            new_parent,
        })
    }

    fn confirmed(&self, path: &str) -> bool {
        path_key(Path::new(path)) == path_key(&self.to)
            && missing(&self.from)
            && inspect(&self.to) == Some(self.item)
    }

    fn replay(&self, redo: bool) -> Result<(), String> {
        let (source, target) = if redo {
            (&self.from, &self.to)
        } else {
            (&self.to, &self.from)
        };
        // Deny rename/deletion of both parent folders until publication.
        let guard = |path: &Path, expected: Identity| {
            let parent = path.parent().ok_or_else(changed)?;
            let file = open(parent, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)
                .map_err(|_| changed())?;
            if identify(&file) != Some(expected) || canonical(parent).as_deref() != Some(parent) {
                return Err(changed());
            }
            Ok(file)
        };
        let _from = guard(&self.from, self.old_parent)?;
        let _to = guard(&self.to, self.new_parent)?;
        let file = open(source, DELETE, FILE_SHARE_READ).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => t(
                "项目已不在记录的位置，请刷新目录后核对。",
                "The item is no longer at the recorded location. Refresh the folder to check.",
            )
            .into(),
            _ => super::name_error(t("移动项目", "move the item"), e),
        })?;
        if identify(&file) != Some(self.item) || canonical(source).as_ref() != Some(source) {
            return Err(changed());
        }
        if !missing(target) {
            return Err(occupied());
        }
        move_handle_no_replace(&file, target).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => occupied(),
            _ => super::name_error(t("移动项目", "move the item"), e),
        })
    }
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

#[derive(Serialize, Default)]
pub(super) struct Entry {
    id: u64,
    kind: &'static str,
    time: u64,
    pub(super) source: String,
    pub(super) target: String,
    pub(super) count: usize,
    pub(super) completed: usize,
    state: &'static str,
    error: String,
    undone: bool,
    #[serde(skip)]
    pub(super) cancelled: bool,
    #[serde(skip)]
    pub(super) noop: bool,
    #[serde(skip)]
    step: Option<Step>,
}

impl Entry {
    pub(super) fn prepare(&mut self, source: &Path, target: &Path) {
        self.step = Step::capture(source, target);
    }

    fn finish(&mut self, error: Option<&String>) {
        self.time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.completed = self.completed.min(self.count);
        self.state = if error.is_none() && !self.cancelled && self.completed == self.count {
            "done"
        } else if self.completed > 0 {
            "partial"
        } else if self.cancelled {
            "cancelled"
        } else {
            "failed"
        };
        if let Some(error) = error {
            self.error.clone_from(error);
        }
        if self.state != "done"
            || !self
                .step
                .as_ref()
                .is_some_and(|step| step.confirmed(&self.target))
        {
            self.step = None;
        }
    }
}

struct History {
    items: VecDeque<Entry>,
    next: u64,
    active: usize,
    replaying: bool,
}

static HISTORY: Mutex<History> = Mutex::new(History {
    items: VecDeque::new(),
    next: 1,
    active: 0,
    replaying: false,
});

fn history() -> std::sync::MutexGuard<'static, History> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner())
}

fn busy() -> String {
    t(
        "文件操作尚未结束，请稍后再试。",
        "Wait for the current file operation to finish.",
    )
    .into()
}

impl History {
    fn next_step(&self, redo: bool) -> Option<&Entry> {
        let mut steps = self
            .items
            .iter()
            .filter(|e| e.step.is_some() && e.undone == redo);
        if redo {
            steps.next()
        } else {
            steps.next_back()
        }
    }

    fn status(&self) -> Value {
        let busy = self.replaying || self.active > 0;
        let undo = self.next_step(false).map(|e| e.id);
        let redo = self.next_step(true).map(|e| e.id);
        json!({"items":self.items.iter().rev().collect::<Vec<_>>(),
            "canUndo":!busy && undo.is_some(),"canRedo":!busy && redo.is_some(),
            "undoId":undo,"redoId":redo,"busy":busy})
    }
}

pub(super) fn track<T>(
    kind: &'static str,
    source: &str,
    target: &str,
    count: usize,
    action: impl FnOnce(&mut Entry) -> Result<T, String>,
) -> Result<T, String> {
    {
        let mut history = history();
        if history.replaying {
            return Err(busy());
        }
        history.active += 1;
    }
    let mut entry = Entry {
        kind,
        source: source.into(),
        target: target.into(),
        count,
        ..Default::default()
    };
    let outcome = action(&mut entry);
    entry.finish(outcome.as_ref().err());
    let mut history = history();
    history.active -= 1;
    if !entry.noop {
        if entry.completed > 0 {
            for item in history.items.iter_mut().filter(|item| item.undone) {
                item.step = None;
            }
        }
        entry.id = history.next;
        history.next += 1;
        if history.items.len() >= LIMIT {
            history.items.pop_front();
        }
        history.items.push_back(entry);
    }
    outcome
}

pub fn operations(args: &Value) -> Result<Value, String> {
    let action = args["action"].as_str().unwrap_or("");
    let mut journal = history();
    if action == "status" {
        return Ok(journal.status());
    }
    if journal.replaying || journal.active != 0 {
        return Err(busy());
    }
    if action == "clear" {
        journal.items.clear();
        return Ok(journal.status());
    }
    let redo = match action {
        "undo" => false,
        "redo" => true,
        _ => return Err(t("未知记录操作。", "Unknown history action.").into()),
    };
    let entry = journal
        .next_step(redo)
        .ok_or_else(|| t("没有可恢复的操作。", "No reversible operation."))?;
    if args.get("id").is_some_and(|v| v.as_u64() != Some(entry.id)) {
        return Err(t(
            "操作记录已变化，请刷新后重试。",
            "History changed. Refresh and try again.",
        )
        .into());
    }
    let id = entry.id;
    let step = entry
        .step
        .clone()
        .expect("next_step only selects reversible entries");
    journal.replaying = true;
    drop(journal);
    let outcome = step.replay(redo);
    let mut journal = history();
    journal.replaying = false;
    outcome?;
    if let Some(entry) = journal.items.iter_mut().find(|e| e.id == id) {
        entry.undone = !redo;
    }
    Ok(journal.status())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{rename, transfer};
    use tempfile::{TempDir, tempdir};

    static SERIAL: Mutex<()> = Mutex::new(());
    struct Sample {
        _lock: std::sync::MutexGuard<'static, ()>,
        root: TempDir,
    }
    impl Sample {
        fn new() -> Self {
            let lock = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
            command("clear").unwrap();
            Self {
                _lock: lock,
                root: tempdir().unwrap(),
            }
        }
        fn path(&self, name: &str) -> String {
            self.root.path().join(name).to_str().unwrap().into()
        }
    }
    fn command(action: &str) -> Result<Value, String> {
        operations(&json!({"action":action}))
    }

    #[test]
    fn rename_replay_preserves_conflicting_and_replaced_files() {
        let sample = Sample::new();
        let before = sample.path("答复 ①.txt");
        fs::write(&before, b"original").unwrap();
        let after = rename(&before, "reply.txt").unwrap();
        let state = command("status").unwrap();
        assert_eq!(state["canUndo"], true, "{state}");
        assert_eq!(state["items"][0]["target"], after);
        assert!(operations(&json!({"action":"undo","id":0})).is_err());
        fs::write(&before, b"keep").unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(&before).unwrap(), b"keep");
        assert_eq!(fs::read(&after).unwrap(), b"original");
        fs::remove_file(&before).unwrap();
        assert_eq!(command("undo").unwrap()["canRedo"], true);
        assert_eq!(fs::read(&before).unwrap(), b"original");
        command("redo").unwrap();
        fs::rename(&after, sample.path("parked")).unwrap();
        fs::write(&after, b"replacement").unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(&after).unwrap(), b"replacement");
        assert!(!Path::new(&before).exists());
    }

    #[test]
    fn shell_move_and_copy_use_real_receipts() {
        let sample = Sample::new();
        let src = sample.path("a.txt");
        let dst = sample.path("folder");
        fs::write(&src, b"first").unwrap();
        fs::create_dir(&dst).unwrap();
        let moved = transfer(std::slice::from_ref(&src), &dst, true).unwrap();
        let state = command("status").unwrap();
        assert_eq!(state["items"][0]["completed"], 1, "{state}");
        assert_eq!(state["canUndo"], true, "{state}");
        assert_eq!(moved.len(), 1);
        assert_eq!(fs::read(&moved[0]).unwrap(), b"first");
        command("undo").unwrap();
        command("redo").unwrap();
        command("undo").unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"first");
        let second = sample.path("b.txt");
        fs::write(&second, b"second").unwrap();
        let copied = transfer(&[src.clone(), second], &dst, false).unwrap();
        assert_eq!(copied.len(), 2);
        let state = command("status").unwrap();
        assert_eq!(state["items"][0]["completed"], 2, "{state}");
        assert_eq!(state["items"][0]["kind"], "copy");
        assert_eq!(state["canUndo"], false);
        assert_eq!(state["canRedo"], false);
        assert!(command("redo").is_err());
        command("clear").unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"first");
    }

    #[test]
    fn multi_move_counts_roots_and_cut_transfer_is_one_entry() {
        let sample = Sample::new();
        let dir = sample.path("tree");
        let file = sample.path("another");
        let nested = sample.path(r"tree\nested");
        let dest = sample.path("out");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&dest).unwrap();
        fs::write(&file, b"test").unwrap();
        fs::write(&nested, b"nested").unwrap();
        transfer(&[dir, nested, file], &dest, true).unwrap();
        let status = command("status").unwrap();
        let row = &status["items"][0];
        assert_eq!(row["count"], 2);
        assert_eq!(row["completed"], 2, "{status}");
        assert_eq!(row["state"], "done");
        assert_eq!(status["canUndo"], false);
        assert_eq!(
            fs::read(sample.path(r"out\tree\nested")).unwrap(),
            b"nested"
        );

        // Exercise the same transfer path as a cut/paste, without touching
        // the system clipboard or relying on its current contents.
        let cut = sample.path(r"out\another");
        let root = sample.path("");
        track("paste", &cut, &root, 1, |entry| {
            crate::files::transfer_items(std::slice::from_ref(&cut), &root, true, entry)
        })
        .unwrap();
        let status = command("status").unwrap();
        assert_eq!(status["items"].as_array().unwrap().len(), 2);
        assert_eq!(status["items"][0]["kind"], "paste");
        assert_eq!(status["canUndo"], true, "{status}");
        command("undo").unwrap();
        assert_eq!(fs::read(&cut).unwrap(), b"test");
    }

    #[test]
    fn history_is_bounded_and_cannot_be_cleared_mid_operation() {
        let _sample = Sample::new();
        for _ in 0..LIMIT + 2 {
            track("copy", "source", "destination", 1, |entry| {
                assert!(command("clear").is_err());
                entry.completed = 1;
                Ok(())
            })
            .unwrap();
        }
        track("recycle", "sample", "", 1, |entry| {
            entry.cancelled = true;
            Ok(())
        })
        .unwrap();
        let status = command("status").unwrap();
        assert_eq!(status["items"].as_array().unwrap().len(), LIMIT);
        assert_eq!(status["items"][0]["state"], "cancelled");
        assert_eq!(command("clear").unwrap()["items"], json!([]));
    }

    #[test]
    fn replaced_parent_and_later_hard_link_are_rejected() {
        let sample = Sample::new();
        let srcdir = sample.path("old");
        let dst = sample.path("new");
        fs::create_dir(&srcdir).unwrap();
        fs::create_dir(&dst).unwrap();
        let file = sample.path(r"old\test");
        fs::write(&file, b"data").unwrap();
        let new = transfer(&[file], &dst, true).unwrap().remove(0);
        assert_eq!(command("status").unwrap()["canUndo"], true);
        fs::rename(&srcdir, sample.path("retained")).unwrap();
        fs::create_dir(&srcdir).unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(&new).unwrap(), b"data");
        let file = rename(&new, "again").unwrap();
        fs::hard_link(&file, sample.path("another link")).unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(file).unwrap(), b"data");
    }

    #[test]
    fn folder_history_branch_and_errors() {
        let sample = Sample::new();
        let initial = sample.path("original");
        fs::create_dir(&initial).unwrap();
        let renamed = rename(&initial, "first").unwrap();
        let second = rename(&renamed, "second").unwrap();
        assert!(rename(&second, "CON").is_err());
        let status = command("status").unwrap();
        assert_eq!(status["items"][0]["state"], "failed");
        assert_eq!(status["items"][1]["id"], status["undoId"]);
        command("undo").unwrap();
        command("undo").unwrap();
        assert!(Path::new(&initial).is_dir());
        command("redo").unwrap();
        let latest = rename(&renamed, "different").unwrap();
        assert!(Path::new(&latest).is_dir());
        assert!(command("redo").is_err());
        let _: Result<(), String> = track("copy", "sample", "target", 2, |entry| {
            entry.completed = 1;
            Err("fixture error".into())
        });
        let state = command("status").unwrap();
        assert_eq!(state["items"][0]["state"], "partial");
        assert_eq!(state["items"][0]["completed"], 1);
        assert_eq!(state["items"][0]["error"], "fixture error");
    }
}
