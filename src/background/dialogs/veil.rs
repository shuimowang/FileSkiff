//! The native modal still belongs to the caller. Keep its controls and modal
//! loop alive for validation, but don't leave a second interactive surface
//! behind the picker. Never change a window already managed by a compositor.
use super::target::{Identity, Target, is_dialog};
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
    target: Identity,
    picker: u32,
    since: Instant,
    hidden_start: bool,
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
    // The resident holds a provisional guard until it has verified the
    // actual contents. Never use a provisional identity to send input.
    pub(super) fn begin(identity: Identity) -> Option<Self> {
        Self::mask(identity, std::process::id(), || {
            identity.exists() && super::target::foreground_dialog(identity.window())
        })
    }
    // The owner is still foreground while Chromium builds Save As. The
    // only action permitted here is masking a verified, hidden file dialog.
    // Losing either identity or encountering another foreground wins.
    pub(super) fn begin_hidden(identity: Identity, owner: Identity) -> Option<Self> {
        let h = identity.window();
        if unsafe { IsWindowVisible(h) != 0 } {
            return None;
        }
        Self::mask(identity, std::process::id(), || unsafe {
            let front = GetForegroundWindow();
            identity.exists()
                && owner.exists()
                && GetWindow(h, GW_OWNER) == owner.window()
                && windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(owner.window())
                    == 0
                && (front == h || (front == owner.window() && IsWindowVisible(h) == 0))
        })
    }
    pub(super) fn window(&self) -> HWND {
        self.target.window()
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since)
            >= if self.hidden_start {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(1200)
            }
    }

    // A slow Shell can build a hidden window for over a second. Charge
    // that time to construction, not to the display/launch deadline.
    pub(super) fn became_visible(&mut self) {
        if std::mem::take(&mut self.hidden_start) {
            self.since = Instant::now();
        }
    }

    pub(super) fn handoff(mut self, target: Target, picker: u32) -> Option<Self> {
        let h = self.window();
        if self.target != target.identity()
            || !target.active()
            || !self.valid()
            || unsafe { SetPropW(h, OWNER, picker as usize as HANDLE) == 0 }
        {
            return None;
        }
        self.picker = picker;
        self.since = Instant::now();
        self.valid().then_some(self)
    }

    pub(super) fn acquire(target: Target, picker: u32) -> Option<Self> {
        target.application()?;
        Self::mask(target.identity(), picker, || target.active())
    }

    fn mask(target: Identity, picker: u32, active: impl Fn() -> bool) -> Option<Self> {
        let h = target.window();
        if picker == 0 || !active() {
            return None;
        }
        unsafe {
            let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if !supported(h) || !active() || SetPropW(h, OWNER, picker as usize as HANDLE) == 0 {
                return None;
            }
            if !belongs_to(h, picker) || !active() || GetWindowLongW(h, GWL_EXSTYLE) as u32 != style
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
                hidden_start: IsWindowVisible(h) == 0,
            };
            if !belongs_to(h, picker)
                || !active()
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

pub(crate) fn waiting(h: HWND) -> bool {
    belongs_to(h, std::process::id()) && transparent(h) && unsafe { GetPropW(h, READY).is_null() }
}
pub(super) fn presented(h: HWND) -> bool {
    let pid = std::process::id();
    belongs_to(h, pid)
        && transparent(h)
        && unsafe { SetPropW(h, READY, pid as usize as HANDLE) != 0 }
}

pub(super) fn paired(h: HWND) -> bool {
    let pid = std::process::id();
    belongs_to(h, pid) && transparent(h) && unsafe { GetPropW(h, READY) as usize == pid as usize }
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
pub(crate) fn restore_on_disconnect(origin: Option<&str>) {
    if let Some(origin) = origin
        && let Some((handle, _)) = origin.split_once(':')
        && let Ok(raw) = handle.parse::<isize>()
    {
        restore(raw as HWND, std::process::id());
    }
}
