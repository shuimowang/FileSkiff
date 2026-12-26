//! Present only the window that accepted this foreground request.
//! The UI owner restores synchronously outside the active GPUI update. The
//! invoking process checks the eventual HWND after the shell menu goes away.
use super::windows::Window;
use crate::window_context;
use serde_json::Value;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetClassNameW, GetForegroundWindow, GetShellWindow,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SW_MAXIMIZE, SW_RESTORE,
        SW_SHOW, SetForegroundWindow, ShowWindow,
    },
};

fn desktop_surface(h: HWND) -> bool {
    if h.is_null() {
        return false;
    }
    let mut class = [0u16; 64];
    unsafe {
        let shell = GetShellWindow();
        if shell.is_null() {
            return false;
        }
        if h == shell {
            return true;
        }
        let mut owner = 0;
        let mut current = 0;
        GetWindowThreadProcessId(shell, &mut owner);
        GetWindowThreadProcessId(h, &mut current);
        if owner == 0 || owner != current {
            return false;
        }
        let len = GetClassNameW(h, class.as_mut_ptr(), class.len() as i32);
        len > 0
            && matches!(
                String::from_utf16_lossy(&class[..len as usize]).as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            )
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Origin {
    window: isize,
    desktop: bool,
}

fn may_activate(same: bool, from_desktop: bool, now_desktop: bool, activated: bool) -> bool {
    // Never pull focus back from an unrelated application, or from a user who
    // switched away after our window was first observed in the foreground.
    !activated && (same || (from_desktop && now_desktop))
}

impl Origin {
    pub(crate) fn capture() -> Self {
        let h = unsafe { GetForegroundWindow() };
        Self {
            window: h as isize,
            desktop: desktop_surface(h),
        }
    }

    // Run via GPUI's foreground executor, not while Workspace is borrowed.
    // Restoring a minimized HWND can synchronously deliver size/focus events.
    pub(crate) fn show_owned(self, hwnd: isize, maximize: bool) {
        let h = hwnd as HWND;
        if window_context::window_pid(hwnd) != Ok(std::process::id()) {
            return;
        }
        unsafe {
            let current = GetForegroundWindow();
            if !current.is_null()
                && current != h
                && !may_activate(
                    current as isize == self.window,
                    self.desktop,
                    desktop_surface(current),
                    false,
                )
            {
                return;
            }
            if maximize && (IsZoomed(h) == 0 || IsIconic(h) != 0) {
                ShowWindow(h, SW_MAXIMIZE);
            } else if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            } else if IsWindowVisible(h) == 0 {
                ShowWindow(h, SW_SHOW);
            }
            if IsIconic(h) == 0 && IsWindowVisible(h) != 0 && GetForegroundWindow() != h {
                SetForegroundWindow(h);
            }
        }
    }

    // The caller started by Explorer can still have foreground permission
    // when a second-hop GPUI process cannot activate itself. Confirm the
    // live recipient instead of trusting the one frame captured in the reply.
    pub(super) fn finish(self, reply: &Value, roots: &[String], deadline: Instant) {
        if reply["ok"] != true || reply["ready"] != true {
            return;
        }
        let Some(hwnd) = reply["hwnd"].as_str().and_then(|h| h.parse::<isize>().ok()) else {
            return;
        };
        let Ok(target) = Window::inspect(hwnd) else {
            return;
        };
        if reply["pid"] != target.pid || !target.matches(roots) {
            return;
        }
        let h = hwnd as HWND;
        let stop = deadline.min(Instant::now() + Duration::from_millis(350));
        let mut attempted = None::<Instant>;
        let mut visible_since = None::<Instant>;
        while target.alive() {
            let now = Instant::now();
            let current = unsafe { GetForegroundWindow() };
            let shown = unsafe { IsWindowVisible(h) != 0 && IsIconic(h) == 0 };
            if shown && current == h {
                if now.duration_since(*visible_since.get_or_insert(now))
                    >= Duration::from_millis(32)
                    || now >= stop
                {
                    return;
                }
            } else if !current.is_null()
                && current != h
                && !may_activate(
                    current as isize == self.window,
                    self.desktop,
                    desktop_surface(current),
                    visible_since.is_some(),
                )
            {
                break;
            } else if shown
                && attempted
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(85))
            {
                unsafe {
                    SetForegroundWindow(h);
                }
                attempted = Some(now);
            }
            if now >= stop {
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        if target.alive() && unsafe { GetForegroundWindow() != h } {
            let blink = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd: h,
                dwFlags: FLASHW_TRAY,
                uCount: 3,
                dwTimeout: 0,
            };
            unsafe {
                FlashWindowEx(&blink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_origin_or_its_desktop_menu_can_hand_off_focus() {
        assert!(may_activate(true, false, false, false));
        assert!(may_activate(false, true, true, false));
        assert!(!may_activate(false, false, true, false));
        assert!(!may_activate(false, true, false, false));
        assert!(!may_activate(true, true, true, true));
    }
}
