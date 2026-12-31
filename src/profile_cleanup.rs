//! Inspect once, then delete only the selected, verified handles. A directory
//! name, an extension or a path found *inside* settings never grants ownership.
use crate::files::{
    self,
    identity::{self, Identity},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_READONLY, FILE_DISPOSITION_INFO, FILE_READ_DATA, FILE_SHARE_READ,
    FILE_STREAM_INFO, FILE_TRAVERSE, FileDispositionInfo, FileStreamInfo,
    GetFileInformationByHandleEx, SetFileInformationByHandle,
};

const CHANGED: &str = "profile_changed";
const IN_USE: &str = "profile_in_use";
const MAX_FILES: usize = 16_384;
const MAX_DIRS: usize = 2048;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Cache,
    Settings,
    Passwords,
}

#[derive(Clone, Copy)]
enum Dir {
    Root,
    Rust,
    Runtime,
    Compatibility,
    Index,
    OldIndex,
    Scopes,
    IndexScopes,
    OldScopes,
    Scoped,
    ScopedIndex,
    ScopedLegacy,
    Favorites,
    Passwords,
    WebView,
    Browser,
    Default,
    Cache,
    Code,
    Blocks,
    Simple,
    SimpleIndex,
}

#[derive(Clone, Copy)]
enum Kind {
    FolderSizes,
    Recent,
    ReleaseSeen,
    Shelf,
    DesktopLayout,
    WeatherCache,
    CopyLog,
    LegacyBinary,
    Database,
    Owner,
    Wal,
    Shm,
    Settings,
    Places,
    Monitors,
    Password,
    BlockIndex,
    BlockData,
    Shader,
    SimpleHeader,
    SimpleItem,
    SimpleTable,
}

impl Kind {
    fn group(self) -> Group {
        match self {
            Self::Settings
            | Self::Places
            | Self::Monitors
            | Self::CopyLog
            | Self::Recent
            | Self::ReleaseSeen
            | Self::Shelf
            | Self::DesktopLayout => Group::Settings,
            Self::Password => Group::Passwords,
            _ => Group::Cache,
        }
    }
}

fn scope(name: &str, digits: usize) -> bool {
    name.len() == digits
        && name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
}

// Early builds extracted a specific 1.8.8 compatibility executable to a
// content-addressed directory. Do not generalize this to arbitrary EXEs.
const LEGACY_HASHES: [&str; 3] = [
    "3a428194295f5879f277a93788b1fe8c317fe2aabd5e526bc1df2a0b6a4de1cc",
    "6d4bf30de6aa3a1718a9bd4491ce4b1c64cefd91fe6098574a9c70d857af9e90",
    "e24ced5f58d521d0b20741aa2bff56f29181d9c338d2355afcf350b84db703c0",
];

fn directory(parent: Dir, name: &str) -> Option<Dir> {
    use Dir::*;
    Some(match (parent, name) {
        (Root, "Rust") => Rust,
        (Rust, "Runtime") => Runtime,
        (Runtime, id) if LEGACY_HASHES.iter().any(|hash| &hash[..24] == id) => Compatibility,
        (Root, "Index") => OldIndex,
        (Root | ScopedLegacy, "Favorites") => Favorites,
        (Root | Scoped, "ArchivePasswords") => Passwords,
        (Rust, "Index") => Index,
        (Rust, "Scopes") => Scopes,
        (OldIndex, "Scopes") => OldScopes,
        (Index, "Scopes") => IndexScopes,
        (Scopes, key) if scope(key, 24) => Scoped,
        (OldScopes, key) if scope(key, 24) => ScopedLegacy,
        (IndexScopes, key) if scope(key, 24) => ScopedIndex,
        (Rust | Scoped, "WebView") => WebView,
        (WebView, "EBWebView") => Browser,
        (Browser, "Default") => Default,
        (Browser, "GrShaderCache" | "ShaderCache" | "GraphiteDawnCache")
        | (Default, "DawnGraphiteCache" | "DawnWebGPUCache" | "GPUCache") => Blocks,
        (Default, "Cache") => Cache,
        (Default, "Code Cache") => Code,
        (Cache, "Cache_Data") | (Code, "js" | "wasm") => Simple,
        (Simple, "index-dir") => SimpleIndex,
        _ => return None,
    })
}

fn kind(parent: Dir, name: &str) -> Option<Kind> {
    use Dir::*;
    Some(match (parent, name) {
        (Rust | Scoped, "settings.json") => Kind::Settings,
        (Rust | Scoped, crate::native_picker::folder_sizes::cache::FILE_NAME) => Kind::FolderSizes,
        (Rust | Scoped, crate::recent::FILE_NAME) => Kind::Recent,
        (Rust | Scoped, crate::update::seen::FILE_NAME) => Kind::ReleaseSeen,
        (Rust | Scoped, crate::shelf::FILE_NAME) => Kind::Shelf,
        (Rust | Scoped, crate::desktop_data::FILE_NAME) => Kind::DesktopLayout,
        (Rust | Scoped, crate::weather::cache::NAME) => Kind::WeatherCache,
        (Rust | Scoped, s) if crate::copy_log::is_name(s) => Kind::CopyLog,
        (Compatibility, "Qingyu.Compatibility.exe") => Kind::LegacyBinary,
        (Root | ScopedLegacy, "folder-monitors.xml") => Kind::Monitors,
        (Favorites, "places.v2") => Kind::Places,
        (Passwords, s) if s.strip_suffix(".bin").is_some_and(|v| scope(v, 64)) => Kind::Password,
        (Index | ScopedIndex, "files.db") => Kind::Database,
        (Index | ScopedIndex, "files.owner") => Kind::Owner,
        (Index | ScopedIndex, "files.db-wal") => Kind::Wal,
        (Index | ScopedIndex, "files.db-shm") => Kind::Shm,
        (Blocks, "index") => Kind::BlockIndex,
        (Blocks, "data_0" | "data_1" | "data_2" | "data_3") => Kind::BlockData,
        (Blocks, s)
            if s.strip_prefix("f_")
                .is_some_and(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit())) =>
        {
            Kind::Shader
        }
        (Simple, "index") => Kind::SimpleHeader,
        (Simple, s)
            if s.split_once('_').is_some_and(|(hash, suffix)| {
                hash.len() == 16
                    && hash.bytes().all(|b| b.is_ascii_hexdigit())
                    && matches!(suffix, "0" | "1")
            }) =>
        {
            Kind::SimpleItem
        }
        (SimpleIndex, "the-real-index") => Kind::SimpleTable,
        _ => return None,
    })
}

// Read only through the inspected file, never through paths in the document.
fn recognizable(kind: Kind, path: &Path, file: &File, len: u64) -> bool {
    fn valid(kind: Kind, path: &Path, mut file: &File, len: u64) -> Option<bool> {
        use Kind::*;
        match kind {
            CopyLog => return Some(crate::copy_log::owns(path, file)),
            FolderSizes => return Some(crate::native_picker::folder_sizes::cache::owns(file)),
            Recent => return Some(crate::recent::owns(file)),
            ReleaseSeen => return Some(crate::update::seen::owns(file)),
            Shelf => return Some(crate::shelf::owns(file)),
            DesktopLayout => return Some(crate::desktop_data::owns(file)),
            WeatherCache => return Some(crate::weather::cache::owns(file)),
            LegacyBinary => {
                if len != 75_034_112 {
                    return None;
                }
                let dir = path.parent()?.file_name()?.to_str()?;
                let expected = LEGACY_HASHES.iter().find(|hash| &hash[..24] == dir)?;
                let mut hasher = Sha256::new();
                io::copy(&mut file, &mut hasher).ok()?;
                return Some(format!("{:x}", hasher.finalize()) == *expected);
            }
            Settings | Places | Monitors => {
                let max = if matches!(kind, Settings) {
                    262_144
                } else {
                    1_048_576
                };
                if len > max {
                    return None;
                }
                let mut data = String::new();
                file.take(max + 1).read_to_string(&mut data).ok()?;
                let text = data.trim_start_matches('\u{feff}').trim_end();
                return Some(match kind {
                    Settings => {
                        let state: Value = serde_json::from_str(text).ok()?;
                        let keys = state.as_object()?;
                        keys.len() == 4
                            && state["active"].is_u64()
                            && state["favorites"].is_array()
                            && state["tabs"].is_array()
                            && state["prefs"]["theme"].is_string()
                            && state["prefs"]["restoreTabs"].is_boolean()
                            && state["prefs"]["showHidden"].is_boolean()
                    }
                    Places => {
                        let mut lines = text.lines();
                        lines.next() == Some("QingyuPlaces/2")
                            && lines.all(|line| {
                                line.split_once('\t').is_some_and(|(key, value)| {
                                    matches!(key, "known" | "legacy" | "path")
                                        && !value.is_empty()
                                        && !value.contains('\t')
                                })
                            })
                    }
                    Monitors => {
                        let mut lines = text.lines();
                        lines.next() == Some("<?xml version=\"1.0\" encoding=\"utf-8\"?>")
                            && lines.next() == Some("<folderMonitors>")
                            && lines.next_back() == Some("</folderMonitors>")
                            && lines.all(|line| {
                                line.starts_with("  <folder path64=\"")
                                    && line.contains("\" events=\"")
                                    && line.contains("\" recursive=\"")
                                    && line.contains("\" notify=\"")
                                    && line.ends_with("\" />")
                            })
                    }
                    _ => unreachable!(),
                });
            }
            Password => {
                if len == 0 || len > 1_048_576 {
                    return None;
                }
                // The vault verifies the per-record DPAPI entropy and wipes
                // the plaintext itself. No secret is ever part of this plan.
                return Some(crate::archive::owns_password(
                    path.parent()?.parent()?,
                    path.file_stem()?.to_str()?,
                ));
            }
            Owner => return Some(len == 0),
            _ => {}
        }
        let mut data = [0u8; 100];
        let n = len.min(data.len() as u64) as usize;
        file.read_exact(&mut data[..n]).ok()?;
        let bytes = &data[..n];
        // FileSkiff's database ID and schema revision live in the SQLite header.
        const SIMPLE: [u8; 8] = [0x30, 0x5c, 0x72, 0xa7, 0x1b, 0x6d, 0xfb, 0xfc];
        Some(match kind {
            Database => {
                len >= 512
                    && len.is_multiple_of(512)
                    && bytes.starts_with(b"SQLite format 3\0")
                    && bytes[60..64] == 1u32.to_be_bytes()
                    && bytes[68..72] == 0x51595249u32.to_be_bytes()
            }
            Wal => {
                len >= 32
                    && matches!(&bytes[..4], [0x37, 0x7f, 0x06, 0x82 | 0x83])
                    && bytes[4..8] == 3007000u32.to_be_bytes()
                    && {
                        let page = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
                        (512..=65_536).contains(&page)
                            && page.is_power_of_two()
                            && (len - 32).is_multiple_of(page as u64 + 24)
                    }
            }
            Shm => {
                len >= 32768
                    && len.is_multiple_of(32768)
                    && bytes.starts_with(&3007000u32.to_le_bytes())
                    && bytes[..48] == bytes[48..96]
            }
            BlockIndex => len >= 368 && bytes.starts_with(&[0xc3, 0xca, 0x03, 0xc1, 0, 0, 3, 0]),
            BlockData => {
                let index = path
                    .file_name()?
                    .to_str()?
                    .strip_prefix("data_")?
                    .parse::<usize>()
                    .ok()?;
                let width = [36u32, 256, 1024, 4096].get(index).copied()?;
                len >= 8192
                    && bytes.starts_with(&[0xc3, 0xca, 0x04, 0xc1, 0, 0, 2, 0])
                    && bytes[8..10] == (index as u16).to_le_bytes()
                    && bytes[12..16] == width.to_le_bytes()
            }
            Shader => len >= 16 && bytes.starts_with(b"\x0d\0\0\0BPLG\x01\0\0\0"),
            SimpleHeader => {
                len == 24 && bytes.starts_with(&SIMPLE) && bytes[8..12] == 9u32.to_le_bytes()
            }
            SimpleItem => len >= 24 && bytes.starts_with(&SIMPLE),
            SimpleTable => {
                len >= 48
                    && u32::from_le_bytes(bytes[..4].try_into().ok()?) as u64 == len - 8
                    && bytes[8..16] == [0x6f, 0x79, 0x20, 0x72, 0x65, 0x74, 0x6e, 0x65]
            }
            _ => unreachable!(),
        })
    }
    valid(kind, path, file, len) == Some(true)
}

fn failure(e: io::Error) -> String {
    match e.raw_os_error() {
        Some(5 | 32 | 33) => IN_USE,
        _ => CHANGED,
    }
    .into()
}

fn open_directory(path: &Path) -> Result<(File, Identity)> {
    let file = identity::open(path, FILE_TRAVERSE, FILE_SHARE_READ).map_err(failure)?;
    let id = identity::stable(&file).ok_or(CHANGED)?;
    if !file.metadata().map_err(failure)?.is_dir() {
        return Err(CHANGED.into());
    }
    Ok((file, id))
}

#[derive(Eq, PartialEq)]
struct Stamp {
    id: Identity,
    size: u64,
    modified: u64,
    change: i64,
}

fn stamp(file: &File) -> Result<Stamp> {
    let meta = file.metadata().map_err(failure)?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_READONLY != 0 {
        return Err(CHANGED.into());
    }
    let id = identity::stable(file).ok_or(CHANGED)?;
    let change = identity::change_time(file).ok_or(CHANGED)?;
    if !plain_stream(file, false) {
        return Err(CHANGED.into());
    }
    Ok(Stamp {
        id,
        size: meta.len(),
        modified: meta.last_write_time(),
        change,
    })
}

pub(crate) fn plain_stream(file: &File, directory: bool) -> bool {
    // Named streams might hold unrelated data. Fail closed if Windows cannot
    // enumerate the file's streams or the buffer was too small.
    let mut stream = [0u64; 64];
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            stream.as_mut_ptr().cast(),
            size_of_val(&stream) as u32,
        )
    } == 0
    {
        return directory && io::Error::last_os_error().raw_os_error() == Some(38);
    }
    let info = unsafe { &*stream.as_ptr().cast::<FILE_STREAM_INFO>() };
    if directory {
        return info.NextEntryOffset == 0 && info.StreamNameLength == 0;
    }
    if info.NextEntryOffset != 0 || info.StreamNameLength != 14 {
        return false;
    }
    // StreamName is a variable-length UTF-16 field in the aligned buffer.
    let name = unsafe {
        let offset = std::mem::offset_of!(FILE_STREAM_INFO, StreamName);
        std::slice::from_raw_parts(stream.as_ptr().cast::<u8>().add(offset).cast::<u16>(), 7)
    };
    name.iter().copied().eq("::$DATA".encode_utf16())
}

pub(crate) fn mark_deleted(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Item {
    path: PathBuf,
    stamp: Stamp,
    kind: Kind,
}

pub(crate) struct Plan {
    root: PathBuf,
    dirs: HashMap<PathBuf, Identity>,
    files: Vec<Item>,
    warnings: Vec<String>,
}

pub(crate) fn inspect() -> Result<Plan> {
    let local = files::local_app_data().ok_or(CHANGED)?;
    let supplied = std::env::var_os("LOCALAPPDATA").ok_or(CHANGED)?;
    if !local.as_os_str().eq_ignore_ascii_case(&supplied) {
        return Err(CHANGED.into());
    }
    inspect_root(&local.join("QingyuExplorer"))
}

#[cfg(test)]
pub(crate) fn inspect_at(root: &Path) -> Result<Plan> {
    inspect_root(root)
}

fn inspect_root(root: &Path) -> Result<Plan> {
    if !root.is_absolute()
        || !identity::local(root)
        || root.file_name() != Some(std::ffi::OsStr::new("QingyuExplorer"))
        || root
            .components()
            .any(|p| matches!(p, Component::ParentDir | Component::CurDir))
    {
        return Err(CHANGED.into());
    }
    let mut plan = Plan {
        root: root.into(),
        dirs: HashMap::new(),
        files: Vec::new(),
        warnings: Vec::new(),
    };
    let mut chain = Vec::new();
    for parent in root
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let (file, id) = open_directory(parent)?;
        plan.dirs.insert(parent.into(), id);
        chain.push(file);
    }
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(plan),
        Err(e) => return Err(failure(e)),
        _ => {}
    }
    plan.visit(root, Dir::Root)?;
    Ok(plan)
}

impl Plan {
    fn warn(&mut self, path: &Path) {
        let text = path
            .strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy();
        if self.warnings.len() < 24 {
            if !self.warnings.iter().any(|p| p == &text) {
                self.warnings.push(text.into_owned());
            }
        } else if self.warnings.len() == 24 {
            self.warnings.push("…".into());
        }
    }

    fn visit(&mut self, dir: &Path, role: Dir) -> Result<()> {
        if self.dirs.len() >= MAX_DIRS || self.files.len() >= MAX_FILES {
            self.warn(dir);
            return Ok(());
        }
        let (_pinned, id) = open_directory(dir)?;
        self.dirs.insert(dir.into(), id);
        let mut group = Vec::new();
        let mut rejected = false;
        let db = matches!(role, Dir::Index | Dir::ScopedIndex);
        for entry in fs::read_dir(dir).map_err(failure)? {
            let entry = entry.map_err(failure)?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                self.warn(&path);
                continue;
            };
            if matches!(role, Dir::Root) && name == "Commands" {
                continue;
            }
            if let Some(child) = directory(role, name) {
                if self.visit(&path, child).is_err() {
                    self.warn(&path);
                }
                continue;
            }
            let Some(kind) = kind(role, name) else {
                // WebView creates many non-cache files including user state.
                // Keep them all and summarize those by their parent folder.
                self.warn(if matches!(role, Dir::Browser | Dir::Default) {
                    dir
                } else {
                    &path
                });
                if db && name.starts_with("files.db-") {
                    rejected = true;
                }
                continue;
            };
            if self.files.len() + group.len() >= MAX_FILES {
                self.warn(dir);
                rejected = true;
                break;
            }
            let checked = identity::open(&path, FILE_READ_DATA, FILE_SHARE_READ)
                .ok()
                .and_then(|file| {
                    let stamp = stamp(&file).ok()?;
                    recognizable(kind, &path, &file, stamp.size).then_some(Item {
                        path: path.clone(),
                        stamp,
                        kind,
                    })
                });
            if let Some(file) = checked {
                group.push(file);
            } else {
                self.warn(&path);
                rejected = true;
            }
        }
        if db && (rejected || !group.iter().any(|f| matches!(f.kind, Kind::Database))) {
            for item in group {
                self.warn(&item.path);
            }
        } else {
            self.files.extend(group);
        }
        Ok(())
    }

    pub(crate) fn view(&self) -> Value {
        let bytes = |category| {
            self.files
                .iter()
                .filter(|f| f.kind.group() == category)
                .map(|f| f.stamp.size)
                .fold(0u64, u64::saturating_add)
        };
        json!({"root":self.root,"cacheBytes":bytes(Group::Cache),"settingsBytes":bytes(Group::Settings),
            "passwordBytes":bytes(Group::Passwords),"warnings":self.warnings})
    }

    pub(crate) fn apply(&self, cache: bool, settings: bool, passwords: bool) -> Result<()> {
        let mut pinned: HashMap<PathBuf, File> = HashMap::new();
        let mut verified = Vec::new();
        let mut empty_candidates = Vec::new();
        // Preflight all selected handles before marking anything for deletion.
        for entry in &self.files {
            let selected = match entry.kind.group() {
                Group::Cache => cache,
                Group::Settings => settings,
                Group::Passwords => passwords,
            };
            if !selected {
                continue;
            }
            for dir in entry
                .path
                .ancestors()
                .skip(1)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                if pinned.contains_key(dir) {
                    continue;
                }
                let (handle, id) = if dir.starts_with(&self.root)
                    && let Ok(file) = identity::open(dir, FILE_TRAVERSE | DELETE, FILE_SHARE_READ)
                {
                    let id = identity::stable(&file).ok_or(CHANGED)?;
                    empty_candidates.push(dir.to_owned());
                    (file, id)
                } else {
                    open_directory(dir)?
                };
                if self.dirs.get(dir) != Some(&id) {
                    return Err(CHANGED.into());
                }
                pinned.insert(dir.into(), handle);
            }
            let file = identity::open(&entry.path, FILE_READ_DATA | DELETE, FILE_SHARE_READ)
                .map_err(failure)?;
            if stamp(&file)? != entry.stamp
                || !recognizable(entry.kind, &entry.path, &file, entry.stamp.size)
            {
                return Err(CHANGED.into());
            }
            verified.push((file, &entry.stamp));
        }
        for (file, expected) in verified {
            if stamp(&file)? != *expected {
                return Err(CHANGED.into());
            }
            mark_deleted(&file).map_err(failure)?;
        }
        // Only ancestors of verified selected files, deepest first. Unknown
        // children, alternate streams, or inaccessible folders stay in place.
        empty_candidates.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for dir in empty_candidates {
            let Some(file) = pinned.remove(&dir) else {
                continue;
            };
            if !fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_none())
                || !plain_stream(&file, true)
            {
                continue;
            }
            if let Err(e) = mark_deleted(&file)
                && e.kind() != io::ErrorKind::DirectoryNotEmpty
            {
                return Err(failure(e));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::symlink_dir;
    use tempfile::TempDir;

    const SETTINGS: &[u8] = br#"{"active":0,"favorites":[],"tabs":[],"prefs":{"theme":"system","showHidden":false,"restoreTabs":true}}"#;
    const MONITORS: &[u8] =
        b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<folderMonitors>\n</folderMonitors>\n";

    fn fixture() -> (TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = PathBuf::from(crate::clean_path(temp.path())).join("QingyuExplorer");
        (temp, root)
    }
    fn write(path: &Path, data: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    #[test]
    fn shelf_cleanup_verifies_the_snapshot_without_following_its_entries() {
        let _session = crate::shelf::fixture();
        let (temp, root) = fixture();
        let storage = root.join("Rust");
        let shelf = storage.join(crate::shelf::FILE_NAME);
        let fake = storage
            .join("Scopes/0123456789ABCDEF01234567")
            .join(crate::shelf::FILE_NAME);
        let source = temp.path().join("retain.txt");
        write(&fake, br#"{"format":"FileSkiff.Shelf/1","items":[]}"#);
        write(&source, b"retain");
        crate::shelf::set_storage(&storage);
        crate::shelf::request(&json!({"action":"add","paths":[source]})).unwrap();
        let plan = inspect_root(&root).unwrap();
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].path, shelf);
        plan.apply(true, false, false).unwrap();
        assert!(shelf.is_file());
        plan.apply(false, true, false).unwrap();
        assert!(!shelf.exists());
        assert!(fake.is_file());
        assert_eq!(fs::read(&source).unwrap(), b"retain");
    }

    #[test]
    fn only_verified_copy_logs_belong_to_personal_settings() {
        use crate::copy_log::Log;
        let (temp, root) = fixture();
        let normal = root.join("Rust");
        let scoped = normal.join("Scopes/0123456789ABCDEF01234567");
        fs::create_dir_all(&scoped).unwrap();
        let outside = temp.path().join("keep.txt");
        fs::write(&outside, b"keep").unwrap();
        let mut active = Log::create(&normal, outside.to_str().unwrap().as_bytes()).unwrap();
        active.append(b"publishing").unwrap();
        let pending = Log::create(&scoped, b"plan").unwrap();
        let fake = normal.join(".FileSkiff-Copy-00000000000000000000000000000000.log");
        fs::write(&fake, b"FileSkiff.CopyLog/1\0forged").unwrap();
        let blocked = inspect_root(&root).unwrap();
        assert_eq!(blocked.view()["settingsBytes"], 0);
        drop(active);
        drop(pending);
        let plan = inspect_root(&root).unwrap();
        assert_eq!(plan.files.len(), 2);
        assert!(plan.view()["settingsBytes"].as_u64().unwrap() > 0);
        assert_eq!(plan.view()["cacheBytes"], 0);
        plan.apply(true, false, false).unwrap();
        assert!(plan.files.iter().all(|item| item.path.exists()));
        plan.apply(false, true, false).unwrap();
        assert!(plan.files.iter().all(|item| !item.path.exists()));
        assert_eq!(fs::read(fake).unwrap(), b"FileSkiff.CopyLog/1\0forged");
        assert_eq!(fs::read(outside).unwrap(), b"keep");
    }

    #[test]
    fn encrypted_records_require_a_valid_vault_key_and_separate_consent() {
        use std::io::Write;
        let (tmp, root) = fixture();
        let archive = tmp.path().join("sample.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let password = "unit-test-only";
        let opts = zip::write::SimpleFileOptions::default()
            .with_aes_encryption(zip::AesMode::Aes256, password);
        zip.start_file("test.txt", opts).unwrap();
        zip.write_all(b"synthetic").unwrap();
        drop(zip.finish().unwrap());
        let response = crate::archive::handle(
            "archive_unlock",
            &json!({"path":archive,"password":password,"remember":true}),
            &root,
        )
        .unwrap();
        assert_eq!(response["savedPassword"], true);
        let vault = root.join("ArchivePasswords");
        let record = fs::read_dir(&vault)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let other = vault.join(format!("{}.bin", "F".repeat(64)));
        fs::copy(&record, &other).unwrap();
        let plan = inspect_at(&root).unwrap();
        assert_eq!(
            plan.view()["passwordBytes"],
            fs::metadata(&record).unwrap().len()
        );
        assert_eq!(plan.files.len(), 1);
        plan.apply(true, true, false).unwrap();
        assert!(record.exists() && other.exists());
        plan.apply(false, false, true).unwrap();
        assert!(!record.exists() && other.exists() && archive.exists());
    }

    #[test]
    fn prunes_only_verified_empty_ancestors() {
        let (_tmp, root) = fixture();
        write(&root.join("Rust/settings.json"), SETTINGS);
        write(&root.join("Favorites/places.v2"), b"QingyuPlaces/2\n");
        inspect_at(&root)
            .unwrap()
            .apply(false, true, false)
            .unwrap();
        assert!(!root.exists());
        let fake = root
            .join("Rust/Runtime")
            .join(&LEGACY_HASHES[0][..24])
            .join("Qingyu.Compatibility.exe");
        write(&fake, b"other program");
        write(&root.join("Rust/settings.json"), SETTINGS);
        let plan = inspect_at(&root).unwrap();
        assert_eq!(plan.files.len(), 1);
        assert!(!plan.warnings.is_empty());
        plan.apply(true, true, true).unwrap();
        assert!(fake.exists() && !root.join("Rust/settings.json").exists());
    }

    #[test]
    fn independent_choices_and_unknown_files_survive() {
        let (_tmp, root) = fixture();
        let app = root.join("Rust");
        let missing = inspect_at(&root).unwrap();
        assert!(missing.files.is_empty());
        missing.apply(true, true, true).unwrap();
        assert!(!root.exists());
        write(&app.join("settings.json"), SETTINGS);
        write(&root.join("folder-monitors.xml"), MONITORS);
        write(
            &root.join("Favorites/places.v2"),
            b"QingyuPlaces/2\r\nknown\tdesktop\r\n",
        );
        let index = app.join("Index");
        fs::create_dir_all(&index).unwrap();
        let db = index.join("files.db");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "PRAGMA application_id=0x51595249;PRAGMA user_version=1;CREATE TABLE test(value);",
            )
            .unwrap();
        write(&index.join("files.owner"), &[]);
        let cache = app.join("WebView/EBWebView/Default/GPUCache/data_0");
        let mut block = vec![0; 8192];
        block[..8].copy_from_slice(&[0xc3, 0xca, 0x04, 0xc1, 0, 0, 2, 0]);
        block[12..16].copy_from_slice(&36u32.to_le_bytes());
        write(&cache, &block);
        let wrong_slot = cache.with_file_name("data_2");
        write(&wrong_slot, &block);
        let keep = [
            "Rust/WebView/EBWebView/Default/GPUCache/notes.txt",
            "Rust/WebView/EBWebView/Default/GPUCache/data_1",
            "Rust/WebView/EBWebView/Default/History",
            "Rust/WebView/downloads/project.pdf",
            "Rust/Index/other.db",
            "Commands/FileSkiff.exe",
            "ArchivePasswords/0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF.bin",
            "Rust/Scopes/unknown/settings.json",
            "Downloads/Quicker Link/readme.txt",
        ];
        for name in keep {
            write(&root.join(name), b"preserve");
        }
        let plan = inspect_at(&root).unwrap();
        let summary = plan.view();
        assert_eq!(
            summary["cacheBytes"],
            db.metadata().unwrap().len() + 8192,
            "{summary}"
        );
        assert!(summary["settingsBytes"].as_u64().unwrap() > SETTINGS.len() as u64);
        assert_eq!(summary["passwordBytes"], 0);
        assert!(!plan.warnings.is_empty());
        plan.apply(false, true, false).unwrap();
        assert!(cache.exists() && db.exists());
        assert!(!app.join("settings.json").exists());
        assert!(!root.join("Favorites/places.v2").exists());
        assert!(!root.join("folder-monitors.xml").exists());
        plan.apply(true, false, true).unwrap();
        assert!(!cache.exists() && !db.exists() && !index.join("files.owner").exists());
        assert_eq!(fs::read(wrong_slot).unwrap(), block);
        for name in keep {
            assert_eq!(fs::read(root.join(name)).unwrap(), b"preserve");
        }
    }

    #[test]
    fn refuses_substitution_and_validates_all_before_deleting() {
        let (_tmp, root) = fixture();
        let settings = root.join("Rust/settings.json");
        let monitors = root.join("folder-monitors.xml");
        write(&settings, SETTINGS);
        write(&monitors, MONITORS);
        let plan = inspect_at(&root).unwrap();
        assert_eq!(plan.files.len(), 2);
        fs::rename(&settings, root.join("original")).unwrap();
        write(&settings, SETTINGS);
        assert_eq!(plan.apply(false, true, false).unwrap_err(), CHANGED);
        assert!(monitors.exists() && settings.exists());
        let plan = inspect_at(&root).unwrap();
        fs::rename(root.join("Rust"), root.join("renamed")).unwrap();
        fs::create_dir(root.join("Rust")).unwrap();
        fs::rename(root.join("renamed/settings.json"), &settings).unwrap();
        assert_eq!(plan.apply(false, true, false).unwrap_err(), CHANGED);
        assert_eq!(fs::read(&settings).unwrap(), SETTINGS);
        let plan = inspect_at(&root).unwrap();
        let busy = identity::open(&monitors, FILE_READ_DATA, FILE_SHARE_READ).unwrap();
        assert_eq!(plan.apply(false, true, false).unwrap_err(), IN_USE);
        drop(busy);
        assert!(settings.exists() && monitors.exists());
    }

    #[test]
    fn skips_hard_links_extra_streams_and_reparse_points() {
        let (tmp, root) = fixture();
        let outside = tmp.path().join("outside/settings.json");
        write(&outside, SETTINGS);
        fs::create_dir_all(root.join("Rust")).unwrap();
        let path = root.join("Rust/settings.json");
        fs::hard_link(&outside, &path).unwrap();
        let plan = inspect_at(&root).unwrap();
        assert!(plan.files.is_empty() && !plan.warnings.is_empty());
        fs::remove_file(&path).unwrap();
        write(&path, SETTINGS);
        let plan = inspect_at(&root).unwrap();
        fs::hard_link(&path, root.join("second-link")).unwrap();
        assert!(plan.apply(true, true, true).is_err());
        fs::remove_file(root.join("second-link")).unwrap();
        let stream = path.with_file_name("settings.json:user-note");
        fs::write(&stream, b"mine").unwrap();
        assert!(inspect_at(&root).unwrap().files.is_empty());
        assert_eq!(fs::read(stream).unwrap(), b"mine");
        fs::rename(root.join("Rust"), root.join("old")).unwrap();
        if symlink_dir(outside.parent().unwrap(), root.join("Rust")).is_ok() {
            let plan = inspect_at(&root).unwrap();
            assert!(plan.files.is_empty() && !plan.warnings.is_empty());
            plan.apply(true, true, true).unwrap();
        }
        assert_eq!(fs::read(outside).unwrap(), SETTINGS);
    }

    #[test]
    fn scope_keys_and_sqlite_identity_must_match() {
        let (_tmp, root) = fixture();
        let key = "A123456789ABCDEF01234567";
        let settings = root.join("Rust/Scopes").join(key).join("settings.json");
        let xml = root
            .join("Index/Scopes")
            .join(key)
            .join("folder-monitors.xml");
        write(&settings, SETTINGS);
        write(&xml, MONITORS);
        let unknown = root.join("Rust/Scopes/ABCDEF/settings.json");
        write(&unknown, SETTINGS);
        let db = root.join("Rust/Index/Scopes").join(key).join("files.db");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch("CREATE TABLE user_data(info);")
            .unwrap();
        write(&root.join("Rust/settings.json"), b"{}");
        let plan = inspect_at(&root).unwrap();
        assert_eq!(plan.files.len(), 2, "{}", plan.view());
        plan.apply(true, true, true).unwrap();
        assert!(!settings.exists() && !xml.exists());
        assert!(unknown.exists() && db.exists() && root.join("Rust/settings.json").exists());
    }
}
