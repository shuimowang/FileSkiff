use super::*;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    System::SystemInformation::GetTickCount64,
    UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetPropW, IsIconic, IsWindowVisible, RemovePropW,
        SetPropW,
    },
};
use windows_sys::core::w;
const SERVER: *const u16 = w!("FileSkiff.Navigation.v1");
const PROFILE: *const u16 = w!("FileSkiff.Profile.v1");
const SCOPE: *const u16 = w!("FileSkiff.Scope.v1");
const STARTING: *const u16 = w!("FileSkiff.Starting.v1");
const ACTIVE: *const u16 = w!("FileSkiff.Active.v1");
fn key(text: &str) -> usize {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash, Hasher};
    text.hash(&mut hash);
    hash.finish() as usize | 1
}
pub(super) fn profile() -> usize {
    key(&crate::files::path_key(&crate::get_profile()))
}
pub(super) fn scope(roots: &[String]) -> usize {
    key(&crate::scope_key(roots))
}
pub(crate) fn focused(hwnd: isize) {
    unsafe {
        SetPropW(hwnd as HWND, ACTIVE, GetTickCount64().max(1) as _);
    }
}
pub(crate) fn shown(hwnd: isize) {
    unsafe {
        RemovePropW(hwnd as HWND, STARTING);
    }
}
pub(crate) fn unregister(hwnd: isize) {
    for name in [SERVER, PROFILE, SCOPE, ACTIVE, STARTING] {
        unsafe {
            RemovePropW(hwnd as HWND, name);
        }
    }
}
pub(super) fn register(hwnd: isize, nonce: usize, roots: &[String]) -> Result<()> {
    for (name, id) in [
        (PROFILE, profile()),
        (SCOPE, scope(roots)),
        (STARTING, nonce),
        (SERVER, nonce),
    ] {
        if unsafe { SetPropW(hwnd as HWND, name, id as _) } == 0 {
            unregister(hwnd);
            return Err(Failure::failed(io::Error::last_os_error()));
        }
    }
    Ok(())
}
fn prop(hwnd: isize, name: *const u16) -> usize {
    unsafe { GetPropW(hwnd as HWND, name) as usize }
}
// Windows can briefly keep the foreground HWND during minimization.
// Use the same definition in routing, strict queries and snapshot flags.
struct Visibility {
    visible: bool,
    minimized: bool,
    foreground: bool,
}

fn visibility(hwnd: isize) -> Visibility {
    let h = hwnd as HWND;
    unsafe {
        let visible = IsWindowVisible(h) != 0;
        let minimized = IsIconic(h) != 0;
        Visibility {
            visible,
            minimized,
            foreground: visible && !minimized && GetForegroundWindow() == h,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Window {
    pub hwnd: isize,
    pub pid: u32,
    pub nonce: usize,
}
impl Window {
    pub fn inspect(hwnd: isize) -> Result<Self> {
        let nonce = prop(hwnd, SERVER);
        if nonce == 0 {
            return Err(Failure::gone());
        }
        let pid = window_context::window_pid(hwnd).map_err(|_| Failure::gone())?;
        if !window_context::peer(pid) {
            return Err(Failure::denied());
        }
        let value = Self { hwnd, pid, nonce };
        if !value.alive() {
            return Err(Failure::gone());
        }
        Ok(value)
    }
    pub fn alive(self) -> bool {
        prop(self.hwnd, SERVER) == self.nonce
            && window_context::window_pid(self.hwnd) == Ok(self.pid)
    }
    pub fn matches(self, roots: &[String]) -> bool {
        prop(self.hwnd, PROFILE) == profile() && prop(self.hwnd, SCOPE) == scope(roots)
    }
    pub fn visible(self) -> bool {
        unsafe { IsWindowVisible(self.hwnd as HWND) != 0 }
    }
    fn foreground(self) -> bool {
        visibility(self.hwnd).foreground
    }
    pub fn snapshot(self) -> Result<Value> {
        if !self.alive() {
            return Err(Failure::gone());
        }
        let mut state =
            window_context::protocol_snapshot(self.hwnd, self.pid).map_err(|e| match e {
                window_context::ReadError::NotReady | window_context::ReadError::Failed => {
                    Failure::busy()
                }
                window_context::ReadError::Denied(reason) => Failure::new("access_denied", reason),
                _ => Failure::denied(),
            })?;
        if !self.alive() {
            return Err(Failure::gone());
        }
        decorate(&mut state, self.hwnd, self.pid);
        Ok(state)
    }
}
pub(super) fn decorate(state: &mut Value, hwnd: isize, pid: u32) {
    let current = state["selection"].clone();
    if let Some(tabs) = state.get_mut("tabs").and_then(Value::as_array_mut) {
        for tab in tabs {
            let side = if tab["activePane"] == "right" {
                "right"
            } else {
                "left"
            };
            if tab["panes"][side]["selection"].is_null() {
                tab["panes"][side]["selection"] = current.clone();
            }
            for field in ["selection", "selectionCount", "ready", "truncated"] {
                tab[field] = tab["panes"][side][field].clone();
            }
        }
    }
    state["hwnd"] = json!(hwnd.to_string());
    state["pid"] = json!(pid);
    let flags = visibility(hwnd);
    state["foreground"] = json!(flags.foreground);
    state["minimized"] = json!(flags.minimized);
    state["visible"] = json!(flags.visible);
}
unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
    if prop(hwnd as isize, SERVER) != 0 {
        unsafe { (*(data as *mut Vec<isize>)).push(hwnd as isize) }
    }
    1
}
fn list(roots: &[String], routing: bool) -> Vec<Window> {
    candidates(roots, routing, false)
}
// A CLI host acknowledges requests before the first frame. Only navigation
// may reuse that hidden HWND, never selection queries or a hidden old window.
fn candidates(roots: &[String], routing: bool, include_starting: bool) -> Vec<Window> {
    let mut handles = Vec::<isize>::new();
    unsafe {
        EnumWindows(Some(collect), (&raw mut handles) as LPARAM);
    }
    let profile_key = profile();
    let scope_key = scope(roots);
    let mut windows: Vec<_> = handles
        .into_iter()
        .filter(|h| {
            prop(*h, PROFILE) == profile_key
                && (!routing && roots.is_empty() || prop(*h, SCOPE) == scope_key)
        })
        .filter_map(|h| Window::inspect(h).ok())
        .filter(|w| {
            !routing || w.visible() || (include_starting && prop(w.hwnd, STARTING) == w.nonce)
        })
        .collect();
    // Keep z-order for ties, with foreground and most recently used first.
    windows.sort_by_cached_key(|w| std::cmp::Reverse((w.foreground(), prop(w.hwnd, ACTIVE))));
    windows
}
// Picker windows never register as navigation targets. Restrict this list
// to visible windows sharing both the profile and the same index scope.
pub(crate) fn current_folder(roots: &[String]) -> Option<String> {
    list(roots, true).into_iter().find_map(|w| {
        let info = w.snapshot().ok()?;
        (info["ready"] == true)
            .then(|| info["path"].as_str().map(str::to_owned))
            .flatten()
    })
}

/// Read only the most recently active window. An empty, unready or
/// multi-selection there must never expose a file from an older window.
pub(crate) fn current_selection(roots: &[String]) -> Option<Value> {
    list(roots, true).first()?.snapshot().ok()
}

pub(crate) fn open_folders(roots: &[String]) -> Vec<String> {
    let mut folders = Vec::new();
    let mut keys = std::collections::HashSet::new();
    let mut push = |item: &Value| {
        if let Some(path) = item.as_str().filter(|p| !p.is_empty())
            && keys.insert(crate::files::path_key(Path::new(path)))
        {
            folders.push(path.to_owned());
        }
    };
    for w in list(roots, true) {
        let Ok(snapshot) = w.snapshot() else { continue };
        push(&snapshot["path"]);
        for tab in snapshot["tabs"].as_array().into_iter().flatten() {
            push(&tab["left"]);
            push(&tab["right"]);
        }
    }
    folders
}

// Close only verified windows belonging to this installation and scope.
// Each window retains its normal checks for active file and transfer jobs.
pub(crate) fn close_windows(roots: &[String], request_close: bool) -> bool {
    let mut open = false;
    for window in list(roots, false) {
        if window.matches(roots) && window.alive() {
            open = true;
            if request_close {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                        window.hwnd as HWND,
                        windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                        0,
                        0,
                    );
                }
            }
        }
    }
    open
}
// A summon must never navigate, overwrite a tab or interrupt a dialog.
pub(crate) fn summon(roots: &[String], monitor: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetLastActivePopup, SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
    };
    // The GPUI workspace does not install the old window message hook.
    // Let the caller use its --monitor-panel entry instead.
    if monitor {
        return false;
    }
    for w in candidates(roots, true, true) {
        if !w.alive() {
            continue;
        }
        if prop(w.hwnd, STARTING) == w.nonce {
            // The requested window will present itself once its page is ready.
            return true;
        }
        let hwnd = w.hwnd as HWND;
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            let popup = GetLastActivePopup(hwnd);
            let target = if !popup.is_null() && IsWindowVisible(popup) != 0 {
                popup
            } else {
                hwnd
            };
            SetForegroundWindow(target);
        }
        return true;
    }
    false
}

fn has_folder(state: &Value, folder: &str) -> bool {
    let matches = |v: &Value| {
        v.as_str().is_some_and(|p| {
            p == folder
                || crate::files::path_key(Path::new(p)) == crate::files::path_key(Path::new(folder))
        })
    };
    state["tabs"].as_array().is_some_and(|tabs| {
        tabs.iter()
            .any(|tab| matches(&tab["left"]) || matches(&tab["right"]))
    })
}
pub(super) fn choose(request: &Incoming, hwnd: Option<isize>) -> Result<Option<Window>> {
    if let Some(h) = hwnd {
        let target = Window::inspect(h)?;
        if !request.roots.is_empty() && !target.matches(&request.roots) {
            return Err(Failure::gone());
        }
        return Ok(Some(target));
    }
    let windows = candidates(&request.roots, true, true);
    if request.recycle_bin {
        // A bin page is a virtual location. Matching the ordinary directory
        // underneath it could select an unrelated Desktop tab or window.
        let mut available = None;
        for w in windows {
            if let Ok(info) = w.snapshot()
                && let Some(tabs) = info["tabs"].as_array()
            {
                if tabs.iter().any(|tab| tab["view"] == "recycleBin") {
                    return Ok(Some(w));
                }
                if tabs.len() >= 24 {
                    continue;
                }
            }
            available.get_or_insert(w);
        }
        return Ok(available);
    }
    if !request.new_tab
        && !request.split
        && let Some(first) = request.targets.first()
    {
        for &w in &windows {
            if let Ok(info) = w.snapshot()
                && has_folder(&info, &first.folder)
            {
                return Ok(Some(w));
            }
        }
    }
    Ok(windows.first().copied())
}

pub(super) fn query(
    op: &str,
    hwnd: Option<isize>,
    roots: &[String],
    json_mode: bool,
) -> Result<Value> {
    if op == "--list-windows" {
        let rows = list(roots, false).into_iter().map(|w| {
            let state = w.snapshot().unwrap_or_else(|_| json!({"ready":false}));
            let mut basic = json!({
                "ready":state["ready"],"path":state["path"],"activeTabId":state["activeTabId"],
                "tabCount":state["tabs"].as_array().map_or(0, Vec::len),"activePane":state["activePane"]
            });
            decorate(&mut basic, w.hwnd, w.pid);
            basic
        }).collect::<Vec<_>>();
        return Ok(json!({"ok":true,"windows":rows}));
    }
    let w = if let Some(h) = hwnd {
        let w = Window::inspect(h)?;
        if !roots.is_empty() && !w.matches(roots) {
            return Err(Failure::gone());
        }
        w
    } else {
        list(roots, false)
            .into_iter()
            .find(|w| w.visible())
            .ok_or_else(Failure::gone)?
    };
    // A background window can still be loading. Strict foreground queries
    // must not report its readiness or fall back to its snapshot.
    if op == "--active-window" && !w.foreground() {
        return Err(Failure::gone());
    }
    let mut info = w.snapshot()?;
    if op == "--active-window" && info["foreground"] != true {
        return Err(Failure::gone());
    }
    if op == "--selection" && info["truncated"] == true {
        return Err(Failure::new(
            "too_large",
            "The selection exceeds the shared snapshot limit.",
        ));
    }
    if op == "--current-dir" && !info["path"].is_string() {
        return Err(Failure::busy());
    }
    if (op == "--current-dir" || op == "--selection") && info["ready"] != true {
        return Err(Failure::busy());
    }
    if op == "--current-dir" || op == "--selection" {
        let mut out = json!({"ok":true,"hwnd":w.hwnd.to_string(),"pid":w.pid,"activeTabId":info["activeTabId"],"activePane":info["activePane"],"path":info["path"],"view":info["view"]});
        if op == "--selection" {
            out["selection"] = info["selection"].take();
        }
        return Ok(out);
    }
    if !json_mode && op == "--query" {
        info["hwnd"] = json!(w.hwnd);
        if let Some(tabs) = info["tabs"].as_array_mut() {
            for tab in tabs {
                tab["active"] = tab["activePane"].clone();
            }
        }
    }
    info["ok"] = true.into();
    Ok(info)
}
