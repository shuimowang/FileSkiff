use crate::i18n::t;
use ::windows::Win32::{
    Foundation::HANDLE as FileHandle,
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    },
};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        SystemInformation::GetSystemTime,
        Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
};

pub(super) struct Owner {
    handle: HANDLE,
    pub has_control: bool,
}

impl Owner {
    pub fn new(file: &Path) -> io::Result<Self> {
        let digest = Sha256::digest(file.to_string_lossy().to_uppercase().as_bytes());
        let token: String = digest[..16]
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect();
        let name = wide(format!(r"Local\QingyuFolderMonitor-{token}"));
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            handle,
            has_control: false,
        })
    }

    pub fn acquire(&mut self) -> io::Result<bool> {
        if !self.has_control {
            match unsafe { WaitForSingleObject(self.handle, 0) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => self.has_control = true,
                WAIT_TIMEOUT => {}
                _ => return Err(io::Error::last_os_error()),
            }
        }
        Ok(self.has_control)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            if self.has_control {
                ReleaseMutex(self.handle);
            }
            CloseHandle(self.handle);
        }
    }
}

pub(super) fn iso_time() -> String {
    let mut stamp = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { GetSystemTime(&mut stamp) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}0000Z",
        stamp.wYear,
        stamp.wMonth,
        stamp.wDay,
        stamp.wHour,
        stamp.wMinute,
        stamp.wSecond,
        stamp.wMilliseconds
    )
}

pub(super) type DirectoryIdentity = (u64, [u8; 16]);

pub(super) fn directory_identity(path: &Path) -> io::Result<Option<DirectoryIdentity>> {
    if !std::fs::metadata(path)?.is_dir() {
        return Err(io::Error::other(t(
            "该路径不是文件夹。",
            "The path does not point to a folder.",
        )));
    }
    // Some redirected and network filesystems do not expose Windows file IDs.
    // Keep those usable and still check their availability by path.
    let Ok(directory) = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
    else {
        return Ok(None);
    };
    let mut info = FILE_ID_INFO::default();
    let identified = unsafe {
        GetFileInformationByHandleEx(
            FileHandle(directory.as_raw_handle()),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    Ok(identified
        .ok()
        .map(|()| (info.VolumeSerialNumber, info.FileId.Identifier)))
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}
