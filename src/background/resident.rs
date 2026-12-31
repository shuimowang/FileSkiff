//! One message-only workload per profile. Use a hidden top-level window so
//! Explorer's TaskbarCreated broadcast can restore the notification icon.
use super::*;
use std::{cell::RefCell, ptr::null, sync::OnceLock};
use windows_sys::{
    Win32::{
        Foundation::{LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const TRAY: u32 = WM_APP + 170;
const CHECK_EXIT: usize = 1;
const RESTORE_TRAY: usize = 2;
pub(super) const LANGUAGE: u32 = WM_APP + 171;
static RESTART: OnceLock<u32> = OnceLock::new();
thread_local! { static HOST:RefCell<Option<Host>>=const{RefCell::new(None)}; }

struct Host {
    module: crate::module_status::Registration,
    window: HWND,
    profile: Profile,
    tray: bool,
    quitting: Option<Instant>,
    win_e: Option<win_e::Binding>,
    dialogs: Option<dialogs::Binding>,
    desktop: surface::Surface,
    monitor: Option<std::sync::Arc<crate::monitor::Monitor>>,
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
        let title = t("青屿文件管理器", "FileSkiff");
        for (dest, c) in data.szTip.iter_mut().take(127).zip(title.encode_utf16()) {
            *dest = c;
        }
        unsafe { Shell_NotifyIconW(operation, &data) != 0 }
    }

    fn reload(&mut self) -> usize {
        // A managed EXE is valid only while its stable launcher points here.
        // Entry ownership was verified on startup. A concurrent package
        // sweep can hold the cache mutex, so don't reacquire it on every
        // window open or confuse a busy cache with a version change.
        let exe = env::current_exe().unwrap_or_default();
        if crate::update::managed_path(&exe)
            && packages::desktop::owned_launcher(&exe) != self.profile.target
        {
            return STOPPED;
        }
        let Ok((_, options)) = self.profile.read() else {
            return STOPPED;
        };
        // Win+E must work when there is no window to restore. Only a
        // user opt-out, standby exit or installation change should release it.
        if !options.win_e {
            self.win_e.take();
        }
        let watches = self.profile.watches();
        let mut result = if dialogs::Binding::apply(&mut self.dialogs, &options, &self.profile) {
            READY
        } else {
            DIALOG_UNAVAILABLE
        };
        if watches && self.monitor.is_none() {
            match monitor_pipe::listen(&self.profile, self.window) {
                Ok(service) => self.monitor = Some(service),
                Err(_) => result = 0,
            }
        }
        if !self.tray || !self.icon(NIM_MODIFY) {
            self.tray = self.icon(NIM_ADD);
        }
        if !self.tray {
            unsafe {
                SetTimer(self.window, RESTORE_TRAY, 4000, None);
            }
            if result == READY {
                result = NO_ICON;
            }
        }
        if options.win_e && !self.win_e.as_ref().is_some_and(win_e::Binding::active) {
            self.win_e.take();
            match win_e::Binding::install(self.window) {
                Ok(binding) => self.win_e = Some(binding),
                Err(code) => result = code,
            }
        }
        self.desktop.apply(self.window, &self.profile, &options);
        result
    }
    fn exit_app(&mut self) {
        if self.quitting.is_some() {
            return;
        }
        if !automation::close_windows(&self.profile.roots, true) {
            self.stop();
            return;
        }
        // Continue pumping the tray and monitor while a window asks about
        // ongoing operations. A refusal disarms this request immediately.
        self.quitting = Some(Instant::now());
        unsafe {
            SetTimer(self.window, CHECK_EXIT, 160, None);
        }
    }
    fn cancel_exit(&mut self) {
        self.quitting = None;
        unsafe {
            KillTimer(self.window, CHECK_EXIT);
        }
    }
    fn stop(&mut self) {
        self.win_e.take();
        self.dialogs.take();
        self.desktop.close();
        self.state = STOPPED;
        unsafe {
            PostMessageW(self.window, WM_CLOSE, 0, 0);
        }
    }

    fn summon(&mut self, monitor: bool) {
        if self.quitting.is_some() {
            return;
        }
        if automation::summon(&self.profile.roots, monitor) {
            self.pending = None;
            return;
        }
        if let Some((since, child)) = &mut self.pending
            && since.elapsed() < Duration::from_secs(10)
            && matches!(child.try_wait(), Ok(None))
        {
            return;
        }
        if let Ok(child) = start(false, &self.profile.roots, monitor) {
            unsafe {
                AllowSetForegroundWindow(child.id());
            }
            self.pending = Some((Instant::now(), child));
        }
    }
    fn handle(&mut self, message: u32, key: WPARAM, detail: LPARAM) -> LRESULT {
        match message {
            launch::OPEN => {
                if !self.profile.roots.is_empty()
                    || self.quitting.is_some()
                    || self.state == STOPPED
                {
                    return 0;
                }
                if let Some(child) = launch::accept(key, detail) {
                    unsafe { AllowSetForegroundWindow(child.id()) };
                    self.pending = Some((Instant::now(), child));
                    return 1;
                }
                return 0;
            }
            APPLY => {
                set_language(key);
                self.module.refresh();
                self.state = self.reload();
                if self.state == STOPPED {
                    self.stop();
                }
            }
            STATUS => (),
            MONITOR_READY => return self.monitor.is_some() as LRESULT,
            SHOW_MONITOR => self.summon(true),
            WATCH_COUNT => return self.monitor.as_ref().map_or(0, |m| m.active() as LRESULT),
            TRAY_ACTIVE => return self.tray as LRESULT,
            surface::STATE => return self.desktop.state() as LRESULT,
            surface::CONNECT => return self.desktop.accepts(key) as LRESULT,
            surface::ATTACHED => {
                let accepted = self.desktop.ready(key, detail as HWND);
                if accepted {
                    self.profile.desktop_attached();
                }
                return accepted as LRESULT;
            }
            surface::COUNTDOWN => {
                if self.tray && self.profile.roots.is_empty() && self.desktop.accepts(key) {
                    notifications::timer(self.window, detail);
                }
            }
            surface::STOP => {
                if self.desktop.accepts(key) {
                    return self.desktop.disable(&self.profile) as LRESULT;
                }
                return 0;
            }
            WM_TIMER if key == surface::TIMER => self.desktop.tick(&self.profile),
            CANCEL_EXIT => self.cancel_exit(),
            WM_TIMER if key == CHECK_EXIT && self.quitting.is_some() => {
                if !automation::close_windows(&self.profile.roots, false) {
                    self.cancel_exit();
                    self.stop();
                } else if self
                    .quitting
                    .is_some_and(|time| time.elapsed() > Duration::from_secs(120))
                {
                    self.cancel_exit();
                }
            }
            WM_TIMER if key == RESTORE_TRAY => {
                if self.tray || self.icon(NIM_ADD) {
                    self.tray = true;
                    unsafe {
                        KillTimer(self.window, RESTORE_TRAY);
                    }
                    if self.state == NO_ICON {
                        self.state = READY;
                    }
                }
            }
            TRAY if self.tray && key == 1 && detail as u32 == NIN_BALLOONUSERCLICK => {
                if notifications::monitor_clicked(self.window) {
                    self.summon(true)
                }
            }
            DIALOG_ACTIVE => {
                return self.dialogs.as_ref().is_some_and(dialogs::Binding::active) as LRESULT;
            }
            WIN_E_ACTIVE => {
                return self.win_e.as_ref().is_some_and(win_e::Binding::active) as LRESULT;
            }
            win_e::SUMMON => {
                if let Some(binding) = self.win_e.as_ref()
                    && binding.accepts(key)
                {
                    self.summon(false);
                }
            }
            LANGUAGE => {
                set_language(key);
                self.module.refresh();
                unsafe {
                    SetWindowTextW(
                        self.window,
                        wide(t("后台服务", "Background service")).as_ptr(),
                    );
                }
                self.desktop.notify(surface::RELOAD);
                if self.tray {
                    self.icon(NIM_MODIFY);
                }
            }
            TRAY if self.tray
                && key == 1
                && matches!(detail as u32, WM_LBUTTONUP | WM_LBUTTONDBLCLK) =>
            {
                self.summon(false)
            }
            _ if Some(&message) == RESTART.get() && message != 0 => {
                // Also retry if the shell was not ready at sign-in.
                self.tray = false;
                self.desktop.shell_restarted();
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
        self.desktop.close();
        self.win_e.take();
        self.dialogs.take();
        if let Some(monitor) = self.monitor.take() {
            monitor.shutdown();
        }
        if self.tray {
            self.icon(NIM_DELETE);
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
        AppendMenuW(
            menu,
            MF_STRING,
            3,
            wide(t("文件夹监控", "Folder monitor")).as_ptr(),
        );
        let recovery = dialogs::Recovery::available();
        if recovery.is_some() {
            AppendMenuW(
                menu,
                MF_STRING,
                4,
                wide(t("恢复系统文件窗口", "Restore system file dialog")).as_ptr(),
            );
        }
        let desktop = HOST.with(|slot| {
            slot.try_borrow()
                .ok()
                .and_then(|h| h.as_ref().map(|h| h.desktop.state()))
                .unwrap_or(0)
        });
        if matches!(desktop, 0 | surface::PAUSED) {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                7,
                wide(crate::shell_menu::restore::label()).as_ptr(),
            );
        }
        if desktop != 0 {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            if desktop == surface::ACTIVE {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    5,
                    wide(t(
                        "显示或隐藏图标和桌面组件",
                        "Show or hide icons and desktop widgets",
                    ))
                    .as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_STRING,
                6,
                wide(t("恢复 Windows 桌面", "Restore Windows desktop")).as_ptr(),
            );
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING,
            2,
            wide(t("退出青屿", "Exit FileSkiff")).as_ptr(),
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
                HOST.with(|slot| {
                    if let Ok(mut host) = slot.try_borrow_mut()
                        && let Some(host) = host.as_mut()
                    {
                        host.exit_app();
                    }
                });
            }
            3 => {
                PostMessageW(window, SHOW_MONITOR, 0, 0);
            }
            4 => {
                if let Some(ticket) = recovery {
                    ticket.request(window);
                }
            }
            5..=7 => {
                HOST.with(|slot| {
                    if let Ok(mut host) = slot.try_borrow_mut()
                        && let Some(host) = host.as_mut()
                    {
                        match picked {
                            5 => host.desktop.notify(surface::TOGGLE),
                            7 => host.profile.restore_from_tray(),
                            _ => {
                                host.desktop.disable(&host.profile);
                            }
                        }
                    }
                });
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
            | launch::OPEN
            | STATUS
            | MONITOR_READY
            | TRAY_ACTIVE
            | WATCH_COUNT
            | CANCEL_EXIT
            | WM_TIMER
            | SHOW_MONITOR
            | WIN_E_ACTIVE
            | DIALOG_ACTIVE
            | surface::STATE
            | surface::CONNECT
            | surface::ATTACHED
            | surface::STOP
            | surface::COUNTDOWN
            | TRAY
            | LANGUAGE
            | win_e::SUMMON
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
    if profile.roots.is_empty() {
        crate::desktop_host::recover_abandoned();
        let _ = std::thread::Builder::new()
            .name("fileskiff-menu-upgrade".into())
            .spawn(crate::shell_menu::migrate_legacy);
    }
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
            wide(t("后台服务", "Background service")).as_ptr(),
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
        let module = crate::module_status::register(
            window as isize,
            &profile.storage,
            crate::module_status::Role::Service,
        );
        let mut host = Host {
            module,
            window,
            profile,
            win_e: None,
            dialogs: None,
            desktop: surface::Surface::default(),
            monitor: None,
            tray: false,
            quitting: None,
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
