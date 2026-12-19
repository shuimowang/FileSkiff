//! A short-lived, window-local visibility lease. A handle cannot carry the
//! lease into a replacement HWND. Only the desktop child and its supervisor
//! can release their own lease and no registry or user data is involved.
use super::{Shell, assistant_class, class, owner};
use crate::user_registry::wide;
use std::{
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const LEASE: *const u16 = w!("FileSkiff.Desktop.Visible.1");

struct Gate(HANDLE);
impl Gate {
    fn take(id: u32) -> Option<Self> {
        let name = wide(&format!(r"Local\FileSkiff.SurfaceRestore.1.{id}"));
        let h = unsafe { CreateMutexW(null_mut(), 0, name.as_ptr()) };
        if h.is_null() {
            return None;
        }
        match unsafe { WaitForSingleObject(h, 30) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Self(h)),
            _ => {
                unsafe { CloseHandle(h) };
                None
            }
        }
    }
}
impl Drop for Gate {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

fn marked(h: HWND) -> usize {
    unsafe { GetPropW(h, LEASE) as usize }
}
fn visible(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE != 0 }
}

fn change(h: HWND, show: bool, deadline: Instant) -> bool {
    if !show && !visible(h) {
        return true;
    }
    let flags = SWP_NOACTIVATE
        | SWP_NOMOVE
        | SWP_NOSIZE
        | SWP_NOOWNERZORDER
        | SWP_NOZORDER
        | SWP_ASYNCWINDOWPOS
        | if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
    // Never activate Explorer or reorder sibling windows. A queued show
    // also balances a queued hide when an unresponsive target recovers.
    if unsafe { SetWindowPos(h, null_mut(), 0, 0, 0, 0, flags) } == 0 {
        return false;
    }
    while visible(h) != show && Instant::now() < deadline {
        if unsafe { IsWindow(h) } == 0 {
            return show;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    visible(h) == show
}

impl Shell {
    fn eligible(self, h: HWND, icons: Option<HWND>) -> bool {
        if h.is_null() || unsafe { GetParent(h) } != self.view || owner(self.view) != self.pid {
            return false;
        }
        if Some(h) == icons {
            return owner(h) == self.pid;
        }
        assistant_class(h)
    }

    fn visit(self, mut op: impl FnMut(HWND) -> bool) -> bool {
        let mut w = unsafe { GetWindow(self.view, GW_CHILD) };
        let list = self.icons();
        let mut ok = true;
        for _ in 0..512 {
            if w.is_null() {
                return ok;
            }
            let next = unsafe { GetWindow(w, GW_HWNDNEXT) };
            if self.eligible(w, list) {
                ok &= op(w);
            }
            w = next;
        }
        false
    }

    pub(super) fn suppress(self, id: u32) -> bool {
        let Some(_gate) = Gate::take(id) else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_millis(105);
        self.visit(|h| {
            // Never claim a window that the user or its owner had hidden.
            if unsafe { IsWindowVisible(h) } == 0 {
                return true;
            }
            let lease = marked(h);
            if lease != 0 && lease != id as usize {
                return false;
            }
            if lease == 0 && unsafe { SetPropW(h, LEASE, id as usize as HANDLE) } == 0 {
                return false;
            }
            marked(h) == id as usize && change(h, false, deadline)
        })
    }

    pub(super) fn release(self, id: u32) -> bool {
        let Some(_gate) = Gate::take(id) else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_millis(105);
        self.visit(|h| {
            if marked(h) != id as usize {
                return true;
            }
            if !change(h, true, deadline) {
                return false;
            }
            if marked(h) == id as usize {
                unsafe { RemovePropW(h, LEASE) };
            }
            marked(h) != id as usize
        })
    }
}

/// The supervising process passes the PID it actually launched. If Explorer
/// has replaced its window tree, the original child HWNDs no longer exist.
pub(crate) fn restore_for(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    Shell::for_restore().is_none_or(|shell| shell.release(pid))
}

/// Last resort after both the tray and renderer disappeared together.
/// process_exists() deliberately regards permission failures and PID reuse
/// as "still running". A missing marker or uncertain identity does nothing.
pub(crate) fn recover_abandoned() {
    if let Some(shell) = Shell::for_restore() {
        shell.recover();
    }
}

impl Shell {
    pub(super) fn recover(self) {
        let mut pids = Vec::new();
        self.visit(|h| {
            if let Ok(id) = u32::try_from(marked(h))
                && id != 0
                && !pids.contains(&id)
                && !crate::window_context::process_exists(id)
            {
                pids.push(id);
            }
            true
        });
        for id in pids {
            // release() reacquires the per-renderer gate and checks each
            // eligible direct child and its original property before acting.
            if !crate::window_context::process_exists(id) {
                let _ = self.release(id);
            }
        }
    }
}

/// A stalled WebView must not leave a transparent hit target above Explorer.
/// The supervisor supplies its own pending child PID; verify both parts of
/// the pair, the renderer image, and the Shell parent before hiding anything.
pub(crate) fn hide_input_for(pid: u32) {
    if pid == 0 || !crate::window_context::peer(pid) {
        return;
    }
    let Some(shell) = Shell::for_restore() else {
        return;
    };
    unsafe {
        let mut input = null_mut();
        for _ in 0..32 {
            input = FindWindowExW(shell.view, input, w!("FileSkiff.Canvas.1"), null_mut());
            if input.is_null() {
                return;
            }
            if owner(input) != pid
                || GetParent(input) != shell.view
                || GetWindowLongW(input, GWL_STYLE) as u32 & (WS_CHILD | WS_POPUP) != WS_CHILD
                || GetWindowLongW(input, GWL_EXSTYLE) as u32 & WS_EX_LAYERED == 0
            {
                continue;
            }
            let content = GetWindowLongPtrW(input, GWLP_USERDATA) as HWND;
            if owner(content) == pid
                && GetParent(content) == shell.view
                && class(content) == "Window Class"
                && owner(input) == pid
                && class(input) == "FileSkiff.Canvas.1"
            {
                ShowWindowAsync(input, SW_HIDE);
                return;
            }
        }
    }
}
