//! Let an interactive search take over index maintenance from desktop pins.
//! This per-logon marker is a hint only. The database writer's file lock
//! remains authoritative even when the marker cannot be opened.
use sha2::{Digest, Sha256};
use std::{
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE,
};

fn name(database: &Path) -> Vec<u16> {
    let key = Sha256::digest(crate::files::path_key(database).as_bytes());
    format!(r"Local\FileSkiff.Index.Active.{key:x}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}
pub(super) fn announce(database: &Path) -> Option<OwnedHandle> {
    let n = name(database);
    let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, n.as_ptr()) };
    (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
}
pub(super) fn active(database: &Path) -> bool {
    let raw = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name(database).as_ptr()) };
    if raw.is_null() {
        return false;
    }
    drop(unsafe { OwnedHandle::from_raw_handle(raw) });
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_foreground_search_releases_only_its_scope() {
        let folder = tempfile::tempdir().unwrap();
        let db = folder.path().join("one");
        assert!(!active(&db));
        let a = announce(&db).unwrap();
        let b = announce(&db).unwrap();
        assert!(active(&db));
        assert!(!active(&folder.path().join("two")));
        drop(a);
        assert!(active(&db));
        drop(b);
        assert!(!active(&db))
    }
}
