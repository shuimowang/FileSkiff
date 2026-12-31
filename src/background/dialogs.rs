//! FileSkiff front end for supported Windows file dialogs. A separate, low-overhead message loop
//! keeps a blocked third-party window away from the tray and monitor threads.
mod browser;
#[cfg(test)]
mod chrome_lab;
mod focus;
mod multi;
mod places;
mod pool;
mod target;
mod veil;
use super::{Options, Profile};
use std::{
    env,
    path::Path,
    ptr::null_mut,
    sync::{Arc, OnceLock, Weak, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use target::{Kind, Snapshot, Target};
pub(crate) use veil::restore_on_disconnect;
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentThreadId,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        Input::KeyboardAndMouse::{
            MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_G, VK_O,
        },
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Default, PartialEq)]
struct Config {
    auto: bool,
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
            auto: options.dialog_auto,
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
        let host = profile.window() as isize;
        let Ok(worker) = thread::Builder::new()
            .name("file-dialogs".into())
            .spawn(move || run(opts, roots, tx, host))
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
const CONTROL_READY: u32 = WM_APP + 443;
thread_local! {
    static CONTROL_QUEUED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// During construction of a hidden foreground common dialog, wake up as
// soon as its Shell view or filename control is created. Coalesce the
// control burst and still run the full preflight on the binding thread.
unsafe extern "system" fn control_created(
    _: HWINEVENTHOOK,
    _: u32,
    control: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != 0 || child != 0 || control.is_null() || CONTROL_QUEUED.get() {
        return;
    }
    unsafe {
        if !matches!(
            GetDlgCtrlID(control),
            IDOK | IDCANCEL | 1001 | 1121 | 1148 | 1152 | 41477
        ) {
            return;
        }
        let root = GetAncestor(control, GA_ROOT);
        if root.is_null() || root != GetForegroundWindow() {
            return;
        }
        if PostThreadMessageW(GetCurrentThreadId(), CONTROL_READY, root as usize, 0) != 0 {
            CONTROL_QUEUED.set(true);
        }
    }
}

// Never listen for control creation globally. This temporary hook only
// covers one UI thread and is removed at preflight, visibility or blur.
struct Construction {
    dialog: HWND,
    hook: HWINEVENTHOOK,
}
impl Construction {
    fn listen(dialog: HWND) -> Option<Self> {
        unsafe {
            let mut pid = 0;
            let tid = GetWindowThreadProcessId(dialog, &mut pid);
            if pid == 0 || tid == 0 || pid == std::process::id() {
                return None;
            }
            let hook = SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_CREATE,
                null_mut(),
                Some(control_created),
                pid,
                tid,
                WINEVENT_OUTOFCONTEXT,
            );
            (!hook.is_null()).then_some(Self { dialog, hook })
        }
    }
}
impl Drop for Construction {
    fn drop(&mut self) {
        unsafe {
            UnhookWinEvent(self.hook);
        }
    }
}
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
    fn handles(&self, id: usize) -> bool {
        match id {
            101 => self.current,
            102 => self.picker,
            _ => false,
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

// A language or options change replaces the binding thread. Retain just
// dialog identities in this resident so refocusing doesn't open them twice.
static HANDLED: std::sync::Mutex<Vec<Target>> = std::sync::Mutex::new(Vec::new());

// A Chromium broker can expose a filename box, then briefly replace it or
// stall WM_GETTEXT while assembling the Shell view. Only retry behind an
// intact mask, with the same modal owner and no intervening input.
struct BrowserStartup {
    target: Target,
    since: Instant,
    input: u32,
    name: Option<String>,
}

impl BrowserStartup {
    fn permits(&self, target: Target, at: Instant, input: Option<u32>) -> bool {
        self.target.same_dialog(target)
            && self.target.same_request(target)
            && Some(self.input) == input
            && at.saturating_duration_since(self.since) < Duration::from_millis(800)
    }
}

// One prompt for each native dialog, including after cancel, refocus or
// a child control rebuild. Never keep its file name after the dwell interval.
#[derive(Default)]
struct AutoGate {
    seen: Vec<Target>,
    candidate: Option<(Snapshot, Instant)>,
    warming: Option<(Target, Instant, Option<String>)>,
    empty_save_input: Option<u32>,
    startup: Option<BrowserStartup>,
}

impl AutoGate {
    // During a successful handoff the browser can be foreground again
    // before Windows destroys its disabled, closing common dialog.
    fn returning_to(&self, owner: target::Identity) -> bool {
        self.seen
            .iter()
            .any(|dialog| dialog.caller() == Some(owner))
    }

    fn handled(&self, target: Target) -> bool {
        self.seen.iter().any(|t| t.same_dialog(target))
    }

    fn consume(&mut self, target: Target) {
        self.candidate = None;
        self.warming = None;
        self.startup = None;
        self.empty_save_input = None;
        if !self.handled(target) {
            self.seen.retain(|t| t.exists());
            self.seen.push(target);
        }
    }

    fn interrupt(&mut self) {
        if let Some(startup) = self.startup.take() {
            self.consume(startup.target);
        }
        if let Some((target, _, _)) = self.warming.take() {
            self.consume(target);
        }
        if let Some((before, _)) = self.candidate.take() {
            // Once the user switches away, leave the original dialog manual.
            self.consume(before.target);
        }
    }

    // The shell may populate a Save As name after the address and type.
    // Allow only the initial blank-to-filled transition, and only if the
    // input timestamp has not advanced. Never take over after a user edit.
    fn host_prefill(&self, old: &str, current: &Snapshot, input: Option<u32>) -> bool {
        current.target.kind == Kind::Save
            && old.is_empty()
            && !current.text.is_empty()
            && self.empty_save_input.is_some()
            && self.empty_save_input == input
    }

    // Keep the usual two-sample gate for every dialog. For an already
    // masked browser, an unreadable frame restarts that check rather than
    // counting as a user edit. Never extend the original deadline.
    fn browser_ready(
        &mut self,
        target: Target,
        sample: Option<&Snapshot>,
        at: Instant,
        input: u32,
    ) -> bool {
        if self.handled(target) {
            return false;
        }
        let startup = self.startup.get_or_insert(BrowserStartup {
            target,
            since: at,
            input,
            name: None,
        });
        let changed_name = startup
            .name
            .as_ref()
            .zip(sample)
            .is_some_and(|(name, s)| !s.text.is_empty() && name != &s.text);
        // Chromium may set the image name noticeably later than the filter
        // and folder. Do not issue a blank save request while it is still
        // filling the form. Genuine unnamed saves remain supported.
        let blank_grace = target.kind == Kind::Save
            && at.saturating_duration_since(startup.since) < Duration::from_millis(220);
        if target.kind == Kind::Save && changed_name {
            self.consume(target);
            return false;
        }
        let can_retry = startup.permits(target, at, Some(input));
        if !can_retry {
            // Mouse motion alone is not a reason to discard an intact pair.
            if startup.target == target
                && let Some(s) = sample
                && self.candidate.as_ref().is_some_and(|(old, _)| old == s)
                && at.saturating_duration_since(startup.since) < Duration::from_millis(800)
            {
                return self.observe(s, at);
            }
            self.consume(target);
            return false;
        }
        if target.kind == Kind::Save
            && startup.name.is_none()
            && let Some(s) = sample.filter(|s| !s.text.is_empty())
        {
            startup.name = Some(s.text.clone());
        }
        let Some(s) = sample.filter(|s| {
            s.target == target
                && s.pick_options().is_some()
                && !((blank_grace || startup.name.is_some()) && s.text.is_empty())
        }) else {
            self.candidate = None;
            return false;
        };
        if self.candidate.as_ref().is_some_and(|(old, _)| old != s) {
            self.candidate = None;
        }
        self.observe(s, at)
    }

    fn ready(&mut self, target: Target, snapshot: Option<&Snapshot>, at: Instant) -> bool {
        if self.handled(target) {
            return false;
        }
        if let Some((old, _, _)) = self.warming.as_ref()
            && !old.same_dialog(target)
        {
            self.interrupt();
        }
        if let Some((_, started, text)) = self.warming.as_ref()
            && (at.saturating_duration_since(*started) >= Duration::from_millis(320)
                || text.as_ref().zip(snapshot).is_some_and(|(s, cur)| {
                    s != &cur.text && !self.host_prefill(s, cur, focus::last_input())
                }))
        {
            self.consume(target);
            return false;
        }
        if let Some(s) = snapshot
            && s.pick_options().is_some()
        {
            self.warming = None;
            return self.observe(s, at);
        }
        if self.candidate.is_some() {
            self.consume(target);
        } else {
            let (_, _, text) = self.warming.get_or_insert((target, at, None));
            if text.is_none() {
                *text = snapshot.map(|s| s.text.clone());
                if target.kind == Kind::Save && text.as_deref() == Some("") {
                    self.empty_save_input = focus::last_input();
                }
            } else if text.as_deref() == Some("") && snapshot.is_some_and(|s| !s.text.is_empty()) {
                *text = snapshot.map(|s| s.text.clone());
                self.empty_save_input = None;
            }
        }
        false
    }

    // A settled dialog needs only foreground notifications and its
    // registered hotkeys. Keep the fast timer for discovery and handoff.
    fn poll_delay(
        &self,
        pending: bool,
        candidate: bool,
        current: Option<Target>,
        auto: bool,
    ) -> u32 {
        if pending {
            return 90;
        }
        if !candidate {
            return 0;
        }
        // Chrome can foreground a still-invisible dialog while it builds its
        // controls. Look again next frame, not a whole 90 ms after it appears.
        if self.candidate.is_some()
            || self.warming.is_some()
            || self.startup.is_some()
            || (auto && current.is_none())
        {
            return 16;
        }
        if current.is_none_or(|t| auto && !self.handled(t)) {
            90
        } else {
            900
        }
    }

    fn observe(&mut self, now: &Snapshot, at: Instant) -> bool {
        let input = if now.target.kind == Kind::Save {
            focus::last_input()
        } else {
            None
        };
        self.observe_with_input(now, at, input)
    }

    fn observe_with_input(&mut self, now: &Snapshot, at: Instant, input: Option<u32>) -> bool {
        if self.handled(now.target) {
            return false;
        }
        let Some((first, since)) = self.candidate.as_ref() else {
            if now.target.kind == Kind::Save && now.text.is_empty() {
                self.empty_save_input = input;
            }
            self.candidate = Some((now.clone(), at));
            return false;
        };
        if !first.target.same_dialog(now.target) {
            self.interrupt();
            self.candidate = Some((now.clone(), at));
            return false;
        }
        if self.host_prefill(&first.text, now, input)
            && first.target == now.target
            && first.folder == now.folder
            && first.filter == now.filter
        {
            self.candidate = Some((now.clone(), at));
            self.empty_save_input = None;
            return false;
        }
        // Don't pull focus away after typing, navigation or changing a filter.
        if now != first {
            self.consume(now.target);
            return false;
        }
        if at.saturating_duration_since(*since) < Duration::from_millis(16) {
            return false;
        }
        self.consume(now.target);
        true
    }
}

#[derive(Debug, PartialEq)]
enum Decision {
    Choose(String),
    Multiple(String, multi::Grant),
    Continue(target::Continuation),
    Cancel,
}
struct Choice {
    decision: Decision,
    caller: Option<target::Identity>,
    child: u32,
    finished: Instant,
}
const HANDOFF_TIMEOUT: Duration = Duration::from_millis(940);

// Hold the mask and lifetime pipe through the handoff. Start the deadline
// before validating a returned path: even a mapped drive can stop responding
// after the picker exits, and must not leave the system dialog invisible.
#[derive(Default)]
struct Lease {
    // Keep control of the original dialog on the resident thread even if
    // process creation is blocked by storage or an antivirus scan.
    early: std::sync::Mutex<Option<veil::Guard>>,
    // The tuple drops the veil before releasing the worker lifetime pipe.
    // Production holds a request cancellation token. Standalone native
    // regression hosts hold the single-use stdin lease until the same point.
    pair: OnceLock<(veil::Guard, Box<dyn Send + Sync>)>,
    exited: OnceLock<Instant>,
    restore_from: OnceLock<isize>,
    checking_batch: OnceLock<()>,
}

impl Lease {
    fn startup_valid(&self) -> bool {
        self.early.lock().is_ok_and(|g| {
            g.as_ref()
                .is_none_or(|mask| mask.valid() && !mask.expired(Instant::now()))
        })
    }
    fn expired(&self) -> bool {
        // Bound slow host validation separately from the focus transition.
        // Never extend a cancellation or an ordinary single-file handoff.
        let limit = if self.checking_batch.get().is_some() {
            Duration::from_secs(2)
        } else {
            HANDOFF_TIMEOUT
        };
        self.exited.get().is_some_and(|end| end.elapsed() >= limit)
    }
}

// The tray's nested menu loop may outlive the dialog. A weak ticket cannot
// prolong the veil or act on a later request, even with the same HWND.
static CURRENT_PICKER: std::sync::Mutex<Weak<Lease>> = std::sync::Mutex::new(Weak::new());

pub(super) struct Recovery(Weak<Lease>);

impl Recovery {
    fn live(&self) -> Option<Arc<Lease>> {
        let lease = self.0.upgrade()?;
        let masked = lease.pair.get().is_some_and(|(g, _)| g.valid())
            || lease
                .early
                .try_lock()
                .ok()?
                .as_ref()
                .is_some_and(veil::Guard::valid);
        (masked && lease.exited.get().is_none() && lease.restore_from.get().is_none())
            .then_some(lease)
    }

    pub(super) fn available() -> Option<Self> {
        let ticket = Self(CURRENT_PICKER.lock().ok()?.clone());
        ticket.live()?;
        Some(ticket)
    }

    pub(super) fn request(self, tray: HWND) {
        if let Some(lease) = self.live() {
            // The normal pending tick releases the veil and this request.
            // No cross-thread clicks, no clipboard access, no response timer.
            let _ = lease.restore_from.set(tray as isize);
        }
    }
}

struct Pending {
    // Drop releases only this request. A missed reply retires the worker.
    // The waiter has a weak reference so a dead owner cannot strand a window.
    picker_lifetime: Arc<Lease>,
    before: Snapshot,
    reply: mpsc::Receiver<Option<Choice>>,
    choice: Option<Choice>,
}
impl Pending {
    // Child exit can precede Windows restoring the original modal dialog.
    // Keep the result only over this narrowly bounded focus transition.
    fn waiting(&mut self, config: &Config) -> bool {
        let original = self.before.target;
        if self.picker_lifetime.restore_from.get().is_some()
            || !original.exists()
            || !self.picker_lifetime.startup_valid()
            || self
                .picker_lifetime
                .pair
                .get()
                .is_some_and(|(guard, _)| !guard.valid())
            || self.picker_lifetime.expired()
        {
            return false;
        }
        if self.choice.is_none() {
            self.choice = match self.reply.try_recv() {
                Ok(choice) => choice,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        let Some(choice) = self.choice.as_mut() else {
            return false;
        };
        let fresh =
            || choice.finished.elapsed() < HANDOFF_TIMEOUT && !self.picker_lifetime.expired();
        if !fresh() {
            return false;
        }
        if !original.alive() {
            // A modal owner can be temporarily disabled during the handoff.
            return true;
        }
        if original.active() {
            let selection = match &mut choice.decision {
                Decision::Choose(path) => Some(path.as_str()),
                Decision::Multiple(text, grant) => {
                    if !grant.current(original) || original.caller() != choice.caller {
                        return false;
                    }
                    Some(text.as_str())
                }
                Decision::Continue(next) => {
                    return next.waiting(&self.before, config, fresh, choice.caller);
                }
                Decision::Cancel => None,
            };
            if original.apply(&self.before, selection, config, fresh, choice.caller)
                && let Some(path) = selection
            {
                // This confirms a location choice, not an application write.
                places::handed_off(&self.before, choice.caller, path);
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

// Compare the native controls a second time after GPUI initialization.
// A short-lived change detector, not a persisted identifier or credential.
// Neither the filename nor the dialog caption goes into the environment.
fn marker(before: &Snapshot) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    before.hash(&mut hash);
    format!("{}:{:016x}", before.target.window() as isize, hash.finish())
}

/// One presentation per request. A reused process never inherits an
/// earlier HWND, recipient or response, even if the OS recycles a handle.
#[derive(Debug)]
pub(crate) struct Pairing {
    pub origin: String,
    checked: OnceLock<(Target, Option<target::Identity>)>,
    presented: OnceLock<Presented>,
}
impl Pairing {
    pub fn new(origin: String) -> Self {
        Self {
            origin,
            checked: OnceLock::new(),
            presented: OnceLock::new(),
        }
    }
    pub fn legacy() -> Option<&'static Self> {
        static LEGACY: OnceLock<Option<Pairing>> = OnceLock::new();
        LEGACY
            .get_or_init(|| env::var("FILESKIFF_DIALOG_ORIGIN").ok().map(Self::new))
            .as_ref()
    }
    pub fn preparing(&self) -> bool {
        let hwnd = unsafe { GetForegroundWindow() };
        !hwnd.is_null()
            && self.origin.starts_with(&format!("{}:", hwnd as isize))
            && veil::waiting(hwnd)
    }
    pub fn verify(&self) -> bool {
        self.verify_snapshot(false)
    }
    pub fn verify_worker(&self) -> bool {
        self.preparing() && self.verify_snapshot(true)
    }
    fn verify_snapshot(&self, worker: bool) -> bool {
        let token = &self.origin;
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() || !token.starts_with(&format!("{}:", hwnd as isize)) {
            return false;
        }
        let config = Config::default();
        let input = focus::last_input();
        let start = Instant::now();
        let mut retry = 0;
        loop {
            let current = Target::sample(hwnd, &config)
                .filter(|s| s.folder.is_some() || !s.target.browser_modal(&config));
            if let Some(s) = current {
                // A different readable value, even in a cold dialog, is
                // never a transient error and is never retried.
                if marker(&s) != *token || !s.target.active() {
                    return false;
                }
                let expected = (s.target, s.target.caller());
                return self.checked.get_or_init(|| expected) == &expected;
            }
            // A file broker may temporarily stop pumping messages after
            // showing its view. Wait for responsiveness on the background
            // executor, never send input or extend the presentation lease.
            if !retry_unreadable(worker, retry, start.elapsed(), input, focus::last_input())
                || !self.preparing()
                || unsafe { GetForegroundWindow() } != hwnd
            {
                return false;
            }
            retry += 1;
            if worker && !target::responsive(hwnd) {
                return false;
            }
            if unsafe { GetForegroundWindow() } != hwnd
                || input != focus::last_input()
                || !veil::waiting(hwnd)
            {
                return false;
            }
        }
    }

    // Recheck cheap live identities on the UI thread immediately before
    // showing the picker. The native caller may have been closed or replaced
    // while the last cross-process snapshot was being validated.
    pub fn still_current(&self, host: isize) -> bool {
        self.checked.get().is_some_and(|&(origin, caller)| {
            origin.window() as isize == host && origin.active() && origin.caller() == caller
        })
    }
}

fn retry_unreadable(
    worker: bool,
    retry: u32,
    elapsed: Duration,
    initial: Option<u32>,
    current: Option<u32>,
) -> bool {
    initial.is_some()
        && initial == current
        && retry < if worker { 2 } else { 1 }
        && elapsed < Duration::from_millis(540)
}

// Only the current GPUI receiver holds this pair. Windows can otherwise
// choose the taskbar (or a different app) when this top-level window exits,
// leaving a correct result stranded outside the still-open native dialog.
#[derive(Clone, Copy, Debug)]
struct Presented {
    child: isize,
    origin: Target,
    caller: Option<target::Identity>,
}

impl Pairing {
    pub fn remember(&self, child: isize, host: isize) -> bool {
        let front = unsafe { GetForegroundWindow() };
        if child == 0 || front as isize != child || child == host {
            return false;
        }
        let mut pid = 0;
        if unsafe { GetWindowThreadProcessId(front, &mut pid) } == 0 || pid != std::process::id() {
            return false;
        }
        // The complete snapshot was matched immediately before ShowWindow.
        // Check the same live controls here without another cross-process
        // text round trip on the first visible frame. Submission and cancel
        // both verify the native snapshot again.
        let Some(&(origin, caller)) = self.checked.get() else {
            return false;
        };
        origin.window() == host as HWND
            && origin.alive()
            && origin.caller() == caller
            && unsafe { GetForegroundWindow() } == front
            && veil::presented(origin.window())
            && self
                .presented
                .set(Presented {
                    child,
                    origin,
                    caller,
                })
                .is_ok()
    }

    // User cancellation only. Leave the picker in front instead of activating
    // a short-lived hidden dialog while its owner is still disabled.
    pub fn dismiss(&self, resident: Option<u32>) -> bool {
        let Some(&Presented {
            child,
            origin,
            caller: Some(caller),
        }) = self.presented.get()
        else {
            return false;
        };
        let picker = child as HWND;
        if !resident.is_some_and(crate::window_context::peer)
            || !veil::paired(origin.window())
            || unsafe { GetForegroundWindow() != picker }
        {
            return false;
        }
        let Some(snapshot) = origin.snapshot(&Config::default()) else {
            return false;
        };
        if self.origin != marker(&snapshot) {
            return false;
        }
        focus::dismiss(picker, origin, caller)
    }

    pub fn return_focus(&self, resident: Option<u32>) {
        let Some(&Presented { child, origin, .. }) = self.presented.get() else {
            return;
        };
        let h = child as HWND;
        if unsafe { GetForegroundWindow() } != h || !origin.alive() {
            return;
        }
        let config = Config::default();
        // Check the original PID, creation time, owner and exact controls.
        // The resident verifies the filename, folder and filter again before it
        // can touch the native controls. This function changes only activation.
        if Target::probe(origin.window(), &config) != Some(origin) {
            return;
        }
        unsafe {
            if GetForegroundWindow() == h && IsWindowVisible(h) != 0 && IsIconic(h) == 0 {
                // Only the verified, same-installation resident can finish the
                // second hop after the picker exits. Never grant it by name.
                if let Some(pid) = resident.filter(|pid| crate::window_context::peer(*pid)) {
                    AllowSetForegroundWindow(pid);
                }
                if GetForegroundWindow() == h && SetForegroundWindow(origin.window()) != 0 {
                    // The target can have its own input queue. Give it a bounded
                    // chance to process the activation before destroying the picker.
                    let mut ignored = 0;
                    SendMessageTimeoutW(
                        origin.window(),
                        WM_NULL,
                        0,
                        0,
                        SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                        100,
                        &mut ignored,
                    );
                }
            }
        }
    }
}

fn picker(
    worker: &mut pool::Worker,
    before: &Snapshot,
    roots: &[String],
    id: usize,
    owner: Weak<Lease>,
    masked: bool,
    locations: Option<places::Request>,
    selection: Option<multi::Probe>,
) -> Option<Choice> {
    let options = before.pick_options()?;
    let caller = before.target.caller();
    let grant = match selection {
        Some(check) => check.finish(before.target, caller),
        None => multi::Grant::probe(before.target, caller),
    };
    let mut args = vec![
        match before.target.kind {
            Kind::Save => "--save-file",
            Kind::Open => "--pick-file",
            Kind::Folder => "--pick-folder",
        }
        .to_owned(),
    ];
    if let Some(name) = options.name {
        args.push(format!("--name={name}"));
    }
    if let Some(filter) = options.filter {
        args.push(format!("--filter={filter}"));
    }
    args.push(format!("--initial-dir={}", options.folder));
    if id == 101 {
        args.push("--source=tabs".into());
    }
    for root in roots {
        args.push(format!("--index-root={root}"));
    }
    if grant.is_some() {
        args.push("--multiple".into());
    }
    if locations
        .as_ref()
        .is_some_and(|item| !item.same_owner(caller))
    {
        return None;
    }
    let request = crate::picker::wire::Request {
        id: 0,
        args,
        app: before.target.application()?,
        origin: marker(before),
        directory_upload: before.target.upload_folder,
        places: locations
            .as_ref()
            .map_or_else(Vec::new, places::Request::dirs),
    };
    // The gate already observed a stable snapshot. Keep the last full
    // validation, but do it behind the veil instead of delaying the handoff.
    if !before.target.active()
        || (!masked && !veil::supported(before.target.window()))
        || !owner.upgrade()?.startup_valid()
    {
        return None;
    }
    let pid = worker.id();
    let mask = owner.upgrade().and_then(|job| {
        if job.restore_from.get().is_some() || !job.startup_valid() {
            return None;
        }
        if masked {
            let guard = job.early.lock().ok()?.take()?;
            guard.handoff(before.target, pid)
        } else {
            veil::Guard::acquire(before.target, pid)
        }
    });
    let guard = mask?;
    owner
        .upgrade()?
        .pair
        .set((guard, Box::new(worker.claim())))
        .ok()?;
    // Do not block the broker on another WM_GETTEXT during cold Shell
    // startup. The worker verifies the exact snapshot after building its
    // hidden window, before presentation; the resident rechecks on submit.
    if !before.target.active()
        || before.target.caller() != caller
        || !owner.upgrade()?.startup_valid()
    {
        return None;
    }
    unsafe {
        AllowSetForegroundWindow(pid);
    }
    let response = worker.exchange(request)?;
    let reply = serde_json::to_vec(&response.body).ok()?;
    if reply.len() > crate::picker::wire::MAX_RECEIPT {
        return None;
    }
    if let Some(item) = locations {
        item.clear_if_requested(&reply);
    }
    let finished = Instant::now();
    {
        let job = owner.upgrade()?;
        if grant.is_some() && response.code == 0 {
            job.checking_batch.set(()).ok()?;
        }
        job.exited.set(finished).ok()?;
    }
    let decision = multi::receive(before, grant, response.code, &reply)?;
    let finished = if matches!(decision, Decision::Multiple(..)) {
        Instant::now()
    } else {
        finished
    };
    Some(Choice {
        decision,
        caller,
        child: pid,
        finished,
    })
}

// User cancel and system fallback have distinct exit statuses. In particular,
// a crash, malformed output or lost IPC must never dismiss the user's dialog.
fn decision(code: i32, bytes: &[u8], kind: Kind) -> Option<Decision> {
    let result: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    // A posted WM_CLOSE must never be followed by a second IDCANCEL,
    // including when the app is slow or keeps the dialog open.
    if result.get("nativeCancelSent").is_some() {
        return None;
    }
    let paths = result["paths"].as_array()?;
    if code == 3
        && result["ok"] == false
        && result["cancelled"] == false
        && result["error"] == "continue_in_system_dialog"
        && paths.is_empty()
    {
        let name = match result.get("name")? {
            serde_json::Value::Null => None,
            value => Some(value.as_str()?),
        };
        let folder = result["folder"].as_str()?;
        return target::Continuation::new(kind, folder, name).map(Decision::Continue);
    }
    if code == 1
        && result["ok"] == false
        && result["cancelled"] == true
        && result["error"] == "cancelled"
        && paths.is_empty()
    {
        return Some(Decision::Cancel);
    }
    if code != 0
        || result["ok"] != true
        || result["cancelled"] != false
        || !result["error"].is_null()
        || paths.len() != 1
    {
        return None;
    }
    let path = paths[0].as_str()?;
    let p = Path::new(path);
    (p.is_absolute()
        && !path.contains(['\0', '\n', '\r', '"'])
        && match kind {
            Kind::Open => p.is_file(),
            Kind::Folder => p.is_dir(),
            Kind::Save => p.parent().is_some_and(Path::is_dir) && !p.is_dir(),
        })
    .then(|| Decision::Choose(path.to_owned()))
}

fn start(
    pool: &mut pool::Pool,
    target: Target,
    config: &Config,
    roots: &[String],
    id: usize,
) -> Option<Pending> {
    if !target.active() {
        return None;
    }
    if id == 101
        && let Some(dir) = crate::automation::current_folder(roots)
    {
        target.snapshot(config)?;
        if target.navigate(&dir).is_some() {
            return None;
        }
    }
    launch_picker(pool, target.snapshot(config)?, roots, id, None, None)
}

fn launch_picker(
    pool: &mut pool::Pool,
    before: Snapshot,
    roots: &[String],
    id: usize,
    early: Option<veil::Guard>,
    selection: Option<multi::Probe>,
) -> Option<Pending> {
    before.pick_options()?;
    let (tx, reply) = mpsc::channel();
    let listener = unsafe { GetCurrentThreadId() };
    let masked = early.is_some();
    let lifetime = Arc::new(Lease {
        early: std::sync::Mutex::new(early),
        ..Lease::default()
    });
    let owner = Arc::downgrade(&lifetime);
    let args = before.clone();
    let locations = places::Request::start(&before);
    let roots = roots.to_vec();
    pool.run(move |worker| {
        if tx
            .send(
                worker.and_then(|w| {
                    picker(w, &args, &roots, id, owner, masked, locations, selection)
                }),
            )
            .is_ok()
        {
            // Complete the handoff on the owner's next message, without a timer delay.
            unsafe {
                PostThreadMessageW(listener, RESCAN, 0, 0);
            }
        }
    })
    .then_some(())?;
    if let Ok(mut active) = CURRENT_PICKER.lock() {
        *active = Arc::downgrade(&lifetime);
    }
    Some(Pending {
        picker_lifetime: lifetime,
        before,
        reply,
        choice: None,
    })
}

fn run(config: Config, roots: Vec<String>, ready: mpsc::SyncSender<u32>, host: isize) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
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
        let mut gate = AutoGate::default();
        if let Ok(mut previous) = HANDLED.lock() {
            gate.seen = std::mem::take(&mut *previous);
            gate.seen.retain(|t| t.exists());
        }
        let mut keys: Option<Keys> = None;
        let mut pending: Option<Pending> = None;
        let mut pool = pool::Pool::new(host);
        let mut watch: Option<browser::Watch> = None;
        let mut warming = null_mut();
        let mut selection: Option<multi::Probe> = None;
        let mut early: Option<veil::Guard> = None;
        let mut construction: Option<Construction> = None;
        let mut attempted = null_mut();
        let mut timer = 0;
        let mut interval = 0;
        let mut probes = 0;
        let mut message = MSG::default();
        PostThreadMessageW(tid, RESCAN, 0, 0);
        if ready.send(tid).is_ok() {
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                if message.hwnd.is_null() && message.message == browser::DISABLED {
                    if pending.is_none()
                        && let Some(listener) = watch.as_mut()
                    {
                        listener.notify(&message, &config, &mut pool, &gate);
                    }
                    continue;
                }
                if message.hwnd.is_null() && message.message == CONTROL_READY {
                    CONTROL_QUEUED.set(false);
                    if construction
                        .as_ref()
                        .is_none_or(|c| c.dialog as usize != message.wParam)
                    {
                        continue;
                    }
                }
                let key = message.message == WM_HOTKEY
                    && message.hwnd.is_null()
                    && keys
                        .as_ref()
                        .is_some_and(|keys| keys.handles(message.wParam));
                if key {
                    if pending.is_none()
                        && let Some(target) = current
                    {
                        if config.auto && target.active() {
                            gate.consume(target);
                        }
                        early = None;
                        pending = start(&mut pool, target, &config, &roots, message.wParam);
                    }
                } else if !(message.hwnd.is_null()
                    && matches!(message.message, RESCAN | WM_TIMER | CONTROL_READY))
                {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                    continue;
                }
                if let Some(job) = pending.as_mut()
                    && !job.waiting(&config)
                {
                    let restore = job.picker_lifetime.restore_from.get().copied();
                    let original = job.before.target;
                    pending = None;
                    if let Some(tray) = restore {
                        gate.consume(original);
                        // Restore only the specific dialog. Do not interrupt
                        // a user who has already moved to another application.
                        if GetForegroundWindow() == tray as HWND
                            && original.alive()
                            && Target::probe(original.window(), &config) == Some(original)
                            && GetForegroundWindow() == tray as HWND
                        {
                            SetForegroundWindow(original.window());
                        }
                    }
                }
                let h = GetForegroundWindow();
                if pending.is_none()
                    && let Some(mask) = watch.as_mut().and_then(|w| w.transfer(h))
                {
                    early = Some(mask);
                    attempted = h;
                    warming = h;
                }
                if pending.is_some() {
                    watch = None;
                } else if message.message == RESCAN {
                    browser::Watch::follow(&mut watch, h, &config, &mut pool, &gate);
                }
                let preparing_owner =
                    pending.is_none() && watch.as_mut().is_some_and(|w| w.tick(h, &config, &gate));
                if message.message == RESCAN || pending.is_some() {
                    probes = 0;
                }
                // Keep trying while a foreground #32770 finishes creating its controls.
                // Target::probe still checks visibility, enabled state and identity before
                // registering either key. Unrelated dialogs stop after a bounded initial scan.
                let candidate = pending.is_none()
                    && probes < if config.auto { 80 } else { 40 }
                    && target::is_dialog(h);
                if construction
                    .as_ref()
                    .is_some_and(|c| !candidate || c.dialog != h || IsWindowVisible(h) != 0)
                {
                    construction = None;
                }
                if !candidate || current.is_some_and(|t| !t.active()) {
                    let rebuilding = candidate
                        && early.is_some()
                        && gate.startup.as_ref().is_some_and(|s| {
                            s.target.window() == h
                                && s.target.exists()
                                && s.permits(s.target, Instant::now(), focus::last_input())
                        });
                    if rebuilding {
                        gate.candidate = None;
                    } else {
                        gate.interrupt();
                    }
                    keys = None;
                    current = None;
                }
                if !candidate || h != warming {
                    warming = null_mut();
                }
                if selection
                    .as_ref()
                    .is_some_and(|p| Some(p.target) != current)
                {
                    selection = None;
                }
                if h != attempted {
                    attempted = null_mut();
                }
                if !candidate
                    || early
                        .as_ref()
                        .is_some_and(|g| g.window() != h || !g.valid() || g.expired(Instant::now()))
                {
                    early = None;
                }
                if gate.startup.as_ref().is_some_and(|s| {
                    s.target.window() != h
                        || early.is_none()
                        || (current.is_none()
                            && !s.permits(s.target, Instant::now(), focus::last_input()))
                }) {
                    gate.interrupt();
                }
                if candidate {
                    if config.auto
                        && probes == 0
                        && warming != h
                        && attempted != h
                        && !gate.seen.iter().any(|t| t.window() == h && t.exists())
                        && Target::warming_browser(h, &config)
                    {
                        pool.warm();
                        warming = h;
                    }
                    // Foreground notification often precedes the first visible
                    // frame. Do not wait for the shell to finish WM_GETTEXT
                    // before masking a verified file-dialog control tree.
                    if config.auto
                        && early.is_none()
                        && attempted != h
                        && !gate.seen.iter().any(|t| t.window() == h && t.exists())
                        && veil::supported(h)
                        && let Some(identity) = Target::preflight(h, &config)
                    {
                        early = veil::Guard::begin(identity);
                        if early.is_some() {
                            if warming != h {
                                pool.warm();
                                warming = h;
                            }
                            attempted = h;
                            construction = None;
                        }
                    }
                    if config.auto
                        && current.is_none()
                        && early.is_none()
                        && construction.is_none()
                        && attempted != h
                        && probes == 0
                        && IsWindowVisible(h) == 0
                    {
                        construction = Construction::listen(h);
                    }
                    if let Some(guard) = early.as_mut()
                        && IsWindowVisible(h) != 0
                    {
                        guard.became_visible();
                    }
                    let first_read = current.is_none();
                    if first_read {
                        current = Target::probe(h, &config);
                        if current.is_none() {
                            if message.message != CONTROL_READY {
                                probes += 1;
                            }
                        }
                        if current.is_some() && config.keys {
                            keys = Some(Keys::register());
                        }
                    }
                    if let Some(dialog) = current {
                        if config.auto && !gate.handled(dialog) {
                            if first_read && dialog.kind == Kind::Open && selection.is_none() {
                                selection = multi::Probe::begin(dialog, dialog.caller());
                            }
                            let sample = if first_read {
                                dialog.read_fields()
                            } else {
                                dialog.snapshot(&config)
                            };
                            let ready = if !dialog.active() {
                                false
                            } else if early.is_some()
                                && dialog.browser_modal(&config)
                                && let Some(input) = focus::last_input()
                            {
                                gate.browser_ready(dialog, sample.as_ref(), Instant::now(), input)
                            } else if gate.startup.is_some() {
                                gate.interrupt();
                                false
                            } else {
                                gate.ready(dialog, sample.as_ref(), Instant::now())
                            };
                            if ready {
                                pending = sample.and_then(|s| {
                                    launch_picker(
                                        &mut pool,
                                        s,
                                        &roots,
                                        102,
                                        early.take(),
                                        selection.take(),
                                    )
                                });
                            } else if sample.is_none()
                                && (gate.warming.is_some() || gate.startup.is_some())
                            {
                                // The controls themselves can be rebuilt at startup.
                                current = None;
                                keys = None;
                            }
                        }
                        if gate.handled(dialog) {
                            early = None;
                        }
                        if pending.is_some() {
                            keys = None;
                            current = None;
                        }
                    }
                }
                // After the first 48 frames, back off on unrelated or slow
                // dialogs. Never keep a discovery timer when nothing is open.
                let delay = if preparing_owner {
                    16
                } else if candidate && current.is_none() && probes >= 48 {
                    90
                } else {
                    gate.poll_delay(pending.is_some(), candidate, current, config.auto)
                };
                if delay != interval {
                    if timer != 0 {
                        KillTimer(null_mut(), timer);
                        timer = 0;
                    }
                    if delay > 0 {
                        timer = SetTimer(null_mut(), 0, delay, None);
                    }
                    interval = if timer == 0 { 0 } else { delay };
                }
            }
        }
        drop(early);
        gate.interrupt();
        if let Ok(mut previous) = HANDLED.lock() {
            *previous = gate.seen;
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

#[cfg(test)]
mod receipt_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_temporary_read_failure_is_bounded_and_cannot_outlive_input() {
        let t = Duration::from_millis(185);
        assert!(retry_unreadable(true, 0, t, Some(120), Some(120)));
        assert!(retry_unreadable(true, 1, t, Some(120), Some(120)));
        assert!(!retry_unreadable(true, 2, t, Some(120), Some(120)));
        assert!(!retry_unreadable(false, 1, t, Some(120), Some(120)));
        assert!(!retry_unreadable(
            true,
            0,
            Duration::from_millis(540),
            Some(120),
            Some(120)
        ));
        assert!(!retry_unreadable(true, 0, t, Some(120), Some(121)));
        assert!(!retry_unreadable(true, 0, t, None, None));
    }
    #[test]
    fn user_cancel_is_never_inferred_from_a_process_exit() {
        let value = json!({"ok":false,"cancelled":true,"error":"cancelled","paths":[]});
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(decision(1, &bytes, Kind::Open), Some(Decision::Cancel));
        let handled = br#"{"ok":false,"cancelled":true,"error":"cancelled","paths":[],"nativeCancelSent":true}"#;
        assert!(decision(1, handled, Kind::Open).is_none());
        for code in [0, 2, 3, 8, -1] {
            assert!(decision(code, &bytes, Kind::Open).is_none());
        }
        for raw in [
            &b""[..],
            br#"{"ok":false,"cancelled":false,"error":"use_system_dialog","paths":[]}"#,
            br#"{"ok":false,"cancelled":true,"error":"cancelled","paths":["file"]}"#,
            br#"{"ok":true,"cancelled":false,"paths":["relative"]}"#,
        ] {
            for code in [0, 1, 3] {
                assert!(decision(code, raw, Kind::Save).is_none());
            }
        }
    }

    #[test]
    fn native_receipt_never_truncates_multiple_paths() {
        let folder = tempfile::tempdir().unwrap();
        let second = folder.path().join("other");
        std::fs::create_dir(&second).unwrap();
        let a = folder.path().join("a.zip");
        std::fs::write(&a, b"a").unwrap();
        for b in [folder.path().join("b.zip"), second.join("a.zip")] {
            std::fs::write(&b, b"b").unwrap();
            let body =
                serde_json::to_vec(&json!({"ok":true,"cancelled":false,"paths":[a,b]})).unwrap();
            assert!(decision(0, &body, Kind::Open).is_none());
        }
    }

    #[test]
    fn continue_receipt_never_confirms_or_cancels() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("occupied.zip");
        std::fs::write(&file, b"existing").unwrap();
        let mut receipt = json!({"ok":false,"cancelled":false,"error":"continue_in_system_dialog",
            "paths":[],"folder":root.path(),"name":null});
        let parse = |code, kind, body: &serde_json::Value| {
            decision(code, &serde_json::to_vec(body).unwrap(), kind)
        };
        for kind in [Kind::Open, Kind::Folder, Kind::Save] {
            assert!(matches!(
                parse(3, kind, &receipt),
                Some(Decision::Continue(_))
            ));
            for code in [0, 1, 2, 8, -1] {
                assert!(parse(code, kind, &receipt).is_none());
            }
        }
        receipt["name"] = json!("另存 新名称.zip");
        assert!(matches!(
            parse(3, Kind::Save, &receipt),
            Some(Decision::Continue(_))
        ));
        for kind in [Kind::Open, Kind::Folder] {
            assert!(parse(3, kind, &receipt).is_none());
        }
        for (key, invalid) in [
            ("ok", json!(true)),
            ("cancelled", json!(true)),
            ("error", json!("use_system_dialog")),
            ("paths", json!([file])),
            ("folder", json!(file)),
            ("folder", json!(root.path().join("missing"))),
            ("folder", json!("shell:Desktop")),
            ("folder", json!("..")),
            ("name", json!("..\\foo.zip")),
            ("name", json!("NUL.zip")),
            ("name", json!("*.zip")),
            ("name", json!("")),
            ("name", json!(123)),
        ] {
            let mut malformed = receipt.clone();
            malformed[key] = invalid;
            assert!(parse(3, Kind::Save, &malformed).is_none(), "{key}");
        }
    }

    #[test]
    fn only_one_existing_selection_of_the_right_kind_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("中文 one.zip");
        let data = |paths: serde_json::Value| {
            serde_json::to_vec(&json!({"ok":true,"cancelled":false,"paths":paths})).unwrap()
        };
        let one = data(json!([file]));
        assert!(decision(0, &one, Kind::Open).is_none());
        assert!(decision(0, &one, Kind::Save).is_some());
        std::fs::write(&file, b"example").unwrap();
        assert!(decision(0, &one, Kind::Open).is_some());
        let inconsistent =
            json!({"ok":true,"cancelled":false,"paths":[file],"error":"caller_closed"});
        assert!(decision(0, &serde_json::to_vec(&inconsistent).unwrap(), Kind::Open).is_none());
        assert!(decision(0, &one, Kind::Folder).is_none());
        assert!(decision(0, &data(json!([file, file])), Kind::Open).is_none());
        assert!(decision(0, &data(json!([root.path()])), Kind::Folder).is_some());
        assert!(decision(0, &data(json!([root.path()])), Kind::Save).is_none());
    }
}
