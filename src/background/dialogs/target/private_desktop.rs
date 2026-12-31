//! Live shell test. The only windows it operates on are native dialogs
//! created on a brand new desktop. The interactive input desktop is untouched.
use super::super::{AutoGate, Choice, Decision, Pending, places, veil::Guard};
use super::*;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IBindCtx,
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_DONTADDTORECENT,
            FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog,
            FileSaveDialog, IFileDialog, IShellItem, SHCreateItemFromParsingName,
            SIGDN_FILESYSPATH,
        },
    },
    core::{PCWSTR, w},
};
use windows_sys::Win32::{
    Foundation::HWND, System::Threading::GetCurrentThreadId,
    UI::Input::KeyboardAndMouse::GetActiveWindow,
};

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateDesktopW(
        name: *const u16,
        device: *const u16,
        mode: *mut u8,
        flags: u32,
        access: u32,
        security: *const u8,
    ) -> *mut u8;
    fn SetThreadDesktop(desktop: *mut u8) -> i32;
    fn CloseDesktop(desktop: *mut u8) -> i32;
    fn GetThreadDesktop(thread: u32) -> *mut u8;
}
fn e2e() -> bool {
    std::env::var("FILESKIFF_SHELL_TEST_E2E").as_deref() == Ok("1")
}
fn scenario(what: &str) -> bool {
    std::env::var("FILESKIFF_TEST_CASE").as_deref() == Ok(what)
}

struct Case {
    kind: Kind,
    root: String,
    ticks: u32,
    step: u8,
    failure: String,
    gate: AutoGate,
    handoff: Option<Pending>,
    requested: Option<String>,
    early: Option<std::sync::mpsc::Receiver<(Guard, bool)>>,
}
const NEW_NAME: &str = "另存 新名称.zip";

// A private desktop has no global foreground window, so production GPUI
// must refuse direct presentation there. Exercise its real exit function
// in a child, then let Pending process the receipt against a live Shell HWND.
fn continue_picker(before: &Snapshot) -> Option<Pending> {
    let target = before.target;
    let mut child = std::process::Command::new(std::env::current_exe().ok()?)
        .args(["three_shell_dialogs", "--ignored", "--nocapture"])
        .env("FILESKIFF_TEST_CONTINUE_RECEIPT", "1")
        .env("FILESKIFF_DIALOG_DIRECT", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let pid = child.id();
    let pipe = child.stdin.take()?;
    let guard = Guard::acquire(target, pid);
    let reply = child.wait_with_output().ok()?;
    let finished = Instant::now();
    let guard = guard?;
    if !hidden(target) {
        return None;
    }
    let bytes = reply
        .stdout
        .split(|&b| b == b'\n')
        .find(|line| line.starts_with(b"{"))?;
    let decision = super::super::decision(reply.status.code()?, bytes, target.kind)?;
    if !matches!(decision, Decision::Continue(_)) {
        return None;
    }
    let picker_lifetime = std::sync::Arc::new(super::super::Lease::default());
    picker_lifetime.pair.set((guard, Box::new(pipe))).ok()?;
    picker_lifetime.exited.set(finished).ok()?;
    Some(Pending {
        picker_lifetime,
        before: before.clone(),
        reply: std::sync::mpsc::channel().1,
        choice: Some(Choice {
            decision,
            caller: target.caller(),
            child: pid,
            finished,
        }),
    })
}

thread_local! {static CURRENT:RefCell<Option<Case>> = const{ RefCell::new(None) };}

unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    CURRENT.with(|slot| {
        let Ok(mut state) = slot.try_borrow_mut() else {
            return;
        };
        let Some(case) = state.as_mut() else {
            return;
        };
        test_tick(case);
    });
}
// Use a disposable native edit on this desktop. An edit during the dwell
// interval must suppress automatic invocation, and one made while a previous
// picker is open must also defeat a freshly returned but stale choice.
fn edit_guards(original: &Snapshot, cfg: &Config) -> bool {
    let target = original.target;
    let now = Instant::now();
    let mut blank = original.clone();
    blank.folder = None;
    let mut loading = AutoGate::default();
    let later = |ms| now + Duration::from_millis(ms);
    if loading.ready(target, None, now)
        || loading.ready(target, Some(&blank), later(32))
        || loading.ready(target, Some(original), later(64))
        || !loading.ready(target, Some(original), later(96))
        || loading.ready(target, Some(original), later(128))
    {
        return false;
    }
    let mut expired = AutoGate::default();
    if expired.ready(target, None, now)
        || expired.ready(target, Some(original), later(500))
        || !expired.handled(target)
    {
        return false;
    }
    let mut editing = AutoGate::default();
    let mut interrupted = AutoGate::default();
    if editing.observe(original, now) || interrupted.observe(original, now) {
        return false;
    }
    interrupted.interrupt();
    if interrupted.observe(original, now + Duration::from_millis(600))
        || interrupted.observe(original, now + Duration::from_millis(1200))
    {
        return false;
    }
    let edit = target.input as HWND;
    if !target.active() || !set_text(edit, "user-input") {
        return false;
    }
    let Some(changed) = target.snapshot(cfg) else {
        return false;
    };
    if changed.text != "user-input"
        || editing.observe(&changed, now + Duration::from_millis(250))
        || editing.observe(&changed, now + Duration::from_millis(850))
    {
        return false;
    }
    // A blocked path check can still own the sender after the picker exits.
    // The resident must be able to let the user continue in the host dialog.
    let (_sender, reply) = std::sync::mpsc::channel();
    let mut blocked = Pending {
        picker_lifetime: Default::default(),
        before: changed.clone(),
        reply,
        choice: None,
    };
    if !blocked.waiting(cfg)
        || blocked
            .picker_lifetime
            .exited
            .set(now - Duration::from_secs(2))
            .is_err()
        || blocked.waiting(cfg)
    {
        return false;
    }
    let mut stale = Pending {
        picker_lifetime: Default::default(),
        before: original.clone(),
        reply: std::sync::mpsc::channel().1,
        choice: Some(Choice {
            decision: Decision::Choose("unexpected edit".into()),
            caller: target.caller(),
            child: 0,
            finished: Instant::now(),
        }),
    };
    if stale.waiting(cfg) || text(edit).as_deref() != Some("user-input") {
        return false;
    }
    let Some(parent) = original
        .folder
        .as_deref()
        .and_then(|dir| Path::new(dir).parent())
        .and_then(Path::to_str)
    else {
        return false;
    };
    let Some(mut next) = Continuation::new(target.kind, parent, None) else {
        return false;
    };
    if next.waiting(original, cfg, || true, target.caller()) || next.navigating {
        return false;
    }
    text(edit).as_deref() == Some("user-input")
        && target.active()
        && set_text(edit, &original.text)
        && target.snapshot(cfg).as_ref() == Some(original)
}

// WS_VISIBLE stays set when the dialog is transparent. Check what Windows
// actually applied, independently of the production guard's bookkeeping.
fn hidden(host: Target) -> bool {
    let h = host.window();
    let mut alpha = u8::MAX;
    let mut flags = 0;
    host.exists()
        && unsafe {
            IsWindowVisible(h) == 0
                || (GetLayeredWindowAttributes(h, null_mut(), &mut alpha, &mut flags) != 0
                    && flags & LWA_ALPHA != 0
                    && alpha == 0)
        }
}

fn unmasked(host: Target) -> bool {
    host.alive()
        && unsafe { GetWindowLongW(host.window(), GWL_EXSTYLE) as u32 & WS_EX_LAYERED == 0 }
}

// Use the real modal HWND, veil and lifetime pipe. The tray command must
// discard a pending receipt without either filling or closing this dialog.
fn recover_twice(before: &Snapshot, cfg: &Config) -> Option<()> {
    use super::super::{CURRENT_PICKER, Lease, Recovery};
    use std::sync::{Arc, mpsc};
    let target = before.target;
    super::super::pool::verify_retirement(before);
    assert!(unmasked(target) && target.snapshot(cfg).as_ref() == Some(before));
    let mut stale: Option<Recovery> = None;
    for starting in [true, false] {
        let mut child = std::process::Command::new(std::env::current_exe().ok()?)
            .args(["--list"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let pipe = child.stdin.take()?;
        let lifetime = Arc::new(Lease::default());
        if starting {
            *lifetime.early.lock().ok()? = Some(Guard::begin(target.identity())?);
        } else {
            let guard = Guard::acquire(target, child.id())?;
            lifetime.pair.set((guard, Box::new(pipe))).ok()?;
        }
        *CURRENT_PICKER.lock().ok()? = Arc::downgrade(&lifetime);
        let (tx, reply) = mpsc::channel();
        let mut pending = Pending {
            picker_lifetime: lifetime,
            before: before.clone(),
            reply,
            choice: None,
        };
        if let Some(old) = stale.take() {
            old.request(target.window());
        }
        (hidden(target) && pending.waiting(cfg)).then_some(())?;
        stale = Recovery::available();
        Recovery::available()?.request(target.window());
        tx.send(Some(Choice {
            decision: Decision::Cancel,
            caller: target.caller(),
            child: child.id(),
            finished: Instant::now(),
        }))
        .ok()?;
        (!pending.waiting(cfg)).then_some(())?;
        drop(pending);
        child.wait().ok()?;
        (Recovery::available().is_none()
            && unmasked(target)
            && target.snapshot(cfg).as_ref() == Some(before))
        .then_some(())?;
    }
    eprintln!("Tray recovery: original dialog unchanged, stale ticket ignored");
    Some(())
}

// On this private desktop model another app between the modal dialog
// and its disabled owner. Exercise the production handoff before BM_CLICK.
fn check_return_order(target: Target) -> bool {
    let Some(caller) = target.caller() else {
        return false;
    };
    let h = target.window();
    let owner = caller.window();
    unsafe {
        let other = CreateWindowExW(
            0,
            windows_sys::core::w!("Static"),
            windows_sys::core::w!("unrelated"),
            WS_OVERLAPPEDWINDOW,
            8,
            8,
            300,
            200,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null(),
        );
        if other.is_null() {
            return false;
        }
        let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSIZE | SWP_NOMOVE;
        let arranged = SetWindowPos(owner, h, 0, 0, 0, 0, flags) != 0
            && SetWindowPos(other, h, 0, 0, 0, 0, flags | SWP_SHOWWINDOW) != 0
            && GetWindow(h, GW_HWNDNEXT) == other
            && IsWindowEnabled(owner) == 0
            && GetActiveWindow() == h;
        if arranged {
            // Reject an unrelated window even if its process identity matches.
            if let Some(wrong) = Identity::capture(other) {
                super::super::focus::prepare(target, wrong);
            }
            if GetWindow(h, GW_HWNDNEXT) != other {
                DestroyWindow(other);
                return false;
            }
            super::super::focus::prepare(target, caller);
        }
        let ok = arranged
            && GetWindow(h, GW_HWNDNEXT) == owner
            && IsWindowEnabled(owner) == 0
            && GetActiveWindow() == h;
        DestroyWindow(other);
        ok
    }
}

fn test_tick(case: &mut Case) {
    if case.ticks > 42 {
        eprintln!("failed step {}: {}", case.step, case.failure);
        std::process::exit(20);
    }
    case.ticks += 1;
    if case.step == 3 {
        case.failure = "A returned decision did not dismiss the native dialog".into();
        return;
    }
    let current = unsafe { GetActiveWindow() };
    if current.is_null() {
        case.failure = "no active window".into();
        return;
    }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(current, &mut pid) } != unsafe { GetCurrentThreadId() }
        || pid != std::process::id()
    {
        return;
    }
    let cfg = Config {
        auto: true,
        keys: false,
        excluded: vec![],
        scoped: true,
        test_pid: Some(pid),
        language: "en",
    };
    let detected = Target::probe(current, &cfg);
    if let Some(rx) = case.early.as_ref() {
        // The guard may arrive during WM_INITDIALOG. Keep it until the
        // normal probe confirms a complete, visible, interactive layout,
        // exactly as the resident does. Never bypass the expiry check.
        let Some(actual) = detected else {
            case.failure = "waiting for a complete dialog under the preflight mask".into();
            return;
        };
        match rx.try_recv() {
            Ok((guard, masked_before_show)) => {
                case.early = None;
                if guard.window() != current || guard.expired(Instant::now()) || !guard.valid() {
                    case.failure = "preflight mask did not survive opening".into();
                    case.ticks = 99;
                    return;
                }
                eprintln!(
                    "early {:?}: masked_before_visible={masked_before_show}",
                    case.kind
                );
                if !hidden(actual)
                    || guard.handoff(actual, std::process::id()).is_none()
                    || !unmasked(actual)
                {
                    case.failure = "preflight handoff or recovery".into();
                    case.ticks = 99;
                    return;
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => {
                case.failure = "preflight could not identify the dialog".into();
                case.ticks = 99;
                return;
            }
        }
    }
    if scenario("custom") {
        let ok = unsafe { GetDlgItem(current, IDOK) };
        if case.ticks > 3
            && is_dialog(current)
            && text(ok).as_deref() == Some("Open and publish")
            && detected.is_none()
        {
            eprintln!("Native {:?}: custom action retained", case.kind);
            case.step = 3;
            unsafe {
                PostMessageW(current, WM_CLOSE, 0, 0);
            }
        } else {
            case.failure = "unexpected recognition of a custom action".into();
        }
        return;
    }
    let Some(target) = detected else {
        case.failure = format!("failed detection {}", class(current));
        return;
    };
    if target.kind != case.kind {
        case.failure = format!("unexpected kind {:?}", target.kind);
        return;
    }
    if let Some(mut pending) = case.handoff.take() {
        if pending.waiting(&cfg) {
            case.handoff = Some(pending);
            return;
        }
        drop(pending.picker_lifetime);
        let Some(after) = target.snapshot(&cfg) else {
            case.failure = "dialog lost during continuation".into();
            case.ticks = 99;
            return;
        };
        if after.target != pending.before.target
            || after.folder.as_deref() != Some(&case.root)
            || after.filter_caption != pending.before.filter_caption
            || (case.kind == Kind::Save && after.text != NEW_NAME)
            || !target.active()
            || !unmasked(target)
            || !case.gate.handled(target)
        {
            case.failure = format!(
                "continuation: folder={:?}, name={:?}, filter={:?}",
                after.folder, after.text, after.filter_caption
            );
            case.ticks = 99;
            return;
        }
        eprintln!(
            "F11 {:?}: original dialog active at requested directory, not submitted",
            case.kind
        );
        case.step = 3;
        unsafe {
            PostMessageW(current, WM_CLOSE, 0, 0);
        }
        return;
    }
    let Some(snapshot) = target.snapshot(&cfg) else {
        case.failure = "snapshot failed".into();
        return;
    };
    if scenario("pattern") || scenario("virtual") {
        let pattern = snapshot
            .filter_caption
            .as_deref()
            .is_some_and(|v| v.contains("report?.zip"));
        if case.ticks > 3
            && snapshot.pick_options().is_none()
            && (scenario("pattern") && pattern && snapshot.folder.is_some()
                || scenario("virtual")
                    && snapshot.folder.is_none()
                    && snapshot.address_caption.is_some())
        {
            eprintln!(
                "Native {:?}: kept unsupported {} in original window",
                case.kind,
                if pattern { "filter" } else { "location" }
            );
            case.step = 3;
            unsafe {
                PostMessageW(current, WM_CLOSE, 0, 0);
            }
        } else {
            case.failure = format!(
                "unexpected host filter/location {:?} {:?}",
                snapshot.filter_caption, snapshot.address_caption
            );
        }
        return;
    }
    if case.kind != Kind::Folder && snapshot.filter.as_deref() != Some("*.zip") {
        case.failure = format!("filter {:?}", snapshot.filter);
        return;
    }
    let chosen = if scenario("live") && e2e() {
        format!("{}\\00 new 中文.zip", case.root)
    } else {
        format!("{}\\01 picked 中文.zip", case.root)
    };
    let saved = format!("{}\\delivery.zip", case.root);
    let expected = if case.kind == Kind::Folder {
        case.root.as_str()
    } else if case.kind == Kind::Save || scenario("prefill") {
        &saved
    } else {
        &chosen
    };
    if case.step == 0 {
        let mut manual = AutoGate::default();
        // The manual shortcut must suppress a later auto-open on the same HWND.
        assert_eq!(manual.poll_delay(false, false, None, true), 0);
        assert_eq!(manual.poll_delay(false, true, None, true), 16);
        assert_eq!(manual.poll_delay(false, true, Some(target), true), 90);
        manual.consume(target);
        assert_eq!(manual.poll_delay(false, true, Some(target), true), 900);
        assert_eq!(manual.poll_delay(true, false, None, true), 90);
        let now = Instant::now();
        if manual.observe(&snapshot, now)
            || manual.observe(&snapshot, now + Duration::from_millis(550))
        {
            case.failure = "manual invocation allowed a duplicate".into();
            case.ticks = 99;
            return;
        }
        if !scenario("prefill") && !scenario("continue") && target.navigate(&case.root).is_none() {
            case.failure = "address edit failed".into();
            return;
        }
        case.step = 1;
        return;
    }
    if case.step == 1 {
        let initial = if scenario("continue") {
            Path::new(&case.root).parent().and_then(Path::to_str)
        } else {
            Some(case.root.as_str())
        };
        if snapshot.folder.as_deref() != initial {
            case.failure = "waiting for navigation".into();
            return;
        }
        if (case.kind == Kind::Save || scenario("prefill")) && snapshot.text != "delivery.zip" {
            case.failure = "save name changed".into();
            return;
        }
        if !case.gate.observe(&snapshot, Instant::now()) {
            case.failure = "automatic invocation did not become ready".into();
            return;
        }

        if case
            .gate
            .observe(&snapshot, Instant::now() + Duration::from_secs(1))
            || !edit_guards(&snapshot, &cfg)
        {
            case.failure = "Duplicate launch, stale input or focus guard".into();
            case.ticks = 99;
            return;
        }
        let mut excluded = cfg.clone();
        excluded.excluded.push(target.application().unwrap());
        if Target::probe(current, &excluded).is_some() {
            case.failure = "Exclusion ignored".into();
            case.ticks = 99;
            return;
        }
        let mut delayed = Pending {
            picker_lifetime: Default::default(),
            before: snapshot.clone(),
            reply: std::sync::mpsc::channel().1,
            choice: Some(Choice {
                decision: Decision::Cancel,
                caller: target.caller(),
                child: 0,
                finished: Instant::now() - Duration::from_secs(2),
            }),
        };
        if delayed.waiting(&cfg)
            || !target.active()
            || target.snapshot(&cfg).as_ref() != Some(&snapshot)
        {
            case.failure = "Expired cancellation".into();
            case.ticks = 99;
            return;
        }
        if scenario("continue") {
            if recover_twice(&snapshot, &cfg).is_none() {
                case.failure = "failed tray recovery".into();
                case.ticks = 99;
                return;
            }
            case.handoff = continue_picker(&snapshot);
            if case.handoff.is_none() {
                case.failure = "invalid continuation receipt or mask".into();
                case.ticks = 99;
            }
            case.step = 2;
            return;
        }
        let cancel = std::env::var_os("FILESKIFF_TEST_CANCEL").is_some();
        let verified = if e2e() {
            let Some(ok) = call_picker(case, expected, &snapshot, cancel) else {
                case.failure = "Picker integration".into();
                case.ticks = 99;
                return;
            };
            ok
        } else {
            // Also exercise restoration without starting GPUI. A failed
            // handoff must leave a usable dialog, with its contents intact.
            let guard = Guard::acquire(target, std::process::id());
            if guard.is_none() || !hidden(target) {
                case.failure = "Native dialog remained visible".into();
                case.ticks = 99;
                return;
            }
            drop(guard);
            expected.to_owned()
        };
        if !unmasked(target) || target.snapshot(&cfg).as_ref() != Some(&snapshot) {
            case.failure = "Native dialog was not restored intact".into();
            case.ticks = 99;
            return;
        }
        if scenario("caption-close") || scenario("system-close") {
            if !check_return_order(target) {
                case.failure = "Owner was not staged behind the active dialog".into();
                case.ticks = 99;
                return;
            }
            eprintln!("Owner directly behind dialog, still disabled, dialog still active");
        }
        let decision = if cancel {
            Decision::Cancel
        } else {
            case.requested = Some(verified.clone());
            Decision::Choose(verified)
        };
        case.step = 3;
        if std::env::var_os("FILESKIFF_TEST_OVERWRITE").is_some() {
            // Deliberately do not accept the overwrite warning. Inspect only
            // windows owned by this test's shell dialog on its private desktop.
            let host = current as isize;
            let top = unsafe { GetAncestor(current, GA_ROOTOWNER) } as isize;
            let tid = unsafe { GetCurrentThreadId() };
            let desktop = unsafe { GetThreadDesktop(tid) } as usize;
            std::thread::spawn(move || {
                assert_ne!(unsafe { SetThreadDesktop(desktop as _) }, 0);
                for turn in 0..100 {
                    let mut info = GUITHREADINFO {
                        cbSize: size_of::<GUITHREADINFO>() as u32,
                        ..Default::default()
                    };
                    let popup = unsafe {
                        if GetGUIThreadInfo(tid, &mut info) != 0 {
                            info.hwndActive
                        } else {
                            GetLastActivePopup(top as HWND)
                        }
                    };
                    if turn == 40 {
                        eprintln!(
                            "Observed active {:?} class={} host disabled={}",
                            popup,
                            class(popup),
                            unsafe { IsWindowEnabled(host as HWND) == 0 }
                        );
                    }
                    let mut pid = 0;
                    if !popup.is_null()
                        && popup as isize != host
                        && unsafe { GetWindowThreadProcessId(popup, &mut pid) } == tid
                        && pid == std::process::id()
                        && class(popup) == "#32770"
                        && unsafe {
                            IsWindowVisible(popup) != 0 && IsWindowEnabled(host as HWND) == 0
                        }
                    {
                        eprintln!("Verified that Windows still requests overwrite confirmation");
                        std::process::exit(0);
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                eprintln!("No overwrite prompt detected");
                std::process::exit(21);
            });
        }
        let save_session = places::Request::start(&snapshot);
        let mut pending = Pending {
            picker_lifetime: Default::default(),
            before: snapshot,
            reply: std::sync::mpsc::channel().1,
            choice: Some(Choice {
                decision,
                caller: target.caller(),
                child: 0,
                finished: Instant::now(),
            }),
        };
        if pending.waiting(&cfg) {
            case.failure = "Native dialog was not ready".into();
            case.ticks = 99;
        } else if case.kind == Kind::Save && (scenario("accept") || scenario("cancel")) {
            // Use the production block for the next picker in this same
            // session, without launching another GUI or mutating its env.
            let mut command = std::process::Command::new("FileSkiff.exe");
            places::Request::prepare(save_session.as_ref(), &mut command);
            let places = command
                .get_envs()
                .find(|(k, _)| *k == "FILESKIFF_DIALOG_SAVE_PLACES")
                .and_then(|(_, v)| v?.to_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default();
            if save_session.is_none()
                || if cancel {
                    !places.is_empty()
                } else {
                    places.as_slice() != std::slice::from_ref(&case.root)
                }
            {
                case.failure = "Unexpected directory suggestions after Save dialog".into();
                case.ticks = 99;
            } else {
                eprintln!(
                    "Save location memory verified: {} folders, no filename",
                    places.len()
                );
            }
        }
    }
}

fn case(kind: Kind, root: &Path) {
    unsafe {
        let cls = if kind == Kind::Save {
            FileSaveDialog
        } else {
            FileOpenDialog
        };
        let dialog: IFileDialog = CoCreateInstance(&cls, None, CLSCTX_INPROC_SERVER).unwrap();
        let mut flags = FOS_DONTADDTORECENT | FOS_FORCEFILESYSTEM;
        if kind == Kind::Folder {
            flags |= FOS_PICKFOLDERS;
        } else {
            if kind == Kind::Open {
                flags |= FOS_ALLOWMULTISELECT;
            }
            dialog
                .SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: if scenario("pattern") {
                        w!("Files (report?.zip)")
                    } else {
                        w!("ZIP (*.zip)")
                    },
                    pszSpec: if scenario("pattern") {
                        w!("report?.zip")
                    } else {
                        w!("*.zip")
                    },
                }])
                .unwrap();
            if kind == Kind::Save || scenario("prefill") {
                dialog.SetFileName(w!("delivery.zip")).unwrap();
            }
        }
        if scenario("custom") {
            dialog.SetOkButtonLabel(w!("Open and publish")).unwrap();
        }
        let overwrite = std::env::var_os("FILESKIFF_TEST_OVERWRITE").is_some();
        if overwrite {
            flags |= FOS_OVERWRITEPROMPT;
        }
        dialog.SetOptions(flags).unwrap();
        let dir = if scenario("virtual") {
            wide("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
        } else if scenario("prefill") {
            wide(&root.to_string_lossy())
        } else {
            wide(&root.parent().unwrap().to_string_lossy())
        };
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(dir.as_ptr()), None::<&IBindCtx>).unwrap();
        dialog.SetFolder(&item).unwrap();
        CURRENT.with(|c| {
            *c.borrow_mut() = Some(Case {
                kind,
                root: root.to_string_lossy().into_owned(),
                step: 0,
                ticks: 0,
                failure: String::new(),
                gate: AutoGate::default(),
                handoff: None,
                requested: None,
                early: if std::env::var_os("FILESKIFF_TEST_EARLY").is_some()
                    && !scenario("custom")
                    && !scenario("virtual")
                    && !scenario("pattern")
                {
                    Some(watch_first_frame(kind))
                } else {
                    None
                },
            })
        });
        let owner = CreateWindowExW(
            0,
            windows_sys::core::w!("Static"),
            windows_sys::core::w!("test"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            0,
            0,
            408,
            300,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null(),
        );
        assert!(!owner.is_null());
        let timer = SetTimer(owner, 1, 120, Some(tick));
        assert_ne!(timer, 0);
        let result = dialog.Show(Some(windows::Win32::Foundation::HWND(owner)));
        KillTimer(owner, timer);
        assert!(!overwrite, "Overwrite protection was bypassed");
        let case = CURRENT.with(|c| c.borrow_mut().take().unwrap());
        assert_eq!(case.step, 3, "premature close");
        if scenario("continue") || std::env::var_os("FILESKIFF_TEST_CANCEL").is_some() {
            assert_eq!(result.unwrap_err().code().0 as u32, 0x800704C7);
            eprintln!("{kind:?} native cancellation verified");
        } else {
            result.unwrap();
            let item = dialog.GetResult().unwrap();
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).unwrap();
            let path = raw.to_string().unwrap();
            windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
            assert_eq!(
                Path::new(&path),
                Path::new(case.requested.as_deref().unwrap())
            );
            eprintln!("{kind:?} native GetResult returned the selected path on first confirmation");
        }
        std::process::exit(0);
    }
}
// Run the actual structural probe on the same private desktop on a
// different thread. The timer in the host consumes the guard without
// blocking the shell's UI thread, then continues the normal picker test.
fn watch_first_frame(kind: Kind) -> std::sync::mpsc::Receiver<(Guard, bool)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let tid = unsafe { GetCurrentThreadId() };
    let desk = unsafe { GetThreadDesktop(tid) } as usize;
    std::thread::spawn(move || {
        if unsafe { SetThreadDesktop(desk as _) } == 0 {
            return;
        }
        let cfg = Config {
            auto: true,
            scoped: true,
            test_pid: Some(std::process::id()),
            ..Default::default()
        };
        let start = Instant::now();
        let mut first = None;
        let mut visible = None;
        while start.elapsed() < Duration::from_secs(4) {
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(tid, &mut info) } != 0 && is_dialog(info.hwndActive) {
                first.get_or_insert(start.elapsed());
                if unsafe { IsWindowVisible(info.hwndActive) } != 0 {
                    visible.get_or_insert(start.elapsed());
                }
                if let Some(identity) = Target::preflight(info.hwndActive, &cfg) {
                    let detect = start.elapsed();
                    if let Some(guard) = Guard::begin(identity) {
                        let before =
                            visible.is_none() && unsafe { IsWindowVisible(info.hwndActive) == 0 };
                        eprintln!(
                            "early {kind:?}: first={first:?} visible={visible:?} match={detect:?} masked={:?}",
                            start.elapsed()
                        );
                        let _ = tx.send((guard, before));
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    });
    rx
}

fn private(kind: Kind, root: std::path::PathBuf) {
    let name = wide(&format!("FileSkiff.DialogQA.{}", std::process::id()));
    let desktop = unsafe {
        CreateDesktopW(
            name.as_ptr(),
            std::ptr::null(),
            null_mut(),
            0,
            0x1ff,
            std::ptr::null(),
        )
    };
    assert!(!desktop.is_null());
    let id = desktop as usize;
    let result = std::thread::spawn(move || {
        unsafe {
            assert_ne!(SetThreadDesktop(id as _), 0);
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        }
        case(kind, &root);
        unsafe {
            CoUninitialize();
        }
    })
    .join();
    unsafe {
        CloseDesktop(desktop);
    }
    result.unwrap();
}
#[test]
#[ignore = "requires Windows and permission to create a private desktop"]
fn three_shell_dialogs() {
    if let Ok(sub) = std::env::var("FILESKIFF_SHELL_TEST_KIND") {
        let kind = match sub.as_str() {
            "Open" => Kind::Open,
            "Folder" => Kind::Folder,
            "Save" => Kind::Save,
            _ => panic!(),
        };
        let root = std::path::PathBuf::from(std::env::var_os("FILESKIFF_SHELL_TEST_ROOT").unwrap());
        assert_eq!(root.file_name(), Some(std::ffi::OsStr::new("Fixture")));
        if scenario("continue") && std::env::var_os("FILESKIFF_TEST_CONTINUE_RECEIPT").is_some() {
            println!(); // Separate the test harness banner from the JSON line.
            crate::picker::continue_native(
                root.to_str().unwrap(),
                (kind == Kind::Save).then_some(NEW_NAME),
            );
        }
        private(kind, root);
        panic!("private run exited prematurely");
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Fixture");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("01 picked 中文.zip"), b"private placeholder").unwrap();
    std::fs::write(root.join("delivery.zip"), b"save must not overwrite").unwrap();
    let mut errors = vec![];
    for (kind, mode) in [
        (Kind::Open, "accept"),
        (Kind::Save, "accept"),
        (Kind::Folder, "accept"),
        (Kind::Open, "continue"),
        (Kind::Save, "continue"),
        (Kind::Folder, "continue"),
        (Kind::Open, "cancel"),
        (Kind::Open, "caption-close"),
        (Kind::Save, "system-close"),
        (Kind::Save, "cancel"),
        (Kind::Folder, "cancel"),
        (Kind::Save, "overwrite"),
        (Kind::Open, "prefill"),
        (Kind::Open, "custom"),
        (Kind::Save, "custom"),
        (Kind::Folder, "custom"),
        (Kind::Open, "pattern"),
        (Kind::Save, "pattern"),
        (Kind::Save, "virtual"),
        (Kind::Open, "live"),
    ] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["three_shell_dialogs", "--ignored", "--nocapture"])
            .env("FILESKIFF_SHELL_TEST_KIND", format!("{kind:?}"))
            .env("FILESKIFF_TEST_CASE", mode)
            .env("FILESKIFF_SHELL_TEST_ROOT", &root);
        command
            .env_remove("FILESKIFF_TEST_CANCEL")
            .env_remove("FILESKIFF_TEST_OVERWRITE")
            .env_remove("FILESKIFF_DIALOG_ORIGIN")
            .env_remove("FILESKIFF_DIALOG_DIRECT");
        if matches!(
            mode,
            "cancel" | "caption-close" | "system-close" | "pattern" | "custom" | "virtual"
        ) {
            command.env("FILESKIFF_TEST_CANCEL", "1");
        }
        if mode == "overwrite" {
            command.env("FILESKIFF_TEST_OVERWRITE", "1");
        }
        let mut timeout = 10;
        if e2e() && mode != "continue" {
            let source = std::env::var_os("FILESKIFF_COMMAND_TEST_EXE").unwrap();
            let profile = temp.path().join(format!("{kind:?}-{mode}-test"));
            std::fs::create_dir(&profile).unwrap();
            std::fs::copy(source, profile.join("FileSkiff.exe")).unwrap();
            command
                .env("LOCALAPPDATA", &profile)
                .env("APPDATA", &profile)
                .env("FILESKIFF_DIALOG_RETURN", "1")
                .env("TEMP", &profile)
                .env("TMP", &profile);
            // On the private desktop there is no global foreground HWND.
            // Exercise direct mode's lifetime reader and exit path, without
            // trying to present over the interactive user's real dialog.
            if matches!(mode, "cancel" | "caption-close" | "system-close") {
                command
                    .env_remove("FILESKIFF_DIALOG_RETURN")
                    .env("FILESKIFF_DIALOG_DIRECT", "1");
            }
            timeout = 52;
        }
        let mut child = command.spawn().unwrap();
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                if !status.success() {
                    errors.push((kind, mode));
                }
                break;
            }
            if start.elapsed().as_secs() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                errors.push((kind, mode));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    assert_eq!(
        std::fs::read(root.join("delivery.zip")).unwrap(),
        b"save must not overwrite"
    );
    assert!(errors.is_empty(), "{errors:?}");
}

// GPUI handles key-down events in the message loop before dispatch. Post to
// the sole test HWND on the private desktop, without focusing it or calling
// SendInput. The process handle stays open so a reused PID cannot pass.
fn drive_gpui(
    process: windows_sys::Win32::Foundation::HANDLE,
    kind: Kind,
    cancel: bool,
    on_ready: impl FnOnce() -> bool,
) -> bool {
    use windows_sys::Win32::{
        Foundation::WAIT_TIMEOUT,
        System::Threading::{GetProcessId, WaitForSingleObject},
    };
    let pid = unsafe { GetProcessId(process) };
    if pid == 0 {
        return false;
    }
    let alive = || unsafe { WaitForSingleObject(process, 0) == WAIT_TIMEOUT };
    let owns = |h: HWND| unsafe {
        let mut owner = 0;
        !h.is_null()
            && alive()
            && GetWindowThreadProcessId(h, &mut owner) != 0
            && owner == pid
            && IsWindowVisible(h) != 0
            && class(h) == "Zed::Window"
    };
    let started = Instant::now();
    let hwnd = loop {
        if !alive() || started.elapsed() > Duration::from_secs(10) {
            return false;
        }
        let h = unsafe {
            FindWindowExW(
                null_mut(),
                null_mut(),
                windows_sys::core::w!("Zed::Window"),
                std::ptr::null(),
            )
        };
        if owns(h) && msg(h, WM_NULL, 0, 0).is_some() {
            break h;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if !on_ready() {
        return false;
    }
    let key = |vk, scan: isize| unsafe {
        let bits = 1 | (scan << 16);
        owns(hwnd)
            && PostMessageW(hwnd, WM_KEYDOWN, vk, bits) != 0
            && (!alive()
                || (owns(hwnd) && PostMessageW(hwnd, WM_KEYUP, vk, bits | 0xc0000000) != 0))
    };
    eprintln!(
        "GPUI {kind:?} private HWND={} PID={pid}, cancel={cancel}",
        hwnd as usize
    );
    if cancel {
        if scenario("caption-close") || scenario("system-close") {
            // Send to this test process on the private desktop only. This
            // exercises GPUI's real window procedure, not just the Escape path.
            let (message, param) = if scenario("system-close") {
                // SC_CLOSE is a system-menu action. A freshly visible HWND can
                // answer WM_NULL before its first frame / menu is interactive.
                // Exercise the command after the same settling interval used
                // by keyboard selection, and verify its real input queue.
                std::thread::sleep(Duration::from_millis(250));
                let mut info = GUITHREADINFO {
                    cbSize: size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                let tid = unsafe { GetWindowThreadProcessId(hwnd, null_mut()) };
                if tid == 0
                    || unsafe { GetGUIThreadInfo(tid, &mut info) } == 0
                    || info.hwndActive != hwnd
                    || info.hwndFocus != hwnd
                    || unsafe { IsWindowEnabled(hwnd) } == 0
                {
                    return false;
                }
                (WM_SYSCOMMAND, SC_CLOSE as usize)
            } else {
                (WM_CLOSE, 0)
            };
            eprintln!("picker system close {message:#x} {param:#x}");
            return owns(hwnd) && unsafe { PostMessageW(hwnd, message, param, 0) != 0 };
        }
        return key(0x1b, 0x01);
    }
    // Directory contents arrive asynchronously. Let the new window process
    // its initial frame before selecting the first matching ZIP.
    if scenario("prefill") {
        std::thread::sleep(Duration::from_millis(250));
        if !key(0x74, 0x3f) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    } else if kind == Kind::Open {
        std::thread::sleep(Duration::from_millis(250));
        if scenario("live") {
            let Some(folder) = std::env::var_os("FILESKIFF_SHELL_TEST_ROOT") else {
                return false;
            };
            let folder = Path::new(&folder);
            for file in ["00 a.txt", "00 new 中文.zip"] {
                if std::fs::File::create_new(folder.join(file)).is_err() {
                    return false;
                }
            }
            // Only the ZIP should appear, even after a watcher refresh.
            std::thread::sleep(Duration::from_millis(950));
        }
        if !key(0x28, 0x150) {
            return false;
        }
    }
    // Folder accepts the current directory. Save reuses the original name,
    // pointing to an existing fixture whose bytes must remain unchanged.
    key(0x0d, 0x1c)
}

// Optional real picker under --ignored. The desktop name is explicit: a
// process started on an elevated/system desktop or the current user desktop
// is never used as the UI automation target.
fn call_picker(case: &Case, expected: &str, before: &Snapshot, cancel: bool) -> Option<String> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0},
        System::Threading::*,
    };
    let mode = match case.kind {
        Kind::Open => "--pick-file",
        Kind::Save => "--save-file",
        Kind::Folder => "--pick-folder",
    };
    let location = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)?;
    let exe = location.join("FileSkiff.exe");
    let report = location.join(if cancel {
        "cancel.json"
    } else {
        "receipt.json"
    });
    let result = std::fs::File::create_new(&report).ok()?;
    // A NUL input would miss a shutdown deadlock: the resident holds this
    // writer until the picker has completely exited, even on cancellation.
    let (input, lifetime) = std::io::pipe().ok()?;
    let error = std::fs::File::create("NUL").ok()?;
    let mut desktop = wide(&format!("FileSkiff.DialogQA.{}", std::process::id()));
    let options = before.pick_options()?;
    let filter = options
        .filter
        .map(|f| format!(" --filter \"{f}\""))
        .unwrap_or_default();
    let name = options
        .name
        .map(|s| format!(" --name \"{s}\""))
        .unwrap_or_default();
    let folder = options.folder;
    let mut args = wide(&format!(
        "\"{}\" {mode} --initial-dir \"{folder}\" --index-root \"{folder}\"{filter}{name} --json --no-dialog --close-on-stdin-eof",
        exe.display()
    ));
    let process = unsafe {
        for handle in [
            result.as_raw_handle(),
            input.as_raw_handle(),
            error.as_raw_handle(),
        ] {
            if SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0 {
                return None;
            }
        }
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_mut_ptr(),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: input.as_raw_handle(),
            hStdOutput: result.as_raw_handle(),
            hStdError: error.as_raw_handle(),
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        if CreateProcessW(
            wide(&exe.to_string_lossy()).as_ptr(),
            args.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_NO_WINDOW,
            std::ptr::null(),
            wide(&location.to_string_lossy()).as_ptr(),
            &si,
            &mut pi,
        ) == 0
        {
            return None;
        }
        CloseHandle(pi.hThread);
        OwnedHandle::from_raw_handle(pi.hProcess)
    };
    drop((result, input, error));
    // A non-input desktop cannot exercise foreground transfer. Pair the two
    // real HWNDs here only after GPUI responds, keeping the guard through exit.
    let host = before.target;
    let mut guard = None;
    let ok = drive_gpui(process.as_raw_handle(), case.kind, cancel, || {
        if !unmasked(host) {
            return false;
        }
        guard = Guard::acquire(host, std::process::id());
        guard.is_some() && hidden(host)
    }) && unsafe { WaitForSingleObject(process.as_raw_handle(), 18500) == WAIT_OBJECT_0 };
    drop(guard);
    drop(lifetime);
    if !ok {
        unsafe {
            TerminateProcess(process.as_raw_handle(), 3);
        }
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).ok()?).ok()?;
    let mut status = u32::MAX;
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut status) } == 0 {
        return None;
    }
    if cancel {
        if status != 1
            || value["ok"] != false
            || value["cancelled"] != true
            || !value["paths"].as_array()?.is_empty()
        {
            return None;
        }
        eprintln!("{mode} cancelled; JSON and exit code 1 verified");
        return Some(String::new());
    }
    if status != 0 || value["ok"] != true || value["paths"].as_array()?.len() != 1 {
        return None;
    }
    let actual = value["paths"][0].as_str()?;
    if actual != expected {
        return None;
    }
    eprintln!("{mode} on private desktop returned expected path; verified JSON");
    Some(actual.into())
}
