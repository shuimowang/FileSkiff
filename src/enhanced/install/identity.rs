//! A service image must never live in a user-writable directory.
//! All security descriptors here are for new objects, never for changing
//! permissions on an existing executable or directory.
use super::{Result, conflict, io_error};
use crate::i18n::t;
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
            LocalFree,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            *,
        },
        Storage::FileSystem::*,
        System::{
            Com::CoTaskMemFree,
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{
            Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath},
            WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
        },
    },
    core::w,
};

struct Local(HANDLE);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid_text(value: PSID) -> Result<String> {
    let mut raw = null_mut();
    if value.is_null() || unsafe { ConvertSidToStringSidW(value, &mut raw) } == 0 {
        return Err(conflict());
    }
    let _allocation = Local(raw.cast());
    unsafe {
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(raw, len)).map_err(|_| conflict())
    }
}

fn identity(process: HANDLE) -> Result<(String, bool)> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut buf = [0usize; 32];
    let mut n = 0;
    let mut elevation = TOKEN_ELEVATION::default();
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as _,
            &mut n,
        )
    } == 0
        || unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of_val(&elevation) as _,
                &mut n,
            )
        } == 0
    {
        return Err(io_error());
    }
    let sid = sid_text(unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid })?;
    Ok((sid, elevation.TokenIsElevated != 0))
}

pub(super) fn user() -> Result<String> {
    Ok(identity(unsafe { GetCurrentProcess() })?.0)
}

// Do not bind to a different administrator supplied in a credential prompt.
pub(crate) fn installer_user() -> Result<String> {
    desktop_account(true)
}

// A local bridge must be bound to the interactive account even when only
// reading its status. Installation and removal additionally require elevation.
pub(crate) fn desktop_user() -> Result<String> {
    desktop_account(false)
}

fn desktop_account(require_admin: bool) -> Result<String> {
    let (user, admin) = identity(unsafe { GetCurrentProcess() })?;
    let mut pid = 0;
    let shell = unsafe { GetShellWindow() };
    let mismatch = || {
        t(
            "请使用登录 Windows 的同一账户确认管理员权限。",
            "Confirm administrator access with the account signed in to Windows.",
        )
        .to_owned()
    };
    if (require_admin && !admin)
        || shell.is_null()
        || unsafe { GetWindowThreadProcessId(shell, &mut pid) } == 0
    {
        return Err(mismatch());
    }
    let shell = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if shell.is_null() {
        return Err(mismatch());
    }
    let shell = unsafe { OwnedHandle::from_raw_handle(shell) };
    if identity(shell.as_raw_handle())?.0 != user {
        return Err(mismatch());
    }
    Ok(user)
}

pub(crate) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub(crate) fn program_files() -> Result<PathBuf> {
    let mut raw = null_mut();
    let status =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFilesX64, 0, null_mut(), &mut raw) };
    if status < 0 || raw.is_null() {
        return Err(conflict());
    }
    let path = unsafe {
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let name = OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        PathBuf::from(name)
    };
    // Program Files is a system known folder, not a shell/environment override.
    if !path.is_absolute()
        || !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        return Err(conflict());
    }
    for dir in path.ancestors().skip(1) {
        let metadata = std::fs::symlink_metadata(dir).map_err(io_error_from)?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(conflict());
        }
    }
    Ok(path)
}

fn io_error_from(e: std::io::Error) -> String {
    e.to_string()
}

fn privileged(sid: &str) -> bool {
    matches!(
        sid,
        "S-1-5-18"
            | "S-1-5-32-544"
            | "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
    )
}

fn check_acl(file: &File) -> Result<()> {
    const MUTATE: u32 = GENERIC_ALL
        | GENERIC_WRITE
        | WRITE_OWNER
        | WRITE_DAC
        | DELETE
        | FILE_DELETE_CHILD
        | FILE_APPEND_DATA
        | FILE_WRITE_DATA
        | FILE_WRITE_ATTRIBUTES
        | FILE_WRITE_EA;
    let (mut owner, mut dacl, mut sd) = (null_mut(), null_mut(), null_mut());
    let err = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(conflict());
    }
    let _sd = Local(sd);
    if dacl.is_null() || !privileged(&sid_text(owner)?) {
        return Err(conflict());
    }
    for n in 0..unsafe { (*dacl).AceCount } {
        let mut raw = null_mut();
        if unsafe { GetAce(dacl, n as u32, &mut raw) } == 0 || raw.is_null() {
            return Err(conflict());
        }
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        if header.AceFlags as u32 & INHERIT_ONLY_ACE != 0 || header.AceType == 1 {
            continue;
        }
        if header.AceType != 0 || (header.AceSize as usize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(conflict());
        }
        let ace = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
        if ace.Mask & MUTATE != 0
            && !privileged(&sid_text((&raw const ace.SidStart).cast_mut().cast())?)
        {
            return Err(conflict());
        }
    }
    Ok(())
}

pub(crate) fn directory(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .map_err(io_error_from)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
            != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(conflict());
    }
    check_acl(&file)?;
    Ok(file)
}

pub(crate) fn open_verified(path: &Path, max: u64) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(io_error_from)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
        || file.metadata().map_err(io_error_from)?.len() > max
    {
        return Err(conflict());
    }
    check_acl(&file)?;
    Ok(file)
}

pub(crate) fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut file = open_verified(path, max)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error_from)?;
    Ok(bytes)
}

// Explicit owner and DACL at creation so even an administrator with a split
// token cannot change the service via the ordinary desktop account.
pub(crate) fn create(path: &Path, bytes: Option<&[u8]>) -> Result<()> {
    let mut raw = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)"),
            SDDL_REVISION_1,
            &mut raw,
            null_mut(),
        )
    } == 0
    {
        return Err(io_error());
    }
    let _sd = Local(raw);
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
        lpSecurityDescriptor: raw,
        bInheritHandle: 0,
    };
    let name = wide(path);
    if let Some(bytes) = bytes {
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                &attrs,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io_error());
        }
        let mut file = unsafe { File::from_raw_handle(handle) };
        if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(e.to_string());
        }
    } else if unsafe { CreateDirectoryW(name.as_ptr(), &attrs) } == 0 {
        return Err(io_error());
    }
    Ok(())
}
