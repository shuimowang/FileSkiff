//! Opt-in handoff of newly shown Windows File Explorer windows.
//! No shell associations are changed. Only the user's own Explorer frame
//! can be handed off, and only once FileSkiff confirms the exact target.
mod dispatch;
mod inspect;

use super::{Options, Profile};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        System::SystemInformation::GetTickCount64,
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Folder(PathBuf, Vec<PathBuf>),
    Home,
}

#[derive(Clone, Copy, PartialEq)]
struct Routes {
    folders: bool,
    home: bool,
}
impl Routes {
    fn accepts(self, target: &Target) -> bool {
        match target {
            Target::Folder(..) => self.folders,
            Target::Home => self.home,
        }
    }
}

struct Opened {
    hwnd: isize,
    pid: u32,
    since: Instant,
    current: Arc<AtomicBool>,
}
struct Observer {
    hook: HWINEVENTHOOK,
    foreground: HWINEVENTHOOK,
    frames: HashMap<isize, Arc<AtomicBool>>,
    send: mpsc::SyncSender<Opened>,
}

thread_local! {static OBSERVER:RefCell<Option<Observer>>=const{RefCell::new(None)};}

fn cabinet(h: HWND) -> bool {
    let mut s = [0u16; 32];
    let n = unsafe { GetClassNameW(h, s.as_mut_ptr(), s.len() as i32) };
    n > 0
        && s[..n as usize]
            .iter()
            .copied()
            .eq("CabinetWClass".encode_utf16())
}

fn shell_pid(h: HWND) -> Option<u32> {
    unsafe {
        let mut pid = 0;
        if h.is_null()
            || GetAncestor(h, GA_ROOT) != h
            || GetWindowThreadProcessId(h, &mut pid) == 0
            || pid == 0
        {
            return None;
        }
        Some(pid)
    }
}

unsafe extern "system" fn event(
    hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    time: u32,
) {
    if hwnd.is_null() || object != 0 || child != 0 {
        return;
    }
    let key = hwnd as isize;
    OBSERVER.with(|state| {
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        let Some(obs) = state
            .as_mut()
            .filter(|o| o.hook == hook || o.foreground == hook)
        else {
            return;
        };
        if event == EVENT_OBJECT_DESTROY {
            if let Some(flag) = obs.frames.remove(&key) {
                flag.store(false, Ordering::Release);
            }
            return;
        }
        if !matches!(event, EVENT_OBJECT_SHOW | EVENT_SYSTEM_FOREGROUND)
            || obs.frames.contains_key(&key)
            || !cabinet(hwnd)
        {
            return;
        }
        let Some(pid) = shell_pid(hwnd) else {
            return;
        };
        // Explorer may take focus while its preloaded frame is still hidden.
        // Do not consume the subsequent SHOW notification in that case.
        if event == EVENT_SYSTEM_FOREGROUND && unsafe { IsWindowVisible(hwnd) } == 0 {
            return;
        }
        let current = Arc::new(AtomicBool::new(true));
        obs.frames.insert(key, current.clone());
        let Some(age) = event_age(unsafe { GetTickCount64() } as u32, time) else {
            return;
        };
        // Dropped or late requests stay in Explorer. Never wait inside the callback.
        let _ = obs.send.try_send(Opened {
            hwnd: key,
            pid,
            since: Instant::now() - age,
            current,
        });
    });
}

fn event_age(now: u32, timestamp: u32) -> Option<Duration> {
    // WinEvent timestamps wrap at 32 bits and can lead the tick clock by
    // one timer quantum. Discard a queued event once the user could be working.
    let age = now.wrapping_sub(timestamp) as i32;
    (-32..=650)
        .contains(&age)
        .then(|| Duration::from_millis(age.max(0) as u64))
}

pub(super) struct Binding {
    routes: Routes,
    live: Arc<AtomicBool>,
    worker: JoinHandle<()>,
    hook: HWINEVENTHOOK,
    foreground: HWINEVENTHOOK,
}

impl Binding {
    pub(super) fn active(&self, home: bool) -> bool {
        !self.worker.is_finished()
            && self.live.load(Ordering::Acquire)
            && if home {
                self.routes.home
            } else {
                self.routes.folders
            }
    }
    pub(super) fn apply(slot: &mut Option<Self>, options: &Options, profile: &Profile) -> bool {
        let routes = Routes {
            folders: options.folder_open,
            home: options.explorer_launch,
        };
        if slot
            .as_ref()
            .is_some_and(|s| s.routes == routes && !s.worker.is_finished())
        {
            return true;
        }
        slot.take();
        if !routes.folders && !routes.home {
            return true;
        }
        if !profile.roots.is_empty() || !crate::window_context::ordinary_client() {
            return false;
        }
        let live = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::sync_channel(6);
        let (started, ready) = mpsc::sync_channel(1);
        let running = live.clone();
        let Ok(worker) = thread::Builder::new()
            .name("fileskiff-folder-open".into())
            .spawn(move || {
                unsafe {
                    if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                        .is_err()
                    {
                        return;
                    }
                }
                struct Apartment;
                impl Drop for Apartment {
                    fn drop(&mut self) {
                        unsafe { CoUninitialize() }
                    }
                }
                let _apt = Apartment;
                let Some(shell) = inspect::connect() else {
                    return;
                };
                if started.send(inspect::registered(&shell)).is_err() {
                    return;
                }
                drop(shell);
                while let Ok(item) = rx.recv() {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    handoff(item, routes, &running);
                }
            })
        else {
            return false;
        };
        let Ok(registered) = ready.recv_timeout(Duration::from_millis(1350)) else {
            return false;
        };
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_SHOW,
                null_mut(),
                Some(event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_null() {
            return false;
        }
        // Some Explorer launches publish the root only when it takes focus.
        // Both notifications go through the same one-shot frame registry.
        let foreground = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if foreground.is_null() {
            unsafe {
                UnhookWinEvent(hook);
            }
            return false;
        }
        let mut frames = HashMap::new();
        let mut h = null_mut();
        loop {
            h = unsafe { FindWindowExW(null_mut(), h, w!("CabinetWClass"), std::ptr::null()) };
            if h.is_null() || frames.contains_key(&(h as isize)) {
                break;
            }
            // Windows can pre-create a hidden CabinetWClass with no registered
            // Shell browser. It only becomes a user's window on its first SHOW.
            if protect_existing(
                unsafe { IsWindowVisible(h) != 0 || IsIconic(h) != 0 },
                registered.as_ref().map(|r| r.contains(&(h as isize))),
            ) {
                frames.insert(h as isize, Arc::new(AtomicBool::new(false)));
            }
        }
        OBSERVER.with(|state| {
            *state.borrow_mut() = Some(Observer {
                hook,
                foreground,
                frames,
                send: tx,
            })
        });
        *slot = Some(Self {
            routes,
            live,
            worker,
            hook,
            foreground,
        });
        true
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        unsafe {
            UnhookWinEvent(self.hook);
            UnhookWinEvent(self.foreground);
        }
        OBSERVER.with(|state| {
            if let Some(obs) = state.borrow_mut().take() {
                for flag in obs.frames.into_values() {
                    flag.store(false, Ordering::Release);
                }
            }
        });
    }
}

fn protect_existing(visible_or_minimized: bool, registered: Option<bool>) -> bool {
    visible_or_minimized || registered != Some(false)
}

fn sole_view(frame: isize, child: isize) -> bool {
    let h = frame as HWND;
    unsafe {
        if child == 0 || GetAncestor(child as HWND, GA_ROOT) != h {
            return false;
        }
        let first = FindWindowExW(h, null_mut(), w!("ShellTabWindowClass"), std::ptr::null());
        // Older versions of Explorer have a direct Shell view without tabs.
        if first.is_null() {
            return GetParent(child as HWND) == h;
        }
        IsChild(first, child as HWND) != 0
            && FindWindowExW(h, first, w!("ShellTabWindowClass"), std::ptr::null()).is_null()
    }
}

impl Opened {
    fn trusted_host(&self) -> bool {
        let mut shell = 0;
        unsafe {
            GetWindowThreadProcessId(GetShellWindow(), &mut shell);
        }
        shell != 0
            && (shell == self.pid || crate::window_context::same_shell_image(self.pid, shell))
    }

    fn valid(&self, live: &AtomicBool) -> bool {
        let h = self.hwnd as HWND;
        self.current.load(Ordering::Acquire)
            && live.load(Ordering::Acquire)
            && cabinet(h)
            && shell_pid(h) == Some(self.pid)
            && unsafe {
                IsWindowVisible(h) != 0
                    && IsIconic(h) == 0
                    && IsWindowEnabled(h) != 0
                    && GetWindow(h, GW_OWNER).is_null()
            }
    }
}

// Never replace an in-progress rename, menu, modal prompt, drag or search.
fn idle(h: HWND) -> bool {
    unsafe {
        let tid = GetWindowThreadProcessId(h, null_mut());
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as _,
            ..Default::default()
        };
        tid != 0
            && GetGUIThreadInfo(tid, &mut info) != 0
            && info.hwndCaret.is_null()
            && info.hwndCapture.is_null()
            && info.hwndMenuOwner.is_null()
            && info.hwndMoveSize.is_null()
    }
}

fn handoff(item: Opened, routes: Routes, live: &AtomicBool) {
    if !item.trusted_host() || !item.valid(live) {
        return;
    }
    let Some(shell) = inspect::connect() else {
        return;
    };
    let h = item.hwnd as HWND;
    let mut stable: Option<inspect::Snapshot> = None;
    let mut changed = Instant::now();
    let mut was_foreground = false;
    // Explorer can show its frame before binding to the destination, and
    // show-item requests set selection after the directory first appears.
    let initial = loop {
        if item.since.elapsed() > Duration::from_millis(2200) || !item.valid(live) {
            return;
        }
        if unsafe { GetForegroundWindow() } != h {
            if was_foreground {
                return;
            }
        } else {
            was_foreground = true;
            if !idle(h) {
                return;
            }
            match inspect::current(&shell, item.hwnd) {
                Some((view, _)) if stable.as_ref() != Some(&view) => {
                    if let Some(previous) = &stable
                        && !matches!(
                            previous,
                            inspect::Snapshot {
                                target: Target::Home,
                                ..
                            }
                        )
                    {
                        if let (Target::Folder(a, b), Target::Folder(c, _)) =
                            (&previous.target, &view.target)
                        {
                            if previous.view != view.view
                                || !b.is_empty()
                                || !crate::index::same_path(a, c)
                            {
                                return;
                            }
                        } else {
                            return;
                        }
                    }
                    stable = Some(view);
                    changed = Instant::now();
                }
                Some((view, _)) => {
                    let settle = match &view.target {
                        Target::Folder(_, selection) if !selection.is_empty() => 100,
                        Target::Folder(..) => 230,
                        Target::Home => 380,
                    };
                    if changed.elapsed() >= Duration::from_millis(settle) {
                        break view;
                    }
                }
                None if matches!(
                    stable,
                    Some(inspect::Snapshot {
                        target: Target::Folder(..),
                        ..
                    })
                ) =>
                {
                    return;
                }
                None => {
                    stable = None;
                }
            }
        }
        thread::sleep(Duration::from_millis(50));
    };
    if !routes.accepts(&initial.target)
        || item.since.elapsed() > Duration::from_millis(2200)
        || !idle(h)
        || !item.valid(live)
        || unsafe { GetForegroundWindow() } != h
    {
        return;
    }
    let target = match &initial.target {
        Target::Folder(path, items) => dispatch::open(path, items, item.hwnd, live),
        Target::Home => dispatch::home(live),
    };
    let Some(destination) = target else {
        return;
    };
    if !item.valid(live) || item.since.elapsed() > Duration::from_secs(9) {
        return;
    }
    let Some((current, browser)) = inspect::current(&shell, item.hwnd) else {
        return;
    };
    if initial != current || !idle(h) || !item.valid(live) {
        return;
    }
    let dest = destination.hwnd as HWND;
    if !destination.verify() || !item.trusted_host() {
        return;
    }
    unsafe {
        if item.since.elapsed() > Duration::from_secs(9)
            || ![h, dest].contains(&GetForegroundWindow())
            || !idle(h)
            || IsWindowVisible(dest) == 0
            || IsIconic(dest) != 0
            || !sole_view(item.hwnd, current.view)
            || !item.valid(live)
        {
            return;
        }
        let _ = browser.Quit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_unused_hidden_frames_are_eligible_on_first_show() {
        assert!(!protect_existing(false, Some(false)));
        assert!(protect_existing(false, Some(true)));
        assert!(protect_existing(false, None));
        assert!(protect_existing(true, Some(false)));
    }
    #[test]
    fn event_clock_wrap_and_rounding_do_not_drop_fresh_frames() {
        assert_eq!(event_age(9, u32::MAX - 6), Some(Duration::from_millis(16)));
        assert_eq!(event_age(9, 23), Some(Duration::ZERO));
        assert_eq!(event_age(1000, 300), None);
    }
    #[test]
    fn opening_folders_and_launching_home_are_independent() {
        let folder = Target::Folder(PathBuf::from(r"C:\work"), vec![]);
        let file = Target::Folder(PathBuf::from(r"C:\work"), vec![r"C:\work\item".into()]);
        for folders in [false, true] {
            for home in [false, true] {
                let options = Routes { folders, home };
                assert_eq!(options.accepts(&Target::Home), home);
                assert_eq!(options.accepts(&folder), folders);
                assert_eq!(options.accepts(&file), folders);
            }
        }
    }
}
