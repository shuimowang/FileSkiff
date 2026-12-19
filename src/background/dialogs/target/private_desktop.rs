//! Live shell test. The only windows it operates on are native dialogs
//! created on a brand new desktop. The interactive input desktop is untouched.
use super::super::{Bar, Choice, Pending, bar};
use super::*;
use std::cell::RefCell;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IBindCtx,
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_DONTADDTORECENT,
            FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog,
            IShellItem, SHCreateItemFromParsingName,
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
}
struct Case {
    kind: Kind,
    root: String,
    ticks: u32,
    step: u8,
    failure: String,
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
fn test_tick(case: &mut Case) {
    if case.ticks > 42 {
        eprintln!("failed step {}: {}", case.step, case.failure);
        std::process::exit(20);
    }
    case.ticks += 1;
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
        toolbar: false,
        keys: false,
        excluded: vec![],
        scoped: true,
        test_pid: Some(pid),
        language: "en",
    };
    let Some(target) = Target::probe(current, &cfg) else {
        case.failure = format!("failed detection {}", class(current));
        return;
    };
    if target.kind != case.kind {
        case.failure = format!("unexpected kind {:?}", target.kind);
        return;
    }
    let Some(snapshot) = target.snapshot(&cfg) else {
        case.failure = "snapshot failed".into();
        return;
    };
    if case.kind != Kind::Folder && snapshot.filter.as_deref() != Some("*.zip") {
        case.failure = format!("filter {:?}", snapshot.filter);
        return;
    }
    let chosen = format!("{}\\picked 中文.zip", case.root);
    let saved = format!("{}\\delivery.zip", case.root);
    let expected = if case.kind == Kind::Folder {
        case.root.as_str()
    } else if case.kind == Kind::Save {
        &saved
    } else {
        &chosen
    };
    if case.step == 0 {
        // In the isolated desktop, use the actual button's BM_CLICK and
        // native command dispatch. No input is sent to the user desktop.
        unsafe {
            let Some(mut strip) = Bar::create() else {
                case.failure = "toolbar creation".into();
                return;
            };
            strip.follow(target);
            let button = GetDlgItem(strip.hwnd, 102);
            let mut event = MSG::default();
            let shown = IsWindowVisible(button) != 0;
            SendMessageW(button, BM_CLICK, 0, 0);
            let got = PeekMessageW(&mut event, strip.hwnd, bar::CLICK, bar::CLICK, PM_REMOVE) != 0;
            let accepted = strip.pressed(&event) && event.wParam == 102;
            let focused = GetActiveWindow() == current;
            if !shown || !got || !accepted || !focused {
                case.failure =
                    format!("toolbar shown={shown} got={got} accepted={accepted} focus={focused}");
                return;
            }
        }
        if target.navigate(&case.root).is_none() {
            case.failure = "address edit failed".into();
            return;
        }
        case.step = 1;
        return;
    }
    if case.step == 1 {
        if snapshot.folder.as_deref() != Some(&case.root) {
            case.failure = "waiting for navigation".into();
            return;
        }
        if case.kind == Kind::Save && snapshot.text != "initial.zip" {
            case.failure = "save name changed".into();
            return;
        }
        let mut delayed = Pending {
            before: snapshot.clone(),
            reply: std::sync::mpsc::channel().1,
            choice: Some(Choice {
                path: "stale".into(),
                child: 0,
                finished: std::time::Instant::now() - std::time::Duration::from_secs(2),
            }),
        };
        if delayed.waiting(&cfg)
            || text(target.input as HWND).as_deref() != Some(snapshot.text.as_str())
        {
            case.failure = "expired result".into();
            return;
        }
        let verified = if std::env::var_os("FILESKIFF_SHELL_TEST_PORT").is_some() {
            let Some(ok) = call_picker(case, expected, &snapshot) else {
                case.failure = "picker integration".into();
                case.ticks = 99;
                return;
            };
            ok
        } else {
            expected.to_owned()
        };
        let mut current = Pending {
            before: snapshot,
            reply: std::sync::mpsc::channel().1,
            choice: Some(Choice {
                path: verified,
                child: 0,
                finished: std::time::Instant::now(),
            }),
        };
        if current.waiting(&cfg) || text(target.input as HWND).as_deref() != Some(expected) {
            case.failure = "receipt".into();
            return;
        }
        case.step = 2;
        return;
    }
    if snapshot.text != expected {
        case.failure = "readback mismatch".into();
        return;
    }
    let mut excluded = cfg;
    if let Ok(p) = std::env::current_exe()
        && let Some(name) = p.file_name()
    {
        excluded
            .excluded
            .push(name.to_string_lossy().to_lowercase());
        if Target::probe(current, &excluded).is_some() {
            case.failure = "exclusion ignored".into();
            return;
        }
    }
    eprintln!(
        "{:?} toolbar click, navigation, identity, expiry, filename, filter and exclusion passed",
        case.kind
    );
    std::process::exit(0);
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
                    pszName: w!("ZIP (*.zip)"),
                    pszSpec: w!("*.zip"),
                }])
                .unwrap();
            dialog.SetFileName(w!("initial.zip")).unwrap();
        }
        dialog.SetOptions(flags).unwrap();
        let dir = wide(&root.parent().unwrap().to_string_lossy());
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
        panic!("Dialog closed unexpectedly: {result:?}");
    }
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
        private(kind, root);
        panic!("private run exited prematurely");
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Fixture");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("picked 中文.zip"), b"private placeholder").unwrap();
    let mut errors = vec![];
    for kind in [Kind::Open, Kind::Save, Kind::Folder] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["three_shell_dialogs", "--ignored", "--nocapture"])
            .env("FILESKIFF_SHELL_TEST_KIND", format!("{kind:?}"))
            .env("FILESKIFF_SHELL_TEST_ROOT", &root)
            .env_remove("FILESKIFF_SHELL_TEST_PORT");
        let mut timeout = 10;
        if std::env::var("FILESKIFF_SHELL_TEST_E2E").as_deref() == Ok("1") {
            let source = std::env::var_os("FILESKIFF_COMMAND_TEST_EXE").unwrap();
            let profile = temp.path().join(format!("{kind:?}-test"));
            std::fs::create_dir(&profile).unwrap();
            std::fs::copy(source, profile.join("FileSkiff.exe")).unwrap();
            let port = std::net::TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            command
                .env("LOCALAPPDATA", &profile)
                .env("TEMP", &profile)
                .env("TMP", &profile)
                .env("WEBVIEW2_USER_DATA_FOLDER", profile.join("WebView"))
                .env(
                    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                    format!("--remote-debugging-port={port}"),
                )
                .env("FILESKIFF_SHELL_TEST_PORT", port.to_string());
            timeout = 34;
        }
        let mut child = command.spawn().unwrap();
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                if !status.success() {
                    errors.push(kind);
                }
                break;
            }
            if start.elapsed().as_secs() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                errors.push(kind);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    assert!(errors.is_empty(), "{errors:?}");
}

// Optional real picker under --ignored. The desktop name is explicit: a
// process started on an elevated/system desktop or the current user desktop
// is never used as the UI automation target.
fn call_picker(case: &Case, expected: &str, before: &Snapshot) -> Option<String> {
    use std::os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    };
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
    let report = location.join("receipt.json");
    let result = std::fs::File::create_new(&report).ok()?;
    let input = std::fs::File::open("NUL").ok()?;
    let error = std::fs::File::create("NUL").ok()?;
    let mut desktop = wide(&format!("FileSkiff.DialogQA.{}", std::process::id()));
    let filter = before
        .filter
        .as_deref()
        .map(|f| format!(" --filter \"{f}\""))
        .unwrap_or_default();
    let name = if case.kind == Kind::Save {
        format!(" --name \"{}\"", before.text)
    } else {
        String::new()
    };
    let folder = before.folder.as_ref()?;
    let mut args = wide(&format!(
        "\"{}\" {mode} --initial-dir \"{folder}\" --index-root \"{folder}\"{filter}{name} --json --no-dialog",
        exe.display()
    ));
    let process = unsafe {
        for file in [&result, &input, &error] {
            if SetHandleInformation(
                file.as_raw_handle(),
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ) == 0
            {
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
    let mut driver = std::process::Command::new("node")
        .args([
            "--input-type=module",
            "--eval",
            include_str!("picker_probe.mjs"),
            "--",
        ])
        .arg(std::env::var("FILESKIFF_SHELL_TEST_PORT").ok()?)
        .arg(&case.root)
        .arg(expected)
        .arg(format!("{:?}", case.kind))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let ok = unsafe { WaitForSingleObject(process.as_raw_handle(), 18500) == WAIT_OBJECT_0 };
    if !ok {
        unsafe {
            TerminateProcess(process.as_raw_handle(), 3);
        }
        let _ = driver.kill();
        let _ = driver.wait();
        return None;
    }
    if !driver.wait().ok()?.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).ok()?).ok()?;
    if value["ok"] != true || value["paths"].as_array()?.len() != 1 {
        return None;
    }
    let actual = value["paths"][0].as_str()?;
    if actual != expected {
        return None;
    }
    eprintln!("{mode} on private desktop returned expected path; verified JSON");
    Some(actual.into())
}
