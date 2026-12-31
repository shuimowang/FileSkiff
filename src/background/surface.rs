//! The tray process owns at most one desktop surface for its profile.
//! Only a handshake from that child marks the surface usable. Explorer's
//! permanent desktop icon setting remains unchanged.
use super::{Options, Profile, Result, unavailable};
use serde_json::json;
use std::{
    env,
    process::{Child, Command, Stdio},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, KillTimer, PostMessageW, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT,
        SW_HIDE, SendMessageTimeoutW, SetTimer, ShowWindowAsync, WM_APP, WM_CLOSE,
    },
};

pub(super) const STATE: u32 = WM_APP + 181;
pub(crate) const TOGGLE: u32 = WM_APP + 182;
pub(crate) const RELOAD: u32 = WM_APP + 184;
pub(super) const CONNECT: u32 = WM_APP + 186;
pub(super) const ATTACHED: u32 = WM_APP + 187;
pub(super) const STOP: u32 = WM_APP + 188;
pub(super) const COUNTDOWN: u32 = WM_APP + 189;
pub(super) const TIMER: usize = 3;
pub(super) const ACTIVE: usize = 1;
pub(super) const STARTING: usize = 2;
pub(super) const STOPPING: usize = 3;
pub(super) const PAUSED: usize = 4;

fn release_on_exit(lease: &mut Option<u32>, release: impl FnOnce(u32) -> bool) -> bool {
    if !lease.is_none_or(release) {
        return false;
    }
    *lease = None;
    true
}

pub(super) fn phase(enabled: bool, state: usize) -> &'static str {
    match state {
        ACTIVE => "active",
        STARTING => "starting",
        STOPPING => "stopping",
        _ if enabled => "paused",
        _ => "off",
    }
}

fn pid(window: HWND) -> u32 {
    let mut p = 0;
    if !window.is_null() {
        unsafe {
            GetWindowThreadProcessId(window, &mut p);
        }
    }
    p
}

/// Capability held by the surface process. A manually invoked command must
/// never cover the desktop without an opted-in tray supervising that exact PID.
pub(crate) struct Session {
    owner: isize,
    owner_pid: u32,
}

impl Session {
    pub(crate) fn connect(owner: isize, roots: &[String]) -> Result<Self> {
        let mut home = crate::get_profile().join("Rust");
        if !roots.is_empty() {
            home = home.join("Scopes").join(crate::scope_key(roots));
        }
        let profile = Profile::new(home, roots.to_vec(), None);
        let h = owner as HWND;
        let owner_pid = pid(h);
        if owner_pid == 0 || h != profile.window() || !Profile::owner(h) {
            return Err(unavailable());
        }
        let session = Self { owner, owner_pid };
        session.handshake(CONNECT, 0)?;
        Ok(session)
    }
    pub(crate) fn alive(&self) -> bool {
        pid(self.owner as HWND) == self.owner_pid
    }
    fn handshake(&self, message: u32, parameter: isize) -> Result<()> {
        let mut accepted = 0;
        if self.alive()
            && unsafe {
                SendMessageTimeoutW(
                    self.owner as HWND,
                    message,
                    std::process::id() as usize,
                    parameter,
                    SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                    2400,
                    &mut accepted,
                )
            } != 0
            && accepted == 1
        {
            Ok(())
        } else {
            Err(unavailable())
        }
    }
    pub(crate) fn ready(&self, hwnd: isize) -> Result<()> {
        self.handshake(ATTACHED, hwnd)
    }
    // Only numbers cross the process boundary. The resident supplies
    // localized text, the icon and the Windows notification preferences.
    pub(crate) fn countdown_finished(&self, count: u32, minutes: u64) {
        if self.alive() && count > 0 {
            let detail = if count > 1 {
                -(count as isize)
            } else {
                isize::try_from(minutes).unwrap_or_default()
            };
            unsafe {
                PostMessageW(
                    self.owner as HWND,
                    COUNTDOWN,
                    std::process::id() as usize,
                    detail,
                );
            }
        }
    }
    pub(crate) fn stop(&self) -> Result<()> {
        self.handshake(STOP, 0)
    }
}

#[derive(Default)]
pub(super) struct Surface {
    owner: HWND,
    child: Option<Child>,
    window: HWND,
    started: Option<Instant>,
    // Only the PID held by the production child's process handle can own
    // temporary Shell visibility markers. Test profiles never inspect them.
    shell_owner: Option<u32>,
    stop_since: Option<Instant>,
    last_recovery: Option<Instant>,
    enabled: bool,
    stopping: bool,
    restart: bool,
}
impl Surface {
    pub fn state(&self) -> usize {
        if self.stopping {
            STOPPING
        } else if self.child.is_none() {
            if self.enabled { PAUSED } else { 0 }
        } else if self.has_window() {
            ACTIVE
        } else {
            STARTING
        }
    }
    fn has_window(&self) -> bool {
        !self.window.is_null()
            && self
                .child
                .as_ref()
                .is_some_and(|c| c.id() == pid(self.window))
    }
    pub fn accepts(&self, source: usize) -> bool {
        self.enabled
            && !self.stopping
            && self
                .child
                .as_ref()
                .is_some_and(|c| c.id() as usize == source)
    }
    pub fn ready(&mut self, source: usize, h: HWND) -> bool {
        if !self.accepts(source)
            || pid(h) as usize != source
            || (!self.window.is_null() && self.window != h)
        {
            return false;
        }
        self.window = h;
        crate::module_status::surface(self.owner, Some(h));
        true
    }
    pub fn notify(&self, message: u32) {
        if self.state() != ACTIVE {
            return;
        }
        unsafe {
            PostMessageW(self.window, message, 0, 0);
        }
    }
    fn launch(&mut self, profile: &Profile) {
        if !self.enabled || self.child.is_some() {
            return;
        }
        let Ok(exe) = env::current_exe() else { return };
        let mut cmd = Command::new(exe);
        cmd.arg("--desktop-surface")
            .arg((self.owner as isize).to_string());
        for root in &profile.roots {
            cmd.arg("--index-root").arg(root);
        }
        // Do not allow a surface to start without crash supervision.
        if unsafe { SetTimer(self.owner, TIMER, 500, None) } == 0 {
            return;
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(child) = child {
            self.shell_owner = profile.roots.is_empty().then(|| child.id());
            self.child = Some(child);
            self.started = Some(Instant::now());
        } else {
            unsafe {
                KillTimer(self.owner, TIMER);
            }
        }
    }
    pub fn apply(&mut self, owner: HWND, profile: &Profile, options: &Options) {
        self.owner = owner;
        self.enabled = options.desktop;
        if !self.enabled {
            self.close();
            return;
        }
        if self.stopping {
            self.restart = true;
        } else if self.child.is_none() {
            self.launch(profile);
        }
    }
    pub fn close(&mut self) {
        self.restart = false;
        if self.stopping {
            return;
        }
        self.stopping = self.child.is_some();
        self.stop_since = self.stopping.then(Instant::now);
        if self.has_window() {
            unsafe {
                ShowWindowAsync(self.window, SW_HIDE);
                PostMessageW(self.window, WM_CLOSE, 0, 0);
            }
        }
    }
    pub fn disable(&mut self, profile: &Profile) -> bool {
        // Even if a settings write fails, let the user immediately escape
        // the current overlay. The persisted switch can still be retried.
        self.enabled = false;
        self.close();
        disable(profile)
    }
    pub fn shell_restarted(&mut self) {
        if self.enabled {
            self.close();
            self.restart = true;
        }
    }
    fn restore_shell(&self) -> bool {
        self.shell_owner.is_none_or(|pid| {
            crate::desktop_host::hide_input_for(pid);
            crate::desktop_host::restore_for(pid)
        })
    }
    pub fn tick(&mut self, profile: &Profile) {
        if let Some(child) = self.child.as_mut() {
            let status = child.try_wait();
            if status.is_err() {
                // A supervision failure should also return control to Windows.
                self.close();
                let _ = self.restore_shell();
                return;
            }
            if matches!(status, Ok(None)) {
                if !self.stopping
                    && !self.has_window()
                    && self
                        .started
                        .is_some_and(|s| s.elapsed() > Duration::from_secs(20))
                {
                    self.close();
                }
                // Closing the surface may stall. Let normal cleanup go first,
                // but release the Shell even if WM_CLOSE cannot be processed.
                if self
                    .stop_since
                    .is_some_and(|s| s.elapsed() >= Duration::from_secs(2))
                {
                    let _ = self.restore_shell();
                }
                return;
            }
            // Recover an unexpected loss of a live desktop once. Startup
            // failures or repeated crashes leave the real desktop available.
            if !self.stopping
                && self.enabled
                && !self.window.is_null()
                && self
                    .last_recovery
                    .is_none_or(|at| at.elapsed() > Duration::from_secs(60))
            {
                self.restart = true;
                self.last_recovery = Some(Instant::now());
            }
            self.window = null_mut();
            crate::module_status::surface(self.owner, None);
            // Keep the old process handle until all matching marks are
            // cleared, including on abnormal exit before the ready handshake.
            // A replacement must not inherit an already hidden Windows view.
            if !release_on_exit(&mut self.shell_owner, crate::desktop_host::restore_for) {
                self.stopping = true;
                return;
            }
            self.stop_since = None;
            self.child = None;
            self.stopping = false;
            self.started = None;
        }
        unsafe {
            KillTimer(self.owner, TIMER);
        }
        if std::mem::take(&mut self.restart) && self.enabled {
            self.launch(profile);
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        self.close();
        // The resident's timer disappears on tray exit or version handoff.
        // The child also restores on owner loss, so this path is idempotent.
        let _ = self.restore_shell();
    }
}

// The settings writer serializes changes with all other windows, then
// synchronously calls APPLY. Never hold the tray thread across this roundtrip.
fn disable(profile: &Profile) -> bool {
    let profile = profile.clone();
    std::thread::Builder::new()
        .name("fileskiff-desktop-stop".into())
        .spawn(move || {
            let _ = profile.request(&json!({"action":"desktop","value":false}));
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restoration_retries_before_relaunch_and_skips_scoped_profiles() {
        // Use fake callbacks only. Never interact with the live Shell.
        let mut owner = None;
        assert!(release_on_exit(&mut owner, |_| panic!("scoped test")));
        owner = Some(1234);
        assert!(!release_on_exit(&mut owner, |id| {
            assert_eq!(id, 1234);
            false
        }));
        assert_eq!(owner, Some(1234));
        assert!(release_on_exit(&mut owner, |id| id == 1234));
        assert_eq!(owner, None);
        assert!(release_on_exit(&mut owner, |_| panic!("already released")));
    }
    #[test]
    fn desktop_preferences_are_optional_and_independent() {
        let mut current = Options::default();
        assert!(current.stored().is_null());
        current.desktop = true;
        let restored = Options::from_saved(current.stored()).unwrap();
        assert_eq!(current, restored);
        assert!(restored.desktop && !restored.win_e && !restored.dialogs);
        current.desktop = false;
        assert!(current.stored().is_null());
    }

    #[test]
    fn old_desktop_hotkey_does_not_block_loading_or_survive_a_save() {
        let mut saved = json!({
            "owner":"C:\\Files\\FileSkiff.exe",
            "desktop":true,
            "desktopHotkey":"Ctrl+Alt+Space",
            "winE":true,
            "dialogs":true,
            "dialogExcluded":["example.exe"]
        });
        let current = Options::from_saved(saved.clone()).unwrap();
        saved.as_object_mut().unwrap().remove("desktopHotkey");
        assert_eq!(current.stored(), saved);
    }
}
