use super::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    ICC_LISTVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};

#[test]
fn bounds_preserve_negative_monitor_origins_and_taskbar_insets() {
    let area = Bounds {
        x: -1280,
        y: -40,
        width: 3200,
        height: 1120,
    };
    let left = Bounds {
        x: -1280,
        y: -40,
        width: 1280,
        height: 960,
    };
    let work = Bounds {
        x: -1220,
        y: -40,
        width: 1220,
        height: 960,
    };
    let right = Bounds {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    assert_eq!(left.clip_to(area), Some(left));
    assert_eq!(work.clip_to(left), Some(work));
    assert_eq!(work.x - area.x, 60);
    assert_eq!(right.x - area.x, 1280);
    assert_eq!(right.y - area.y, 40);
    assert_eq!(right.clip_to(left), None);
}

#[test]
#[ignore = "reads Windows desktop geometry without changing visibility"]
fn inspect_system_desktop() {
    let shell = Shell::discover().expect("Explorer desktop host");
    let before = Bounds::client(shell.view).expect("desktop bounds");
    assert_eq!(parent().unwrap(), shell.view as isize);
    assert!(shell.icons().is_some());
    let screens = monitors();
    assert!(screens.iter().any(|m| m.primary));
    for screen in &screens {
        assert_eq!(screen.work.clip_to(before), Some(screen.work));
    }
    eprintln!(
        "desktop {} x {}, monitors {}, secondary assistant {}",
        before.width,
        before.height,
        screens.len(),
        assistant_running()
    );
    assert_eq!(Bounds::client(shell.view), Some(before));
}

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

fn new_window(parent: HWND, kind: *const u16, style: u32) -> HWND {
    let h = unsafe {
        CreateWindowExW(
            0,
            kind,
            w!("FileSkiff desktop test"),
            style,
            5,
            5,
            640,
            420,
            parent,
            null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    assert!(!h.is_null(), "{}", std::io::Error::last_os_error());
    h
}

/// No SwitchDesktop, input simulation or hidden changes to Explorer. The
/// worker cannot create windows until it has joined a brand-new non-input desktop.
#[test]
#[ignore = "requires Windows and permission to create a private desktop"]
fn isolated_desktop_window_order_and_recovery() {
    let name = crate::user_registry::wide(&format!(
        "FileSkiff.HostQA.{}.{:x}",
        std::process::id(),
        getrandom::u64().unwrap()
    ));
    let desk = unsafe {
        CreateDesktopW(
            name.as_ptr(),
            std::ptr::null(),
            null_mut(),
            0,
            0x01ff,
            std::ptr::null(),
        )
    } as usize;
    assert_ne!(desk, 0, "{}", std::io::Error::last_os_error());
    let outcome = std::thread::spawn(move || unsafe {
        assert_ne!(SetThreadDesktop(desk as *mut u8), 0);
        let cc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES,
        };
        assert_ne!(InitCommonControlsEx(&cc), 0);
        let root = new_window(
            null_mut(),
            w!("STATIC"),
            WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
        );
        let shell = Shell {
            view: root,
            pid: std::process::id(),
        };
        let icons = new_window(
            root,
            w!("SysListView32"),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
        );
        let other = new_window(null_mut(), w!("STATIC"), WS_POPUP | WS_VISIBLE);
        let icon_style = GetWindowLongW(icons, GWL_STYLE);
        let icon_area = Bounds::client(icons);
        assert!(Host::bind(other, shell).is_err());
        let overlay = new_window(root, w!("STATIC"), WS_CHILD | WS_CLIPSIBLINGS);
        let host = Host::bind(overlay, shell).unwrap();
        assert_eq!(IsWindowVisible(overlay), 0);
        let top_before = GetWindow(root, GW_HWNDPREV);
        host.layout(true, false).unwrap();
        host.shown.set(true);
        assert_eq!(GetParent(overlay), root);
        assert_eq!(
            GetWindowLongW(overlay, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST,
            0
        );
        assert_ne!(GetWindowLongW(overlay, GWL_STYLE) as u32 & WS_CHILD, 0);
        assert_eq!(Bounds::client(overlay), Bounds::client(root));
        assert_eq!(GetWindow(root, GW_HWNDPREV), top_before);
        assert!(host.above(icons));
        // Model the z-order/visibility sequence of showing and restoring
        // the desktop, without synthesizing the user's Win+D shortcut.
        ShowWindow(other, SW_HIDE);
        assert_ne!(IsWindowVisible(overlay), 0);
        ShowWindow(other, SW_SHOWNOACTIVATE);
        let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        assert_ne!(SetWindowPos(other, HWND_TOP, 0, 0, 0, 0, keep), 0);
        assert_ne!(SetWindowPos(icons, HWND_TOP, 0, 0, 0, 0, keep), 0);
        assert!(!host.above(icons));
        assert_ne!(
            SetWindowPos(
                root,
                null_mut(),
                0,
                0,
                818,
                523,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
            ),
            0
        );
        host.layout(true, false).unwrap();
        assert!(host.above(icons));
        assert_eq!(GetWindow(root, GW_HWNDPREV), other);
        assert_eq!(Bounds::client(root), Bounds::client(overlay));
        // Model the old WPF assistant reopening between two refresh ticks.
        let assistant_class = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: GetModuleHandleW(std::ptr::null()),
            lpszClassName: w!("HwndWrapper[KkjQuicker.Desktop;HostQA]"),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&assistant_class), 0);
        let assistant = new_window(
            root,
            assistant_class.lpszClassName,
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
        );
        let assistant_area = Bounds::client(assistant);
        assert_ne!(SetWindowPos(assistant, HWND_TOP, 0, 0, 0, 0, keep), 0);
        assert!(!host.above(icons));
        host.layout(true, false).unwrap();
        assert_eq!(GetTopWindow(root), overlay);
        assert_eq!(GetWindow(overlay, GW_HWNDNEXT), assistant);
        assert_eq!(GetWindow(assistant, GW_HWNDNEXT), icons);
        let hidden = new_window(root, assistant_class.lpszClassName, WS_CHILD);
        let intercept = new_window(root, w!("STATIC"), WS_VISIBLE | WS_CHILD);
        assert_ne!(IsWindowVisible(icons), 0);
        assert_ne!(IsWindowVisible(assistant), 0);
        assert_eq!(IsWindowVisible(hidden), 0);
        host.hide_icons().unwrap();
        assert_eq!(IsWindowVisible(icons), 0);
        assert_eq!(IsWindowVisible(assistant), 0);
        assert_ne!(IsWindowVisible(intercept), 0);
        assert_ne!(IsWindowVisible(root), 0);
        // A matching owner still exists. Startup recovery must not
        // interfere with the running instance.
        shell.recover();
        assert_eq!(IsWindowVisible(icons), 0);
        assert_eq!(IsWindowVisible(assistant), 0);
        assert!(shell.release(std::process::id() + 1));
        assert_eq!(IsWindowVisible(icons), 0);
        assert_eq!(IsWindowVisible(assistant), 0);
        host.restore();
        assert_ne!(IsWindowVisible(icons), 0);
        assert_ne!(IsWindowVisible(assistant), 0);
        assert_eq!(IsWindowVisible(hidden), 0);
        assert_eq!(GetWindowLongW(icons, GWL_STYLE), icon_style);
        // Simulate a marked window after both processes disappeared.
        // Do not depend on a particular PID being unused in this session.
        if let Some(gone) = (0..32)
            .map(|i| u32::MAX - 3 - i * 4)
            .find(|id| !crate::window_context::process_exists(*id))
        {
            assert!(shell.suppress(gone));
            assert_eq!(IsWindowVisible(icons), 0);
            shell.recover();
            assert_ne!(IsWindowVisible(icons), 0);
            assert_ne!(IsWindowVisible(assistant), 0);
            assert_eq!(IsWindowVisible(hidden), 0);
        }
        // Neither a previously hidden list nor an unrelated input or
        // wallpaper sibling may change visibility during restoration.
        ShowWindow(icons, SW_HIDE);
        host.hide_icons().unwrap();
        host.restore();
        assert_eq!(IsWindowVisible(icons), 0);
        assert_ne!(IsWindowVisible(intercept), 0);
        ShowWindow(icons, SW_SHOWNOACTIVATE);
        assert_ne!(DestroyWindow(intercept), 0);
        host.hide_icons().unwrap();
        // Simulate a crashed surface. The supervisor knows only the PID.
        assert_ne!(DestroyWindow(overlay), 0);
        assert!(shell.release(std::process::id()));
        assert_eq!(IsWindowVisible(hidden), 0);
        assert_ne!(DestroyWindow(hidden), 0);
        host.restore();
        assert!(shell.release(std::process::id()));
        assert_eq!(GetTopWindow(root), assistant);
        assert_eq!(GetWindow(assistant, GW_HWNDNEXT), icons);
        assert_eq!(Bounds::client(assistant), assistant_area);
        assert_ne!(IsWindowVisible(assistant), 0);
        assert_ne!(DestroyWindow(assistant), 0);
        assert_ne!(
            UnregisterClassW(assistant_class.lpszClassName, assistant_class.hInstance),
            0
        );
        assert_eq!(GetTopWindow(root), icons);
        assert_eq!(GetWindowLongW(icons, GWL_STYLE), icon_style);
        assert_eq!(Bounds::client(icons), icon_area);
        assert_ne!(IsWindowVisible(icons), 0);
        assert!(host.layout(true, false).is_err());
        let next = new_window(root, w!("STATIC"), WS_CHILD);
        let rebound = Host::bind(next, shell).unwrap();
        rebound.layout(true, false).unwrap();
        assert_ne!(DestroyWindow(root), 0);
        assert_eq!(IsWindow(next), 0);
        assert!(rebound.layout(true, false).is_err());
        assert_ne!(DestroyWindow(other), 0);
    })
    .join();
    let closed = unsafe { CloseDesktop(desk as *mut u8) };
    outcome.unwrap();
    assert_ne!(closed, 0);
}
