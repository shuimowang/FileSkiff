//! Session-local Win+E override. No Explorer policy or Shell registration is
//! changed. The hook only handles the E key, never records or forwards text,
//! and lets Windows handle the shortcut if the resident cannot accept it.
use super::{CONFLICT, Profile, WIN_E_UNAVAILABLE, wide};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateEventW, GetCurrentThreadId, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE},
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP, MOD_WIN, RegisterHotKey,
            SendInput, UnregisterHotKey, VK_CONTROL, VK_E, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::*,
    },
};

const MENU_MASK: u16 = 0xE8;
pub(super) const SUMMON: u32 = WM_APP + 172;
pub(super) const RECHECK: u32 = WM_APP + 173;

// Each GUI window owns a handle to the same lifetime marker. The resident
// never keeps it open. Windows releases it even on abnormal GUI termination.
pub(super) fn marker(profile: &Profile) -> Vec<u16> {
    let exe = std::env::current_exe().unwrap_or_default();
    let id = Sha256::digest(crate::files::path_key(&exe).as_bytes());
    wide(&format!(
        r"Local\FileSkiff.Windows.{}.{id:x}",
        &profile.id[..32]
    ))
}
pub(super) fn join(name: &[u16]) -> Option<OwnedHandle> {
    let h = unsafe { CreateEventW(null_mut(), 1, 0, name.as_ptr()) };
    (!h.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(h) })
}
pub(super) fn windows_open(name: &[u16]) -> bool {
    let h = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if h.is_null() {
        return false;
    }
    drop(unsafe { OwnedHandle::from_raw_handle(h) });
    true
}

struct Target {
    hwnd: HWND,
    generation: usize,
    marker: Vec<u16>,
    require_window: Arc<AtomicBool>,
    held: bool,
    pending: bool,
}
thread_local! {static TARGET:RefCell<Option<Target>>=const{RefCell::new(None)};}

fn exact(left: bool, right: bool, ctrl: bool, alt: bool, shift: bool) -> bool {
    (left || right) && !ctrl && !alt && !shift
}
fn down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

impl Target {
    fn handle_e(&mut self, press: bool) -> bool {
        if !press {
            return std::mem::take(&mut self.held);
        }
        if self.held {
            return true;
        }
        if !exact(
            down(VK_LWIN),
            down(VK_RWIN),
            down(VK_CONTROL),
            down(VK_MENU),
            down(VK_SHIFT),
        ) {
            return false;
        }
        if self.require_window.load(Ordering::Acquire) && !windows_open(&self.marker) {
            unsafe {
                PostMessageW(self.hwnd, RECHECK, 0, 0);
            }
            return false;
        }
        // Without E the shell would see a bare Windows key on release,
        // opening Start over the restored window. Mark this one chord as
        // used with an unassigned, non-printing virtual key. If Windows
        // rejects the pair, pass the original shortcut through untouched.
        let mut mask = INPUT {
            r#type: INPUT_KEYBOARD,
            ..Default::default()
        };
        mask.Anonymous.ki.wVk = MENU_MASK;
        let mut release = mask;
        release.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
        if unsafe { SendInput(2, [mask, release].as_ptr(), size_of::<INPUT>() as i32) } != 2 {
            return false;
        }
        self.held = true;
        self.pending = true;
        self.held
    }
}

unsafe extern "system" fn shortcut(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && l != 0
        && unsafe { (*(l as *const KBDLLHOOKSTRUCT)).vkCode } == VK_E as u32
    {
        let press = matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if (press || matches!(w as u32, WM_KEYUP | WM_SYSKEYUP))
            && TARGET.with(|slot| {
                slot.try_borrow_mut()
                    .is_ok_and(|mut target| target.as_mut().is_some_and(|t| t.handle_e(press)))
            })
        {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

pub(super) struct Binding {
    thread: Option<JoinHandle<()>>,
    tid: u32,
    generation: usize,
    require_window: Arc<AtomicBool>,
}

impl Binding {
    pub(super) fn active(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
    pub(super) fn accepts(&self, id: usize) -> bool {
        self.generation == id && self.active()
    }
    pub(super) fn window_only(&self) -> bool {
        self.require_window.load(Ordering::Acquire)
    }
    pub(super) fn scope(&self, window_only: bool) {
        self.require_window.store(window_only, Ordering::Release);
    }
    pub(super) fn install(hwnd: HWND, marker: Vec<u16>, window_only: bool) -> Result<Self, usize> {
        let require_window = Arc::new(AtomicBool::new(window_only));
        let mode = require_window.clone();
        let target = hwnd as usize;
        let generation = getrandom::u64().map_err(|_| WIN_E_UNAVAILABLE)? as usize | 1;
        let (ready, rx) = mpsc::sync_channel(0);
        // No shell, file or UI work in the keyboard thread. Its queue stays
        // responsive while the tray opens a menu or a window is loading.
        let thread = thread::Builder::new()
            .name("fileskiff-win-e".into())
            .spawn(move || unsafe {
                let owner = CreateEventW(
                    null_mut(),
                    1,
                    0,
                    windows_sys::core::w!("Local\\FileSkiff.WinE.v1"),
                );
                if owner.is_null() {
                    return;
                }
                let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                let _owner = OwnedHandle::from_raw_handle(owner);
                if exists {
                    let _ = ready.send(Err(CONFLICT));
                    return;
                }
                let mut msg = MSG::default();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                if RegisterHotKey(null_mut(), 1, MOD_WIN, MENU_MASK as u32) == 0 {
                    let _ = ready.send(Err(CONFLICT));
                    return;
                }
                TARGET.with(|s| {
                    *s.borrow_mut() = Some(Target {
                        hwnd: target as HWND,
                        generation,
                        marker,
                        require_window: mode,
                        held: false,
                        pending: false,
                    })
                });
                let hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(shortcut),
                    GetModuleHandleW(null_mut()),
                    0,
                );
                if hook.is_null() {
                    return;
                }
                if ready.send(Ok(GetCurrentThreadId())).is_ok() {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        if msg.message == WM_HOTKEY && msg.wParam == 1 {
                            TARGET.with(|s| {
                                if let Some(t) = s.borrow_mut().as_mut()
                                    && std::mem::take(&mut t.pending)
                                {
                                    PostMessageW(t.hwnd, SUMMON, t.generation, 0);
                                }
                            });
                        } else {
                            DispatchMessageW(&msg);
                        }
                    }
                }
                UnhookWindowsHookEx(hook);
                UnregisterHotKey(null_mut(), 1);
                TARGET.with(|s| {
                    s.borrow_mut().take();
                });
            })
            .map_err(|_| WIN_E_UNAVAILABLE)?;
        let tid = rx
            .recv_timeout(Duration::from_millis(1350))
            .map_err(|_| WIN_E_UNAVAILABLE)??;
        Ok(Self {
            thread: Some(thread),
            tid,
            generation,
            require_window,
        })
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            if !thread.is_finished() {
                unsafe {
                    PostThreadMessageW(self.tid, WM_QUIT, 0, 0);
                }
            }
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_the_unmodified_windows_e_chord() {
        for mods in 0..32 {
            assert_eq!(
                exact(
                    mods & 1 != 0,
                    mods & 2 != 0,
                    mods & 4 != 0,
                    mods & 8 != 0,
                    mods & 16 != 0
                ),
                matches!(mods, 1..=3)
            );
        }
    }
    #[test]
    fn marker_lives_only_as_long_as_at_least_one_gui() {
        let name = wide(&format!(
            r"Local\FileSkiff.Test.WinE.{}",
            getrandom::u64().unwrap()
        ));
        assert!(!windows_open(&name));
        let first = join(&name).unwrap();
        let second = join(&name).unwrap();
        drop(first);
        assert!(windows_open(&name));
        drop(second);
        assert!(!windows_open(&name));
    }
}
