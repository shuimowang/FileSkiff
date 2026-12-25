//! An existing tray owner can launch a browser as its child. This channel
//! carries no path, hash, command line, inherited handles or automation data.
use super::{Profile, wide};
use crate::window_context;
use std::{
    env,
    ffi::OsString,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Child, Command, Stdio},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_APP,
    },
};

pub(super) const OPEN: u32 = WM_APP + 192;
const MASK: usize = 7;
const MODES: &[&[&str]] = &[
    &[],
    &["--maximized"],
    &["--gpui"],
    &["--gpui", "--maximized"],
    &["--gpui", "--desktop-entry"],
    &["--gpui", "--desktop-entry", "--maximized"],
];

fn mode(args: &[OsString]) -> Option<usize> {
    MODES.iter().position(|words| {
        words.len() == args.len() && args.iter().zip(*words).all(|(arg, word)| arg == *word)
    })
}

fn ticket_name(client: u32, host: u32, request: usize) -> Vec<u16> {
    wide(&format!(
        r"Local\FileSkiff.Open.1.{client}.{host}.{request:x}"
    ))
}

fn claim(ticket: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(ticket.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

pub(crate) fn try_open_grouped() -> bool {
    // One more than the longest accepted invocation. Never forward a prefix
    // of a CLI operation or an isolated --index-root invocation.
    let args = env::args_os().skip(1).take(4).collect::<Vec<_>>();
    let Some(mode) = mode(&args) else {
        return false;
    };
    let profile = Profile::new(crate::get_profile().join("Rust"), vec![], None);
    let window = profile.window();
    let Ok(host) = window_context::window_pid(window as isize) else {
        return false;
    };
    if !window_context::peer(host) {
        return false;
    }
    let mut bytes = [0; size_of::<usize>()];
    if getrandom::fill(&mut bytes).is_err() {
        return false;
    }
    let request = (usize::from_ne_bytes(bytes) & !MASK) | mode;
    let client = std::process::id();
    let name = ticket_name(client, host, request);
    // Only one side can consume this initially signalled auto-reset event.
    // On timeout the original process can continue iff the tray hasn't
    // claimed the request. A late handler can no longer start a second copy.
    let Ok(ticket) = window_context::private_object(SYNCHRONIZATION_SYNCHRONIZE, |sa| unsafe {
        CreateEventW(sa, 0, 1, name.as_ptr())
    }) else {
        return false;
    };
    let mut reply = 0;
    let delivered = unsafe {
        AllowSetForegroundWindow(host);
        SendMessageTimeoutW(
            window,
            OPEN,
            client as usize,
            request as isize,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            1200,
            &mut reply,
        )
    };
    if delivered == 0 {
        return !claim(&ticket);
    }
    reply != 0
}

pub(super) fn accept(client: usize, request: isize) -> Option<Child> {
    let client = u32::try_from(client).ok()?;
    let args = *MODES.get(request as usize & MASK)?;
    let name = ticket_name(client, std::process::id(), request as usize);
    let raw = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if raw.is_null() {
        return None;
    }
    let ticket = unsafe { OwnedHandle::from_raw_handle(raw) };
    if !window_context::peer(client) || !claim(&ticket) {
        return None;
    }
    // Both launch parsers already accept this empty option terminator. It
    // leaves the session, startup mode and child environment untouched.
    Command::new(env::current_exe().ok()?)
        .args(args)
        .arg("--")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_modes_are_pathless_and_cannot_loop() {
        assert!(MODES.len() <= MASK + 1);
        for (index, words) in MODES.iter().enumerate() {
            let mut args: Vec<_> = words.iter().map(OsString::from).collect();
            assert_eq!(mode(&args), Some(index));
            args.push("--".into());
            assert_eq!(mode(&args), None);
            let shell_args = words
                .iter()
                .copied()
                .filter(|a| !matches!(*a, "--gpui" | "--desktop-entry"))
                .chain(["--"]);
            let parsed = crate::launch::parse(shell_args.map(String::from)).unwrap();
            assert!(parsed.tabs.is_empty() && parsed.roots.is_empty());
            assert_eq!(parsed.maximized, words.contains(&"--maximized"));
        }
    }

    #[test]
    fn other_invocations_keep_their_original_process() {
        for line in [
            "--standby",
            "--cli-host",
            "--quicker-sha256 fa",
            "--gpui --desktop-entry --open C:\\",
            "--gpui --index-root C:\\",
            "--maximized --index-root C:\\",
            "--monitor-panel",
            "--pick-file",
            "--uninstall",
            "--open C:\\",
            "--maximized --json",
        ] {
            let args: Vec<_> = line.split_whitespace().map(OsString::from).collect();
            assert_eq!(mode(&args), None, "{line}");
        }
    }

    #[test]
    fn timeout_and_launch_cannot_both_claim_the_ticket() {
        let raw = unsafe { CreateEventW(std::ptr::null(), 0, 1, std::ptr::null()) };
        assert!(!raw.is_null());
        let ticket = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert!(claim(&ticket));
        assert!(!claim(&ticket));
    }
}
