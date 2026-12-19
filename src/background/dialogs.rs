//! Optional common-dialog companion. A separate, low-overhead message loop
//! keeps a blocked third-party window away from the tray and monitor threads.
mod bar;
mod target;
use super::{Options, Profile};
use bar::Bar;
use std::{
    env,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    ptr::null_mut,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use target::{Kind, Snapshot, Target};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::{CREATE_NO_WINDOW, GetCurrentThreadId},
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        Input::KeyboardAndMouse::{
            MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_G, VK_O,
        },
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, PartialEq)]
struct Config {
    toolbar: bool,
    keys: bool,
    excluded: Vec<String>,
    language: &'static str,
    scoped: bool,
    test_pid: Option<u32>,
}

pub(super) struct Binding {
    config: Config,
    id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Binding {
    pub fn active(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
    pub fn apply(slot: &mut Option<Self>, options: &Options, profile: &Profile) -> bool {
        if !options.dialogs {
            slot.take();
            return true;
        }
        let scoped = !profile.roots.is_empty();
        let config = Config {
            toolbar: options.dialog_toolbar,
            keys: options.dialog_keys,
            excluded: options.dialog_excluded.clone(),
            language: crate::i18n::tag(),
            scoped,
            test_pid: if scoped {
                env::var("FILESKIFF_DIALOG_TEST_PID")
                    .ok()
                    .and_then(|p| p.parse().ok())
            } else {
                None
            },
        };
        if slot
            .as_ref()
            .is_some_and(|b| b.active() && b.config == config)
        {
            return true;
        }
        slot.take();
        let (tx, rx) = mpsc::sync_channel(1);
        let opts = config.clone();
        let roots = profile.roots.clone();
        let Ok(worker) = thread::Builder::new()
            .name("file-dialogs".into())
            .spawn(move || run(opts, roots, tx))
        else {
            return false;
        };
        let Ok(id) = rx.recv_timeout(Duration::from_millis(850)) else {
            return false;
        };
        *slot = Some(Self {
            config,
            id,
            thread: Some(worker),
        });
        true
    }
}
impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            if !thread.is_finished() {
                unsafe {
                    PostThreadMessageW(self.id, WM_QUIT, 0, 0);
                }
            }
            let _ = thread.join();
        }
    }
}

const RESCAN: u32 = WM_APP + 442;
// This is an out-of-context notification only. There is no hook DLL and no
// accessibility traffic while the foreground application is a regular window.
unsafe extern "system" fn foreground(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    unsafe {
        PostThreadMessageW(GetCurrentThreadId(), RESCAN, 0, 0);
    }
}

struct Keys {
    current: bool,
    picker: bool,
}
impl Keys {
    fn register() -> Self {
        let flags = MOD_CONTROL | MOD_NOREPEAT;
        unsafe {
            Self {
                current: RegisterHotKey(null_mut(), 101, flags, VK_G as u32) != 0,
                picker: RegisterHotKey(null_mut(), 102, flags | MOD_SHIFT, VK_O as u32) != 0,
            }
        }
    }
}
impl Drop for Keys {
    fn drop(&mut self) {
        unsafe {
            if self.current {
                UnregisterHotKey(null_mut(), 101);
            }
            if self.picker {
                UnregisterHotKey(null_mut(), 102);
            }
        }
    }
}

struct Choice {
    path: String,
    child: u32,
    finished: Instant,
}
struct Pending {
    before: Snapshot,
    reply: mpsc::Receiver<Option<Choice>>,
    choice: Option<Choice>,
}
impl Pending {
    // Child exit can precede Windows restoring the original modal dialog.
    // Keep the result only over this narrowly bounded focus transition.
    fn waiting(&mut self, config: &Config) -> bool {
        let original = self.before.target;
        if !original.alive() {
            return false;
        }
        if self.choice.is_none() {
            self.choice = match self.reply.try_recv() {
                Ok(choice) => choice,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        let Some(choice) = self.choice.as_ref() else {
            return false;
        };
        let fresh = || choice.finished.elapsed() < Duration::from_millis(940);
        if !fresh() {
            return false;
        }
        if original.active() {
            if original.snapshot(config).as_ref() == Some(&self.before) && fresh() {
                original.fill(&choice.path);
            }
            return false;
        }
        unsafe {
            let front = GetForegroundWindow();
            if front.is_null() {
                return true;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(front, &mut pid);
            pid == choice.child || front == GetWindow(original.window(), GW_OWNER)
        }
    }
}

fn picker(before: &Snapshot, roots: &[String], id: usize) -> Option<Choice> {
    let mut cmd = Command::new(env::current_exe().ok()?);
    cmd.arg(match before.target.kind {
        Kind::Save => "--save-file",
        Kind::Open => "--pick-file",
        Kind::Folder => "--pick-folder",
    });
    if before.target.kind == Kind::Save {
        if let Some(leaf) = Path::new(&before.text).file_name().and_then(|s| s.to_str())
            && !leaf.is_empty()
            && !leaf.contains(['*', '?', '"', '\r', '\n', ':'])
        {
            cmd.arg(format!("--name={leaf}"));
        }
    }
    if let Some(filter) = before.filter.as_ref() {
        cmd.arg("--filter").arg(filter);
    }
    if let Some(folder) = before.folder.as_ref()
        && folder.as_bytes().get(1) == Some(&b':')
        && folder.len() <= 16384
        && Path::new(folder).is_dir()
    {
        cmd.arg("--initial-dir").arg(folder);
    }
    let source = match id {
        101 | 107 => "tabs",
        103 => "search",
        104 => "shelf",
        105 => "recent",
        106 => "favorites",
        108 => "downloads",
        _ => "",
    };
    if !source.is_empty() {
        cmd.arg("--source").arg(source);
    }
    for root in roots {
        cmd.arg("--index-root").arg(root);
    }
    cmd.args(["--json", "--no-dialog"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !before.target.active() {
        return None;
    }
    let child = cmd.spawn().ok()?;
    unsafe {
        AllowSetForegroundWindow(child.id());
    }
    let pid = child.id();
    let output = child.wait_with_output().ok()?;
    let finished = Instant::now();
    if !output.status.success() {
        return None;
    }
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let paths = result.get("paths")?.as_array()?;
    if result["ok"] != true || result["cancelled"] == true || paths.len() != 1 {
        return None;
    }
    let path = paths[0].as_str()?;
    let p = Path::new(path);
    (p.is_absolute()
        && !path.contains(['\0', '\n', '\r', '"'])
        && match before.target.kind {
            Kind::Open => p.is_file(),
            Kind::Folder => p.is_dir(),
            Kind::Save => p.parent().is_some_and(Path::is_dir) && !p.is_dir(),
        })
    .then(|| Choice {
        path: path.to_owned(),
        child: pid,
        finished,
    })
}
fn start(target: Target, config: &Config, roots: &[String], id: usize) -> Option<Pending> {
    if !target.active() {
        return None;
    }
    let before = target.snapshot(config)?;
    if id == 101
        && let Some(dir) = crate::automation::current_folder(roots)
    {
        target.navigate(&dir);
        return None;
    }
    let (tx, reply) = mpsc::channel();
    let args = before.clone();
    let roots = roots.to_vec();
    thread::Builder::new()
        .name("file-dialog-result".into())
        .spawn(move || {
            let _ = tx.send(picker(&args, &roots, id));
        })
        .ok()?;
    Some(Pending {
        before,
        reply,
        choice: None,
    })
}

fn run(config: Config, roots: Vec<String>, ready: mpsc::SyncSender<u32>) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Some(mut bar) = Bar::create() else { return };
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        if hook.is_null() {
            return;
        }
        let dialog_hook = SetWinEventHook(
            EVENT_SYSTEM_DIALOGSTART,
            EVENT_SYSTEM_DIALOGSTART,
            null_mut(),
            Some(foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let tid = GetCurrentThreadId();
        let mut current: Option<Target> = None;
        let mut keys = None;
        let mut pending: Option<Pending> = None;
        let mut timer = 0;
        let mut probes = 0;
        let mut message = MSG::default();
        PostThreadMessageW(tid, RESCAN, 0, 0);
        if ready.send(tid).is_ok() {
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                let button = bar.pressed(&message);
                let key = message.message == WM_HOTKEY
                    && message.hwnd.is_null()
                    && keys.is_some()
                    && matches!(message.wParam, 101 | 102);
                if button || key {
                    if pending.is_none()
                        && let Some(target) = current
                    {
                        pending = start(target, &config, &roots, message.wParam);
                    }
                } else if !(message.hwnd.is_null() && matches!(message.message, RESCAN | WM_TIMER))
                {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                    continue;
                }
                if let Some(job) = pending.as_mut()
                    && !job.waiting(&config)
                {
                    pending = None;
                }
                let h = GetForegroundWindow();
                if message.message == RESCAN || pending.is_some() {
                    probes = 0;
                }
                // Keep trying while a foreground #32770 finishes creating its controls.
                // Target::probe still checks visibility, enabled state and identity before
                // registering either key. Unrelated dialogs stop after 24 attempts.
                let candidate = pending.is_none() && probes < 24 && target::is_dialog(h);
                if !candidate || current.is_some_and(|t| !t.active()) {
                    bar.hide();
                    keys = None;
                    current = None;
                }
                if candidate {
                    if current.is_none() {
                        current = Target::probe(h, &config);
                        if current.is_none() {
                            probes += 1;
                        }
                        if current.is_some() && config.keys {
                            keys = Some(Keys::register());
                        }
                    }
                    if (config.toolbar || keys.as_ref().is_some_and(|k| !k.current && !k.picker))
                        && let Some(dialog) = current
                    {
                        bar.follow(dialog);
                    }
                }
                if candidate || pending.is_some() {
                    if timer == 0 {
                        timer = SetTimer(null_mut(), 0, 150, None);
                    }
                } else if timer != 0 {
                    KillTimer(null_mut(), timer);
                    timer = 0;
                }
            }
        }
        if timer != 0 {
            KillTimer(null_mut(), timer);
        }
        if !dialog_hook.is_null() {
            UnhookWinEvent(dialog_hook);
        }
        UnhookWinEvent(hook);
    }
}
