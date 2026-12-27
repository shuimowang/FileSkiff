//! A picker closes in two steps: first back to the native dialog, then
//! back to its actual owner. Don't let an unrelated window slip between them.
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

fn last_input() -> Option<u32> {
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

pub(super) fn prepare(dialog: Target, owner: Identity) -> Option<Ticket> {
    let native = dialog.window();
    let caller = owner.window();
    if dialog.caller() != Some(owner) || !eligible(caller) || !dialog.active() {
        return None;
    }
    let input = last_input();
    unsafe {
        // The caller may still be disabled by the modal session. Put it just
        // behind the dialog without enabling, activating or waiting on it.
        if GetWindow(native, GW_HWNDNEXT) != caller {
            SetWindowPos(
                caller,
                native,
                0,
                0,
                0,
                0,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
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
            let popup = GetLastActivePopup(h);
            let visible = self.dialog.exists() && IsWindowVisible(native) != 0;
            next(
                last_input() == Some(self.input),
                GetForegroundWindow() == h,
                (!popup.is_null() && popup != h && popup != native && IsWindowVisible(popup) != 0)
                    || (visible && IsWindowEnabled(native) == 0),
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
