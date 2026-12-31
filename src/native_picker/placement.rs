//! Fit FileSkiff to the caller's monitor. The resident owns the native
//! dialog's temporary visibility guard, independently of the GPUI process.
use crate::i18n::t;
use gpui::{Bounds, DisplayId, Pixels, Window, point, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
            MonitorFromWindow,
        },
    },
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{SetActiveWindow, SetFocus},
        WindowsAndMessaging::{
            GA_ROOT, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetCursorPos, GetForegroundWindow,
            GetWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_TOP, IsIconic,
            IsWindowVisible, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
            SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, WS_EX_TOPMOST,
            WindowFromPoint,
        },
    },
};

pub(super) fn recipient(app: Option<&str>) -> String {
    app.filter(|s| {
        !s.trim().is_empty()
            && !s.contains(['\\', '/', ':'])
            && !s.chars().any(|ch| {
                ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
    })
    .unwrap_or_else(|| t("原应用", "Original app"))
    .to_owned()
}

pub(super) fn hwnd(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(raw) => Some(raw.hwnd.get()),
        _ => None,
    }
}

pub(super) struct Target {
    host: isize,
    pub display: DisplayId,
    frame: RECT,
    scale: f32,
}

// Foreground input and stacking order are independent. In particular after
// detaching thread input the keyboard can be in FileSkiff while the native
// dialog still covers the picker. Raise only our own active, non-topmost
// window once. The resident also verifies the original is masked.
fn reveal_picker(child: HWND, host: HWND) -> bool {
    unsafe {
        if child.is_null()
            || host.is_null()
            || child == host
            || GetForegroundWindow() != child
            || GetWindowThreadProcessId(child, std::ptr::null_mut()) != GetCurrentThreadId()
            || IsWindowVisible(child) == 0
            || IsWindowVisible(host) == 0
            || GetWindowLongW(host, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0
            || SetWindowPos(
                child,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ) == 0
        {
            return false;
        }
        // The original dialog can sit on another monitor. It remains
        // masked by the lease; verify the actual picker centre for z-order.
        let mut picker = RECT::default();
        if GetWindowRect(child, &mut picker) == 0 {
            return false;
        }
        let point = POINT {
            x: picker.left.midpoint(picker.right),
            y: picker.top.midpoint(picker.bottom),
        };
        GetAncestor(WindowFromPoint(point), GA_ROOT) == child && GetForegroundWindow() == child
    }
}

// Work in physical coordinates until handing the initial bounds to GPUI.
// The original file dialog often remembers a stale position. Its bounds
// are never the anchor. Centre on the visible owner, or on the work area.
fn centered(work: RECT, owner: Option<RECT>, w: i32, h: i32) -> Option<RECT> {
    fn axis(lo: i32, hi: i32, a: i32, b: i32, size: i32) -> Option<(i32, i32)> {
        let room = hi.checked_sub(lo)?;
        if room <= 0 || size <= 0 {
            return None;
        }
        let n = size.min(room);
        let mid = if b.min(hi) > a.max(lo) {
            a.max(lo).midpoint(b.min(hi))
        } else {
            lo.midpoint(hi)
        };
        let start = mid.saturating_sub(n / 2).clamp(lo, hi - n);
        Some((start, start + n))
    }
    let anchor = owner.unwrap_or(work);
    let (left, right) = axis(work.left, work.right, anchor.left, anchor.right, w)?;
    let (top, bottom) = axis(work.top, work.bottom, anchor.top, anchor.bottom, h)?;
    Some(RECT {
        left,
        right,
        top,
        bottom,
    })
}

fn fit(owner: Option<RECT>, work: RECT, scale: f32) -> Option<RECT> {
    if !scale.is_finite()
        || scale <= 0.
        || work.right.checked_sub(work.left)? < (700. * scale).ceil() as i32
        || work.bottom.checked_sub(work.top)? < (474. * scale).ceil() as i32
    {
        return None;
    }
    centered(
        work,
        owner,
        (956. * scale).round() as i32,
        (650. * scale).round() as i32,
    )
}

pub(super) fn standalone(
    cx: &gpui::App,
    ideal: gpui::Size<Pixels>,
) -> (Option<DisplayId>, Bounds<Pixels>) {
    let mut pt = POINT::default();
    let display = unsafe {
        (GetCursorPos(&mut pt) != 0)
            .then(|| DisplayId::new(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) as u64))
    }
    .and_then(|id| cx.displays().into_iter().find(|d| d.id() == id))
    .or_else(|| cx.primary_display());
    if let Some(display) = display {
        let room = display.visible_bounds().size;
        let size = size(ideal.width.min(room.width), ideal.height.min(room.height));
        let origin = display.bounds().origin
            + point(
                (room.width - size.width) / 2.,
                (room.height - size.height) / 2.,
            );
        (Some(display.id()), Bounds::new(origin, size))
    } else {
        (None, Bounds::centered(None, ideal, cx))
    }
}

// Correct non-client margins and monitor scaling just once, while GPUI
// constructs the window. Never recenter a window moved by the user.
pub(super) fn center_new_window(window: &Window) {
    let Some(h) = hwnd(window) else { return };
    let h = h as HWND;
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut outer = RECT::default();
        if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info) == 0
            || GetWindowRect(h, &mut outer) == 0
        {
            return;
        }
        let Some(frame) = centered(
            info.rcWork,
            None,
            outer.right - outer.left,
            outer.bottom - outer.top,
        ) else {
            return;
        };
        if frame.left != outer.left
            || frame.top != outer.top
            || frame.right != outer.right
            || frame.bottom != outer.bottom
        {
            SetWindowPos(
                h,
                std::ptr::null_mut(),
                frame.left,
                frame.top,
                frame.right - frame.left,
                frame.bottom - frame.top,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
        }
    }
}

// SetWindowPos takes the complete Win32 rectangle. DWM excludes the
// invisible resize margins from the visible frame. Measure this particular
// picker, not a hard-coded border size or the host application's window style.
fn outer_rect(desired: RECT, outer: RECT, visible: RECT) -> Option<RECT> {
    let gaps = [
        visible.left - outer.left,
        visible.top - outer.top,
        outer.right - visible.right,
        outer.bottom - visible.bottom,
    ];
    if gaps.iter().all(|d| *d == 0) || gaps.iter().any(|d| !(0..=64).contains(d)) {
        return None;
    }
    Some(RECT {
        left: desired.left - gaps[0],
        top: desired.top - gaps[1],
        right: desired.right + gaps[2],
        bottom: desired.bottom + gaps[3],
    })
}

impl Target {
    // Preparing a hidden renderer needs only the host geometry. A full
    // marker check is still mandatory immediately before making it visible.
    pub fn for_worker(pair: &crate::background::Pairing) -> Option<Self> {
        if !pair.preparing() {
            return None;
        }
        Self::from_dialog(pair.origin.split_once(':')?.0.parse::<isize>().ok()? as HWND)
    }
    pub fn capture(pair: &crate::background::Pairing) -> Option<Self> {
        let host = pair.origin.split_once(':')?.0.parse::<isize>().ok()?;
        if host == 0 || !pair.verify() {
            return None;
        }
        let hwnd = host as HWND;
        Self::from_dialog(hwnd)
    }

    // Geometry only. This does not confer any right to present the
    // window; the real dialog's owner and bounds must still match later.
    pub(super) fn for_owner(owner: isize) -> Option<Self> {
        let hwnd = owner as HWND;
        unsafe {
            let front = GetForegroundWindow();
            if hwnd.is_null()
                || front.is_null()
                || (front != hwnd && GetWindow(front, GW_OWNER) != hwnd)
                || IsWindowVisible(hwnd) == 0
                || IsIconic(hwnd) != 0
                || windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(hwnd) != 0
            {
                return None;
            }
        }
        Self::geometry(hwnd, hwnd)
    }
    pub(super) fn owned_by(&self, owner: isize) -> bool {
        owner != 0 && unsafe { GetWindow(self.host as HWND, GW_OWNER) as isize == owner }
    }
    fn from_dialog(hwnd: HWND) -> Option<Self> {
        Self::geometry(hwnd, unsafe { GetWindow(hwnd, GW_OWNER) })
    }
    fn geometry(hwnd: HWND, owner: HWND) -> Option<Self> {
        let host = hwnd as isize;
        unsafe {
            // Respect windows that must remain above other applications.
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 {
                return None;
            }
            let mut rect = RECT::default();
            let has_owner = !owner.is_null()
                && IsWindowVisible(owner) != 0
                && IsIconic(owner) == 0
                && (DwmGetWindowAttribute(
                    owner,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut rect).cast(),
                    size_of::<RECT>() as u32,
                ) >= 0
                    || GetWindowRect(owner, &mut rect) != 0)
                && rect.right > rect.left
                && rect.bottom > rect.top;
            let mon = MonitorFromWindow(
                if has_owner { owner } else { hwnd },
                MONITOR_DEFAULTTONEAREST,
            );
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if mon.is_null() || GetMonitorInfoW(mon, &mut info) == 0 {
                return None;
            }
            let (mut x, mut y) = (0, 0);
            if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y) < 0 || x == 0 {
                return None;
            }
            let scale = x as f32 / 96.;
            Some(Self {
                host,
                display: DisplayId::new(mon as u64),
                frame: fit(has_owner.then_some(rect), info.rcWork, scale)?,
                scale,
            })
        }
    }

    pub fn bounds(&self) -> Bounds<Pixels> {
        let logical = |n: i32| px(n as f32 / self.scale);
        let r = self.frame;
        Bounds::new(
            point(logical(r.left), logical(r.top)),
            size(logical(r.right - r.left), logical(r.bottom - r.top)),
        )
    }

    #[cfg(test)]
    pub(crate) fn test_frame(hwnd: HWND) -> Option<[i32; 4]> {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        let former =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let frame = Self::from_dialog(hwnd);
        if !former.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(former);
            }
        }
        let r = frame?.frame;
        Some([r.left, r.top, r.right, r.bottom])
    }

    pub fn present(&self, child: isize, pair: &crate::background::Pairing) -> bool {
        self.position(child) && pair.verify() && self.reveal(child, pair)
    }
    pub(super) fn position(&self, child: isize) -> bool {
        let child = child as HWND;
        let host = self.host as HWND;
        let r = self.frame;
        unsafe {
            if child.is_null() || child == host || GetForegroundWindow() != host {
                return false;
            }
            // Only this short-lived picker opts out of the extra DWM
            // transition. Never modify animations on the native owner.
            let disabled: i32 = 1;
            let _ = windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                child,
                windows_sys::Win32::Graphics::Dwm::DWMWA_TRANSITIONS_FORCEDISABLED as u32,
                (&raw const disabled).cast(),
                size_of::<i32>() as u32,
            );
            // Windows may send WM_DPICHANGED during the initial monitor move.
            // Apply the physical bounds a second time only if Windows resized us.
            let mut located = false;
            for _ in 0..2 {
                // Pre-position our still hidden window in the normal band.
                // Otherwise the first visible frame can be behind the host.
                if SetWindowPos(
                    child,
                    HWND_TOP,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                ) == 0
                {
                    return false;
                }
                let mut actual = RECT::default();
                if GetWindowRect(child, &mut actual) != 0
                    && actual.left == r.left
                    && actual.top == r.top
                    && actual.right == r.right
                    && actual.bottom == r.bottom
                {
                    located = true;
                    break;
                }
            }
            located && GetForegroundWindow() == host
        }
    }

    pub(super) fn reveal(&self, child: isize, pair: &crate::background::Pairing) -> bool {
        let child = child as HWND;
        let host = self.host as HWND;
        let r = self.frame;
        unsafe {
            // Navigation/typing and a monitor or position change must all win
            // over the pending automatic opening. Never chase a moving dialog.
            if child.is_null()
                || GetWindowThreadProcessId(child, std::ptr::null_mut()) != GetCurrentThreadId()
                || !pair.still_current(self.host)
                || !Self::from_dialog(host).is_some_and(|now| {
                    now.host == self.host
                        && now.display == self.display
                        && now.frame.left == r.left
                        && now.frame.right == r.right
                        && now.frame.top == r.top
                        && now.frame.bottom == r.bottom
                })
                || GetForegroundWindow() != host
            {
                return false;
            }
            ShowWindow(child, SW_SHOW);
            if GetForegroundWindow() == host {
                SetForegroundWindow(child);
            }
            // A resident launched at sign-in may lack activation rights even
            // if the caller's file dialog is still foreground. Share focus only
            // for the single transition to our own HWND, then detach before
            // rendering or doing any IPC. Never target unrelated applications.
            if GetForegroundWindow() == host && pair.verify() {
                let ours = GetCurrentThreadId();
                let owner = GetWindowThreadProcessId(host, std::ptr::null_mut());
                if owner != 0
                    && owner != ours
                    && GetWindowThreadProcessId(child, std::ptr::null_mut()) == ours
                    && GetForegroundWindow() == host
                    && AttachThreadInput(ours, owner, 1) != 0
                {
                    if GetForegroundWindow() == host {
                        SetActiveWindow(child);
                        if GetForegroundWindow() == child {
                            SetFocus(child);
                        }
                    }
                    if AttachThreadInput(ours, owner, 0) == 0 {
                        return false;
                    }
                }
            }
            if GetForegroundWindow() != child || IsWindowVisible(child) == 0 {
                return false;
            }
            let (mut visible, mut outer) = (RECT::default(), RECT::default());
            if GetWindowRect(child, &mut outer) != 0
                && DwmGetWindowAttribute(
                    child,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut visible).cast(),
                    size_of::<RECT>() as u32,
                ) >= 0
                && let Some(o) = outer_rect(r, outer, visible)
                && SetWindowPos(
                    child,
                    std::ptr::null_mut(),
                    o.left,
                    o.top,
                    o.right - o.left,
                    o.bottom - o.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                ) == 0
            {
                return false;
            }
            reveal_picker(child, host) && pair.remember(child as isize, self.host)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_visible_frame_covers_the_host_at_125_percent() {
        let r = RECT {
            left: 59,
            top: 63,
            right: 1254,
            bottom: 948,
        };
        let visible = RECT {
            left: 67,
            top: 63,
            right: 1246,
            bottom: 940,
        };
        let out = outer_rect(r, r, visible).unwrap();
        assert_eq!(
            (out.left, out.top, out.right, out.bottom),
            (51, 63, 1262, 956)
        );
        assert!(outer_rect(r, r, r).is_none());
    }
    #[test]
    fn fit_centres_on_owner_or_work_area_and_respects_taskbar() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1020,
        };
        let small = RECT {
            left: -860,
            top: 405,
            right: -25,
            bottom: 1012,
        };
        let r = fit(Some(small), work, 1.25).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1195, 207, 0, 1020));
        let r = fit(None, work, 1.25).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1557, 104, -362, 917));
        let full = RECT {
            left: -1928,
            top: -8,
            right: 8,
            bottom: 1028,
        };
        let r = fit(Some(full), work, 1.5).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1677, 23, -243, 998));
        assert!(fit(Some(small), work, 3.).is_none());
    }
}
