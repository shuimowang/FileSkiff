//! The native modal still belongs to the caller. Keep its controls and modal
//! loop alive for validation, but don't leave a second interactive surface
//! behind the picker. Never change a window already managed by a compositor.
use super::target::{Target, is_dialog};
use std::time::{Duration, Instant};
use windows_sys::{
    Win32::{
        Foundation::{HANDLE, HWND},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const OWNER: *const u16 = w!("FileSkiff.Picker.Owner.1");
const READY: *const u16 = w!("FileSkiff.Picker.Ready.1");
const STYLES: u32 = WS_EX_LAYERED | WS_EX_TRANSPARENT;

pub(super) struct Guard {
    target: Target,
    picker: u32,
    since: Instant,
}

fn belongs_to(h: HWND, pid: u32) -> bool {
    pid != 0 && unsafe { GetPropW(h, OWNER) as usize == pid as usize }
}

fn transparent(h: HWND) -> bool {
    let mut alpha = 255;
    let mut flags = 0;
    unsafe {
        GetWindowLongW(h, GWL_EXSTYLE) as u32 & STYLES == STYLES
            && GetLayeredWindowAttributes(h, std::ptr::null_mut(), &mut alpha, &mut flags) != 0
            && flags == LWA_ALPHA
            && alpha == 0
    }
}

pub(super) fn supported(h: HWND) -> bool {
    unsafe {
        GetWindowLongW(h, GWL_EXSTYLE) as u32 & (STYLES | WS_EX_TOPMOST) == 0
            && GetPropW(h, OWNER).is_null()
            && GetPropW(h, READY).is_null()
    }
}

impl Guard {
    pub(super) fn acquire(target: Target, picker: u32) -> Option<Self> {
        let h = target.window();
        if picker == 0 || !target.active() || target.application().is_none() {
            return None;
        }
        unsafe {
            let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if !supported(h)
                || !target.active()
                || SetPropW(h, OWNER, picker as usize as HANDLE) == 0
            {
                return None;
            }
            if !belongs_to(h, picker)
                || !target.active()
                || GetWindowLongW(h, GWL_EXSTYLE) as u32 != style
            {
                if belongs_to(h, picker) {
                    RemovePropW(h, OWNER);
                }
                return None;
            }
            SetWindowLongW(h, GWL_EXSTYLE, (style | STYLES) as i32);
            let guard = Self {
                target,
                picker,
                since: Instant::now(),
            };
            if !belongs_to(h, picker)
                || !target.active()
                || SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA) == 0
                || !transparent(h)
            {
                return None;
            }
            Some(guard)
        }
    }

    // A stalled picker must not strand the caller during startup. Once shown,
    // the user can browse, minimize or switch applications for as long as needed.
    pub(super) fn valid(&self) -> bool {
        let h = self.target.window();
        belongs_to(h, self.picker)
            && transparent(h)
            && (self.since.elapsed() < Duration::from_secs(5)
                || unsafe { GetPropW(h, READY) as usize == self.picker as usize })
    }
}

pub(super) fn presented(h: HWND) -> bool {
    let pid = std::process::id();
    belongs_to(h, pid)
        && transparent(h)
        && unsafe { SetPropW(h, READY, pid as usize as HANDLE) != 0 }
}

fn restore(h: HWND, pid: u32) {
    if !belongs_to(h, pid) || !is_dialog(h) {
        return;
    }
    unsafe {
        // Clear only bits which were absent before our handoff. Restore alpha
        // first so even a failed style change cannot leave an invisible dialog.
        for _ in 0..2 {
            let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if style & STYLES == 0 || !belongs_to(h, pid) {
                break;
            }
            if style & WS_EX_LAYERED != 0 {
                SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
            }
            if belongs_to(h, pid) {
                let current = GetWindowLongW(h, GWL_EXSTYLE) as u32;
                SetWindowLongW(h, GWL_EXSTYLE, (current & !STYLES) as i32);
            }
        }
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & STYLES != 0 {
            // Keep ownership so the lifetime-pipe fallback can retry.
            return;
        }
        if GetPropW(h, READY) as usize == pid as usize {
            RemovePropW(h, READY);
        }
        if belongs_to(h, pid) {
            RemovePropW(h, OWNER);
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // The property dies with the HWND. A recycled handle is not ours.
        if self.target.exists() {
            restore(self.target.window(), self.picker);
        }
    }
}

// The child also has a lifetime pipe. If the supervisor terminates without
// running Drop, release only the dialog tagged with this child's process ID.
#[cfg(not(test))]
pub(crate) fn restore_on_disconnect() {
    if let Ok(origin) = std::env::var("FILESKIFF_DIALOG_ORIGIN")
        && let Some((handle, _)) = origin.split_once(':')
        && let Ok(raw) = handle.parse::<isize>()
    {
        restore(raw as HWND, std::process::id());
    }
}
