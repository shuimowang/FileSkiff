//! A zero-alpha gap in a layered window gives Windows the real pointer
//! target. No messages are sent to the wallpaper or to Explorer. The only
//! gestures reflected back to our UI start on verified, empty shell pixels.
use super::*;
use std::{
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::Win32::{
    System::Threading::GetCurrentThreadId,
    UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
};

pub(super) const GESTURE: u32 = WM_APP + 386;
const ENABLED: *const u16 = w!("FileSkiff.Desktop.Interactive.1");
const CLICK: usize = 1;
const DOUBLE: usize = 2;
const MENU: usize = 3;
const START: usize = 4;
const MOVE: usize = 5;
const END: usize = 6;
const CANCEL: usize = 7;

pub(super) fn active(h: HWND) -> bool {
    unsafe { GetPropW(h, ENABLED) as usize == 1 }
}
fn provider() -> bool {
    // Detect the desktop provider, never read wallpaper content or settings.
    unsafe { !FindWindowW(w!("WPETrayWindow"), null()).is_null() }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Point(i32, i32);
impl Point {
    fn packed(self) -> isize {
        (self.0 as u16 as isize) | ((self.1 as u16 as isize) << 16)
    }
    fn near(self, other: Self, x: u32, y: u32) -> bool {
        self.0.abs_diff(other.0) <= x && self.1.abs_diff(other.1) <= y
    }
}

#[derive(Default)]
struct Clicks {
    last: Option<(u32, Point)>,
}
impl Clicks {
    fn click(&mut self, point: Point, at: u32, limit: u32, x: u32, y: u32) -> usize {
        if let Some((when, prior)) = self.last.take()
            && at.wrapping_sub(when) <= limit
            && point.near(prior, x, y)
        {
            return DOUBLE;
        }
        self.last = Some((at, point));
        CLICK
    }
}

struct Press {
    point: Point,
    flags: usize,
    dragging: bool,
    moved: u32,
}
struct Router {
    input: HWND,
    view: HWND,
    container: HWND,
    shell: HWND,
    pid: u32,
    left: Option<Press>,
    right: bool,
    clicks: Clicks,
}

fn pid(h: HWND) -> u32 {
    let mut id = 0;
    if !h.is_null() {
        unsafe {
            GetWindowThreadProcessId(h, &mut id);
        }
    }
    id
}

impl Router {
    fn connect(input: HWND) -> Option<Self> {
        unsafe {
            let view = GetParent(input);
            let container = GetParent(view);
            let shell = GetShellWindow();
            let id = pid(shell);
            if id == 0
                || pid(view) != id
                || pid(container) != id
                || pid(input) != std::process::id()
                || FindWindowExW(container, null_mut(), w!("SHELLDLL_DefView"), null()) != view
            {
                return None;
            }
            Some(Self {
                input,
                view,
                container,
                shell,
                pid: id,
                left: None,
                right: false,
                clicks: Clicks::default(),
            })
        }
    }

    // No titles, content, or input from unrelated applications. A popup,
    // another app or a taskbar covering the desktop wins the hit test.
    fn blank(&self, screen: POINT, allow_canvas: bool) -> Option<Point> {
        unsafe {
            let h = WindowFromPoint(screen);
            if h.is_null()
                || !(h == self.view
                    || h == self.container
                    || h == self.shell
                    || (allow_canvas && h == self.input))
            {
                return None;
            }
            if GetShellWindow() != self.shell
                || GetParent(self.input) != self.view
                || pid(self.view) != self.pid
                || pid(self.input) != std::process::id()
                || IsWindowVisible(self.input) == 0
                || !active(self.input)
            {
                return None;
            }
            let mut p = screen;
            let mut client = RECT::default();
            if ScreenToClient(self.input, &mut p) == 0
                || GetClientRect(self.input, &mut client) == 0
                || p.x < 0
                || p.y < 0
                || p.x >= client.right
                || p.y >= client.bottom
            {
                return None;
            }
            Some(Point(p.x, p.y))
        }
    }
    fn post(&self, action: usize, where_: Point, flags: usize) -> bool {
        unsafe { PostMessageW(self.input, GESTURE, action | (flags << 16), where_.packed()) != 0 }
    }
    fn cancel(&self) {
        self.post(CANCEL, Point(0, 0), 0);
    }
    fn dispatch(&mut self, m: u32, pt: POINT, time: u32) -> bool {
        if m == WM_MOUSEMOVE && self.left.is_none() {
            return false;
        }
        let primary = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0;
        let (down, up, other, menu) = if primary {
            (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP)
        } else {
            (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_LBUTTONDOWN, WM_LBUTTONUP)
        };
        if m == down || m == other {
            self.right = false;
            self.left = None;
            let Some(point) = self.blank(pt, false) else {
                self.clicks.last = None;
                return false;
            };
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(0, &mut gui) } != 0
                && (!gui.hwndMenuOwner.is_null() || !gui.hwndCapture.is_null())
            {
                self.clicks.last = None;
                return false;
            }
            if m == other {
                self.clicks.last = None;
                self.right = true;
                return true;
            }
            let held = |key: u16| unsafe { GetAsyncKeyState(key as i32) < 0 };
            let flags = usize::from(held(VK_CONTROL)) * CTRL | usize::from(held(VK_SHIFT)) * SHIFT;
            self.left = Some(Press {
                point,
                flags,
                dragging: false,
                moved: time,
            });
            return false;
        }
        if m == menu && std::mem::take(&mut self.right) {
            return self.blank(pt, false).is_some_and(|p| self.post(MENU, p, 0));
        }
        if m != WM_MOUSEMOVE && m != up {
            return false;
        }
        let Some(mut press) = self.left.take() else {
            return false;
        };
        if m == WM_MOUSEMOVE && time.wrapping_sub(press.moved) < 8 {
            self.left = Some(press);
            return false;
        }
        let Some(point) = self.blank(pt, true) else {
            if press.dragging {
                self.cancel();
            }
            self.clicks.last = None;
            return false;
        };
        if !press.dragging && !point.near(press.point, 4, 4) {
            self.clicks.last = None;
            if !self.post(START, press.point, press.flags) {
                return false;
            }
            press.dragging = true;
        }
        if press.dragging {
            self.post(MOVE, point, press.flags | LEFT);
            press.moved = time;
        }
        if m == up {
            if press.dragging {
                self.post(END, point, press.flags);
            } else if self.blank(pt, false).is_some() {
                let what = unsafe {
                    self.clicks.click(
                        point,
                        time,
                        GetDoubleClickTime(),
                        GetSystemMetrics(SM_CXDOUBLECLK).max(2) as u32 / 2,
                        GetSystemMetrics(SM_CYDOUBLECLK).max(2) as u32 / 2,
                    )
                };
                self.post(what, point, press.flags);
            }
        } else {
            self.left = Some(press)
        }
        // Never synthesize, consume or replay the primary click. It goes
        // through the normal Windows pipeline, including wallpaper input.
        false
    }
}

thread_local! {static ROUTER:RefCell<Option<Router>>=const{RefCell::new(None)};}
unsafe extern "system" fn mouse(code: i32, key: WPARAM, detail: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && detail != 0
        && matches!(
            key as u32,
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
        )
    {
        let event = unsafe { &*(detail as *const MSLLHOOKSTRUCT) };
        if ROUTER.with(|r| {
            r.try_borrow_mut()
                .ok()
                .and_then(|mut b| {
                    b.as_mut()
                        .map(|s| s.dispatch(key as u32, event.pt, event.time))
                })
                .unwrap_or(false)
        }) {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, key, detail) }
}

struct Listener {
    tid: u32,
    thread: JoinHandle<()>,
}
impl Listener {
    fn start(input: HWND) -> Option<Self> {
        let hwnd = input as isize;
        let (tx, rx) = mpsc::sync_channel(0);
        // A dedicated message pump. There is no keyboard hook, timer,
        // synchronous cross-process SendMessage or logging in this path.
        let thread = thread::Builder::new()
            .name("desktop-gestures".into())
            .spawn(move || unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let Some(router) = Router::connect(hwnd as HWND) else {
                    return;
                };
                let mut msg = MSG::default();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                ROUTER.with(|r| r.replace(Some(router)));
                let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), GetModuleHandleW(null()), 0);
                if hook.is_null() {
                    return;
                }
                if tx.send(GetCurrentThreadId()).is_ok() {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                UnhookWindowsHookEx(hook);
                ROUTER.with(|r| r.take());
            })
            .ok()?;
        let tid = rx.recv_timeout(Duration::from_millis(250)).ok()?;
        Some(Self { tid, thread })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if !self.thread.is_finished() {
            unsafe {
                PostThreadMessageW(self.tid, WM_QUIT, 0, 0);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Binding {
    listener: Option<Listener>,
    failed: bool,
}
impl Binding {
    pub(crate) fn apply(
        &mut self,
        canvas: &Canvas,
        enabled: bool,
        sandbox: bool,
    ) -> Result<(), String> {
        let input = canvas.input;
        // The detached test desktop only exercises the hit map. Never
        // install a global listener from a test profile.
        let wanted = enabled && (sandbox || provider());
        if !wanted {
            self.failed = false;
        }
        if self
            .listener
            .as_ref()
            .is_some_and(|l| l.thread.is_finished())
        {
            self.listener = None;
            self.failed = true;
        }
        if wanted && !sandbox && self.listener.is_none() && !self.failed {
            self.listener = Listener::start(input);
            self.failed = self.listener.is_none();
        }
        let passthrough = wanted && (sandbox || self.listener.is_some());
        if active(input) != passthrough {
            unsafe {
                if passthrough {
                    if SetPropW(input, ENABLED, 1usize as _) == 0 {
                        self.listener = None;
                        self.failed = true;
                        return Ok(());
                    }
                } else {
                    RemovePropW(input, ENABLED);
                }
            }
            let mut drawing = canvas.drawing.try_borrow_mut().map_err(|_| unavailable())?;
            let Drawing { buffer, frame } = &mut *drawing;
            if let Some(buf) = buffer.as_mut() {
                buf.present(input, frame, None)?;
            }
        }
        if !wanted {
            self.listener = None;
        }
        Ok(())
    }
}

pub(super) fn handle(h: HWND, gesture: WPARAM, point: LPARAM) {
    if !active(h) || is_popup(h) {
        return;
    }
    let flags = ((gesture >> 16) & (CTRL | SHIFT | LEFT)) | FROM_BLANK;
    // Keep keyboard operations (including paste) available after clicking
    // the desktop. Never activate a desktop that has lost the foreground.
    if matches!(gesture & 0xffff, CLICK | START)
        && unsafe {
            let front = GetForegroundWindow();
            !front.is_null() && front == GetAncestor(h, GA_ROOT)
        }
    {
        unsafe {
            SetFocus(h);
        }
    }
    match gesture & 0xffff {
        CLICK => {
            forward(h, WM_LBUTTONDOWN, point, flags);
            forward(h, WM_LBUTTONUP, point, flags);
        }
        DOUBLE => forward(h, WM_LBUTTONDBLCLK, point, flags),
        MENU => {
            unsafe {
                SetFocus(h);
            }
            forward(h, WM_RBUTTONUP, point, flags)
        }
        START => forward(h, WM_LBUTTONDOWN, point, flags),
        MOVE => forward(h, WM_MOUSEMOVE, point, flags),
        END => forward(h, WM_LBUTTONUP, point, flags),
        CANCEL => forward(h, WM_CANCELMODE, 0, flags),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_click_requires_same_blank_area_and_system_time() {
        let mut clicks = Clicks::default();
        let p = Point(82, 233);
        assert_eq!(clicks.click(p, 10, 350, 2, 2), CLICK);
        assert_eq!(clicks.click(Point(84, 232), 358, 350, 2, 2), DOUBLE);
        assert_eq!(clicks.click(p, 360, 350, 2, 2), CLICK);
        assert_eq!(clicks.click(Point(97, 233), 362, 350, 2, 2), CLICK);
        assert_eq!(clicks.click(p, 1080, 350, 2, 2), CLICK);
        assert_eq!(clicks.click(p, u32::MAX - 4, 350, 2, 2), CLICK);
        assert_eq!(clicks.click(p, 1, 350, 2, 2), DOUBLE);
    }
}
