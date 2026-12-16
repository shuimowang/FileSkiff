//! Optional per-installation standby. This process has no browser, index,
//! folder watchers or file-operation workers. Only the UI can change settings.
mod keys;
pub(crate) mod login;
mod resident;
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
const CONFLICT: usize = 2;
const NO_ICON: usize = 3;
const STOPPED: usize = 4;
const WIN_E_UNAVAILABLE: usize = 5;
const WIN_E_ACTIVE: u32 = WM_APP + 174;

fn unavailable() -> String {
    t(
        "无法启动后台服务，请重试。",
        "Could not start standby. Try again.",
    )
    .into()
}
fn hotkey_busy() -> String {
    t(
        "快捷键已被占用或由系统保留，请换一组。",
        "This shortcut is in use or reserved by Windows. Try another.",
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
        CONFLICT => hotkey_busy(),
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

#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Options {
    owner: PathBuf,
    tray: bool,
    hotkey: String,
    #[serde(default, rename = "winE", skip_serializing_if = "std::ops::Not::not")]
    win_e: bool,
}
impl Options {
    fn enabled(&self) -> bool {
        self.win_e || self.keep_alive(false)
    }
    fn keep_alive(&self, startup: bool) -> bool {
        startup || self.tray || !self.hotkey.is_empty()
    }
    fn stored(&self) -> Value {
        if self.enabled() {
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
    pub(crate) fn window_lease(&self) -> Option<std::os::windows::io::OwnedHandle> {
        win_e::join(&win_e::marker(self))
    }
    pub(crate) fn window_closed(&self) {
        let hwnd = self.window();
        if !hwnd.is_null() && Self::owner(hwnd) {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    hwnd,
                    win_e::RECHECK,
                    0,
                    0,
                );
            }
        }
    }
    fn target(&self) -> Result<&Path> {
        self.target.as_deref().ok_or_else(other_copy)
    }
    fn read(&self) -> Result<(Value, Options)> {
        let raw = preferences::background(&self.storage)?;
        let mut current = Options::default();
        if !raw.is_null() {
            current = serde_json::from_value(raw.clone()).map_err(|_| unavailable())?;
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
    fn window(&self) -> HWND {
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
    fn synchronize(&self, enabled: bool) -> Result<()> {
        let mut hwnd = self.window();
        if !hwnd.is_null() && !Self::owner(hwnd) {
            // Notify an older managed worker to re-check its stable launcher.
            // A different installation must never be closed or taken over.
            if self.message(hwnd, APPLY)? != STOPPED {
                return Err(other_copy());
            }
            hwnd = null_mut();
        }
        if !enabled {
            if !hwnd.is_null() {
                self.message(hwnd, WM_CLOSE)?;
            }
            return Ok(());
        }
        if hwnd.is_null() {
            let child = start(true, &self.roots, None)?;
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
        if let Ok((_, cfg)) = self.read()
            && (cfg.enabled() || self.startup().unwrap_or(false))
        {
            let _ = self.synchronize(true);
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
    pub(crate) fn request(&self, a: &Value) -> Result<Value> {
        let _lock = self.lock()?;
        let action = crate::text(a, "action")?;
        let (raw, old) = self.read()?;
        let mut next = old.clone();
        let login = self.startup();
        let before = login.as_ref().ok().copied().unwrap_or(false);
        let mut startup = before;
        let flag = || a["value"].as_bool().ok_or_else(unavailable);
        match action {
            "status" => (),
            "tray" => next.tray = flag()?,
            "winE" => next.win_e = flag()?,
            "startup" if self.roots.is_empty() => {
                login.as_ref().map_err(Clone::clone)?;
                startup = flag()?;
            }
            "hotkey" => {
                let key = crate::text(a, "value")?;
                if !key.is_empty() && keys::parse(key).is_none() {
                    return Err(hotkey_busy());
                }
                next.hotkey = key.to_owned();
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
            let update_profile = matches!(action, "tray" | "hotkey" | "winE") && updated != raw;
            if update_profile {
                preferences::replace_background(&self.storage, &raw, &updated)?;
            }
            if let Err(error) = self.synchronize(next.enabled() || startup) {
                // A conflict in some other setting must never reverse an
                // explicit opt-out. Keep the switch off even on an IPC timeout.
                if action == "winE" && !next.win_e {
                    let h = self.window();
                    if !h.is_null() && Self::owner(h) && self.message(h, WIN_E_ACTIVE) != Ok(0) {
                        return Err(error);
                    }
                } else {
                    if update_profile {
                        preferences::replace_background(&self.storage, &updated, &raw)?;
                    }
                    if startup != before {
                        login::set(self.target()?, before)?;
                    }
                    let _ = self.synchronize(old.enabled() || before);
                    return Err(error);
                }
            }
        }
        let h = self.window();
        let state = if h.is_null() || !Self::owner(h) {
            STOPPED
        } else {
            self.message(h, STATUS).unwrap_or(0)
        };
        let win_e_active =
            state != STOPPED && !h.is_null() && self.message(h, WIN_E_ACTIVE) == Ok(1);
        let warning = if (next.enabled() || startup) && state != READY {
            Some(status_error(state))
        } else {
            None
        };
        Ok(
            json!({"startup":startup,"tray":next.tray,"hotkey":next.hotkey,"running":state==READY,
            "winE":next.win_e,"winEActive":win_e_active,"warning":warning,"startupError":login.err(),"scoped":!self.roots.is_empty()}),
        )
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

fn start(standby: bool, roots: &[String], folder: Option<&Path>) -> Result<Child> {
    let mut cmd = Command::new(env::current_exe().map_err(|_| unavailable())?);
    if standby {
        cmd.arg("--standby");
    }
    if let Some(folder) = folder {
        cmd.arg("--open").arg(folder);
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

pub(crate) fn new_window(path: &str, roots: &[String]) -> Result<Value> {
    let folder = Path::new(path);
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(t("找不到文件夹。", "Folder not found.").into());
    }
    start(false, roots, Some(folder)).map(|_| Value::Null)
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
    let (_, cfg) = profile.read()?;
    if !cfg.enabled() && !profile.startup().unwrap_or(false) {
        return Ok(());
    }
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
    fn win_e_is_independent_and_does_not_force_standby() {
        let old = json!({"owner":"C:\\Files\\FileSkiff.exe","tray":false,"hotkey":"Ctrl+Alt+E"});
        let mut cfg: Options = serde_json::from_value(old.clone()).unwrap();
        assert!(!cfg.win_e);
        assert_eq!(cfg.stored(), old);
        cfg.win_e = true;
        assert!(cfg.keep_alive(false));
        assert_eq!(cfg.stored()["hotkey"], "Ctrl+Alt+E");
        cfg.hotkey.clear();
        assert!(cfg.enabled());
        assert!(!cfg.keep_alive(false));
        assert!(cfg.keep_alive(true));
        assert_eq!(cfg.stored()["winE"], true);
        cfg.tray = true;
        assert!(cfg.keep_alive(false));
        cfg.tray = false;
        cfg.win_e = false;
        assert!(cfg.stored().is_null());
    }
}
