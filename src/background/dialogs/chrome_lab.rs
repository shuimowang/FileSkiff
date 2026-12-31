//! Isolated integration gate. Test builds only. An ordinary/interactive
//! desktop can never opt into this test by setting an environment variable.
use super::*;
use serde_json::json;
use std::{ffi::c_void, fs, path::PathBuf};

#[link(name = "user32")]
unsafe extern "system" {
    fn GetThreadDesktop(tid: u32) -> *mut u8;
    fn GetUserObjectInformationW(
        object: *mut u8,
        index: i32,
        data: *mut c_void,
        bytes: u32,
        needed: *mut u32,
    ) -> i32;
}
fn lab_name(tid: u32) -> Option<String> {
    let mut name = [0u16; 128];
    let mut used = 0;
    if unsafe {
        GetUserObjectInformationW(
            GetThreadDesktop(tid),
            2,
            name.as_mut_ptr().cast(),
            256,
            &mut used,
        )
    } == 0
    {
        return None;
    }
    let text = String::from_utf16(name.split(|ch| *ch == 0).next()?).ok()?;
    let suffix = text.strip_prefix("FS-Chrome-")?;
    (suffix.len() == 32 && suffix.bytes().all(|c| c.is_ascii_hexdigit())).then_some(text)
}

pub(super) fn private_active(hwnd: HWND) -> bool {
    if env::var("FILESKIFF_QA_CHROME_HWND")
        .ok()
        .and_then(|n| n.parse::<isize>().ok())
        != Some(hwnd as isize)
    {
        return false;
    }
    let Some(desk) = lab_name(unsafe { GetCurrentThreadId() }) else {
        return false;
    };
    let tid = unsafe { GetWindowThreadProcessId(hwnd, null_mut()) };
    if tid == 0 || lab_name(tid) != Some(desk) {
        return false;
    }
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(tid, &mut info) != 0 && info.hwndActive == hwnd }
}

#[test]
#[ignore = "requires a fresh, non-input FS-Chrome test desktop and synthetic HTML file picker"]
fn chrome_roundtrip() {
    let hwnd = env::var("FILESKIFF_QA_CHROME_HWND")
        .unwrap()
        .parse::<isize>()
        .unwrap() as HWND;
    assert!(private_active(hwnd), "not an active private test dialog");
    let dir = PathBuf::from(env::var_os("FILESKIFF_QA_CHROME_DIR").unwrap());
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("session-")
    );
    if env::var("FILESKIFF_QA_MODE").as_deref() == Ok("arrival") {
        arrival(hwnd, &dir);
        return;
    }
    let cfg = Config::default();
    let target = Target::probe(hwnd, &cfg).expect("standard file window");
    if env::var_os("FILESKIFF_QA_PLACEMENT").is_some() {
        let frame =
            crate::native_picker::test_picker_frame(hwnd).expect("a valid owner or monitor");
        fs::write(dir.join("placement.json"), json!(frame).to_string()).unwrap();
    }
    if let Ok(expected) = env::var("FILESKIFF_QA_BROWSER") {
        assert_eq!(target.application().as_deref(), Some(expected.as_str()));
    }
    let before = target.snapshot(&cfg).unwrap();
    let kind = match target.kind {
        Kind::Open => "open",
        Kind::Save => "save",
        Kind::Folder => "folder",
    };
    if let Ok(expected) = env::var("FILESKIFF_QA_KIND") {
        assert_eq!(kind, expected);
    }
    let options = before.pick_options().unwrap_or_else(|| {
        panic!(
            "unsupported dialog: {kind}, has folder={}, filter={:?}, suggested name units={}",
            before.folder.is_some(),
            before.filter,
            before.text.encode_utf16().count()
        )
    });
    let caller = target.caller();
    let grant = multi::Grant::probe(target, caller);
    let cap = json!({"kind":kind,"name":options.name,"folder":options.folder,"multiple":grant.is_some(),"filter":options.filter,"marker":marker(&before)});
    let file = dir.join("capability.json");
    let mode = env::var("FILESKIFF_QA_MODE").unwrap();
    if mode == "probe" {
        let mut gate = AutoGate::default();
        let now = Instant::now();
        assert!(!gate.ready(target, Some(&before), now));
        assert!(gate.ready(target, Some(&before), now + Duration::from_millis(32)));
        fs::write(file, cap.to_string()).unwrap();
        return;
    }
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(file).unwrap()).unwrap(),
        cap
    );
    let raw = fs::read(dir.join("receipt.json")).unwrap();
    if mode == "cancel" {
        assert!(matches!(
            multi::receive(&before, grant, 1, &raw),
            Some(Decision::Cancel)
        ));
        assert!(target.apply(&before, None, &cfg, || true, caller));
        return;
    }
    let root = dir.join("Samples").canonicalize().unwrap();
    let paths = crate::strings(&serde_json::from_slice(&raw).unwrap(), "paths").unwrap();
    for path in &paths {
        let path = crate::picker::absolute(path).unwrap();
        if target.kind == Kind::Save {
            assert!(
                path.parent()
                    .unwrap()
                    .canonicalize()
                    .unwrap()
                    .starts_with(&root)
            );
            assert!(path.file_name().is_some());
            if let Ok(meta) = fs::symlink_metadata(&path) {
                use std::os::windows::fs::MetadataExt;
                assert!(meta.is_file() && meta.file_attributes() & 0x400 == 0);
            }
        } else {
            assert!(path.canonicalize().unwrap().starts_with(&root));
        }
    }
    let selection = multi::receive(&before, grant, 0, &raw);
    if mode == "reject" {
        assert!(grant.is_none() && paths.len() > 1 && selection.is_none());
        assert!(target.snapshot(&cfg).as_ref() == Some(&before));
        return;
    }
    assert_eq!(mode, "apply");
    let chosen = match selection.unwrap() {
        Decision::Choose(s) => s,
        Decision::Multiple(s, g) if g.current(target) => s,
        _ => panic!("no matching selection"),
    };
    assert!(target.apply(&before, Some(&chosen), &cfg, || true, caller));
}

// On a non-input desktop the active window belongs to a different
// input queue. Sample the real signature without touching the window's
// styles. The production guard always checks GetForegroundWindow itself.
fn arrival(hwnd: HWND, dir: &Path) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    let cfg = Config {
        auto: true,
        ..Config::default()
    };
    let browser = target::browser_window(hwnd, &cfg).expect("isolated browser");
    let mut excluded = cfg.clone();
    excluded.excluded = vec!["msedge.exe".to_string(), "chrome.exe".to_string()];
    assert!(target::browser_window(hwnd, &excluded).is_none());
    assert!(target::browser_window(hwnd, &Config::default()).is_none());
    assert!(Target::constructing(browser, hwnd, &cfg).is_none());
    fs::write(dir.join("probe-ready"), b"ready").unwrap();
    let start = Instant::now();
    while unsafe { IsWindowEnabled(hwnd) != 0 } {
        assert!(start.elapsed() < Duration::from_secs(10) && browser.exists());
        thread::sleep(Duration::from_millis(5));
    }
    let disabled = Instant::now();
    let mut earliest = None;
    let mut shot = None;
    let mut at = None;
    loop {
        assert!(disabled.elapsed() < Duration::from_secs(6) && browser.exists());
        assert!(Target::constructing(browser, null_mut(), &cfg).is_none());
        if earliest.is_none()
            && let Some(identity) = Target::constructing(browser, hwnd, &cfg)
        {
            earliest = Some((identity, disabled.elapsed().as_millis() as u64));
        }
        let mut h: HWND = null_mut();
        loop {
            h = unsafe {
                FindWindowExW(
                    null_mut(),
                    h,
                    windows_sys::core::w!("#32770"),
                    std::ptr::null(),
                )
            };
            if h.is_null() {
                break;
            }
            if unsafe { GetWindow(h, GW_OWNER) == hwnd && IsWindowVisible(h) != 0 } {
                at.get_or_insert(disabled.elapsed().as_millis() as u64);
                if let Some(s) = Target::sample(h, &cfg)
                    && s.pick_options().is_some()
                    && s.target.caller() == Some(browser)
                {
                    shot = Some(s);
                }
                break;
            }
        }
        if let Some(first) = &shot {
            assert_eq!(first.target.kind, Kind::Save);
            if let Some((known, _)) = earliest {
                assert_eq!(known, first.target.identity());
            }
            let elapsed = disabled.elapsed().as_millis() as u64;
            assert!(Target::constructing(browser, hwnd, &cfg).is_none());
            let result = json!({"hiddenSignature":earliest.map(|(_,ms)|ms),"visible":at,"options":elapsed,"sameOwner":true});
            fs::write(dir.join("arrival.json"), result.to_string()).unwrap();
            return;
        }
        thread::sleep(Duration::from_millis(12));
    }
}
