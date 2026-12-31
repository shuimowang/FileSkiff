//! Live FileSkiff roles. Never sum a process tree: a game or editor launched
//! from the desktop is not part of FileSkiff. Nothing is polled at idle.
mod work_unit;
use crate::i18n::t;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM},
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetPropW, GetWindowThreadProcessId, RemovePropW, SetPropW,
        },
    },
    core::w,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Module {
    pub pids: Vec<u32>,
    pub unverified: bool,
    pub private_bytes: Option<u64>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub modules: [Module; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Role {
    Manager,
    Desktop,
    Service,
}
impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Manager => t("文件管理器", "File manager"),
            Self::Desktop => t("青屿桌面", "FileSkiff Desktop"),
            Self::Service => t("后台服务", "Background service"),
        }
    }
}

pub(crate) fn browser_title(path: &str) -> String {
    format!("{}  ·  {}  ·  FileSkiff", path, Role::Manager.name())
}

const MODULE: *const u16 = w!("FileSkiff.Module.1");
const CANVAS: *const u16 = w!("FileSkiff.Module.Desktop.1");
const PICKER: *const u16 = w!("FileSkiff.Module.Picker.1");
static SCOPE: AtomicUsize = AtomicUsize::new(0);

fn scope(storage: &Path) -> usize {
    let mut hash = DefaultHasher::new();
    crate::files::path_key(storage).hash(&mut hash);
    (hash.finish() as usize & !3) | 4
}

pub(crate) struct Registration {
    hwnd: isize,
    marker: usize,
    role: Role,
    profile: Option<crate::background::Profile>,
    counter: std::cell::RefCell<Option<work_unit::Unit>>,
}
impl Drop for Registration {
    fn drop(&mut self) {
        let h = self.hwnd as HWND;
        unsafe {
            if !h.is_null() && GetPropW(h, MODULE) as usize == self.marker {
                RemovePropW(h, MODULE);
            }
        }
    }
}

// The actual desktop surface is a child HWND, not an EnumWindows result.
// Link it from the trusted tray window only after the existing PID handshake.
// The child must have its own matching profile/role marker on every read.
pub(crate) fn surface(host: HWND, child: Option<HWND>) {
    unsafe {
        if let Some(window) = child {
            SetPropW(host, CANVAS, window);
        } else {
            RemovePropW(host, CANVAS);
        }
    }
}

// A picker has no visible HWND between requests. Include just the process
// owned by this resident, not arbitrary programs opened by the user. The
// normal snapshot path checks that each PID is a peer before counting it.
pub(crate) struct PickerRegistration {
    host: isize,
    child: u32,
}
impl PickerRegistration {
    pub(crate) fn attach(host: isize, child: u32) -> Self {
        unsafe {
            if pid(host as HWND) == Some(std::process::id()) {
                SetPropW(host as HWND, PICKER, child as usize as _);
            }
        }
        Self { host, child }
    }
}
impl Drop for PickerRegistration {
    fn drop(&mut self) {
        let h = self.host as HWND;
        unsafe {
            if pid(h) == Some(std::process::id())
                && GetPropW(h, PICKER) as usize == self.child as usize
            {
                RemovePropW(h, PICKER);
            }
        }
    }
}
pub(crate) fn desktop_window(host: HWND, storage: &Path) -> Option<HWND> {
    let id = scope(storage);
    unsafe {
        if host.is_null() || GetPropW(host, MODULE) as usize != (id | Role::Service as usize) {
            return None;
        }
        let h = GetPropW(host, CANVAS) as HWND;
        (!h.is_null() && GetPropW(h, MODULE) as usize == (id | Role::Desktop as usize)).then_some(h)
    }
}

pub(crate) fn register(hwnd: isize, storage: &Path, role: Role) -> Registration {
    let key = scope(storage);
    SCOPE.store(key, Ordering::Release);
    let marker = key | role as usize;
    if hwnd != 0 {
        unsafe {
            SetPropW(hwnd as HWND, MODULE, marker as _);
        }
    }
    let registration = Registration {
        hwnd,
        marker,
        role,
        profile: (role != Role::Service)
            .then(|| crate::background::Profile::new(storage.to_path_buf(), Vec::new(), None)),
        counter: Default::default(),
    };
    registration.refresh();
    registration
}

impl Registration {
    // Cold starts create the service after the first frame. Rejoin its
    // Work Unit group on the actual ready event, without polling or waiting
    // for shell startup in the window creation path.
    pub(crate) fn refresh(&self) {
        let owner = self
            .profile
            .as_ref()
            .and_then(|p| {
                let host = p.window();
                if host.is_null()
                    || unsafe { GetPropW(host, MODULE) } as usize
                        != ((self.marker & !3) | Role::Service as usize)
                {
                    return None;
                }
                pid(host).filter(|&id| crate::window_context::peer(id))
            })
            .unwrap_or_else(std::process::id);
        let title = self.role.name();
        let mut counter = self.counter.borrow_mut();
        if counter.as_ref().is_some_and(|c| c.matches(owner, title)) {
            return;
        }
        // Only one provider with this GUID can be active in this process.
        counter.take();
        *counter = work_unit::Unit::new(owner, title);
    }
}

fn pid(h: HWND) -> Option<u32> {
    let mut id = 0;
    if !h.is_null() {
        unsafe {
            GetWindowThreadProcessId(h, &mut id);
        }
    }
    (id != 0).then_some(id)
}

struct Live {
    scope: usize,
    entries: Vec<(Role, u32)>,
}
unsafe extern "system" fn collect(h: HWND, param: LPARAM) -> i32 {
    let state = unsafe { &mut *(param as *mut Live) };
    let marker = unsafe { GetPropW(h, MODULE) } as usize;
    if marker & !3 != state.scope {
        return 1;
    }
    let role = match marker & 3 {
        0 => Role::Manager,
        2 => Role::Service,
        _ => return 1,
    };
    if let Some(id) = pid(h) {
        state.entries.push((role, id));
    }
    if role == Role::Service {
        let renderer = unsafe { GetPropW(h, PICKER) } as usize;
        if renderer > 0 && renderer <= u32::MAX as usize {
            state.entries.push((Role::Service, renderer as u32));
        }
        let child = unsafe { GetPropW(h, CANVAS) };
        if !child.is_null()
            && unsafe { GetPropW(child, MODULE) } as usize == (state.scope | Role::Desktop as usize)
            && let Some(id) = pid(child)
        {
            state.entries.push((Role::Desktop, id));
        }
    }
    1
}

pub(crate) fn private_bytes(pid: u32) -> Option<u64> {
    // Use the same resident-private metric as Windows' process memory column.
    // Neither PrivateUsage (commit) nor WorkingSetSize (includes shared pages)
    // is a substitute if an older system cannot return EX2.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size,
            ..Default::default()
        };
        let ok = K32GetProcessMemoryInfo(h, (&raw mut c).cast(), size);
        CloseHandle(h);
        (ok != 0 && c.cb >= size && c.PrivateWorkingSetSize <= c.WorkingSetSize)
            .then_some(c.PrivateWorkingSetSize as u64)
    }
}

fn summarize(entries: Vec<(Role, u32)>, mut read: impl FnMut(u32) -> Option<u64>) -> Snapshot {
    let mut result = Snapshot::default();
    for (role, pid) in entries {
        if pid == 0 || result.modules.iter().any(|m| m.pids.contains(&pid)) {
            continue;
        }
        let module = &mut result.modules[role as usize];
        let value = read(pid);
        module.private_bytes = if module.pids.is_empty() {
            value
        } else {
            module
                .private_bytes
                .zip(value)
                .and_then(|(a, b)| a.checked_add(b))
        };
        module.pids.push(pid);
    }
    for module in &mut result.modules {
        module.pids.sort_unstable();
    }
    result
}
pub(crate) fn snapshot() -> Result<Snapshot, String> {
    let scope = SCOPE.load(Ordering::Acquire);
    if scope == 0 {
        return Err(t("暂不可用", "Unavailable").to_string());
    }
    let this = std::process::id();
    let mut live = Live {
        scope,
        entries: vec![(Role::Manager, this)],
    };
    if unsafe { EnumWindows(Some(collect), (&raw mut live) as LPARAM) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut unverified = [false; 3];
    live.entries.retain(|&(role, id)| {
        let trusted = id == this || crate::window_context::peer(id);
        unverified[role as usize] |= !trusted;
        trusted
    });
    let mut snapshot = summarize(live.entries, private_bytes);
    for (module, unknown) in snapshot.modules.iter_mut().zip(unverified) {
        module.unverified = unknown && module.pids.is_empty();
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deduplicates_windows_and_aggregates_only_known_processes() {
        let snap = summarize(
            vec![
                (Role::Manager, 5),
                (Role::Manager, 5),
                (Role::Manager, 3),
                (Role::Service, 4),
            ],
            |p| Some(u64::from(p) * 100),
        );
        assert_eq!(snap.modules[0].pids, [3, 5]);
        assert_eq!(snap.modules[0].private_bytes, Some(800));
        assert_eq!(snap.modules[1], Module::default());
        assert_eq!(snap.modules[2].private_bytes, Some(400));
    }
    #[test]
    fn unavailable_counter_is_not_a_false_zero() {
        let snap = summarize(
            vec![(Role::Manager, 1), (Role::Manager, 2), (Role::Manager, 3)],
            |p| (p != 2).then_some(100),
        );
        assert_eq!(snap.modules[0].private_bytes, None);
        assert_eq!(snap.modules[0].pids, [1, 2, 3]);
    }
    #[test]
    fn isolated_storage_does_not_mix_processes() {
        assert_ne!(
            scope(Path::new(r"C:\FileSkiff\A")),
            scope(Path::new(r"C:\FileSkiff\B"))
        );
        assert_eq!(scope(Path::new(r"C:\FileSkiff\A")) & 3, 0);
    }
    #[test]
    fn reads_the_current_process() {
        assert!(private_bytes(std::process::id()).is_some_and(|b| b > 0));
    }
}
