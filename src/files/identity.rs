//! Stable identity checks for history, the file shelf and preview edits.
use super::{ATTR_DIRECTORY, path_key};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
};

#[derive(Clone, Copy, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Identity {
    pub(crate) volume: u64,
    id: [u8; 16],
    created: u64,
    directory: bool,
}

impl Identity {
    // The preview decoder and the host run in separate processes. Give them
    // the same unambiguous input to the edit-token digest without exposing
    // the file ID itself to the WebView.
    pub(crate) fn fingerprint(self) -> [u8; 32] {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&self.volume.to_le_bytes());
        bytes[8..24].copy_from_slice(&self.id);
        bytes[24..].copy_from_slice(&self.created.to_le_bytes());
        bytes
    }
}

pub(crate) fn identify(file: &File) -> Option<Identity> {
    read_id(file, false)
}

fn read_id(file: &File, allow_aliases: bool) -> Option<Identity> {
    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    let mut info = FILE_ID_INFO::default();
    let handle = file.as_raw_handle();
    if unsafe { GetFileInformationByHandle(handle, &mut basic) } == 0
        || basic.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || basic.nNumberOfLinks == 0
        || (!allow_aliases && basic.nNumberOfLinks != 1)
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

pub(crate) fn open(path: &Path, access: u32, share: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(crate) fn inspect(path: &Path) -> Option<Identity> {
    identify(
        &open(
            path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok()?,
    )
}

pub(crate) fn local(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, 58, 92, 0];
    matches!(unsafe { super::GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}

pub(crate) fn canonical(path: &Path) -> Option<PathBuf> {
    let actual = fs::canonicalize(path).ok()?;
    let plain = PathBuf::from(crate::clean_path(&actual));
    (local(&plain) && path_key(&plain) == path_key(path)).then_some(plain)
}

pub(crate) fn stable(file: &File) -> Option<Identity> {
    stable_id(file, false)
}

/// Read-only selection may coalesce hard links. Never authorize a write,
/// move or delete with this identity.
pub(crate) fn picker_id(file: &File) -> Option<Identity> {
    stable_id(file, true)
}

fn stable_id(file: &File, allow_aliases: bool) -> Option<Identity> {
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
    read_id(file, allow_aliases)
}

// Unlike the displayed last-write time, the file system change time also
// changes when an editor writes new bytes and then restores the old date.
// This is deliberately separate from identity: a rename changes this stamp.
pub(crate) fn change_time(file: &File) -> Option<i64> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_BASIC_INFO, FileBasicInfo};
    let mut info = FILE_BASIC_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    (ok != 0).then_some(info.ChangeTime)
}
