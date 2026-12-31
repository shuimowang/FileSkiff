//! Windows Quick Access folder pins. Enumeration is a read-only, ordered
//! overlay. A deliberate star click can request one pin or unpin verb.
use crate::{files, i18n::t};
use std::{
    collections::HashSet,
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    sync::{Arc, Condvar, Mutex, Weak},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::E_NOTIMPL,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            Variant::{VARIANT, VT_BOOL},
        },
        UI::Shell::{Folder2, FolderItem, FolderItem2, IShellDispatch, Shell},
    },
    core::{BSTR, Error, Interface},
};

use windows_sys::{
    Win32::{
        Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    core::w,
};

const QUICK_ACCESS: &str = "shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}";
const TIMEOUT: Duration = Duration::from_secs(2);

type Folders = Result<Vec<String>, String>;

struct Query {
    start: Instant,
    answer: Mutex<Option<Folders>>,
    ready: Condvar,
}

// Concurrent windows in one process share one bounded read, even if a
// third-party Shell provider is stuck. No idle thread and no timer polling.
static ACTIVE: Mutex<Weak<Query>> = Mutex::new(Weak::new());

/// Call from a background task. A failed read is distinct from no pins:
/// callers can keep the last good view while Explorer is restarting.
pub(crate) fn folders() -> Folders {
    let job = {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = active.upgrade() {
            job
        } else {
            let job = Arc::new(Query {
                start: Instant::now(),
                answer: Mutex::new(None),
                ready: Condvar::new(),
            });
            let owner = job.clone();
            std::thread::Builder::new()
                .name("fileskiff-quick-access".into())
                .spawn(move || {
                    let result = read_pins().map_err(|e| e.to_string());
                    *owner.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                    owner.ready.notify_all();
                })
                .map_err(|e| e.to_string())?;
            *active = Arc::downgrade(&job);
            job
        }
    };
    let lock = job.answer.lock().unwrap_or_else(|e| e.into_inner());
    let (result, _) = job
        .ready
        .wait_timeout_while(lock, TIMEOUT.saturating_sub(job.start.elapsed()), |v| {
            v.is_none()
        })
        .unwrap_or_else(|e| e.into_inner());
    result.clone().unwrap_or_else(|| {
        Err(t(
            "操作超时，请重试。",
            "The operation timed out. Please try again.",
        )
        .into())
    })
}

fn is_pin(value: &VARIANT) -> Option<bool> {
    // Do not coerce strings, numbers, empty values or unavailable properties.
    if value.vt() != VT_BOOL {
        return None;
    }
    bool::try_from(value).ok()
}

fn disk_path(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && !path.components().any(|c| c == Component::ParentDir)
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && files::ensure_literal_path(path).is_ok()
}

/// Eligibility is a path/drive check only. Never stat a favorite in the UI.
pub(crate) fn supported(path: &Path) -> bool {
    disk_path(path) && files::identity::local(path)
}

fn read_pins() -> windows::core::Result<Vec<String>> {
    // All COM objects and their owned BSTR/VARIANTs stay on this STA and are
    // released before its COM guard. No InvokeVerb, metadata scan or file open.
    let _sta = crate::thumbnails::Apartment::new()?;
    let shell: IShellDispatch = unsafe { CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER)? };
    Ok(snapshot(&shell)?
        .into_iter()
        .map(|(path, _)| path)
        .collect())
}

fn snapshot(shell: &IShellDispatch) -> windows::core::Result<Vec<(String, FolderItem2)>> {
    let home = unsafe { shell.NameSpace(&VARIANT::from(QUICK_ACCESS))? };
    let items = unsafe { home.Items()? };
    let count = unsafe { items.Count()? };
    let key = BSTR::from("System.Home.IsPinned");
    let mut folders = Vec::new();
    let mut seen = HashSet::new();
    let mut known_property = false;
    for index in 0..count {
        let item = unsafe { items.Item(&VARIANT::from(index))? }.cast::<FolderItem2>()?;
        // IsPinnedToNameSpaceTree is true for frequent folders as well.
        // Query the Home pin flag before obtaining any filesystem path.
        let Some(pinned) = unsafe { item.ExtendedProperty(&key) }
            .ok()
            .as_ref()
            .and_then(is_pin)
        else {
            continue;
        };
        known_property = true;
        if !pinned {
            continue;
        }
        let Ok(path) = String::try_from(unsafe { item.Path()? }) else {
            continue;
        };
        let folder = Path::new(&path);
        if !supported(folder)
            || !unsafe { item.IsFileSystem()? }.as_bool()
            || !unsafe { item.IsFolder()? }.as_bool()
        {
            continue;
        }
        if seen.insert(files::path_key(folder)) {
            folders.push((path, item));
        }
    }
    if count != 0 && !known_property {
        return Err(Error::from_hresult(E_NOTIMPL));
    }
    Ok(folders)
}

// FileSkiff windows can be different processes. Never queue another write
// behind an unresponsive Shell, or retry an acknowledged command as a toggle.
struct Writer(OwnedHandle);

impl Writer {
    fn acquire() -> Result<Self, String> {
        let raw = unsafe {
            CreateMutexW(
                std::ptr::null(),
                0,
                w!("Local\\FileSkiff.QuickAccess.Write.1"),
            )
        };
        if raw.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        match unsafe { WaitForSingleObject(raw, 0) } {
            WAIT_ABANDONED | WAIT_OBJECT_0 => Ok(Self(handle)),
            _ => Err(t(
                "请先完成或取消正在进行的操作。",
                "Finish or cancel active tasks first.",
            )
            .into()),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0.as_raw_handle());
        }
    }
}

fn unavailable() -> String {
    t(
        "当前文件夹不可访问。",
        "The current folder is inaccessible.",
    )
    .into()
}

fn timeout() -> String {
    t(
        "操作超时，请重试。",
        "The operation timed out. Please try again.",
    )
    .into()
}

fn exact_folder(path: &Path) -> Result<std::fs::File, String> {
    if !supported(path) {
        return Err(unavailable());
    }
    // Walk from the volume down. Reject junctions before following their
    // targets, including a local-looking path that redirects to a share.
    let mut current = std::path::PathBuf::new();
    for part in path.components() {
        current.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let meta = current.symlink_metadata().map_err(|_| unavailable())?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(unavailable());
        }
    }
    files::identity::open(path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE).map_err(|_| unavailable())
}

fn same_directory(wanted: &Path, actual: &Path, handle: &std::fs::File) -> bool {
    if wanted == actual {
        return true;
    }
    // Only allow case-normalization if both paths have the same identity.
    supported(actual)
        && files::path_key(wanted) == files::path_key(actual)
        && files::identity::identify(handle).is_some_and(|id| {
            exact_folder(actual)
                .is_ok_and(|candidate| files::identity::identify(&candidate) == Some(id))
        })
}

fn change(path: &str, add: bool, started: Instant) -> Result<(), String> {
    let _writer = Writer::acquire()?;
    let path = crate::picker::absolute(path)?;
    let handle = exact_folder(&path)?;
    let _sta = crate::thumbnails::Apartment::new().map_err(|e| e.to_string())?;
    let shell: IShellDispatch = unsafe { CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| e.to_string())?;
    let read = || snapshot(&shell).map_err(|e| e.to_string());
    let original = read()?;
    let key = files::path_key(&path);
    let existing = original
        .iter()
        .find(|(s, _)| files::path_key(Path::new(s)) == key);
    if let Some((target, _)) = existing
        && !same_directory(&path, Path::new(target), &handle)
    {
        return Err(files::ambiguous_selection());
    }
    if existing.is_some() == add {
        return Ok(());
    }
    let item: FolderItem = if let Some((_, pin)) = existing {
        pin.cast().map_err(|e| e.to_string())?
    } else {
        let location = VARIANT::from(path.to_str().ok_or_else(unavailable)?);
        let folder = unsafe { shell.NameSpace(&location) }.map_err(|e| e.to_string())?;
        let view: Folder2 = folder.cast().map_err(|e| e.to_string())?;
        unsafe { view.Self_() }.map_err(|e| e.to_string())?
    };
    let actual = unsafe { item.Path() }.map_err(|e| e.to_string())?;
    let actual = String::try_from(actual).map_err(|_| unavailable())?;
    if !same_directory(&path, Path::new(&actual), &handle)
        || !unsafe { item.IsFolder() }.is_ok_and(|b| b.as_bool())
        || !unsafe { item.IsFileSystem() }.is_ok_and(|b| b.as_bool())
    {
        return Err(unavailable());
    }
    if started.elapsed() >= TIMEOUT {
        return Err(timeout());
    }
    // Always use an explicit, nonempty canonical verb. In particular, remove
    // via the item obtained from Quick Access, never by calling pin again.
    let verb = VARIANT::from(if add { "pintohome" } else { "unpinfromhome" });
    unsafe { item.InvokeVerb(&verb) }.map_err(|e| e.to_string())?;
    for delay in [0, 40, 80, 160, 320, 640, 960] {
        if started.elapsed() >= Duration::from_secs(5) {
            break;
        }
        if delay != 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if let Ok(after) = read() {
            let found = after
                .iter()
                .any(|(p, _)| same_directory(&path, Path::new(p), &handle));
            if found == add {
                return Ok(());
            }
        }
    }
    Err(timeout())
}

pub(crate) fn set_pinned(path: &str, add: bool) -> Result<(), String> {
    if !disk_path(Path::new(path)) {
        return Err(unavailable());
    }
    let path = path.to_owned();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let started = Instant::now();
    std::thread::Builder::new()
        .name("fileskiff-quick-access-edit".into())
        .spawn(move || {
            let _ = sender.send(change(&path, add, started));
        })
        .map_err(|e| e.to_string())?;
    receiver
        .recv_timeout(Duration::from_secs(6))
        .map_err(|_| timeout())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_boolean_pins_are_accepted() {
        assert_eq!(is_pin(&VARIANT::from(true)), Some(true));
        assert_eq!(is_pin(&VARIANT::from(false)), Some(false));
        assert_eq!(is_pin(&VARIANT::default()), None);
        assert_eq!(is_pin(&VARIANT::from(-1i32)), None);
        assert_eq!(is_pin(&VARIANT::from("true")), None);
    }

    #[test]
    fn roots_survive_but_network_virtual_and_ambiguous_paths_do_not() {
        for s in [r"D:\", r"F:\Projects\文稿", r"E:\A B\开发"] {
            assert!(disk_path(Path::new(s)));
        }
        for s in [
            r"D:",
            r"\Documents",
            r"C:\A\..\B",
            r"\\server\share",
            r"\\?\C:\Folder",
            r"shell:Downloads",
            r"C:\folder. ",
            "C:\\A\0B",
        ] {
            assert!(!disk_path(Path::new(s)));
        }
    }

    #[test]
    #[ignore = "read the current user's actual Quick Access folder count"]
    fn actual_pins_are_local_and_distinct() {
        let paths = folders().expect("Read Quick Access pins");
        let mut seen = HashSet::new();
        for path in &paths {
            let p = Path::new(path);
            assert!(disk_path(p) && files::identity::local(p));
            assert!(seen.insert(files::path_key(p)));
        }
        eprintln!("Explorer local folder pins: {}", paths.len());
    }

    #[test]
    fn rejects_non_folders_without_shell_changes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("plain.txt");
        std::fs::write(&path, "test").unwrap();
        assert!(exact_folder(&path).is_err());
        assert!(exact_folder(&root.path().join("missing")).is_err());
        assert!(!supported(Path::new(r"\\host\share")));
    }

    #[test]
    #[ignore = "explicitly opt in to pin and unpin one new temporary folder"]
    fn round_trip_temporary_folder() {
        assert!(std::env::var("FILESKIFF_PIN_TEST").as_deref() == Ok("1"));
        let fixture = tempfile::Builder::new()
            .prefix("FileSkiff-PinQA-")
            .tempdir()
            .unwrap();
        let folder = fixture.path().to_str().unwrap();
        let original = folders().unwrap();
        let target = files::path_key(fixture.path());
        let matches = |s: &String| files::path_key(Path::new(s)) == target;
        assert!(!original.iter().any(matches));
        // No assertions until the cleanup has been attempted. The only path
        // passed to a modifying verb is the unique, fresh fixture above.
        let add = set_pinned(folder, true);
        let visible = folders();
        let repeated = if add.is_ok() {
            set_pinned(folder, true)
        } else {
            Err(unavailable())
        };
        let remove = set_pinned(folder, false);
        let restored = folders();
        assert!(remove.is_ok(), "temporary pin cleanup failed");
        assert!(
            restored.is_ok_and(|pins| pins == original),
            "original order changed"
        );
        assert!(
            add.is_ok() && repeated.is_ok(),
            "temporary folder not pinned"
        );
        let visible = visible.unwrap();
        assert_eq!(visible.iter().filter(|p| matches(p)).count(), 1);
        assert!(visible.into_iter().filter(|p| !matches(p)).eq(original));
        eprintln!("temporary pin and unpin verified; original order restored");
    }
}
