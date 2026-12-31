//! One tray icon per resident. Countdown notices do not open the monitor.
use crate::i18n::t;
use std::{
    io,
    sync::atomic::{AtomicIsize, Ordering},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::Shell::{
        NIF_INFO, NIIF_INFO, NIIF_RESPECT_QUIET_TIME, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    },
};

static MONITOR_WINDOW: AtomicIsize = AtomicIsize::new(0);

pub(super) fn monitor_clicked(window: HWND) -> bool {
    MONITOR_WINDOW
        .compare_exchange(window as isize, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

fn show(window: isize, title: &str, message: &str, monitor: bool) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window as HWND,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: if monitor {
            NIIF_INFO
        } else {
            NIIF_INFO | NIIF_RESPECT_QUIET_TIME
        },
        ..Default::default()
    };
    fill(&mut data.szInfo, message);
    fill(&mut data.szInfoTitle, title);
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
        return false;
    }
    MONITOR_WINDOW.store(if monitor { window } else { 0 }, Ordering::Release);
    true
}

pub(crate) fn monitor(window: isize, message: &str) -> io::Result<()> {
    if show(
        window,
        t("青屿文件夹监控", "FileSkiff folder monitor"),
        message,
        true,
    ) {
        Ok(())
    } else {
        Err(io::Error::other(t(
            "Windows 当前无法接收文件变化通知。",
            "Windows cannot receive file change notifications right now.",
        )))
    }
}

pub(super) fn timer(window: HWND, detail: isize) {
    let message = if detail < -1 {
        let count = detail.unsigned_abs();
        crate::i18n::fmt!("{count} 个倒计时已结束","{count} timers have finished";count)
    } else if detail > 0 {
        let n = detail;
        crate::i18n::fmt!("{n} 分钟倒计时已结束","{n}-minute timer finished";n)
    } else {
        t("时间到", "Time's up").to_owned()
    };
    // The card stays in the completed state even when Windows suppresses
    // the notice. Do not force a second popup or play an independent sound.
    show(
        window as isize,
        t("青屿倒计时", "FileSkiff timer"),
        &message,
        false,
    );
}

fn fill<const N: usize>(buffer: &mut [u16; N], text: &str) {
    buffer.fill(0);
    let mut used = 0;
    for c in text.chars() {
        let size = c.len_utf16();
        if used + size >= N {
            break;
        }
        c.encode_utf16(&mut buffer[used..used + size]);
        used += size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notifications_preserve_utf16_boundaries() {
        let mut s = [0; 5];
        fill(&mut s, "12✅🚀");
        assert_eq!(String::from_utf16(&s[..3]).unwrap(), "12✅");
        assert_eq!(s[3], 0);
    }
}
