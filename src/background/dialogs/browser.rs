//! An owner gaining WS_DISABLED can precede Chromium's Save As dialog by
//! hundreds of milliseconds. This is only a hint to prepare an empty
//! renderer. Never infer a file operation, mode, name or path from it.
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;

pub(super) const DISABLED: u32 = WM_APP + 444;

pub(super) struct Watch {
    owner: target::Identity,
    hook: HWINEVENTHOOK,
    issued: bool,
    since: Option<Instant>,
    mask: Option<veil::Guard>,
}

unsafe extern "system" fn state(
    hook: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // Ignore accessibility objects and child controls. No message text,
    // browser contents, input events or URLs are read.
    if object != 0 || child != 0 || hwnd.is_null() {
        return;
    }
    unsafe {
        if GetForegroundWindow() == hwnd {
            PostThreadMessageW(GetCurrentThreadId(), DISABLED, hwnd as usize, hook as isize);
        }
    }
}

impl Watch {
    /// One out-of-process notification, scoped to the foreground
    /// browser's own UI thread. No idle polling or injected code.
    pub fn follow(
        slot: &mut Option<Self>,
        h: HWND,
        cfg: &Config,
        pool: &mut pool::Pool,
        gate: &AutoGate,
    ) {
        if slot
            .as_ref()
            .is_some_and(|watch| watch.owner.window() == h && watch.owner.exists())
        {
            return;
        }
        *slot = None;
        let Some(owner) = target::browser_window(h, cfg) else {
            return;
        };
        let (pid, tid) = owner.thread();
        unsafe {
            let hook = SetWinEventHook(
                EVENT_OBJECT_STATECHANGE,
                EVENT_OBJECT_STATECHANGE,
                null_mut(),
                Some(state),
                pid,
                tid,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if !hook.is_null() {
                *slot = Some(Self {
                    owner,
                    hook,
                    issued: false,
                    since: None,
                    mask: None,
                });
                // A foreground change may race the first disable notification.
                if IsWindowEnabled(h) == 0
                    && let Some(watch) = slot
                {
                    watch.start(pool, gate);
                }
            }
        }
    }

    fn start(&mut self, pool: &mut pool::Pool, gate: &AutoGate) {
        if gate.returning_to(self.owner) {
            return;
        }
        self.issued = true;
        self.since = Some(Instant::now());
        pool.prime(self.owner.window() as isize);
    }
    pub fn transfer(&mut self, h: HWND) -> Option<veil::Guard> {
        let mask = self.mask.as_ref()?;
        if mask.window() != h {
            return None;
        }
        self.since = None;
        self.mask
            .take()
            .filter(|guard| guard.valid() && !guard.expired(Instant::now()))
    }

    // Only an outstanding, disabled foreground browser needs discovery.
    // End this short window even if the browser opens an unrelated modal.
    pub fn tick(&mut self, front: HWND, cfg: &Config, gate: &AutoGate) -> bool {
        let Some(start) = self.since else {
            return false;
        };
        let h = self.owner.window();
        if front != h
            || !self.owner.exists()
            || unsafe { IsWindowEnabled(h) != 0 }
            || self.mask.as_ref().map_or_else(
                || start.elapsed() >= Duration::from_millis(1400),
                |guard| !guard.valid() || guard.expired(Instant::now()),
            )
        {
            self.mask = None;
            self.since = None;
            return false;
        }
        if self.mask.is_none()
            && let Some(identity) = target::Target::constructing(self.owner, front, cfg)
        {
            if gate.seen.iter().any(|t| t.identity() == identity) {
                self.since = None;
                return false;
            }
            self.mask = veil::Guard::begin_hidden(identity, self.owner);
        }
        true
    }

    pub fn notify(&mut self, message: &MSG, cfg: &Config, pool: &mut pool::Pool, gate: &AutoGate) {
        let h = message.wParam as HWND;
        if message.lParam != self.hook as isize
            || self.owner.window() != h
            || unsafe { GetForegroundWindow() != h }
            || !self.owner.exists()
        {
            return;
        }
        if unsafe { IsWindowEnabled(h) } != 0 {
            self.issued = false;
            self.since = None;
            self.mask = None;
        } else if !self.issued && target::browser_window(h, cfg) == Some(self.owner) {
            self.start(pool, gate);
            unsafe {
                PostThreadMessageW(GetCurrentThreadId(), RESCAN, 0, 0);
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            UnhookWinEvent(self.hook);
        }
    }
}
