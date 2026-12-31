//! One committed snapshot per profile. Never walk the referenced paths when
//! loading, checking ownership for uninstall, or removing a shelf reference.
use super::{Identity, Item, Result, Shelf, files, identity};
use crate::{preferences::WriteLock, profile_cleanup::plain_stream};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf, Prefix},
    sync::Mutex,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_DATA, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
};

pub(crate) const FILE_NAME: &str = "shelf.json";
const FORMAT: &str = "FileSkiff.Shelf/1";
const MAX_BYTES: u64 = 8 << 20;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

struct Store {
    path: PathBuf,
    cached: Option<(Option<Stamp>, Shelf)>,
}
static STORE: Mutex<Option<Store>> = Mutex::new(None);

pub(crate) fn set_storage(root: &Path) {
    *STORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Store {
        path: root.join(FILE_NAME),
        cached: None,
    });
}

#[cfg(test)]
pub(super) fn reset() {
    *STORE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn valid_item(item: &Item) -> bool {
    let e = &item.entry;
    let path = Path::new(&e.path);
    let mut parts = path.components();
    path.is_absolute()
        && e.path.encode_utf16().count() <= 32767
        && matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(s) if s.to_str().is_some_and(|name| files::child_path(Path::new(""), name).is_ok())))
        && path.file_name().and_then(|s| s.to_str()) == Some(e.name.as_str())
        && item.parent.volume != 0
        && item.parent.volume == item.source.volume
        && e.attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && e.is_dir == (e.attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
        && e.is_dir == e.size.is_none()
}

fn valid(shelf: &Shelf) -> bool {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    shelf.format == FORMAT
        && (1..MAX_SAFE_INTEGER).contains(&shelf.revision)
        && (1..MAX_SAFE_INTEGER).contains(&shelf.next)
        && shelf.items.len() <= super::LIMIT
        && shelf.items.iter().all(|item| {
            (1..shelf.next).contains(&item.id)
                && ids.insert(item.id)
                && valid_item(item)
                && names.insert(files::path_key(Path::new(&item.entry.path)))
        })
}

fn decode(file: &File) -> io::Result<Shelf> {
    let mut data = vec![];
    file.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let shelf: Shelf = serde_json::from_slice(&data).map_err(|_| invalid())?;
    if !valid(&shelf) || serde_json::to_vec(&shelf)? != data {
        return Err(invalid());
    }
    Ok(shelf)
}

pub(crate) fn owns(file: &File) -> bool {
    stamp(file).is_ok() && decode(file).is_ok()
}

#[derive(PartialEq)]
struct Stamp(Identity, u64, i64);

fn stamp(file: &File) -> io::Result<Stamp> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES || !plain_stream(file, false) {
        return Err(invalid());
    }
    Ok(Stamp(
        identity::identify(file).ok_or_else(invalid)?,
        meta.len(),
        identity::change_time(file).ok_or_else(invalid)?,
    ))
}

impl Store {
    fn load(&mut self) -> io::Result<&mut Shelf> {
        // A badge poll only checks the snapshot file, even for 500 entries.
        let file = match identity::open(
            &self.path,
            FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
        ) {
            Ok(file) => Some(file),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let key = file.as_ref().map(stamp).transpose()?;
        if self
            .cached
            .as_ref()
            .is_none_or(|(previous, _)| *previous != key)
        {
            let current = match file {
                Some(f) => decode(&f)?,
                None => Shelf {
                    format: FORMAT.into(),
                    revision: 0,
                    next: 1,
                    items: vec![],
                },
            };
            self.cached = Some((key, current));
        }
        Ok(&mut self.cached.as_mut().unwrap().1)
    }

    fn publish(&mut self, root: &Path) -> io::Result<()> {
        // Discard the uncommitted in-memory mutation on any write error.
        let (_, shelf) = self.cached.take().ok_or_else(invalid)?;
        if !valid(&shelf) {
            return Err(invalid());
        }
        let bytes = serde_json::to_vec(&shelf)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        let mut pending = tempfile::Builder::new()
            .prefix(".shelf-")
            .suffix(".tmp")
            .tempfile_in(root)?;
        pending.write_all(&bytes)?;
        pending.as_file().sync_all()?;
        let file = pending.persist(&self.path).map_err(|e| e.error)?;
        if let Ok(key) = stamp(&file) {
            self.cached = Some((Some(key), shelf));
        }
        Ok(())
    }
}

// Mutations re-read the latest snapshot under the same cross-process lock
// protocol as preferences. Release both locks before any lengthy Shell job.
pub(super) fn access<R>(write: bool, action: impl FnOnce(&mut Shelf) -> Result<R>) -> Result<R> {
    access_at(None, write, action)
}

pub(super) fn access_at<R>(
    profile: Option<&Path>,
    write: bool,
    action: impl FnOnce(&mut Shelf) -> Result<R>,
) -> Result<R> {
    let read_error = |e: io::Error| {
        let name = FILE_NAME;
        crate::i18n::fmt!("无法读取“{name}”：{e}", "Could not read “{name}”: {e}"; name,e)
    };
    let mut state = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let store = state.as_mut().ok_or_else(|| read_error(invalid()))?;
    let root = store
        .path
        .parent()
        .ok_or_else(|| read_error(invalid()))?
        .to_owned();
    // A late request from a retiring desktop worker must never switch profiles.
    if profile.is_some_and(|expected| expected != root) {
        return Err(super::stale());
    }
    let _lock = write.then(|| WriteLock::acquire(&store.path)).transpose()?;
    let _root_handle = if write {
        let handle = identity::open(&root, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)
            .map_err(read_error)?;
        if identity::identify(&handle).is_none() {
            return Err(read_error(invalid()));
        }
        Some(handle)
    } else {
        None
    };
    let shelf = store.load().map_err(read_error)?;
    let revision = shelf.revision;
    let result = action(shelf);
    if write && result.is_err() {
        store.cached = None;
    } else if write && shelf.revision != revision {
        store
            .publish(&root)
            .map_err(|e| crate::i18n::fmt!("保存失败：{e}", "Could not save changes: {e}"; e))?;
    }
    result
}
