use crate::i18n::t;
use ::windows::Win32::{
    Foundation::HANDLE as FileHandle,
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    },
};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HWND, WAIT_ABANDONED,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetSystemTime,
        Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    UI::{
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IDI_APPLICATION,
            LoadIconW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, RegisterWindowMessageW,
            TranslateMessage, WM_APP, WM_LBUTTONDBLCLK, WNDCLASSW, WS_POPUP,
        },
    },
};
use windows_sys::core::w;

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

const OPEN_MONITOR: u32 = WM_APP + 67;
const CLASS: *const u16 = w!("QingyuRustMonitorTray");
fn label() -> &'static str {
    t("青屿文件夹监控", "FileSkiff folder monitor")
}
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    static RESTORE: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct Tray {
    data: NOTIFYICONDATAW,
    language: &'static str,
}

impl Tray {
    pub fn new() -> io::Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let registered = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(tray_window),
                hInstance: instance,
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            });
            if registered == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error());
            }
            TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
            let window = CreateWindowExW(
                0,
                CLASS,
                wide(label()).as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            let icon = LoadIconW(instance, 1_usize as *const u16);
            let icon = if icon.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                icon
            };
            let mut data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: OPEN_MONITOR,
                hIcon: icon,
                ..NOTIFYICONDATAW::default()
            };
            fill(&mut data.szTip, label());
            let mut tray = Self {
                data,
                language: crate::i18n::tag(),
            };
            tray.add()?;
            Ok(tray)
        }
    }

    fn add(&mut self) -> io::Result<()> {
        self.data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        if unsafe { Shell_NotifyIconW(NIM_ADD, &self.data) } == 0 {
            return Err(io::Error::other(t(
                "无法注册 Windows 通知图标。",
                "Could not register the notification area icon.",
            )));
        }
        Ok(())
    }

    pub fn notify(&mut self, message: &str) -> io::Result<()> {
        self.data.uFlags = NIF_INFO;
        fill(&mut self.data.szInfo, message);
        fill(&mut self.data.szInfoTitle, label());
        self.data.dwInfoFlags = NIIF_INFO;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) } == 0 {
            return Err(io::Error::other(t(
                "Windows 当前无法接收文件变化通知。",
                "Windows cannot receive file change notifications right now.",
            )));
        }
        Ok(())
    }

    pub fn pump(&mut self) -> bool {
        let mut event = MSG::default();
        unsafe {
            while PeekMessageW(&mut event, self.data.hWnd, 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&event);
                DispatchMessageW(&event);
            }
        }
        let language = crate::i18n::tag();
        if self.language != language {
            fill(&mut self.data.szTip, label());
            self.data.uFlags = NIF_TIP;
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) };
            self.language = language;
        }
        if RESTORE.with(|restore| restore.replace(false)) {
            let _ = self.add();
        }
        OPEN.with(|open| open.replace(false))
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.data);
            DestroyWindow(self.data.hWnd);
        }
    }
}

unsafe extern "system" fn tray_window(
    window: HWND,
    message: u32,
    key: usize,
    detail: isize,
) -> isize {
    if message == OPEN_MONITOR {
        if matches!(detail as u32, NIN_BALLOONUSERCLICK | WM_LBUTTONDBLCLK) {
            OPEN.with(|open| open.set(true));
        }
        return 0;
    }
    if TASKBAR_CREATED
        .get()
        .is_some_and(|value| *value != 0 && message == *value)
    {
        RESTORE.with(|restore| restore.set(true));
        return 0;
    }
    unsafe { DefWindowProcW(window, message, key, detail) }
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

fn fill<const N: usize>(buffer: &mut [u16; N], text: &str) {
    buffer.fill(0);
    let mut used = 0;
    for c in text.chars() {
        let size = c.len_utf16();
        if used + size >= N {
            break;
        }
        c.encode_utf16(&mut buffer[used..used + size]);
        used += size;
    }
}
