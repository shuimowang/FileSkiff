//! Keep the foreground through a brokered cancellation. Confirmation and
//! fallback continue to use the original dialog and its validation prompts.
use super::target::{Identity, Target};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{GetLastInputInfo, IsWindowEnabled, LASTINPUTINFO},
        WindowsAndMessaging::*,
    },
};

pub(super) struct Ticket {
    dialog: Identity,
    owner: Identity,
    input: u32,
    deadline: Instant,
}

pub(super) fn last_input() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

fn eligible(h: HWND) -> bool {
    unsafe {
        !h.is_null()
            && GetAncestor(h, GA_ROOT) == h
            && IsWindowVisible(h) != 0
            && IsIconic(h) == 0
            && GetWindowLongW(h, GWL_EXSTYLE) as u32 & (WS_EX_NOACTIVATE | WS_EX_TOPMOST) == 0
    }
}

const HANDOFF_LIMIT: Duration = Duration::from_millis(900);

// Unlike the fallback ticket below, the picker still owns the foreground.
// Pointer motion alone is harmless. Stop as soon as focus actually moves.
fn handoff_next(elapsed: Duration, still_front: bool, prompt: bool, modal: bool) -> Next {
    if elapsed >= HANDOFF_LIMIT || !still_front || prompt {
        Next::Stop
    } else if modal {
        Next::Wait
    } else {
        Next::Restore
    }
}

fn other_popup(caller: HWND, native: HWND) -> bool {
    unsafe {
        let popup = GetLastActivePopup(caller);
        !popup.is_null() && popup != caller && popup != native && IsWindowVisible(popup) != 0
    }
}

fn behind(caller: HWND, front: HWND) {
    // Do not enable an app's modal owner or wait on its message pump.
    unsafe {
        if GetWindow(front, GW_HWNDNEXT) != caller {
            SetWindowPos(
                caller,
                front,
                0,
                0,
                0,
                0,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
}

// Called off the UI thread, only after an explicit user cancellation.
// true means WM_CLOSE was posted: never submit a second cancellation,
// even if Windows rejects foreground activation or the owner times out.
pub(super) fn dismiss(picker: HWND, dialog: Target, owner: Identity) -> bool {
    let native = dialog.window();
    let caller = owner.window();
    let in_front = || unsafe { GetForegroundWindow() == picker && eligible(picker) };
    if !in_front()
        || !eligible(caller)
        || dialog.caller() != Some(owner)
        || !dialog.alive()
        || other_popup(caller, native)
        || !super::veil::paired(native)
        || !in_front()
    {
        return false;
    }
    behind(caller, picker);
    if !dialog.alive()
        || !super::veil::paired(native)
        || !in_front()
        || unsafe { PostMessageW(native, WM_CLOSE, 0, 0) } == 0
    {
        return false;
    }

    // A broker can hide its own HWND hundreds of milliseconds before the
    // browser can accept focus. Keep the visible picker alive across this gap.
    let start = Instant::now();
    let state = || {
        let visible = dialog.exists() && unsafe { IsWindowVisible(native) != 0 };
        let front = unsafe { GetForegroundWindow() };
        handoff_next(
            start.elapsed(),
            (front.is_null() || front == picker)
                && eligible(picker)
                && owner.exists()
                && eligible(caller),
            other_popup(caller, native),
            // The broker may disable the dialog as it closes. Wait for
            // destruction/visibility and owner readiness, not a fixed sleep.
            front.is_null() || visible || unsafe { IsWindowEnabled(caller) == 0 },
        )
    };
    loop {
        match state() {
            Next::Stop => break,
            Next::Wait => std::thread::sleep(Duration::from_millis(8)),
            Next::Restore => {
                // Recheck the process creation time and the foreground at
                // the last moment. One request, no retries or input hooks.
                if Identity::capture(caller) == Some(owner)
                    && state() == Next::Restore
                    && unsafe { SetForegroundWindow(caller) != 0 }
                {
                    let activation = Instant::now();
                    while activation.elapsed() < Duration::from_millis(80) {
                        let front = unsafe { GetForegroundWindow() };
                        if !front.is_null() && front != picker {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(4));
                    }
                }
                break;
            }
        }
    }
    true
}

pub(super) fn prepare(dialog: Target, owner: Identity) -> Option<Ticket> {
    let native = dialog.window();
    let caller = owner.window();
    if dialog.caller() != Some(owner) || !eligible(caller) || !dialog.active() {
        return None;
    }
    let input = last_input();
    behind(caller, native);
    // Only a real foreground handoff may request activation later. A modal
    // on a private, non-input desktop can still test the stacking order.
    if unsafe { GetForegroundWindow() } != native {
        return None;
    }
    Some(Ticket {
        dialog: dialog.identity(),
        owner,
        input: input?,
        deadline: Instant::now() + Duration::from_millis(300),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Stop,
    Wait,
    Restore,
}

fn next(unchanged: bool, already_back: bool, popup: bool, modal: bool) -> Next {
    if !unchanged || already_back || popup {
        Next::Stop
    } else if modal {
        Next::Wait
    } else {
        Next::Restore
    }
}

impl Ticket {
    fn step(&self) -> Next {
        let h = self.owner.window();
        let native = self.dialog.window();
        if !self.owner.exists() || !eligible(h) || Instant::now() >= self.deadline {
            return Next::Stop;
        }
        unsafe {
            let visible = self.dialog.exists() && IsWindowVisible(native) != 0;
            let front = GetForegroundWindow();
            // Programmatic activation need not advance the input tick.
            if !front.is_null() && front != h && front != native {
                return Next::Stop;
            }
            next(
                last_input() == Some(self.input),
                front == h,
                other_popup(h, native) || (visible && IsWindowEnabled(native) == 0),
                visible || IsWindowEnabled(h) == 0,
            )
        }
    }

    fn restore(&self) {
        let h = self.owner.window();
        if Identity::capture(h) == Some(self.owner) && self.step() == Next::Restore {
            // One attempt only. Never force activation or attach input queues.
            unsafe {
                SetForegroundWindow(h);
            }
        }
    }

    pub(super) fn after_cancel(self) {
        match self.step() {
            Next::Stop => (),
            Next::Restore => self.restore(),
            Next::Wait => {
                // Some brokers return from BM_CLICK before re-enabling their
                // owner. No hooks or recurring timers outside this transition.
                let _ = std::thread::Builder::new()
                    .name("picker-return".into())
                    .spawn(move || {
                        loop {
                            std::thread::sleep(Duration::from_millis(10));
                            match self.step() {
                                Next::Wait => continue,
                                Next::Stop => break,
                                Next::Restore => return self.restore(),
                            }
                        }
                    });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broker_hides_before_browser_is_enabled() {
        // Relative timings from the .140 Chrome trace. These are test data,
        // not a delay used by the production handoff.
        for (ms, visible, enabled, want) in [
            (0, true, false, Next::Wait),
            (36, false, false, Next::Wait),
            (45, false, false, Next::Wait),
            (259, false, true, Next::Restore),
            (575, false, true, Next::Restore),
        ] {
            assert_eq!(
                handoff_next(Duration::from_millis(ms), true, false, visible || !enabled),
                want
            );
        }
    }

    #[test]
    fn handoff_never_chases_focus_or_outlives_its_budget() {
        for modal in [false, true] {
            assert_eq!(
                handoff_next(Duration::ZERO, false, false, modal),
                Next::Stop
            );
            assert_eq!(handoff_next(Duration::ZERO, true, true, modal), Next::Stop);
            assert_eq!(handoff_next(HANDOFF_LIMIT, true, false, modal), Next::Stop);
        }
    }
    #[test]
    fn only_correct_an_uninterrupted_cancel_after_modal_teardown() {
        assert_eq!(next(true, false, false, false), Next::Restore);
        assert_eq!(next(true, false, false, true), Next::Wait);
        for modal in [false, true] {
            assert_eq!(next(false, false, false, modal), Next::Stop);
            assert_eq!(next(true, true, false, modal), Next::Stop);
            assert_eq!(next(true, false, true, modal), Next::Stop);
        }
    }
}
