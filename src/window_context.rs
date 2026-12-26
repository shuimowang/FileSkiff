//! Live snapshot for one local FileSkiff window. Readers open the section
//! read-only; no messages, commands, clipboard, files or listening sockets.
use crate::i18n::t;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{copy_nonoverlapping, null_mut, write_bytes},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE,
        LocalFree, SetLastError, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::READ_CONTROL,
    System::{
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
            MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CreateMutexW, GetCurrentProcess, GetCurrentProcessId, MUTEX_MODIFY_STATE, OpenMutexW,
            OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetPropW, GetWindowThreadProcessId, RemovePropW, SetPropW,
    },
};
use windows_sys::core::w;

type Result<T> = std::result::Result<T, String>;
const PROPERTY: *const u16 = w!("FileSkiff.Context.v1");
pub(crate) const LIMIT: usize = 1024 * 1024;
const HEADER: usize = 64;
const CAPACITY: usize = HEADER + LIMIT;
const WAIT_MS: u32 = 150;
const LOCK_RIGHTS: u32 = SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE | READ_CONTROL;
const READ_RIGHTS: u32 = FILE_MAP_READ | READ_CONTROL;

fn unavailable() -> String {
    t(
        "青屿窗口尚未就绪或已关闭，请检查目标窗口后重试。",
        "The FileSkiff window is not ready or has closed. Check the target window and try again.",
    )
    .into()
}

fn failure() -> String {
    let error = io::Error::last_os_error();
    crate::i18n::fmt!(
        "无法访问窗口状态：{error}",
        "Cannot access window status: {error}"; error
    )
}

fn own(handle: HANDLE) -> Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(failure());
    }
    // Every call passes a fresh, non-inheritable kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

struct Allocation(HANDLE);
impl Drop for Allocation {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn sid_text(sid: PSID) -> Result<String> {
    let mut text = null_mut();
    if sid.is_null() || unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(unavailable());
    }
    let _allocation = Allocation(text.cast());
    // ConvertSidToStringSidW supplies a NUL-terminated SID string.
    unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| unavailable())
    }
}

fn user(process: HANDLE) -> Result<String> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(failure());
    }
    let token = own(token)?;
    // Aligned storage larger than TOKEN_USER and SECURITY_MAX_SID_SIZE.
    let mut storage = [0usize; 32];
    let mut used = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            size_of_val(&storage) as u32,
            &mut used,
        )
    } == 0
    {
        return Err(failure());
    }
    sid_text(unsafe { (*storage.as_ptr().cast::<TOKEN_USER>()).User.Sid })
}

fn verify_owner(object: &OwnedHandle, sid: &str) -> Result<()> {
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    if unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    } != ERROR_SUCCESS
    {
        return Err(unavailable());
    }
    let _allocation = Allocation(descriptor);
    if sid_text(owner)? != sid {
        return Err(unavailable());
    }
    Ok(())
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

// Explicit owner and protected DACL. Newly opened sections never grant write
// access. Only the creator keeps the original writable mapping handle.
fn create(
    sid: &str,
    access: u32,
    make: impl FnOnce(&SECURITY_ATTRIBUTES) -> HANDLE,
) -> Result<OwnedHandle> {
    let sddl = wide(&format!("O:{sid}D:P(A;;0x{access:08x};;;{sid})"));
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(failure());
    }
    let descriptor = Allocation(descriptor);
    unsafe { SetLastError(ERROR_SUCCESS) };
    let handle = make(&SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    });
    let error = unsafe { GetLastError() };
    let handle = own(handle)?;
    if error == ERROR_ALREADY_EXISTS {
        return Err(unavailable());
    }
    Ok(handle)
}

pub(crate) fn window_pid(hwnd: isize) -> Result<u32> {
    let window = hwnd as HWND;
    let mut pid = 0;
    if window.is_null()
        || unsafe { GetAncestor(window, GA_ROOT) } != window
        || unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0
        || pid == 0
    {
        return Err(unavailable());
    }
    Ok(pid)
}

pub(crate) fn process_exists(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }
    drop(own(handle));
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProcessElevation {
    Standard,
    Elevated,
    Unknown(u32),
}

fn process_elevation(process: HANDLE) -> ProcessElevation {
    use windows_sys::Win32::Foundation::{ERROR_INVALID_DATA, ERROR_INVALID_HANDLE};
    use windows_sys::Win32::Security::{TOKEN_ELEVATION, TokenElevation};
    let mut raw = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) } == 0 {
        return ProcessElevation::Unknown(unsafe { GetLastError() });
    }
    let Ok(token) = own(raw) else {
        return ProcessElevation::Unknown(ERROR_INVALID_HANDLE);
    };
    let mut info = TOKEN_ELEVATION::default();
    let mut used = 0;
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut info).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut used,
        )
    };
    // Capture the error before dropping the token can change GetLastError.
    if read == 0 {
        ProcessElevation::Unknown(unsafe { GetLastError() })
    } else if used != size_of::<TOKEN_ELEVATION>() as u32 {
        ProcessElevation::Unknown(ERROR_INVALID_DATA)
    } else if info.TokenIsElevated != 0 {
        ProcessElevation::Elevated
    } else {
        ProcessElevation::Standard
    }
}

fn ordinary(process: HANDLE) -> bool {
    process_elevation(process) == ProcessElevation::Standard
}

pub(crate) fn client_elevation() -> ProcessElevation {
    process_elevation(unsafe { GetCurrentProcess() })
}

pub(crate) fn peer(pid: u32) -> bool {
    fn check_peer(pid: u32) -> Result<bool> {
        let process = own(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
        let remote = process.as_raw_handle();
        let this = unsafe { GetCurrentProcess() };
        Ok(ordinary(this)
            && ordinary(remote)
            && session(pid)? == session(unsafe { GetCurrentProcessId() })?
            && user(remote)? == user(this)?
            && image(remote)? == image(this)?)
    }
    check_peer(pid).unwrap_or(false)
}

pub(crate) fn private_object(
    access: u32,
    make: impl FnOnce(&SECURITY_ATTRIBUTES) -> HANDLE,
) -> Result<OwnedHandle> {
    let sid = user(unsafe { GetCurrentProcess() })?;
    create(&sid, access, make)
}

pub(crate) fn ordinary_client() -> bool {
    client_elevation() == ProcessElevation::Standard
}

// A folder window may be hosted by a separate copy of Windows Explorer.
// Match the full image of the current desktop shell, never a basename alone.
pub(crate) fn same_shell_image(pid: u32, shell_pid: u32) -> bool {
    fn check(pid: u32, shell_pid: u32) -> Result<bool> {
        let open = |id| own(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) });
        let host = open(pid)?;
        let desktop = open(shell_pid)?;
        let h = host.as_raw_handle();
        let d = desktop.as_raw_handle();
        let this = unsafe { GetCurrentProcess() };
        let sid = user(this)?;
        let session_id = session(std::process::id())?;
        Ok(session_id != 0
            && session(pid)? == session_id
            && session(shell_pid)? == session_id
            && ordinary(h)
            && ordinary(d)
            && user(h)? == sid
            && user(d)? == sid
            && String::from_utf16(&image(h)?)
                .ok()
                .zip(String::from_utf16(&image(d)?).ok())
                .is_some_and(|(target, shell)| target.eq_ignore_ascii_case(&shell)))
    }
    check(pid, shell_pid).unwrap_or(false)
}

// Restart Manager uses the process creation time as well as the PID.
pub(crate) fn same_user_desktop_process(
    pid: u32,
    started: windows_sys::Win32::Foundation::FILETIME,
) -> bool {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetProcessTimes, IsProcessCritical},
    };
    let Ok(target) = own(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }) else {
        return false;
    };
    let h = target.as_raw_handle();
    let this = unsafe { GetCurrentProcess() };
    let mut critical = 1;
    let (mut created, mut ended, mut kernel, mut time) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { IsProcessCritical(h, &mut critical) } == 0
        || critical != 0
        || unsafe { GetProcessTimes(h, &mut created, &mut ended, &mut kernel, &mut time) } == 0
        || created.dwLowDateTime != started.dwLowDateTime
        || created.dwHighDateTime != started.dwHighDateTime
        || !ordinary(h)
        || !ordinary(this)
    {
        return false;
    }
    let (Ok(target_session), Ok(target_sid), Ok(target_name)) = (session(pid), user(h), image(h))
    else {
        return false;
    };
    if target_session == 0
        || session(std::process::id()) != Ok(target_session)
        || user(this) != Ok(target_sid)
    {
        return false;
    }
    let name = String::from_utf16_lossy(&target_name).to_ascii_lowercase();
    !matches!(
        name.rsplit('\\').next(),
        Some(
            "explorer.exe"
                | "sihost.exe"
                | "taskhostw.exe"
                | "dwm.exe"
                | "taskmgr.exe"
                | "svchost.exe"
                | "shellexperiencehost.exe"
        )
    )
}

fn session(pid: u32) -> Result<u32> {
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut session) } == 0 {
        return Err(unavailable());
    }
    Ok(session)
}

fn image(process: HANDLE) -> Result<Vec<u16>> {
    let mut name = vec![0u16; 32768];
    let mut size = name.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut size) } == 0
        || size == 0
    {
        return Err(unavailable());
    }
    name.truncate(size as usize);
    Ok(name)
}

#[derive(Clone, Copy)]
struct Identity {
    hwnd: isize,
    pid: u32,
    nonce: usize,
}

impl Identity {
    fn names(self) -> (Vec<u16>, Vec<u16>) {
        let base = format!(
            r"Local\FileSkiff.Context.1.{}.{:x}.{:x}",
            self.pid, self.hwnd, self.nonce
        );
        (wide(&base), wide(&format!("{base}.lock")))
    }

    fn active(self) -> bool {
        window_pid(self.hwnd) == Ok(self.pid)
            && unsafe { GetPropW(self.hwnd as HWND, PROPERTY) as usize } == self.nonce
    }

    fn header(self, bytes: &[u8]) -> [u8; HEADER] {
        let mut header = [0u8; HEADER];
        header[..8].copy_from_slice(b"FSKCTX01");
        header[8..12].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        header[12..16].copy_from_slice(&self.pid.to_le_bytes());
        header[16..24].copy_from_slice(&(self.hwnd as i64).to_le_bytes());
        header[24..32].copy_from_slice(&(self.nonce as u64).to_le_bytes());
        header[32..].copy_from_slice(&Sha256::digest(bytes));
        header
    }
}

struct Guard<'a>(&'a OwnedHandle);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

fn acquire(lock: &OwnedHandle, writing: bool) -> Result<Guard<'_>> {
    match unsafe { WaitForSingleObject(lock.as_raw_handle(), WAIT_MS) } {
        WAIT_OBJECT_0 => Ok(Guard(lock)),
        WAIT_ABANDONED => {
            // An abandoned mutex is owned by this thread. Only a fresh write
            // can proceed without trusting any previous bytes.
            let guard = Guard(lock);
            if writing {
                Ok(guard)
            } else {
                Err(unavailable())
            }
        }
        WAIT_TIMEOUT => Err(t(
            "窗口状态忙，请稍后再试。",
            "Window status is busy. Try again.",
        )
        .into()),
        _ => Err(failure()),
    }
}

struct View(MEMORY_MAPPED_VIEW_ADDRESS);
impl View {
    fn map(section: &OwnedHandle, access: u32) -> Result<Self> {
        let view = unsafe { MapViewOfFile(section.as_raw_handle(), access, 0, 0, CAPACITY) };
        if view.Value.is_null() {
            return Err(failure());
        }
        Ok(Self(view))
    }
}
impl Drop for View {
    fn drop(&mut self) {
        unsafe { UnmapViewOfFile(self.0) };
    }
}

struct Published {
    id: Identity,
    section: OwnedHandle,
    lock: OwnedHandle,
    used: usize,
}

impl Published {
    fn new(hwnd: isize) -> Result<Self> {
        let pid = window_pid(hwnd)?;
        if pid != unsafe { GetCurrentProcessId() }
            || !unsafe { GetPropW(hwnd as HWND, PROPERTY) }.is_null()
        {
            return Err(unavailable());
        }
        let sid = user(unsafe { GetCurrentProcess() })?;
        let nonce = getrandom::u64().map_err(|_| unavailable())? as usize | 1;
        let id = Identity { hwnd, pid, nonce };
        let (section_name, lock_name) = id.names();
        let lock = create(&sid, LOCK_RIGHTS, |attrs| unsafe {
            CreateMutexW(attrs, 0, lock_name.as_ptr())
        })?;
        let section = create(&sid, READ_RIGHTS, |attrs| unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                attrs,
                PAGE_READWRITE,
                0,
                CAPACITY as u32,
                section_name.as_ptr(),
            )
        })?;
        Ok(Self {
            id,
            section,
            lock,
            used: 0,
        })
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let header = self.id.header(bytes);
        let _guard = acquire(&self.lock, true)?;
        let view = View::map(&self.section, FILE_MAP_WRITE)?;
        let base = view.0.Value.cast::<u8>();
        // All writes are under the per-window kernel mutex. Clear any old tail
        // when a larger selection is replaced by a smaller one.
        unsafe {
            copy_nonoverlapping(bytes.as_ptr(), base.add(HEADER), bytes.len());
            if self.used > bytes.len() {
                write_bytes(base.add(HEADER + bytes.len()), 0, self.used - bytes.len());
            }
            copy_nonoverlapping(header.as_ptr(), base, HEADER);
        }
        let initial = self.used == 0;
        self.used = bytes.len();
        if initial
            && (window_pid(self.id.hwnd)? != self.id.pid
                || unsafe { SetPropW(self.id.hwnd as HWND, PROPERTY, self.id.nonce as HANDLE) }
                    == 0)
        {
            return Err(unavailable());
        }
        if !self.id.active() {
            return Err(unavailable());
        }
        Ok(())
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        if self.id.active() {
            unsafe { RemovePropW(self.id.hwnd as HWND, PROPERTY) };
        }
        if let Ok(_guard) = acquire(&self.lock, true)
            && let Ok(view) = View::map(&self.section, FILE_MAP_WRITE)
        {
            unsafe { write_bytes(view.0.Value.cast::<u8>(), 0, HEADER + self.used) };
        }
    }
}

pub struct Context {
    hwnd: isize,
    published: Mutex<Option<Published>>,
}

impl Context {
    pub fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            published: Mutex::new(None),
        }
    }

    pub fn update(&self, snapshot: Option<&Value>) -> Result<()> {
        let mut current = self.published.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snapshot) = snapshot else {
            current.take();
            return Ok(());
        };
        let result = (|| {
            if !snapshot.is_object() {
                return Err(unavailable());
            }
            let mut bytes = Payload(Vec::new());
            serde_json::to_writer(&mut bytes, snapshot).map_err(|_| {
                t(
                    "窗口状态超过 1 MiB，请减少选中项。",
                    "Window status exceeds 1 MiB. Select fewer items.",
                )
            })?;
            if current.is_none() {
                *current = Some(Published::new(self.hwnd)?);
            }
            current.as_mut().ok_or_else(unavailable)?.write(&bytes.0)
        })();
        if result.is_err() {
            current.take();
        }
        result
    }
}

struct Payload(Vec<u8>);
impl Write for Payload {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > LIMIT - self.0.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
fn query(hwnd: isize) -> Result<Value> {
    let (id, lock, section) =
        open_snapshot(hwnd, window_pid(hwnd)?, false).map_err(|error| match error {
            ReadError::Denied(reason) => reason,
            _ => unavailable(),
        })?;
    read_snapshot(id, &lock, &section)
}

#[derive(Debug)]
pub(crate) enum ReadError {
    NotReady,
    OtherExecutable,
    Privilege,
    Denied(String),
    Failed,
}

impl From<String> for ReadError {
    fn from(reason: String) -> Self {
        Self::Denied(reason)
    }
}

pub(crate) fn protocol_snapshot(hwnd: isize, pid: u32) -> std::result::Result<Value, ReadError> {
    let (id, lock, section) = open_snapshot(hwnd, pid, true)?;
    read_snapshot(id, &lock, &section).map_err(|_| {
        if id.active() {
            ReadError::Failed
        } else {
            ReadError::Denied(unavailable())
        }
    })
}

fn open_snapshot(
    hwnd: isize,
    pid: u32,
    check_elevation: bool,
) -> std::result::Result<(Identity, OwnedHandle, OwnedHandle), ReadError> {
    if session(pid)? != session(unsafe { GetCurrentProcessId() })? {
        return Err(unavailable().into());
    }
    let target = own(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    let this = unsafe { GetCurrentProcess() };
    let sid = user(this)?;
    if user(target.as_raw_handle())? != sid {
        return Err(unavailable().into());
    }
    if check_elevation && !ordinary(target.as_raw_handle()) {
        return Err(ReadError::Privilege);
    }
    if image(target.as_raw_handle())? != image(this)? {
        return Err(ReadError::OtherExecutable);
    }
    // Inspect the publication only after validating the session, user and image.
    let nonce = unsafe { GetPropW(hwnd as HWND, PROPERTY) as usize };
    if nonce == 0 {
        return Err(ReadError::NotReady);
    }
    let id = Identity { hwnd, pid, nonce };
    let (section_name, lock_name) = id.names();
    let lock = own(unsafe { OpenMutexW(LOCK_RIGHTS, 0, lock_name.as_ptr()) })?;
    let section = own(unsafe { OpenFileMappingW(READ_RIGHTS, 0, section_name.as_ptr()) })?;
    verify_owner(&lock, &sid)?;
    verify_owner(&section, &sid)?;
    Ok((id, lock, section))
}

fn read_snapshot(id: Identity, lock: &OwnedHandle, section: &OwnedHandle) -> Result<Value> {
    let bytes = {
        let _guard = acquire(lock, false)?;
        if !id.active() {
            return Err(unavailable());
        }
        let view = View::map(section, FILE_MAP_READ)?;
        let base = view.0.Value.cast::<u8>();
        let mut header = [0u8; HEADER];
        unsafe { copy_nonoverlapping(base, header.as_mut_ptr(), HEADER) };
        let len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        if !(2..=LIMIT).contains(&len) {
            return Err(unavailable());
        }
        let mut bytes = vec![0u8; len];
        unsafe { copy_nonoverlapping(base.add(HEADER), bytes.as_mut_ptr(), len) };
        if header != id.header(&bytes) {
            return Err(unavailable());
        }
        bytes
    };
    let snapshot: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    if !snapshot.is_object() || !id.active() {
        return Err(unavailable());
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        process::Command,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};

    #[test]
    fn unreadable_token_is_never_treated_as_a_known_privilege_level() {
        assert!(matches!(
            process_elevation(null_mut()),
            ProcessElevation::Unknown(_)
        ));
        assert!(!ordinary(null_mut()));
    }

    // A hidden, built-in window class keeps these tests independent of the UI.
    struct Window(HWND);
    impl Window {
        fn new() -> Self {
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    w!("FileSkiff test"),
                    0,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }

        fn hwnd(&self) -> isize {
            self.0 as isize
        }
    }
    impl Drop for Window {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }

    fn sample() -> Value {
        json!({"path":r"D:\测试 目录", "selection":["a.txt","海 🌊.jpg"], "tabs":[{"path":r"D:\"}]})
    }

    #[test]
    fn window_snapshot_lifetime_and_cleanup() {
        fn threadsafe<T: Send + Sync>() {}
        threadsafe::<Context>();
        let a = Window::new();
        let b = Window::new();
        let first = Context::new(a.hwnd());
        let second = Context::new(b.hwnd());
        assert!(query(0).is_err());
        assert!(query(a.hwnd()).is_err());
        assert!(first.published.lock().unwrap().is_none());
        assert!(matches!(
            open_snapshot(a.hwnd(), window_pid(a.hwnd()).unwrap(), false),
            Err(ReadError::NotReady)
        ));
        first.update(Some(&sample())).unwrap();
        assert_eq!(query(a.hwnd()).unwrap(), sample());
        assert!(query(b.hwnd()).is_err());
        let id = first.published.lock().unwrap().as_ref().unwrap().id;
        // A copied property on another HWND does not identify the same section.
        unsafe {
            SetPropW(b.0, PROPERTY, id.nonce as HANDLE);
        }
        assert!(query(b.hwnd()).is_err());
        unsafe {
            RemovePropW(b.0, PROPERTY);
        }
        second.update(Some(&json!({"path":"different"}))).unwrap();
        assert_eq!(query(b.hwnd()).unwrap()["path"], "different");
        assert_eq!(query(a.hwnd()).unwrap(), sample());

        let name = id.names().0;
        assert!(own(unsafe { OpenFileMappingW(FILE_MAP_WRITE, 0, name.as_ptr()) }).is_err());
        let read = own(unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr()) }).unwrap();
        first.update(None).unwrap();
        assert!(query(a.hwnd()).is_err());
        let view = View::map(&read, FILE_MAP_READ).unwrap();
        let cleared = unsafe {
            std::slice::from_raw_parts(
                view.0.Value.cast::<u8>(),
                HEADER + sample().to_string().len(),
            )
        };
        assert!(cleared.iter().all(|b| *b == 0));
        drop(view);
        drop(read);
        assert!(own(unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr()) }).is_err());
        assert!(own(unsafe { OpenMutexW(LOCK_RIGHTS, 0, id.names().1.as_ptr()) }).is_err());
        first.update(Some(&sample())).unwrap();
        assert!(!id.active());
        drop(first);
        assert!(query(a.hwnd()).is_err());
        assert_eq!(query(b.hwnd()).unwrap()["path"], "different");
    }

    #[test]
    fn bounded_and_corrupt_data_fail_closed() {
        let window = Window::new();
        let context = Context::new(window.hwnd());
        context.update(Some(&sample())).unwrap();
        {
            let state = context.published.lock().unwrap();
            let data = state.as_ref().unwrap();
            let _guard = acquire(&data.lock, true).unwrap();
            let view = View::map(&data.section, FILE_MAP_WRITE).unwrap();
            unsafe { view.0.Value.cast::<u8>().add(HEADER + 2).write(0) };
        }
        assert!(query(window.hwnd()).is_err());
        context.update(Some(&sample())).unwrap();
        assert!(
            context
                .update(Some(&json!({"p":"x".repeat(LIMIT)})))
                .is_err()
        );
        assert!(query(window.hwnd()).is_err());
        assert!(context.update(Some(&json!([]))).is_err());
        assert!(query(window.hwnd()).is_err());
    }

    #[test]
    fn one_process_reads_the_other() {
        // Invoke this same test in a separate process so the full suite
        // also works without any special test selectors or environment.
        if let Ok(window) = std::env::var("FILESKIFF_TEST_HWND") {
            let hwnd = window.parse().unwrap();
            assert_eq!(query(hwnd).unwrap(), sample());
            assert!(Context::new(hwnd).update(Some(&sample())).is_err());
            return;
        }
        let window = Window::new();
        let context = Context::new(window.hwnd());
        context.update(Some(&sample())).unwrap();
        let process = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "window_context::tests::one_process_reads_the_other",
            ])
            .env("FILESKIFF_TEST_HWND", window.hwnd().to_string())
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&process.stdout);
        assert!(
            process.status.success() && output.contains("1 passed"),
            "{output}"
        );
        drop(window);
        assert!(query(context.hwnd).is_err());
    }

    #[test]
    fn private_dacl_has_only_the_current_user_and_required_rights() {
        use windows_sys::Win32::Security::{ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, GetAce};
        let window = Window::new();
        let context = Context::new(window.hwnd());
        context.update(Some(&sample())).unwrap();
        let state = context.published.lock().unwrap();
        let data = state.as_ref().unwrap();
        let sid = user(unsafe { GetCurrentProcess() }).unwrap();
        for (handle, rights) in [(&data.section, READ_RIGHTS), (&data.lock, LOCK_RIGHTS)] {
            let (mut acl, mut descriptor) = (null_mut(), null_mut());
            // GetSecurityInfo owns the returned ACL and ACE until LocalFree.
            unsafe {
                assert_eq!(
                    GetSecurityInfo(
                        handle.as_raw_handle(),
                        SE_KERNEL_OBJECT,
                        DACL_SECURITY_INFORMATION,
                        null_mut(),
                        null_mut(),
                        &mut acl,
                        null_mut(),
                        &mut descriptor
                    ),
                    ERROR_SUCCESS
                );
                let _allocation = Allocation(descriptor);
                assert!(!acl.is_null());
                assert_eq!((*acl).AceCount, 1);
                let mut entry = null_mut();
                assert_ne!(GetAce(acl, 0, &mut entry), 0);
                let ace = entry.cast::<ACCESS_ALLOWED_ACE>();
                assert_eq!((*ace).Header.AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
                assert_eq!((*ace).Mask, rights);
                assert_eq!(sid_text((&raw mut (*ace).SidStart).cast()).unwrap(), sid);
            }
        }
    }

    #[test]
    fn a_blocked_reader_times_out_and_concurrent_updates_stay_coherent() {
        let window = Window::new();
        let hwnd = window.hwnd();
        let context = Context::new(hwnd);
        context.update(Some(&json!({"a":1,"b":1}))).unwrap();
        let id = context.published.lock().unwrap().as_ref().unwrap().id;
        let (ready, wait) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let worker = thread::spawn(move || {
            let lock = own(unsafe { OpenMutexW(LOCK_RIGHTS, 0, id.names().1.as_ptr()) }).unwrap();
            let _guard = acquire(&lock, false).unwrap();
            ready.send(()).unwrap();
            let _ = hold.recv_timeout(Duration::from_secs(3));
        });
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        let busy = query(hwnd);
        release.send(()).unwrap();
        worker.join().unwrap();
        assert!(busy.is_err() && started.elapsed() < Duration::from_secs(2));
        thread::scope(|s| {
            s.spawn(|| {
                for k in 2..200 {
                    context.update(Some(&json!({"a":k,"b":k}))).unwrap();
                }
            });
            for _ in 0..100 {
                let state = query(hwnd).unwrap();
                assert_eq!(state["a"], state["b"]);
            }
        });
        assert_eq!(query(hwnd).unwrap()["a"], 199);
    }
}
