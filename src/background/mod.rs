//! One resident per profile serves Win+E, dialog assistance, the tray and
//! configured folder monitors without keeping a browser or disk index open.
mod browse;
mod dialogs;
pub(crate) use dialogs::{can_present_picker, remember_picker_pair, return_picker_focus};
mod launch;
pub(crate) use launch::try_open_grouped;
pub(crate) mod login;
mod monitor_pipe;
mod resident;
mod restore;
pub(crate) use restore::restore_desktop;
pub(crate) mod surface;
mod win_e;

use crate::user_registry::wide;
use crate::{
    automation,
    i18n::{self, t},
    packages, preferences,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, WAIT_ABANDONED, WAIT_OBJECT_0},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForInputIdle, WaitForSingleObject},
    UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APP,
        WM_CLOSE,
    },
};

type Result<T> = std::result::Result<T, String>;
const APPLY: u32 = WM_APP + 168;
const STATUS: u32 = WM_APP + 169;
const READY: usize = 1;
const NO_ICON: usize = 3;
const STOPPED: usize = 4;
const WIN_E_UNAVAILABLE: usize = 5;
const DIALOG_UNAVAILABLE: usize = 6;
const BROWSE_UNAVAILABLE: usize = 7;
const FOLDER_ACTIVE: u32 = WM_APP + 195;
const LAUNCH_ACTIVE: u32 = WM_APP + 196;
const WIN_E_ACTIVE: u32 = WM_APP + 174;
const MONITOR_READY: u32 = WM_APP + 175;
pub(crate) const SHOW_MONITOR: u32 = WM_APP + 176;
const TRAY_ACTIVE: u32 = WM_APP + 177;
const WATCH_COUNT: u32 = WM_APP + 178;
const CANCEL_EXIT: u32 = WM_APP + 179;
const DIALOG_ACTIVE: u32 = WM_APP + 180;

fn unavailable() -> String {
    t(
        "无法启动后台服务，请重试。",
        "Could not start standby. Try again.",
    )
    .into()
}
fn other_copy() -> String {
    t(
        "后台功能已由另一份青屿管理。",
        "Another FileSkiff installation manages standby.",
    )
    .into()
}
fn status_error(code: usize) -> String {
    match code {
        BROWSE_UNAVAILABLE => t(
            "无法连接 Windows 资源管理器。请关闭该选项或重试。",
            "Could not connect to File Explorer. Turn this option off or retry.",
        )
        .into(),
        DIALOG_UNAVAILABLE => t(
            "未能启用青屿文件选择器，请重试。",
            "Could not enable the FileSkiff picker. Try again.",
        )
        .into(),
        WIN_E_UNAVAILABLE => t(
            "未能启用 Win+E，仍由系统资源管理器处理。",
            "Could not enable Win+E. File Explorer still handles it.",
        )
        .into(),
        NO_ICON => t(
            "无法注册 Windows 通知图标。",
            "Could not register the notification area icon.",
        )
        .into(),
        _ => unavailable(),
    }
}
fn code_language() -> usize {
    match i18n::tag() {
        "en" => 2,
        "zh-TW" => 3,
        "ja" => 4,
        "ko" => 5,
        _ => 1,
    }
}
fn set_language(id: usize) {
    if let Some(tag) = ["zh-CN", "en", "zh-TW", "ja", "ko"].get(id.wrapping_sub(1)) {
        i18n::select(tag);
    }
}

fn enabled() -> bool {
    true
}

fn is_enabled(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Options {
    owner: PathBuf,
    #[serde(default, rename = "winE", skip_serializing_if = "std::ops::Not::not")]
    win_e: bool,
    #[serde(
        default,
        rename = "folderOpen",
        skip_serializing_if = "std::ops::Not::not"
    )]
    folder_open: bool,
    #[serde(
        default,
        rename = "explorerLaunch",
        skip_serializing_if = "std::ops::Not::not"
    )]
    explorer_launch: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    dialogs: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    desktop: bool,
    #[serde(
        default = "enabled",
        rename = "dialogKeys",
        skip_serializing_if = "is_enabled"
    )]
    dialog_keys: bool,
    #[serde(
        default = "enabled",
        rename = "dialogAuto",
        skip_serializing_if = "is_enabled"
    )]
    dialog_auto: bool,
    #[serde(
        default,
        rename = "dialogExcluded",
        skip_serializing_if = "Vec::is_empty"
    )]
    dialog_excluded: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            owner: PathBuf::new(),
            win_e: false,
            folder_open: false,
            explorer_launch: false,
            dialogs: false,
            desktop: false,
            dialog_keys: true,
            dialog_auto: true,
            dialog_excluded: vec![],
        }
    }
}

// Exclusions match executable base names only. Never interpret user input
// as a path, a pattern, or a command to launch.
fn exclusions(values: &[String]) -> Result<Vec<String>> {
    if values.len() > 64 {
        return Err(t("最多排除 64 个应用。", "You can exclude up to 64 apps.").into());
    }
    let mut names = Vec::new();
    for value in values {
        let name = value.trim().to_lowercase();
        if name
            .strip_suffix(".exe")
            .is_none_or(|stem| stem.trim().is_empty())
            || crate::files::child_path(Path::new(""), &name).is_err()
        {
            return Err(t(
                "请输入应用的文件名，例如 chrome.exe。",
                "Enter an executable name such as chrome.exe.",
            )
            .into());
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}
impl Options {
    fn from_saved(mut raw: Value) -> Result<Self> {
        // Retired preferences must not block loading unrelated background features.
        if let Some(fields) = raw.as_object_mut() {
            fields.remove("hotkey");
            fields.remove("tray");
            fields.remove("desktopHotkey");
            fields.remove("dialogToolbar");
        }
        let mut options: Self = serde_json::from_value(raw).map_err(|_| unavailable())?;
        options.dialog_excluded = exclusions(&options.dialog_excluded)?;
        Ok(options)
    }
    fn update_dialogs(&mut self, args: &Value) -> Result<()> {
        // Merge a partial edit only after validating it against the live settings.
        if let Some(before) = args.get("previous")
            && (before["dialogs"] != self.dialogs
                || before["dialogKeys"] != self.dialog_keys
                || before["dialogAuto"] != self.dialog_auto)
        {
            return Err(t(
                "系统设置已变化，请刷新状态后重试。",
                "System settings changed. Refresh the status and try again.",
            )
            .into());
        }
        let flag = |key: &str, current| match args.get(key) {
            Some(value) => value.as_bool().ok_or_else(unavailable),
            None => Ok(current),
        };
        let dialogs = flag("value", flag("dialogs", self.dialogs)?)?;
        let keys = flag("dialogKeys", self.dialog_keys)?;
        let auto = flag("dialogAuto", self.dialog_auto)?;
        if !keys && !auto {
            return Err(t(
                "请保留自动选择或快捷键中的一项。要停用青屿文件选择器，请关闭总开关。",
                "Keep automatic opening or shortcuts enabled. To disable the FileSkiff picker, turn off the main switch.",
            )
            .into());
        }
        if let Some(value) = args.get("dialogExcluded") {
            if let Some(previous) = args.get("previousExcluded")
                && *previous != json!(self.dialog_excluded)
            {
                return Err(t("设置正忙。", "Settings are busy.").into());
            }
            let list: Vec<String> =
                serde_json::from_value(value.clone()).map_err(|_| unavailable())?;
            self.dialog_excluded = exclusions(&list)?;
        }
        self.dialogs = dialogs;
        self.dialog_keys = keys;
        self.dialog_auto = auto;
        Ok(())
    }
    fn update_open(&mut self, action: &str, value: bool, previous: &Value) -> Result<()> {
        let conflict = if action == "folderOpen" {
            previous["folderOpen"] != self.folder_open
        } else {
            previous["winE"] != self.win_e || previous["explorerLaunch"] != self.explorer_launch
        };
        if previous.is_object() && conflict {
            return Err(t(
                "系统设置已变化，请刷新状态后重试。",
                "System settings changed. Refresh the status and try again.",
            )
            .into());
        }
        match action {
            "folderOpen" => self.folder_open = value,
            "winE" | "explorerLaunch" => {
                self.win_e = value;
                self.explorer_launch = value && action == "explorerLaunch";
            }
            _ => return Err(unavailable()),
        }
        Ok(())
    }
    fn stored(&self) -> Value {
        if self.win_e
            || self.folder_open
            || self.explorer_launch
            || self.desktop
            || self.dialogs
            || !self.dialog_auto
            || !self.dialog_keys
            || !self.dialog_excluded.is_empty()
        {
            json!(self)
        } else {
            Value::Null
        }
    }
}

struct Lock(HANDLE);
impl Lock {
    fn take(name: &str) -> Result<Self> {
        let h = unsafe { CreateMutexW(null_mut(), 0, wide(name).as_ptr()) };
        if h.is_null() {
            return Err(unavailable());
        }
        match unsafe { WaitForSingleObject(h, 5000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(h)),
            _ => {
                unsafe { CloseHandle(h) };
                Err(unavailable())
            }
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Profile {
    storage: PathBuf,
    roots: Vec<String>,
    target: Option<PathBuf>,
    id: String,
}
impl Profile {
    pub(crate) fn new(storage: PathBuf, roots: Vec<String>, target: Option<PathBuf>) -> Self {
        let id = format!(
            "{:x}",
            Sha256::digest(crate::files::path_key(&storage).as_bytes())
        );
        Self {
            storage,
            roots,
            target,
            id,
        }
    }
    fn target(&self) -> Result<&Path> {
        self.target.as_deref().ok_or_else(other_copy)
    }
    fn read(&self) -> Result<(Value, Options)> {
        let raw = preferences::background(&self.storage)?;
        let mut current = Options::default();
        if !raw.is_null() {
            current = Options::from_saved(raw.clone())?;
            // This is an ownership marker, never a launch path. Moving a
            // portable app must not strand the settings or silently take
            // over a different installation's running worker.
            if current.owner != self.target()? {
                if !self.window().is_null() {
                    return Err(other_copy());
                }
                current = Options::default();
            }
        }
        current.owner = self.target()?.to_owned();
        Ok((raw, current))
    }
    fn startup(&self) -> Result<bool> {
        if self.roots.is_empty() {
            login::status(self.target()?)
        } else {
            Ok(false)
        }
    }
    fn class(&self) -> String {
        format!("FileSkiff.Standby.1.{}", &self.id[..32])
    }
    pub(crate) fn window(&self) -> HWND {
        unsafe { FindWindowW(wide(&self.class()).as_ptr(), std::ptr::null()) }
    }
    fn lock(&self) -> Result<Lock> {
        Lock::take(&format!(
            r"Local\FileSkiff.Standby.Change.{}",
            &self.id[..32]
        ))
    }
    fn message(&self, h: HWND, message: u32) -> Result<usize> {
        let mut result = 0usize;
        if unsafe {
            SendMessageTimeoutW(
                h,
                message,
                code_language(),
                0,
                SMTO_ABORTIFHUNG,
                2300,
                &mut result,
            )
        } == 0
        {
            return Err(unavailable());
        }
        Ok(result)
    }
    fn owner(h: HWND) -> bool {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
        }
        crate::window_context::peer(pid)
    }
    fn monitor_path(&self) -> PathBuf {
        crate::monitor::config_path(&crate::get_profile(), &self.roots)
    }
    fn watches(&self) -> bool {
        crate::monitor::enabled(&self.monitor_path())
    }

    pub(crate) fn monitor(&self, args: &Value) -> Result<Value> {
        let action = crate::text(args, "action")?;
        if !matches!(action, "save" | "remove" | "status" | "clear" | "resume") {
            return Err(t("未知监控操作。", "Unknown monitoring operation.").into());
        }
        let _lock = self.lock()?;
        let editing = matches!(action, "save" | "remove");
        let h = self.window();
        if !h.is_null() && !Self::owner(h) {
            return Err(other_copy());
        }
        if !h.is_null() && self.message(h, MONITOR_READY)? == 1 {
            let reply = if action == "resume" {
                monitor_pipe::request(h, &json!({"action":"status"}))?
            } else {
                monitor_pipe::request(h, args)?
            };
            return Ok(reply);
        }

        // A read never undoes an explicit Exit standby. An initial save or
        // Resume starts the watcher after releasing the XML ownership lock.
        if editing || action == "resume" {
            if !crate::window_context::ordinary_client() {
                return Err(unavailable());
            }
            self.target()?;
            self.read()?;
        }
        let offline = crate::monitor::offline(&self.monitor_path(), args)?;
        if (editing || action == "resume") && offline["paused"] == true {
            let deadline = Instant::now() + Duration::from_millis(3500);
            let result = self.synchronize();
            // WaitForInputIdle can return before the standby window is registered
            // or its monitor pipe is listening. The edit is already committed:
            // only probe readiness, never replay the save or spawn another worker.
            loop {
                let h = self.window();
                if !h.is_null() {
                    if !Self::owner(h) {
                        return Err(other_copy());
                    }
                    if self.message(h, MONITOR_READY)? == 1 {
                        return monitor_pipe::request(h, &json!({"action":"status"}));
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            if editing {
                // Present the saved rule and Resume if standby is still offline.
                return Ok(offline);
            }
            result?;
            return Err(unavailable());
        }
        Ok(offline)
    }

    fn synchronize(&self) -> Result<()> {
        let mut hwnd = self.window();
        if !hwnd.is_null() && !Self::owner(hwnd) {
            // Notify an older managed worker to re-check its stable launcher.
            // A different installation must never be closed or taken over.
            if self.message(hwnd, APPLY)? != STOPPED {
                return Err(other_copy());
            }
            hwnd = null_mut();
        }
        if hwnd.is_null() {
            let child = start(true, &self.roots, false)?;
            if unsafe { WaitForInputIdle(child.as_raw_handle(), 3500) } != 0 {
                return Err(unavailable());
            }
            hwnd = self.window();
            if hwnd.is_null() || !Self::owner(hwnd) {
                return Err(unavailable());
            }
        }
        let result = self.message(hwnd, APPLY)?;
        if result == READY {
            Ok(())
        } else {
            Err(status_error(result))
        }
    }
    pub(crate) fn resume(&self) {
        if !crate::window_context::ordinary_client() {
            return;
        }
        let Ok(_lock) = self.lock() else { return };
        if self.read().is_ok() {
            let _ = self.synchronize();
        }
    }
    pub(crate) fn cancel_exit(&self) {
        let h = self.window();
        if !h.is_null() && Self::owner(h) {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h, CANCEL_EXIT, 0, 0);
            }
        }
    }
    pub(crate) fn language_changed(&self) {
        let h = self.window();
        if !h.is_null() && Self::owner(h) {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    h,
                    resident::LANGUAGE,
                    code_language(),
                    0,
                );
            }
        }
    }
    pub(crate) fn desktop_preferences(&self, args: &Value) -> Result<Value> {
        // Serialize owner checks with standby changes, without starting or
        // reconfiguring standby just to inspect the desktop layout.
        let _lock = self.lock()?;
        let (raw, current) = self.read()?;
        if args["action"] == "set" {
            if !crate::window_context::ordinary_client() {
                return Err(unavailable());
            }
            let h = self.window();
            if (!h.is_null() && !Self::owner(h))
                || raw["owner"]
                    .as_str()
                    .is_some_and(|owner| Path::new(owner) != current.owner.as_path())
            {
                return Err(other_copy());
            }
        }
        crate::desktop_data::preferences(&self.storage, args)
    }
    pub(crate) fn request(&self, a: &Value) -> Result<Value> {
        let _lock = self.lock()?;
        let action = crate::text(a, "action")?;
        let (raw, old) = self.read()?;
        if action == "desktop"
            && raw["owner"]
                .as_str()
                .is_some_and(|owner| Path::new(owner) != old.owner)
        {
            return Err(other_copy());
        }
        let mut next = old.clone();
        let login = self.startup();
        let before = login.as_ref().ok().copied().unwrap_or(false);
        let mut startup = before;
        let flag = || a["value"].as_bool().ok_or_else(unavailable);
        match action {
            "status" => (),
            "winE" | "folderOpen" | "explorerLaunch" => {
                next.update_open(action, flag()?, &a["previous"])?
            }
            "dialogs" => next.update_dialogs(a)?,
            "desktop" => next.desktop = flag()?,
            "startup" if self.roots.is_empty() => {
                login.as_ref().map_err(Clone::clone)?;
                startup = flag()?;
            }
            "retry" => (),
            _ => return Err(unavailable()),
        }
        if action != "status" {
            if !crate::window_context::ordinary_client() {
                return Err(unavailable());
            }
            let updated = next.stored();
            if startup != before {
                login::set(self.target()?, startup)?;
            }
            let update_profile = matches!(
                action,
                "winE" | "dialogs" | "desktop" | "folderOpen" | "explorerLaunch"
            ) && updated != raw;
            if update_profile {
                preferences::replace_background(&self.storage, &raw, &updated)?;
            }
            // An explicit switch back to Windows earns a return path. Never
            // register it on first run, in a scoped picker, or on uninstall.
            // Failure to add the shortcut must not prevent leaving the desktop.
            let restore_verb =
                if self.roots.is_empty() && action == "desktop" && old.desktop && !next.desktop {
                    crate::shell_menu::restore::set(&old.owner, true)
                } else {
                    Ok(())
                };
            if let Err(error) = self.synchronize() {
                // A conflict in some other setting must never reverse an
                // explicit opt-out. Keep the switch off even on an IPC timeout.
                let disabled = match action {
                    "winE" if !next.win_e => Some(WIN_E_ACTIVE),
                    "folderOpen" if !next.folder_open => Some(FOLDER_ACTIVE),
                    "explorerLaunch" if !next.explorer_launch => Some(LAUNCH_ACTIVE),
                    "winE" if old.explorer_launch => Some(LAUNCH_ACTIVE),
                    "dialogs" if !next.dialogs => Some(DIALOG_ACTIVE),
                    "desktop" if !next.desktop => Some(surface::STATE),
                    _ => None,
                };
                if let Some(message) = disabled {
                    let h = self.window();
                    if !h.is_null() && Self::owner(h) && self.message(h, message) != Ok(0) {
                        return Err(error);
                    }
                } else {
                    if update_profile {
                        preferences::replace_background(&self.storage, &updated, &raw)?;
                    }
                    if startup != before {
                        login::set(self.target()?, before)?;
                    }
                    let _ = self.synchronize();
                    return Err(error);
                }
            }
            restore_verb?;
        }
        let h = self.window();
        let state = if h.is_null() || !Self::owner(h) {
            STOPPED
        } else {
            self.message(h, STATUS).unwrap_or(0)
        };
        let win_e_active =
            state != STOPPED && !h.is_null() && self.message(h, WIN_E_ACTIVE) == Ok(1);
        let dialogs_active = state != STOPPED && self.message(h, DIALOG_ACTIVE) == Ok(1);
        let folder_active =
            next.folder_open && state != STOPPED && self.message(h, FOLDER_ACTIVE) == Ok(1);
        let home_active =
            next.explorer_launch && win_e_active && self.message(h, LAUNCH_ACTIVE) == Ok(1);
        let tray = state != STOPPED && self.message(h, TRAY_ACTIVE) == Ok(1);
        let desktop_state = if state != STOPPED {
            self.message(h, surface::STATE).unwrap_or_default()
        } else {
            0
        };
        let desktop_active = desktop_state == surface::ACTIVE;
        let warning = if state != READY {
            Some(status_error(state))
        } else {
            None
        };
        Ok(json!({"startup":startup,"tray":tray,"running":state==READY,
            "desktop":next.desktop, "desktopActive":desktop_active,
            "desktopState":surface::phase(next.desktop, desktop_state),
            "dialogs":next.dialogs,"dialogsActive":dialogs_active,
            "dialogKeys":next.dialog_keys,"dialogAuto":next.dialog_auto,"dialogExcluded":next.dialog_excluded,
            "folderOpen":next.folder_open,"folderOpenActive":folder_active,
            "explorerLaunch":next.explorer_launch,"explorerLaunchActive":home_active,
            "winE":next.win_e,"winEActive":win_e_active,"warning":warning,"startupError":login.err(),"scoped":!self.roots.is_empty()}))
    }
}

pub(crate) fn stop_for_uninstall(exe: &Path) -> Result<()> {
    let storage = crate::get_profile().join("Rust");
    let app = Profile::new(storage, vec![], Some(exe.to_owned()));
    let h = app.window();
    if !h.is_null() && Profile::owner(h) {
        app.message(h, WM_CLOSE)?;
    }
    Ok(())
}

fn start(standby: bool, roots: &[String], monitor: bool) -> Result<Child> {
    let mut cmd = Command::new(env::current_exe().map_err(|_| unavailable())?);
    if standby {
        cmd.arg("--standby");
    } else if monitor {
        cmd.arg("--monitor-panel");
    } else if roots.is_empty() {
        // The tray is already the launching process. Avoid sending this
        // empty launch back to it. No paths follow the option terminator.
        cmd.arg("--");
    }
    for root in roots {
        cmd.arg("--index-root").arg(root);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())
}

pub(crate) fn standby(args: Vec<String>) -> Result<()> {
    if !crate::window_context::ordinary_client()
        || args
            .chunks(2)
            .any(|pair| pair.len() != 2 || pair[0] != "--index-root")
    {
        return Err(unavailable());
    }
    let roots = crate::launch::parse(args)?.roots;
    let mut storage = crate::get_profile().join("Rust");
    if !roots.is_empty() {
        storage = storage.join("Scopes").join(crate::scope_key(&roots));
    }
    i18n::select(preferences::saved_language(&storage).unwrap_or(i18n::FOLLOW_SYSTEM));
    let profile = Profile::new(storage, roots, packages::desktop::launcher(None));
    profile.read()?;
    let existing = profile.window();
    if !existing.is_null() && Profile::owner(existing) {
        return Ok(());
    }
    resident::run(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_handoff_preserves_old_shortcut_and_independent_switches() {
        let mut v = Options::from_saved(json!({"owner":"FileSkiff.exe","winE":true})).unwrap();
        assert!(v.win_e && !v.explorer_launch && !v.folder_open);
        v.update_open("folderOpen", true, &Value::Null).unwrap();
        assert!(
            v.update_open("folderOpen", false, &json!({"folderOpen":false}))
                .is_err()
        );
        v.update_open(
            "explorerLaunch",
            true,
            &json!({"winE":true,"explorerLaunch":false}),
        )
        .unwrap();
        assert!(v.folder_open && v.win_e && v.explorer_launch);
        assert_eq!(Options::from_saved(v.stored()).unwrap(), v);
        v.update_open("winE", true, &Value::Null).unwrap();
        assert!(v.folder_open && v.win_e && !v.explorer_launch);
        v.update_open("explorerLaunch", false, &Value::Null)
            .unwrap();
        assert!(v.folder_open && !v.win_e && !v.explorer_launch);
        v.update_open("folderOpen", false, &Value::Null).unwrap();
        assert!(v.stored().is_null());
    }
    #[test]
    fn file_picker_is_opt_in_and_independent_of_win_e() {
        let old = json!({"owner":"C:\\Apps\\FileSkiff.exe","winE":true});
        let mut options = Options::from_saved(old.clone()).unwrap();
        assert!(!options.dialogs && options.dialog_auto && options.dialog_keys);
        assert!(options.dialog_excluded.is_empty());
        assert_eq!(options.stored(), old);
        options.update_dialogs(&json!({"dialogs":true})).unwrap();
        assert_eq!(options.stored()["dialogs"], true);
        options
            .update_dialogs(&json!({"dialogKeys":false}))
            .unwrap();
        options.update_dialogs(&json!({"value":false})).unwrap();
        assert!(options.win_e && !options.dialogs && !options.dialog_keys);
        let mut restored = Options::from_saved(options.stored()).unwrap();
        assert_eq!(options, restored);
        restored.update_dialogs(&json!({"value":true})).unwrap();
        assert!(restored.dialogs && restored.dialog_auto && !restored.dialog_keys);
        restored.win_e = false;
        assert_eq!(restored.stored()["dialogs"], true);
        assert!(
            restored
                .update_dialogs(&json!({"dialogAuto":false}))
                .is_err()
        );
        assert!(restored.dialog_auto);
    }

    #[test]
    fn picker_upgrades_toolbar_settings_without_opt_in_or_duplicate_controls() {
        for enabled in [true, false] {
            for toolbar in [true, false] {
                let old = json!({
                    "owner":"FileSkiff.exe", "winE":true, "desktop":true,
                    "dialogs":enabled, "dialogToolbar":toolbar,
                    "dialogKeys":false, "dialogExcluded":["chrome.exe"]
                });
                let options = Options::from_saved(old).unwrap();
                assert_eq!(options.dialogs, enabled);
                assert!(
                    options.desktop && options.win_e && options.dialog_auto && !options.dialog_keys
                );
                assert_eq!(options.dialog_excluded, ["chrome.exe"]);
                let clean = options.stored();
                assert!(clean.get("dialogToolbar").is_none());
                assert!(clean.get("dialogAuto").is_none());
                assert_eq!(Options::from_saved(clean).unwrap(), options);
            }
        }
    }

    #[test]
    fn stale_picker_window_cannot_overwrite_a_newer_change() {
        let mut current = Options::default();
        let before = json!({"dialogs":false,"dialogAuto":true,"dialogKeys":true});
        let request = json!({"dialogs":true,"previous":before});
        current.update_dialogs(&request).unwrap();
        assert!(current.dialogs);
        let unchanged = current.clone();
        assert!(
            current
                .update_dialogs(&json!({"dialogAuto":false,"previous":before}))
                .is_err()
        );
        assert_eq!(current, unchanged);
    }

    #[test]
    fn shortcuts_only_picker_survives_disabling_and_reenabling() {
        let mut options = Options::default();
        options.update_dialogs(&json!({"dialogs":true})).unwrap();
        assert!(options.dialog_auto);
        options
            .update_dialogs(&json!({"dialogAuto":false}))
            .unwrap();
        options.update_dialogs(&json!({"dialogs":false})).unwrap();
        assert_eq!(options.stored()["dialogAuto"], false);
        let mut restored = Options::from_saved(options.stored()).unwrap();
        assert!(!restored.dialog_auto && !restored.dialogs && restored.dialog_keys);
        restored.update_dialogs(&json!({"dialogs":true})).unwrap();
        assert!(restored.dialogs && !restored.dialog_auto);
        assert!(
            restored
                .update_dialogs(&json!({"dialogAuto":"yes"}))
                .is_err()
        );
        assert!(
            restored
                .update_dialogs(&json!({"dialogKeys":false}))
                .is_err()
        );
        assert!(restored.dialog_keys && !restored.dialog_auto);
        restored
            .update_dialogs(&json!({"dialogAuto":true,"dialogKeys":false}))
            .unwrap();
        assert!(restored.dialog_auto && !restored.dialog_keys);
    }

    #[test]
    fn file_dialog_exclusions_cannot_redirect_or_clobber_other_windows() {
        let mut options = Options::default();
        options
            .update_dialogs(&json!({
                "dialogExcluded":[" chrome.EXE ", "Chrome.exe", "测试 应用.Exe"],
                "previousExcluded":[]
            }))
            .unwrap();
        assert_eq!(options.dialog_excluded, vec!["chrome.exe", "测试 应用.exe"]);
        assert_eq!(Options::from_saved(options.stored()).unwrap(), options);
        assert!(
            options
                .update_dialogs(&json!({"dialogExcluded":[],"previousExcluded":[]}))
                .is_err()
        );
        options.update_dialogs(&json!({"dialogs":true})).unwrap();
        assert_eq!(options.dialog_excluded.len(), 2);
        for name in [
            "*",
            "*.exe",
            ".exe",
            "..\\chrome.exe",
            "app.exe:stream.exe",
            "a",
            "bad\n.exe",
            "NUL.exe",
        ] {
            assert!(exclusions(&[name.to_owned()]).is_err(), "{name}");
        }
        assert!(exclusions(&vec!["a.exe".to_string(); 65]).is_err());
        options
            .update_dialogs(&json!({"dialogExcluded":[], "dialogs":false}))
            .unwrap();
        assert!(options.stored().is_null());
    }

    #[test]
    fn win_e_is_independent_of_the_tray() {
        let mut options = Options::default();
        assert!(options.stored().is_null());
        options.win_e = true;
        let saved = options.stored();
        assert_eq!(saved["winE"], true);
        assert!(saved.get("tray").is_none());
        assert!(saved.get("hotkey").is_none());
        assert!(Options::from_saved(saved).unwrap().win_e);
        options.win_e = false;
        assert!(options.stored().is_null());
    }

    #[test]
    fn migration_keeps_win_e_and_drops_retired_settings() {
        let mut old =
            json!({"owner":"C:\\Files\\FileSkiff.exe","tray":false,"hotkey":"Ctrl+Alt+E"});
        let retired = Options::from_saved(old.clone()).unwrap();
        assert!(retired.stored().is_null());
        old["winE"] = json!(true);
        let migrated = Options::from_saved(old.clone()).unwrap();
        assert!(migrated.win_e);
        assert_eq!(migrated.stored()["owner"], old["owner"]);
        assert_eq!(migrated.stored()["winE"], true);
        assert!(migrated.stored().get("hotkey").is_none());
        old["other"] = json!(true);
        assert!(Options::from_saved(old).is_err());
    }
}
