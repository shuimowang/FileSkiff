//! Quick Look is a separate process. Transfer foreground permission at
//! launch, but activate only the HWND that answers on this child's pipe.
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    process::{self, Child},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{SetActiveWindow, SetFocus},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Source {
    front: isize,
    pid: u32,
    surface: isize,
}

fn identity(h: HWND) -> (u32, u32) {
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
    (pid, tid)
}

fn queue(h: HWND) -> Option<GUITHREADINFO> {
    let (_, tid) = identity(h);
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    (tid != 0 && unsafe { GetGUIThreadInfo(tid, &mut info) != 0 }).then_some(info)
}

impl Source {
    // Capture at the key/click, before the request crosses the work queue.
    // The input canvas is a child of Explorer's desktop, so its foreground
    // root can belong to Explorer even though the key reached FileSkiff.
    pub(crate) fn capture(surface: isize) -> Self {
        let canvas = surface as HWND;
        let root = unsafe { GetAncestor(canvas, GA_ROOT) };
        let mut front = unsafe { GetForegroundWindow() };
        if front.is_null() && !canvas.is_null() {
            front = root;
        }
        let (pid, _) = identity(front);
        let own_canvas = !canvas.is_null() && identity(canvas).0 == process::id();
        let allowed = pid == process::id()
            || (own_canvas
                && (front == root
                    || queue(canvas)
                        .is_some_and(|info| info.hwndFocus == canvas && info.hwndActive == front)));
        Self {
            front: front as isize,
            pid: if allowed { pid } else { 0 },
            surface,
        }
    }

    fn current(self) -> bool {
        let expected = self.front as HWND;
        if self.pid == 0 || identity(expected).0 != self.pid {
            return false;
        }
        let now = unsafe { GetForegroundWindow() };
        if !now.is_null() {
            return now == expected;
        }
        // A private desktop has no global foreground. Require the actual
        // input canvas to retain focus in its own active host.
        let canvas = self.surface as HWND;
        !canvas.is_null()
            && queue(canvas).is_some_and(|i| i.hwndActive == expected && i.hwndFocus == canvas)
    }

    pub(super) fn grant(self, child: u32) {
        if self.current() {
            unsafe {
                AllowSetForegroundWindow(child);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Preview {
    handle: isize,
    pid: u32,
    surface: isize,
}

// One desktop scene per process, one live preview per scene. Never hold
// this lock across any window call, pipe I/O or child wait.
static DESKTOP: Mutex<Option<Preview>> = Mutex::new(None);

impl Preview {
    fn live(self) -> bool {
        self.pid != 0 && crate::window_context::window_pid(self.handle) == Ok(self.pid)
    }

    // A thread can keep its own active/focused HWND while another thread's
    // window covers it. Without a global foreground, check actual Z order.
    fn above_source(self) -> bool {
        let root = unsafe { GetAncestor(self.surface as HWND, GA_ROOT) };
        if root.is_null() {
            return false;
        }
        let mut h = self.handle as HWND;
        for _ in 0..128 {
            h = unsafe { GetWindow(h, GW_HWNDPREV) };
            if h.is_null() || h == root {
                return h.is_null();
            }
        }
        false
    }

    fn active(self) -> bool {
        let h = self.handle as HWND;
        let front = unsafe { GetForegroundWindow() };
        (unsafe { IsIconic(h) == 0 && IsWindowVisible(h) != 0 })
            && (front == h
                || (front.is_null()
                    && self.above_source()
                    && queue(h).is_some_and(|i| i.hwndActive == h && !i.hwndFocus.is_null())))
    }

    fn raise(self, source: Source) {
        if !self.live() || self.active() || !source.current() {
            return;
        }
        let h = self.handle as HWND;
        unsafe {
            if IsIconic(h) != 0 {
                ShowWindowAsync(h, SW_RESTORE);
                // Restoring on the child thread may itself change stacking.
                // The next attempt positions the restored, normal window.
                return;
            }
            if !source.current() || !self.live() {
                return;
            }
            // Windows can leave HWND_TOP behind the input window when
            // activation is still pending. If it covered this preview, use
            // the slot immediately above it in the normal (non-topmost) band.
            let insert_after = if self.surface != 0 && !self.above_source() {
                let prev = GetWindow(source.front as HWND, GW_HWNDPREV);
                if !prev.is_null()
                    && prev != h
                    && GetWindowLongW(prev, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0
                {
                    prev
                } else {
                    HWND_TOP
                }
            } else {
                HWND_TOP
            };
            SetWindowPos(
                h,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_ASYNCWINDOWPOS | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            if source.current() {
                SetForegroundWindow(h);
            }
            if self.pid == process::id() && (GetForegroundWindow() == h || source.current()) {
                SetActiveWindow(h);
                SetFocus(h);
            }
        }
    }

    fn finish(self, source: Source) {
        // A foreground change can complete asynchronously. Only retry while
        // our exact source is still active, never after a user switches away.
        let start = Instant::now();
        for delay in [0, 60, 160] {
            while start.elapsed() < Duration::from_millis(delay) {
                if !self.live() || self.active() || !source.current() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if !self.live() || self.active() || !source.current() {
                return;
            }
            self.raise(source);
        }
        if self.live() && !self.active() && source.current() {
            let info = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd: self.handle as HWND,
                dwFlags: FLASHW_TRAY,
                uCount: 2,
                dwTimeout: 0,
            };
            unsafe {
                FlashWindowEx(&info);
            }
        }
    }
}

pub(crate) fn ready(handle: isize, source: Source) {
    let view = Preview {
        handle,
        pid: process::id(),
        surface: source.surface,
    };
    let allowed = source.current();
    if allowed {
        view.raise(source);
    }
    let mut reply = [0; 9];
    reply[..8].copy_from_slice(&(handle as i64).to_le_bytes());
    reply[8] = u8::from(allowed && !view.active());
    let mut pipe = std::io::stdout().lock();
    let _ = pipe.write_all(&reply).and_then(|_| pipe.flush());
}

pub(super) struct Registration(Preview);

pub(super) fn receive(child: &mut Child, source: Source) -> Option<Registration> {
    let mut reply = [0u8; 9];
    child.stdout.take()?.read_exact(&mut reply).ok()?;
    let view = Preview {
        handle: i64::from_le_bytes(reply[..8].try_into().ok()?) as isize,
        pid: child.id(),
        surface: source.surface,
    };
    if !view.live() {
        return None;
    }
    if source.surface != 0 {
        *DESKTOP.lock().ok()? = Some(view);
    }
    if reply[8] == 1 {
        view.finish(source);
    }
    Some(Registration(view))
}

impl Drop for Registration {
    fn drop(&mut self) {
        if self.0.surface != 0
            && let Ok(mut slot) = DESKTOP.lock()
            && *slot == Some(self.0)
        {
            *slot = None;
        }
    }
}

pub(crate) fn recall(source: Source) {
    let Some(view) = DESKTOP.lock().ok().and_then(|slot| *slot) else {
        return;
    };
    if source.surface == 0 || view.surface != source.surface || !source.current() || !view.live() {
        return;
    }
    source.grant(view.pid);
    let _ = std::thread::Builder::new()
        .name("peek-restore".into())
        .spawn(move || view.finish(source));
}
