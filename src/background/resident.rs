//! One message-only workload per profile. Use a hidden top-level window so
//! Explorer's TaskbarCreated broadcast can restore the notification icon.
use super::*;
use std::{cell::RefCell, ptr::null, sync::OnceLock};
use windows_sys::{
    Win32::{
        Foundation::{LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey},
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const TRAY: u32 = WM_APP + 170;
const CHECK_WINDOWS: usize = 32;
pub(super) const LANGUAGE: u32 = WM_APP + 171;
static RESTART: OnceLock<u32> = OnceLock::new();
thread_local! { static HOST:RefCell<Option<Host>>=const{RefCell::new(None)}; }

struct Host {
    window: HWND,
    profile: Profile,
    tray: bool,
    key: Option<(i32, String)>,
    win_e: Option<win_e::Binding>,
    marker: Vec<u16>,
    window_only: bool,
    pending: Option<(Instant, Child)>,
    state: usize,
}

impl Host {
    fn icon(&self, operation: u32) -> bool {
        let icon = unsafe { LoadIconW(GetModuleHandleW(null()), 1_usize as _) };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: if icon.is_null() {
                unsafe { LoadIconW(null_mut(), IDI_APPLICATION) }
            } else {
                icon
            },
            ..Default::default()
        };
        let mut title = t("青屿文件管理器", "FileSkiff").to_string();
        if let Some((_, key)) = &self.key {
            title.push_str("  ·  ");
            title.push_str(key);
        }
        for (dest, c) in data.szTip.iter_mut().take(127).zip(title.encode_utf16()) {
            *dest = c;
        }
        unsafe { Shell_NotifyIconW(operation, &data) != 0 }
    }

    fn reload(&mut self) -> usize {
        // A managed EXE is valid only while its stable launcher points here.
        if crate::update::managed_path(&env::current_exe().unwrap_or_default())
            && packages::desktop::launcher(None) != self.profile.target
        {
            return STOPPED;
        }
        let Ok((_, options)) = self.profile.read() else {
            return STOPPED;
        };
        let window_only = !options.keep_alive(self.profile.startup().unwrap_or(false));
        self.window_only = window_only;
        if !options.win_e {
            self.win_e.take();
            unsafe {
                KillTimer(self.window, CHECK_WINDOWS);
            }
        }
        if window_only && (!options.win_e || !win_e::windows_open(&self.marker)) {
            return STOPPED;
        }
        let old = self.key.as_ref().map_or("", |(_, k)| k.as_str());
        let mut result = READY;
        if old != options.hotkey {
            // Acquire the replacement before releasing the working binding.
            let id = if self.key.as_ref().is_some_and(|(id, _)| *id == 1) {
                2
            } else {
                1
            };
            if options.hotkey.is_empty()
                || keys::parse(&options.hotkey).is_some_and(|(mods, vk)| unsafe {
                    RegisterHotKey(self.window, id, mods, vk) != 0
                })
            {
                if let Some((prior, _)) = self.key.take() {
                    unsafe {
                        UnregisterHotKey(self.window, prior);
                    }
                }
                if !options.hotkey.is_empty() {
                    self.key = Some((id, options.hotkey));
                }
            } else {
                result = CONFLICT;
            }
        }
        if options.tray {
            if !self.tray || !self.icon(NIM_MODIFY) {
                self.tray = self.icon(NIM_ADD);
                if !self.tray && result == READY {
                    result = NO_ICON;
                }
            }
        } else if self.tray {
            self.icon(NIM_DELETE);
            self.tray = false;
        }
        if options.win_e {
            if let Some(ref binding) = self.win_e
                && binding.active()
            {
                binding.scope(window_only);
            } else {
                self.win_e.take();
                match win_e::Binding::install(self.window, self.marker.clone(), window_only) {
                    Ok(binding) => self.win_e = Some(binding),
                    Err(code) => result = code,
                }
            }
            // A normal close sends RECHECK immediately. This timer only
            // reaps a window-only worker if a GUI process died abruptly.
            unsafe {
                if window_only {
                    SetTimer(self.window, CHECK_WINDOWS, 3000, None);
                } else {
                    KillTimer(self.window, CHECK_WINDOWS);
                }
            }
        }
        result
    }
    fn stop(&mut self) {
        self.win_e.take();
        self.state = STOPPED;
        unsafe {
            KillTimer(self.window, CHECK_WINDOWS);
            PostMessageW(self.window, WM_CLOSE, 0, 0);
        }
    }

    fn summon(&mut self) {
        if automation::summon(&self.profile.roots) {
            self.pending = None;
            return;
        }
        if let Some((since, child)) = &mut self.pending
            && since.elapsed() < Duration::from_secs(10)
            && matches!(child.try_wait(), Ok(None))
        {
            return;
        }
        if let Ok(child) = start(false, &self.profile.roots, None) {
            unsafe {
                AllowSetForegroundWindow(child.id());
            }
            self.pending = Some((Instant::now(), child));
        }
    }
    fn handle(&mut self, message: u32, key: WPARAM, detail: LPARAM) -> LRESULT {
        match message {
            APPLY => {
                set_language(key);
                self.state = self.reload();
                if self.state == STOPPED {
                    self.stop();
                }
            }
            STATUS => (),
            WIN_E_ACTIVE => {
                return self.win_e.as_ref().is_some_and(win_e::Binding::active) as LRESULT;
            }
            win_e::SUMMON => {
                if let Some(binding) = self.win_e.as_ref()
                    && binding.accepts(key)
                {
                    if binding.window_only() && !win_e::windows_open(&self.marker) {
                        self.stop();
                    } else {
                        self.summon();
                    }
                }
            }
            win_e::RECHECK | WM_TIMER if message == win_e::RECHECK || key == CHECK_WINDOWS => {
                if self.window_only && !win_e::windows_open(&self.marker) {
                    self.stop();
                }
            }
            LANGUAGE => {
                set_language(key);
                if self.tray {
                    self.icon(NIM_MODIFY);
                }
            }
            WM_HOTKEY => {
                if self.key.as_ref().is_some_and(|(id, _)| *id == key as i32) {
                    self.summon();
                }
            }
            TRAY if self.tray
                && key == 1
                && matches!(detail as u32, WM_LBUTTONUP | WM_LBUTTONDBLCLK) =>
            {
                self.summon()
            }
            _ if Some(&message) == RESTART.get() && message != 0 => {
                // Also retry if the shell was not ready at sign-in.
                self.tray = false;
                self.state = self.reload();
                if self.state == STOPPED {
                    self.stop();
                }
            }
            _ => return 0,
        }
        self.state as LRESULT
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.win_e.take();
        if self.tray {
            self.icon(NIM_DELETE);
        }
        if let Some((id, _)) = self.key.take() {
            unsafe {
                UnregisterHotKey(self.window, id);
            }
        }
    }
}

fn menu(window: HWND) {
    // The shell owns the nested menu loop. Do not hold a RefCell borrow
    // across TrackPopupMenu (it can dispatch a settings refresh or shutdown).
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(
            menu,
            MF_STRING,
            1,
            wide(t("打开青屿", "Open FileSkiff")).as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING,
            2,
            wide(t("退出后台", "Exit standby")).as_ptr(),
        );
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        SetForegroundWindow(window);
        let picked = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            point.x,
            point.y,
            0,
            window,
            null(),
        );
        DestroyMenu(menu);
        match picked {
            1 => {
                PostMessageW(window, TRAY, 1, WM_LBUTTONUP as isize);
            }
            2 => {
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
            _ => {
                PostMessageW(window, WM_NULL, 0, 0);
            }
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE || msg == WM_ENDSESSION && w != 0 {
        HOST.with(|slot| {
            if let Ok(mut state) = slot.try_borrow_mut() {
                state.take();
            }
        });
        unsafe {
            DestroyWindow(window);
        }
        return 0;
    }
    if msg == WM_DESTROY {
        unsafe {
            PostQuitMessage(0);
        }
        return 0;
    }
    if msg == TRAY && w == 1 && l as u32 == WM_RBUTTONUP {
        menu(window);
        return 0;
    }
    if matches!(
        msg,
        APPLY
            | STATUS
            | WIN_E_ACTIVE
            | WM_HOTKEY
            | TRAY
            | LANGUAGE
            | win_e::SUMMON
            | win_e::RECHECK
            | WM_TIMER
    ) || Some(&msg) == RESTART.get()
    {
        return HOST.with(|slot| {
            let Ok(mut state) = slot.try_borrow_mut() else {
                return 0;
            };
            state.as_mut().map_or(0, |host| host.handle(msg, w, l))
        });
    }
    unsafe { DefWindowProcW(window, msg, w, l) }
}

pub(super) fn run(profile: Profile) -> Result<()> {
    let _instance = Lock::take(&format!(
        r"Local\FileSkiff.Standby.Owner.{}",
        &profile.id[..32]
    ))?;
    let class = wide(&profile.class());
    unsafe {
        let instance = GetModuleHandleW(null());
        let class_info = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&class_info) == 0 {
            return Err(unavailable());
        }
        RESTART.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            w!("FileSkiff"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err(unavailable());
        }
        let mut host = Host {
            window,
            marker: win_e::marker(&profile),
            window_only: false,
            profile,
            win_e: None,
            tray: false,
            key: None,
            pending: None,
            state: STOPPED,
        };
        host.state = host.reload();
        if host.state == STOPPED {
            DestroyWindow(window);
            return Ok(());
        }
        HOST.with(|slot| *slot.borrow_mut() = Some(host));
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        HOST.with(|slot| {
            slot.borrow_mut().take();
        });
    }
    Ok(())
}
