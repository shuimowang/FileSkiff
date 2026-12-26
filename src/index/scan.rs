use crate::files::Entry;
use std::cell::RefCell;
use std::ffi::{OsString, c_void};
use std::fs;
use std::io;
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FULL_DIR_INFO, FILE_ID_BOTH_DIR_INFO, FileFullDirectoryInfo, FileIdBothDirectoryInfo,
};

pub(super) const DIRECTORY: u32 = 0x10;
pub(super) const REPARSE: u32 = 0x400;
const FULL_NAME: usize = offset_of!(FILE_FULL_DIR_INFO, FileName);
const BOTH_NAME: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
const BOTH_ID: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileId);
const DIRECTORY_BUFFER: usize = 64 * 1024;

type Listing = (Vec<Entry>, Vec<(PathBuf, u64)>);

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0; DIRECTORY_BUFFER]);
}

pub(super) fn fixed_roots() -> Vec<PathBuf> {
    let bits = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| bits & (1 << i) != 0)
        .map(|i| format!("{}:\\", char::from(b'A' + i)))
        .filter(|root| unsafe { GetDriveTypeW(wide(Path::new(root)).as_ptr()) } == 3)
        .map(PathBuf::from)
        .collect()
}

/// A complete result for an accessible directory. Reparse-point directories
/// remain as entries in the parent but their targets are never traversed.
pub(super) fn directory(
    path: &Path,
    excluded: &impl Fn(&Path) -> bool,
    stop: &AtomicBool,
) -> io::Result<Option<Vec<Entry>>> {
    if excluded(path) {
        return Ok(None);
    }
    if stop.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    match batch::<false>(path, excluded, stop, 0) {
        Ok(result) => Ok(result.map(|(entries, _)| entries)),
        Err(error) if matches!(error.raw_os_error(), Some(1 | 5 | 50 | 87 | 120)) => {
            standard(path, excluded, stop)
        }
        Err(error) => Err(error),
    }
}

/// Names and permissions always come from the caller's own directory handle.
/// The hint may underestimate a large directory or overestimate an empty one.
pub(super) fn planned(
    path: &Path,
    excluded: &impl Fn(&Path) -> bool,
    stop: &AtomicBool,
    capacity: usize,
) -> io::Result<Option<Listing>> {
    if excluded(path) {
        return Ok(None);
    }
    if stop.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    match batch::<true>(path, excluded, stop, capacity.min(255)) {
        Ok(listing) => Ok(listing),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
        Err(_) => {
            // Discard every partial page and start again with a fresh handle.
            // A filesystem that lacks file IDs must still return every child.
            Ok(directory(path, excluded, stop)?.map(|entries| {
                let children = entries
                    .iter()
                    .filter(|item| item.attributes & (DIRECTORY | REPARSE) == DIRECTORY)
                    .map(|item| (PathBuf::from(&item.path), 0))
                    .collect();
                (entries, children)
            }))
        }
    }
}

pub(super) fn item(path: &Path) -> io::Result<Option<Entry>> {
    let metadata = match fs::symlink_metadata(native(path)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    Ok(entry(
        path,
        name.to_owned(),
        metadata.file_attributes(),
        metadata.file_size(),
        metadata.last_write_time(),
    ))
}

pub(super) fn reachable(parent: &Path, root: &Path) -> bool {
    let mut current = Some(parent);
    while let Some(path) = current {
        let Ok(meta) = fs::symlink_metadata(native(path)) else {
            return false;
        };
        if meta.file_attributes() & (DIRECTORY | REPARSE) != DIRECTORY {
            return false;
        }
        if super::same_path(path, root) {
            return true;
        }
        current = path.parent();
    }
    false
}

fn batch<const IDS: bool>(
    path: &Path,
    excluded: &impl Fn(&Path) -> bool,
    stop: &AtomicBool,
    capacity: usize,
) -> io::Result<Option<Listing>> {
    let file = unsafe {
        CreateFileW(
            wide(&native(path)).as_ptr(),
            0x81, // FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES
            7,
            std::ptr::null_mut(),
            3,
            0x0220_0000, // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            0,
        )
    };
    if file == -1 {
        return Err(io::Error::last_os_error());
    }
    struct Handle(isize);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
    let file = Handle(file);
    let mut tags = [0u32; 2];
    if unsafe { GetFileInformationByHandleEx(file.0, 9, tags.as_mut_ptr().cast(), 8) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if tags[0] & (DIRECTORY | REPARSE) != DIRECTORY {
        return Ok(None);
    }
    BUFFER.with_borrow_mut(|buffer| {
        let mut entries = Vec::with_capacity(capacity);
        let mut children = Vec::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if unsafe {
                GetFileInformationByHandleEx(
                    file.0,
                    if IDS {
                        FileIdBothDirectoryInfo
                    } else {
                        FileFullDirectoryInfo
                    },
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                )
            } == 0
            {
                let error = io::Error::last_os_error();
                return if error.raw_os_error() == Some(18) {
                    Ok(Some((entries, children)))
                } else {
                    Err(error)
                };
            }
            read_page::<IDS>(buffer, path, excluded, &mut entries, &mut children)?;
        }
    })
}

fn read_page<const IDS: bool>(
    bytes: &[u8],
    path: &Path,
    excluded: &impl Fn(&Path) -> bool,
    entries: &mut Vec<Entry>,
    children: &mut Vec<(PathBuf, u64)>,
) -> io::Result<()> {
    let name_offset = if IDS { BOTH_NAME } else { FULL_NAME };
    let mut offset = 0;
    loop {
        let record = bytes.get(offset..).ok_or(io::ErrorKind::InvalidData)?;
        if record.len() < name_offset {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let next = u32_at(record, 0) as usize;
        let length = u32_at(record, 60) as usize;
        if length == 0
            || length & 1 != 0
            || length > record.len() - name_offset
            || (next != 0
                && (next & 7 != 0
                    || next < name_offset + length
                    || next > record.len() - name_offset))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut wide_name = [0u16; 256];
        if length / 2 > wide_name.len() {
            // NTFS names fit 255 code units; allow other file systems to use
            // their normal directory reader for longer names.
            return Err(io::Error::from_raw_os_error(50));
        }
        for (out, pair) in wide_name
            .iter_mut()
            .zip(record[name_offset..name_offset + length].chunks_exact(2))
        {
            *out = u16::from_le_bytes([pair[0], pair[1]]);
        }
        if let Ok(name) = String::from_utf16(&wide_name[..length / 2]) {
            if name != "." && name != ".." {
                let child = path.join(&name);
                if !excluded(&child) {
                    if let Some(item) = entry(
                        &child,
                        name,
                        u32_at(record, 56),
                        u64_at(record, 40),
                        u64_at(record, 24),
                    ) {
                        if IDS && item.attributes & (DIRECTORY | REPARSE) == DIRECTORY {
                            children.push((child, u64_at(record, BOTH_ID)));
                        }
                        entries.push(item);
                    }
                }
            }
        }
        if next == 0 {
            return Ok(());
        }
        offset += next;
    }
}

fn standard(
    path: &Path,
    excluded: &impl Fn(&Path) -> bool,
    stop: &AtomicBool,
) -> io::Result<Option<Vec<Entry>>> {
    let metadata = fs::symlink_metadata(native(path))?;
    if metadata.file_attributes() & (DIRECTORY | REPARSE) != DIRECTORY {
        return Ok(None);
    }
    let mut entries = Vec::new();
    for item in fs::read_dir(native(path))? {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let item = item?;
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        let p = path.join(&name);
        if excluded(&p) {
            continue;
        }
        let metadata = match item.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if let Some(value) = entry(
            &p,
            name,
            metadata.file_attributes(),
            metadata.file_size(),
            metadata.last_write_time(),
        ) {
            entries.push(value);
        }
    }
    Ok(Some(entries))
}

fn entry(path: &Path, name: String, attrs: u32, size: u64, filetime: u64) -> Option<Entry> {
    let is_dir = attrs & DIRECTORY != 0;
    let extension = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_lowercase()
    };
    Some(Entry {
        path: path.to_str()?.to_owned(),
        name,
        is_dir,
        size: if is_dir { None } else { Some(size) },
        modified: (filetime != 0).then(|| (filetime / 10_000) as i64 - 11_644_473_600_000),
        extension,
        attributes: attrs,
    })
}

fn native(path: &Path) -> PathBuf {
    let raw = path.as_os_str().to_string_lossy();
    if raw.starts_with(r"\\?\") {
        return path.to_owned();
    }
    if let Some(unc) = raw.strip_prefix(r"\\") {
        return PathBuf::from(format!(r"\\?\UNC\{unc}"));
    }
    let mut wide_path: Vec<u16> = r"\\?\".encode_utf16().collect();
    wide_path.extend(path.as_os_str().encode_wide());
    PathBuf::from(OsString::from_wide(&wide_path))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(
        bytes[at..at + 4]
            .try_into()
            .expect("validated record layout"),
    )
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(
        bytes[at..at + 8]
            .try_into()
            .expect("validated record layout"),
    )
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        sa: *mut c_void,
        mode: u32,
        flags: u32,
        template: isize,
    ) -> isize;
    fn CloseHandle(handle: isize) -> i32;
    fn GetFileInformationByHandleEx(
        file: isize,
        class: i32,
        destination: *mut c_void,
        bytes: u32,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(name: &str, attributes: u32, id: u64, more: bool) -> Vec<u8> {
        let utf16: Vec<_> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let len = (BOTH_NAME + utf16.len()).next_multiple_of(8);
        let mut bytes = vec![0; len];
        if more {
            bytes[..4].copy_from_slice(&(len as u32).to_le_bytes());
        }
        bytes[40..48].copy_from_slice(&91u64.to_le_bytes());
        bytes[56..60].copy_from_slice(&attributes.to_le_bytes());
        bytes[60..64].copy_from_slice(&(utf16.len() as u32).to_le_bytes());
        bytes[BOTH_ID..BOTH_ID + 8].copy_from_slice(&id.to_le_bytes());
        bytes[BOTH_NAME..BOTH_NAME + utf16.len()].copy_from_slice(&utf16);
        bytes
    }

    fn parse(page: &[u8]) -> io::Result<Listing> {
        let mut result = (vec![], vec![]);
        read_page::<true>(
            page,
            Path::new(r"C:\root"),
            &|p| p.ends_with("excluded"),
            &mut result.0,
            &mut result.1,
        )?;
        Ok(result)
    }

    #[test]
    fn id_both_reports_only_regular_child_directories() {
        assert_eq!(
            (FileIdBothDirectoryInfo, BOTH_ID, BOTH_NAME, FULL_NAME),
            (10, 96, 104, 68)
        );
        let id = 0xf123_0000_0000_1234;
        let page = [
            packed(".", DIRECTORY, 1, true),
            packed("..", DIRECTORY, 2, true),
            packed("excluded", DIRECTORY, 3, true),
            packed("link", DIRECTORY | REPARSE, 4, true),
            packed("A.TXT", 0, 5, true),
            packed("目录🚢", DIRECTORY, id, false),
        ]
        .concat();
        let (rows, children) = parse(&page).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].attributes, DIRECTORY | REPARSE);
        assert_eq!(rows[1].size, Some(91));
        assert_eq!(rows[1].extension, "txt");
        assert_eq!(rows[2].size, None);
        assert_eq!(children, vec![(PathBuf::from(r"C:\root\目录🚢"), id)]);
    }

    #[test]
    fn id_both_rejects_bad_offsets_and_truncated_pages() {
        let record = packed("A", DIRECTORY, 13, false);
        assert!(parse(&record[..BOTH_NAME + 2]).is_ok());
        for n in [0, 64, BOTH_ID, BOTH_NAME, BOTH_NAME + 1] {
            assert!(parse(&record[..n]).is_err());
        }
        for (field, bad) in [
            (0, 8u32),
            (0, 104),
            (0, 107),
            (0, 112),
            (0, u32::MAX),
            (60, 0),
            (60, 1),
            (60, 30),
            (60, u32::MAX),
        ] {
            let mut page = record.clone();
            page[field..field + 4].copy_from_slice(&bad.to_le_bytes());
            assert!(parse(&page).is_err());
        }
    }

    #[test]
    fn planned_matches_standard_across_pages_for_any_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        let stop = AtomicBool::new(false);
        let excluded = |p: &Path| p.ends_with("excluded");
        let (empty, children) = planned(path, &excluded, &stop, usize::MAX)
            .unwrap()
            .unwrap();
        assert!(empty.is_empty() && empty.capacity() <= 255 && children.is_empty());
        fs::create_dir(path.join("excluded")).unwrap();
        fs::create_dir(path.join("中文， 目录🚢")).unwrap();
        // Even the smaller full-directory format must need multiple pages.
        for i in 0..310 {
            fs::write(
                path.join(format!("{i:03}-{}-中文.txt", "x".repeat(76))),
                b"example",
            )
            .unwrap();
        }
        let normalized = |mut entries: Vec<Entry>| {
            entries.sort_by(|a, b| a.path.cmp(&b.path));
            serde_json::to_value(entries).unwrap()
        };
        let ordinary = directory(path, &excluded, &stop).unwrap().unwrap();
        assert_eq!(ordinary.len(), 311);
        let original = normalized(ordinary);
        for hint in [0, 1, 255, usize::MAX] {
            let (rows, children) = planned(path, &excluded, &stop, hint).unwrap().unwrap();
            assert_eq!(normalized(rows), original);
            assert_eq!(children.len(), 1);
            assert_eq!(children[0].0, path.join("中文， 目录🚢"));
        }
        assert!(planned(path, &|_| true, &stop, 0).unwrap().is_none());
        stop.store(true, Ordering::Release);
        assert_eq!(
            planned(path, &excluded, &stop, 0).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }
}
