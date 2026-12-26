//! Position only the FileSkiff window. If the picker dies at any point, the
//! caller's original dialog remains visible and able to receive input.
use crate::i18n::t;
use gpui::{Bounds, DisplayId, Pixels, Window, point, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    },
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{SetActiveWindow, SetFocus},
        WindowsAndMessaging::{
            GA_ROOT, GWL_EXSTYLE, GetAncestor, GetForegroundWindow, GetWindowLongW, GetWindowRect,
            GetWindowThreadProcessId, HWND_TOP, IsWindowVisible, SW_SHOW, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
            SetWindowPos, ShowWindow, WS_EX_TOPMOST, WindowFromPoint,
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
// window once. The original stays untouched and remains the fallback.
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
        let mut common = RECT::default();
        let (mut picker, mut original) = (RECT::default(), RECT::default());
        if GetWindowRect(host, &mut original) == 0
            || GetWindowRect(child, &mut picker) == 0
            || windows_sys::Win32::Graphics::Gdi::IntersectRect(&mut common, &picker, &original)
                == 0
        {
            return false;
        }
        let point = POINT {
            x: common.left.midpoint(common.right),
            y: common.top.midpoint(common.bottom),
        };
        GetAncestor(WindowFromPoint(point), GA_ROOT) != host && GetForegroundWindow() == child
    }
}

// Work in physical coordinates until handing the initial bounds to GPUI.
// A small dialog grows about its centre, a maximized one fills the work area.
fn fit(host: RECT, work: RECT, scale: f32) -> Option<RECT> {
    let axis = |a: i32, b: i32, lo: i32, hi: i32, ideal: f32, min: f32| {
        let room = hi.checked_sub(lo)?;
        let span = b.checked_sub(a)?;
        if span <= 0 || room < (min * scale).ceil() as i32 {
            return None;
        }
        let n = span.max((ideal * scale).round() as i32).min(room);
        let begin = a.saturating_sub((n - span).max(0) / 2).clamp(lo, hi - n);
        Some((begin, begin + n))
    };
    let (left, right) = axis(host.left, host.right, work.left, work.right, 956., 700.)?;
    let (top, bottom) = axis(host.top, host.bottom, work.top, work.bottom, 650., 474.)?;
    Some(RECT {
        left,
        right,
        top,
        bottom,
    })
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
    pub fn capture() -> Option<Self> {
        let host = std::env::var("FILESKIFF_DIALOG_ORIGIN")
            .ok()?
            .split_once(':')?
            .0
            .parse::<isize>()
            .ok()?;
        if host == 0 || !crate::background::can_present_picker() {
            return None;
        }
        let hwnd = host as HWND;
        unsafe {
            // Respect windows that must remain above other applications.
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 {
                return None;
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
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
            let mut rect = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&raw mut rect).cast(),
                size_of::<RECT>() as u32,
            ) < 0
                && GetWindowRect(hwnd, &mut rect) == 0
            {
                return None;
            }
            Some(Self {
                host,
                display: DisplayId::new(mon as u64),
                frame: fit(rect, info.rcWork, scale)?,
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

    pub fn present(&self, child: isize) -> bool {
        let child = child as HWND;
        let host = self.host as HWND;
        let r = self.frame;
        unsafe {
            if child.is_null() || child == host || GetForegroundWindow() != host {
                return false;
            }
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
            // Navigation/typing and a monitor or position change must all win
            // over the pending automatic opening. Never chase a moving dialog.
            if !located
                || !Self::capture().is_some_and(|now| {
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
            if GetForegroundWindow() == host && crate::background::can_present_picker() {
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
            reveal_picker(child, host)
                && crate::background::remember_picker_pair(child as isize, self.host)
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
    fn fit_covers_dialog_on_offset_monitor_and_respects_taskbar() {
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
        let r = fit(small, work, 1.25).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1195, 207, 0, 1020));
        let full = RECT {
            left: -1928,
            top: -8,
            right: 8,
            bottom: 1028,
        };
        let r = fit(full, work, 1.5).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1920, 0, 0, 1020));
        assert!(fit(small, work, 3.).is_none());
    }
}
