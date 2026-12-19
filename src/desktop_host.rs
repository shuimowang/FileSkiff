//! A desktop surface is born as a hidden child of Explorer's folder view.
//! Explorer and the wallpaper provider own their original surfaces.
//! We place a child above them and temporarily hide only visible icon views.
mod visibility;
pub(crate) use visibility::{hide_input_for, recover_abandoned, restore_for};

use crate::i18n::t;
use serde_json::{Value, json};
use std::{cell::Cell, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::Gdi::{
            ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        },
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

fn unavailable() -> String {
    t(
        "无法连接 Windows 桌面，请稍后重试。",
        "Cannot attach to the Windows desktop. Try again later.",
    )
    .to_owned()
}

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    if !window.is_null() {
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
    }
    pid
}

fn class(window: HWND) -> String {
    let mut buf = [0u16; 192];
    let count = unsafe { GetClassNameW(window, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..count as usize])
}

#[derive(Clone, Copy)]
struct Shell {
    view: HWND,
    pid: u32,
}

impl Shell {
    fn icons(self) -> Option<HWND> {
        let list = unsafe { FindWindowExW(self.view, null_mut(), w!("SysListView32"), null_mut()) };
        (owner(list) == self.pid && !list.is_null()).then_some(list)
    }

    fn in_container(parent: HWND, pid: u32, restoring: bool) -> Option<Self> {
        if owner(parent) != pid {
            return None;
        }
        let view = unsafe { FindWindowExW(parent, null_mut(), w!("SHELLDLL_DefView"), null_mut()) };
        if owner(view) != pid || (!restoring && unsafe { IsWindowVisible(view) } == 0) {
            return None;
        }
        let shell = Self { view, pid };
        if !restoring {
            shell.icons()?;
        }
        Some(shell)
    }

    fn discover() -> Option<Self> {
        Self::find(false)
    }
    fn for_restore() -> Option<Self> {
        Self::find(true)
    }
    fn find(restoring: bool) -> Option<Self> {
        let root = unsafe { GetShellWindow() };
        let pid = owner(root);
        if pid == 0 || !matches!(class(root).as_str(), "Progman" | "WorkerW") {
            return None;
        }
        if let Some(found) = Self::in_container(root, pid, restoring) {
            return Some(found);
        }
        // Depending on Windows version, WorkerW can be a child of Progman
        // or a separate top-level window of the same shell process.
        for container in [root, null_mut()] {
            let mut after = null_mut();
            for _ in 0..128 {
                after = unsafe { FindWindowExW(container, after, w!("WorkerW"), null_mut()) };
                if after.is_null() {
                    break;
                }
                if let Some(found) = Self::in_container(after, pid, restoring) {
                    return Some(found);
                }
            }
        }
        None
    }
}

pub(crate) fn parent() -> Result<isize, String> {
    Shell::discover()
        .map(|s| s.view as isize)
        .ok_or_else(unavailable)
}

fn assistant_class(hwnd: HWND) -> bool {
    class(hwnd).starts_with("HwndWrapper[KkjQuicker.Desktop;")
}
fn assistant_window(hwnd: HWND) -> bool {
    (unsafe { IsWindowVisible(hwnd) != 0 }) && assistant_class(hwnd)
}

#[cfg(test)]
pub(crate) fn assistant_running() -> bool {
    let Some(shell) = Shell::discover() else {
        return false;
    };
    let mut child = unsafe { GetWindow(shell.view, GW_CHILD) };
    for _ in 0..512 {
        if child.is_null() {
            break;
        }
        if assistant_window(child) {
            return true;
        }
        child = unsafe { GetWindow(child, GW_HWNDNEXT) };
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Bounds {
    fn rect(r: RECT) -> Self {
        Self {
            x: r.left,
            y: r.top,
            width: r.right.saturating_sub(r.left),
            height: r.bottom.saturating_sub(r.top),
        }
    }
    fn clip_to(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        (x < right && y < bottom).then_some(Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }
    fn client(window: HWND) -> Option<Self> {
        let mut r = RECT::default();
        let mut pt = POINT::default();
        if unsafe { GetClientRect(window, &mut r) } == 0
            || unsafe { ClientToScreen(window, &mut pt) } == 0
            || r.right <= 0
            || r.bottom <= 0
        {
            return None;
        }
        Some(Self {
            x: pt.x,
            y: pt.y,
            width: r.right,
            height: r.bottom,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Monitor {
    panel: Bounds,
    work: Bounds,
    primary: bool,
}

fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(h: HMONITOR, _: HDC, _: *mut RECT, context: LPARAM) -> i32 {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(h, &mut info) } != 0 {
            let items = unsafe { &mut *(context as *mut Vec<Monitor>) };
            let panel = Bounds::rect(info.rcMonitor);
            if let Some(work) = Bounds::rect(info.rcWork).clip_to(panel) {
                items.push(Monitor {
                    panel,
                    work,
                    primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
        }
        1
    }
    let mut result = Vec::<Monitor>::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(add),
            (&raw mut result) as LPARAM,
        );
    }
    result.sort_by_key(|m| (!m.primary, m.panel.x, m.panel.y));
    result
}

pub(crate) struct Host {
    window: HWND,
    shell: Shell,
    shown: Cell<bool>,
    leased: Cell<bool>,
}

impl Host {
    /// A WindowBuilder must use with_parent_window(parent()?) from birth.
    /// Never fall back to showing a detached fullscreen window.
    pub(crate) fn attach(hwnd: isize) -> Result<Self, String> {
        let shell = Shell::discover().ok_or_else(unavailable)?;
        Self::bind(hwnd as HWND, shell)
    }

    fn bind(window: HWND, shell: Shell) -> Result<Self, String> {
        let result = Self {
            window,
            shell,
            shown: Cell::new(false),
            leased: Cell::new(false),
        };
        if !result.child() || unsafe { IsWindowVisible(window) } != 0 {
            return Err(unavailable());
        }
        // Keep keyboard input enabled; SWP_NOACTIVATE only applies to the
        // placement itself. Normal clicks can then focus the WebView.
        let style = unsafe { GetWindowLongW(window, GWL_STYLE) } as u32;
        let ex = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
        let plain = (style | WS_CLIPSIBLINGS | WS_CLIPCHILDREN)
            & !(WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX);
        let flags = (ex | WS_EX_TOOLWINDOW)
            & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_NOACTIVATE);
        unsafe {
            SetWindowLongW(window, GWL_STYLE, plain as i32);
            SetWindowLongW(window, GWL_EXSTYLE, flags as i32);
        }
        result.layout(false, true)?;
        Ok(result)
    }

    fn child(&self) -> bool {
        let w = self.window;
        let shell = self.shell;
        unsafe {
            !w.is_null()
                && !shell.view.is_null()
                && shell.pid != 0
                && GetWindowThreadProcessId(w, null_mut()) == GetCurrentThreadId()
                && owner(w) == std::process::id()
                && owner(shell.view) == shell.pid
                && GetParent(w) == shell.view
                && GetWindowLongW(w, GWL_STYLE) as u32 & (WS_CHILD | WS_POPUP) == WS_CHILD
                && GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0
        }
    }

    fn valid(&self) -> bool {
        self.child()
            && owner(unsafe { GetShellWindow() }) == self.shell.pid
            && class(self.shell.view) == "SHELLDLL_DefView"
    }

    // Compare sibling order only inside the desktop view. No HWND_TOPMOST,
    // SetForegroundWindow or top-level z-order manipulation is involved.
    fn above(&self, icons: HWND) -> bool {
        let mut w = unsafe { GetWindow(self.shell.view, GW_CHILD) };
        for _ in 0..512 {
            if w == self.window {
                return true;
            }
            // A pre-existing desktop assistant can bring its own child back
            // to the front. Move only our layer, never the foreign sibling.
            if w.is_null() || w == icons || assistant_window(w) {
                return false;
            }
            w = unsafe { GetWindow(w, GW_HWNDNEXT) };
        }
        false
    }

    fn layout(&self, show: bool, first: bool) -> Result<Bounds, String> {
        let bounds = Bounds::client(self.shell.view).ok_or_else(unavailable)?;
        let icons = self.shell.icons().ok_or_else(unavailable)?;
        if !self.child() {
            return Err(unavailable());
        }
        let resize = first || Bounds::client(self.window) != Some(bounds);
        let restack = show && (!self.shown.get() || !self.above(icons));
        let reveal =
            show && unsafe { GetWindowLongW(self.window, GWL_STYLE) } as u32 & WS_VISIBLE == 0;
        if resize || restack || reveal {
            let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if first {
                flags |= SWP_FRAMECHANGED;
            }
            if !restack {
                flags |= SWP_NOZORDER;
            }
            if !resize {
                flags |= SWP_NOSIZE | SWP_NOMOVE;
            }
            if reveal {
                flags |= SWP_SHOWWINDOW;
            }
            if unsafe {
                SetWindowPos(
                    self.window,
                    HWND_TOP,
                    0,
                    0,
                    bounds.width,
                    bounds.height,
                    flags,
                )
            } == 0
                || !self.child()
                || (show && !self.above(icons))
            {
                return Err(unavailable());
            }
        }
        Ok(bounds)
    }

    pub(crate) fn show(&self) -> Result<(), String> {
        if !self.valid() {
            return Err(unavailable());
        }
        self.layout(true, false)?;
        self.shown.set(true);
        self.hide_icons()
    }

    fn hide_icons(&self) -> Result<(), String> {
        self.leased.set(true);
        if self.shell.suppress(std::process::id()) {
            return Ok(());
        }
        self.restore();
        Err(unavailable())
    }

    pub(crate) fn restore(&self) {
        self.shown.set(false);
        if self.leased.get() && self.shell.release(std::process::id()) {
            self.leased.set(false);
        }
    }

    pub(crate) fn refresh(&self) -> Result<Value, String> {
        let result = self.measure();
        if result.is_err() {
            self.restore();
        }
        result
    }

    fn measure(&self) -> Result<Value, String> {
        if !self.valid() {
            return Err(unavailable());
        }
        let bounds = self.layout(self.shown.get(), false)?;
        let screens = monitors();
        let mut result = Vec::new();
        for screen in &screens {
            let Some(panel) = screen.panel.clip_to(bounds) else {
                continue;
            };
            let Some(work) = screen.work.clip_to(panel) else {
                continue;
            };
            result.push(json!({
                "x":panel.x-bounds.x,"y":panel.y-bounds.y,
                "width":panel.width,"height":panel.height,"primary":screen.primary,
                "work":{"x":work.x-bounds.x,"y":work.y-bounds.y,"width":work.width,"height":work.height},
            }));
        }
        if result.is_empty() {
            return Err(unavailable());
        }
        if self.shown.get() {
            self.hide_icons()?;
        }
        Ok(json!({"width":bounds.width,"height":bounds.height,"monitors":result}))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(test)]
mod tests;
