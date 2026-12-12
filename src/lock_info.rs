//! Best-effort diagnostics after a failed file operation. Restart Manager reports
//! possible users of a file, not proof that a particular process blocked deletion.
use serde_json::{Value, json};
use std::{
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    ptr::null,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
    },
    System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
        RmStartSession,
    },
};

const MAX_SHOWN: usize = 8;
const MAX_RECORDS: usize = 128;
static BUSY: AtomicBool = AtomicBool::new(false);

struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

struct Session(u32);
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the session was successfully started by this thread and is ended once.
        unsafe { RmEndSession(self.0) };
    }
}

/// Discovery is read-only. Never hold up the original error indefinitely
/// or accumulate workers if the Windows service is slow to answer.
fn records(path: &Path) -> Vec<RM_PROCESS_INFO> {
    if !path.is_absolute()
        || path.as_os_str().len() > 3 * 32_766
        || BUSY.swap(true, Ordering::AcqRel)
    {
        return Vec::new();
    }
    let permit = Permit;
    let target = path.to_owned();
    let (send, receive) = mpsc::sync_channel(1);
    if thread::Builder::new()
        .name("fileskiff-lock-info".into())
        .spawn(move || {
            let owners = query(&target);
            drop(permit);
            let _ = send.send(owners);
        })
        .is_err()
    {
        return Vec::new();
    }
    receive
        .recv_timeout(Duration::from_millis(1500))
        .unwrap_or_default()
}

// Walk from the drive root so even an intermediate junction is rejected before
// accessing anything beneath it. Do not read contents or recall cloud files.
fn local_file(path: &Path) -> Option<Vec<u16>> {
    if !path.is_absolute() || !crate::files::identity::local(path) {
        return None;
    }
    let raw = path.to_str()?;
    if raw.encode_utf16().count() > 32_766 {
        return None;
    }
    let mut current = PathBuf::from(raw.get(..3)?);
    let mut parts = raw.get(3..)?.split(['\\', '/']).peekable();
    for _ in 0..64 {
        current = crate::files::child_path(&current, parts.next()?).ok()?;
        let meta = current.symlink_metadata().ok()?;
        if meta.file_attributes()
            & (FILE_ATTRIBUTE_DEVICE
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_REPARSE_POINT)
            != 0
        {
            return None;
        }
        if parts.peek().is_none() {
            return meta
                .is_file()
                .then(|| current.as_os_str().encode_wide().chain([0]).collect());
        }
        if !meta.is_dir() {
            return None;
        }
    }
    None
}

fn query(path: &Path) -> Vec<RM_PROCESS_INFO> {
    let Some(file) = local_file(path) else {
        return Vec::new();
    };
    let mut handle = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: both outputs are writable; the session key has room for the NUL.
    if unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let session = Session(handle);
    let names = [file.as_ptr()];
    // SAFETY: one live, NUL-terminated filename and no service or process lists.
    if unsafe { RmRegisterResources(session.0, 1, names.as_ptr(), 0, null(), 0, null()) }
        != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let mut entries = vec![RM_PROCESS_INFO::default(); MAX_SHOWN];
    for _ in 0..3 {
        let mut count = entries.len() as u32;
        let mut needed = 0;
        let mut reasons = 0;
        // SAFETY: count equals the capacity of the initialized writable slice.
        let status = unsafe {
            RmGetList(
                session.0,
                &mut needed,
                &mut count,
                entries.as_mut_ptr(),
                &mut reasons,
            )
        };
        match status {
            ERROR_SUCCESS if count as usize <= entries.len() => {
                entries.truncate(count as usize);
                return entries;
            }
            ERROR_MORE_DATA if (entries.len() + 1..=MAX_RECORDS).contains(&(needed as usize)) => {
                entries.resize(needed as usize, RM_PROCESS_INFO::default());
            }
            _ => break,
        }
    }
    Vec::new()
}

fn summarize(records: &[RM_PROCESS_INFO]) -> Vec<Value> {
    let mut seen = Vec::new();
    let mut result = Vec::new();
    for record in records {
        let pid = record.Process.dwProcessId;
        if pid == 0 || pid == u32::MAX || seen.contains(&pid) {
            continue;
        }
        seen.push(pid);
        let units = record.strAppName.split(|&v| v == 0).next().unwrap_or(&[]);
        let raw = String::from_utf16_lossy(units);
        let name: String = raw
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .chars()
            .filter(|&c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .collect();
        let name = name.trim();
        result.push(json!({"pid":pid,"name":if name.is_empty() { "—" } else { name }}));
        if result.len() == MAX_SHOWN {
            break;
        }
    }
    result
}

// Only allow a normal request to a single verified desktop window. A PID
// supplied by the UI is never an address for a message. Resolve it from the
// current Restart Manager result again after the user confirms.
struct Target {
    window: isize,
    title: String,
    ticket: String,
}

fn only_window(pid: u32) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible,
        WS_EX_TOOLWINDOW,
    };
    struct Scan {
        pid: u32,
        found: Option<isize>,
    }
    unsafe extern "system" fn visit(hwnd: *mut std::ffi::c_void, data: isize) -> i32 {
        // SAFETY: EnumWindows invokes its visitor synchronously.
        let scan = unsafe { &mut *(data as *mut Scan) };
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == scan.pid
                && IsWindowVisible(hwnd) != 0
                && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
            {
                if scan.found.is_some() {
                    return 0;
                }
                scan.found = Some(hwnd as isize);
            }
        }
        1
    }
    let mut scan = Scan { pid, found: None };
    if unsafe { EnumWindows(Some(visit), (&raw mut scan) as isize) } == 0 {
        return None;
    }
    scan.found
}

fn resolve(record: &RM_PROCESS_INFO) -> Option<Target> {
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::{
        System::RestartManager::{RmMainWindow, RmOtherWindow},
        UI::WindowsAndMessaging::{GW_OWNER, GetShellWindow, GetWindow, GetWindowTextW},
    };
    let pid = record.Process.dwProcessId;
    if pid <= 4
        || pid == std::process::id()
        || (record.ApplicationType != RmMainWindow && record.ApplicationType != RmOtherWindow)
        || record.strServiceShortName[0] != 0
    {
        return None;
    }
    let time = record.Process.ProcessStartTime;
    if !crate::window_context::same_user_desktop_process(pid, time) {
        return None;
    }
    let window = only_window(pid)?;
    let hwnd = window as _;
    if unsafe { !GetWindow(hwnd, GW_OWNER).is_null() || GetShellWindow() == hwnd }
        || crate::window_context::window_pid(window) != Ok(pid)
    {
        return None;
    }
    let mut text = [0u16; 512];
    // Only read the caption of a different process's top-level window.
    let length = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
    if length <= 0 || length as usize >= text.len() - 1 {
        return None;
    }
    let title = String::from_utf16_lossy(&text[..length as usize]);
    let mut hash = Sha256::new();
    hash.update(pid.to_le_bytes());
    hash.update(time.dwHighDateTime.to_le_bytes());
    hash.update(time.dwLowDateTime.to_le_bytes());
    hash.update(window.to_le_bytes());
    hash.update(title.as_bytes());
    let title: String = title
        .chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect();
    if title.trim().is_empty() {
        return None;
    }
    Some(Target {
        window,
        title,
        ticket: format!("{:x}", hash.finalize()),
    })
}

fn blocked_file(path: &Path, retry: &str) -> bool {
    !retry.is_empty()
        && local_file(path).is_some()
        && crate::files::recycling::stamp(path).as_deref() == Some(retry)
        && crate::files::recycling::locked(path)
}

pub(crate) fn inspect(path: &Path, retry: &str) -> Vec<Value> {
    let records = records(path);
    let mut items = summarize(&records);
    if !items.is_empty() && blocked_file(path, retry) {
        for item in &mut items {
            if let Some(record) = records
                .iter()
                .find(|record| item["pid"] == record.Process.dwProcessId)
                && let Some(target) = resolve(record)
            {
                item["ticket"] = target.ticket.into();
                item["title"] = target.title.into();
            }
        }
    }
    items
}

pub(crate) fn release(path: &Path, retry: &str, ticket: &str) -> Result<Value, String> {
    use crate::i18n::t;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    let stale = || {
        t(
            "文件或占用窗口已变化，请刷新后再试。",
            "The file or window changed. Refresh and try again.",
        )
        .to_owned()
    };
    if ticket.len() != 64 || !blocked_file(path, retry) {
        return Err(stale());
    }
    // Only the read-only discovery task can outlive its timeout. A late
    // discovery cannot post a close message after this request has returned.
    let records = records(path);
    let (pid, window) = records
        .iter()
        .take(MAX_SHOWN)
        .find_map(|record| {
            let target = resolve(record)?;
            (target.ticket == ticket).then_some((record.Process.dwProcessId, target.window))
        })
        .ok_or_else(stale)?;
    if !blocked_file(path, retry) || crate::window_context::window_pid(window) != Ok(pid) {
        return Err(stale());
    }
    // No force-close, process termination, handle manipulation or elevation.
    if unsafe { PostMessageW(window as _, WM_CLOSE, 0, 0) } == 0 {
        return Err(t(
            "无法请求关闭，请在该程序中手动关闭文件。",
            "Could not request closure. Close the file in the app.",
        )
        .into());
    }
    for _ in 0..15 {
        thread::sleep(Duration::from_millis(100));
        if !crate::files::recycling::locked(path) {
            break;
        }
    }
    if crate::files::recycling::stamp(path).as_deref() != Some(retry) {
        return Err(stale());
    }
    Ok(json!({"released": !crate::files::recycling::locked(path)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::OpenOptionsExt};

    #[test]
    fn only_regular_local_files_are_eligible() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            Path::new("relative.txt"),
            Path::new(r"\\invalid.example\share\file.txt"),
            Path::new(r"\\.\pipe\anything"),
            dir.path(),
            &dir.path().join("missing.txt"),
            &dir.path().join("NUL.txt"),
            &dir.path().join("file.txt:stream"),
        ] {
            assert!(local_file(path).is_none());
        }
    }

    #[test]
    fn only_bounded_unique_display_names_and_pids_are_returned() {
        let mut rows = Vec::new();
        for pid in [0, u32::MAX, 42, 42, 43, 44, 45, 46, 47, 48, 49, 50] {
            let mut row = RM_PROCESS_INFO::default();
            row.Process.dwProcessId = pid;
            let text: Vec<_> = "C:\\QA\\编辑器\n\u{202e}\0ignore".encode_utf16().collect();
            row.strAppName[..text.len()].copy_from_slice(&text);
            rows.push(row);
        }
        let owners = summarize(&rows);
        assert_eq!(owners.len(), MAX_SHOWN);
        assert_eq!(owners[0], json!({"pid":42,"name":"编辑器"}));
        assert_eq!(owners[1]["pid"], 43);
    }

    #[test]
    fn exclusive_fixture_is_detected_and_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("占用 测试.txt");
        fs::write(&file, b"local test only").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let pid = std::process::id();
        assert!(inspect(&file, "").iter().any(|item| item["pid"] == pid));
        drop(lock);
        assert!(!inspect(&file, "").iter().any(|item| item["pid"] == pid));
        assert_eq!(fs::read(&file).unwrap(), b"local test only");
    }
}
