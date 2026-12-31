//! Detect the common dialog by its control tree, never by the localized title.
//! Text transfers go to a specific validated HWND; no clipboard or global input.
use super::Config;
use crate::{user_registry::wide, window_context};
use std::{path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{
        Input::KeyboardAndMouse::{IsWindowEnabled, VK_RETURN},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Open,
    Save,
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Target {
    hwnd: isize,
    pid: u32,
    tid: u32,
    created: u64,
    owner: isize,
    input: isize,
    ok: isize,
    cancel: isize,
    filter: isize,
    address: isize,
    pub kind: Kind,
    pub upload_folder: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Snapshot {
    pub target: Target,
    pub text: String,
    pub folder: Option<String>,
    pub filter: Option<String>,
    address_caption: Option<String>,
    filter_caption: Option<String>,
}

pub(super) struct PickOptions<'a> {
    pub folder: &'a str,
    pub name: Option<&'a str>,
    pub filter: Option<&'a str>,
}

/// F11 navigates the original dialog. The address bar is asynchronous:
/// send the request once, then read its breadcrumb on later resident ticks.
/// No confirming or cancelling button is involved.
#[derive(Debug, PartialEq)]
pub(super) struct Continuation {
    folder: String,
    name: Option<String>,
    navigating: bool,
}

impl Continuation {
    pub(super) fn new(kind: Kind, folder: &str, name: Option<&str>) -> Option<Self> {
        // Match pick_options' drive paths. Shell address bars may expand
        // environment tokens or interpret device paths as commands.
        if folder.as_bytes().get(1) != Some(&b':') || folder.matches('%').count() > 1 {
            return None;
        }
        let path = crate::picker::absolute(folder).ok()?;
        if !path.is_dir() {
            return None;
        }
        if let Some(name) = name {
            if kind != Kind::Save || name.trim() != name {
                return None;
            }
            crate::files::child_path(&path, name).ok()?;
        }
        Some(Self {
            folder: path.to_str()?.to_owned(),
            name: name.map(str::to_owned),
            navigating: false,
        })
    }

    // true keeps the existing veil for another bounded tick. Any mismatch,
    // expiry or loss of activation releases it without touching another HWND.
    pub(super) fn waiting(
        &mut self,
        before: &Snapshot,
        config: &Config,
        fresh: impl Fn() -> bool,
        caller: Option<Identity>,
    ) -> bool {
        let target = before.target;
        let matches_owner = || (target.owner == 0 || caller.is_some()) && target.caller() == caller;
        if !fresh() || !target.active() || !matches_owner() {
            return false;
        }
        let Some(current) = target.snapshot(config) else {
            return false;
        };
        if (!self.navigating && current != *before)
            || current.filter_caption != before.filter_caption
            || !fresh()
        {
            return false;
        }
        let arrived = current.folder.as_deref().is_some_and(|path| {
            crate::files::path_key(Path::new(path))
                == crate::files::path_key(Path::new(&self.folder))
        });
        if !arrived {
            if self.navigating {
                return current.folder.is_none() || current.folder == before.folder;
            }
            self.navigating = true;
            return target.navigate(&self.folder).is_some();
        }
        if let Some(name) = self.name.as_deref()
            && current.text == before.text
            && current.text != name
            && current.filter.as_deref().is_none_or(|filter| {
                let lower = name.to_lowercase();
                filter
                    .split(';')
                    .any(|mask| lower.ends_with(mask.trim_start_matches('*')))
            })
            && matches_owner()
            && fresh()
        {
            // fill reads back the edit. Even on failure leave it to the
            // user and host dialog to decide what to do next.
            target.fill(name);
        }
        false
    }
}

impl Snapshot {
    // Keep a virtual location, an unsupported mask, or a quoted group of
    // files in the original dialog. None of them means "use the Desktop".
    pub(super) fn pick_options(&self) -> Option<PickOptions<'_>> {
        let folder = self.folder.as_deref()?;
        if folder.encode_utf16().count() > 16384
            || !Path::new(folder).is_absolute()
            || folder.as_bytes().get(1) != Some(&b':')
        {
            return None;
        }
        if let Some(caption) = self.filter_caption.as_deref()
            && self.filter.is_none()
            && !unrestricted(caption)
        {
            return None;
        }
        let name = if self.target.kind == Kind::Folder || self.text.is_empty() {
            None
        } else {
            Some(proposed_name(folder, &self.text)?)
        };
        Some(PickOptions {
            folder,
            name,
            filter: self.filter.as_deref(),
        })
    }
}

fn proposed_name<'a>(folder: &str, text: &'a str) -> Option<&'a str> {
    let text = if let Some(quoted) = text.strip_prefix('"') {
        quoted.strip_suffix('"')?
    } else {
        text
    };
    if text.ends_with(['/', '\\', '.']) {
        return None;
    }
    let path = Path::new(text);
    let name = if path.is_absolute() {
        let parent = path.parent()?;
        if crate::files::path_key(parent) != crate::files::path_key(Path::new(folder)) {
            return None;
        }
        path.file_name()?.to_str()?
    } else {
        text
    };
    if name.trim() != name {
        return None;
    }
    crate::files::child_path(Path::new(folder), name).ok()?;
    Some(name)
}

// Controls on Windows 10/11, including the DirectUI save dialog layout.
const FILENAME: i32 = 1148;
const FILETYPE: i32 = 1136;
const FOLDER: i32 = 1152;
const ADDRESS: i32 = 41477;
fn class(h: HWND) -> String {
    let mut b = [0; 64];
    let n = unsafe { GetClassNameW(h, b.as_mut_ptr(), b.len() as i32) };
    String::from_utf16_lossy(&b[..n as usize])
}
fn id(h: HWND) -> i32 {
    unsafe { GetDlgCtrlID(h) }
}
fn parent(h: HWND) -> HWND {
    unsafe { GetParent(h) }
}
fn msg(h: HWND, m: u32, w: usize, l: isize) -> Option<usize> {
    let mut r = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            m,
            w,
            l,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
            180,
            &mut r,
        )
    };
    (ok != 0).then_some(r)
}
pub(super) fn responsive(h: HWND) -> bool {
    // No data or input. The same short timeout as our control reads.
    msg(h, WM_NULL, 0, 0).is_some()
}
fn text(h: HWND) -> Option<String> {
    let mut short = [0u16; 512];
    let n = msg(h, WM_GETTEXT, short.len(), short.as_mut_ptr() as isize)?;
    if n < short.len() - 1 {
        return String::from_utf16(&short[..n]).ok();
    }
    // The first result may have been truncated. Read the complete value
    // before comparing snapshots, including a possible UTF-16 surrogate pair.
    let mut buf = vec![0u16; 32768];
    let len = msg(h, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
    if len >= buf.len() - 1 {
        return None;
    }
    String::from_utf16(&buf[..len]).ok()
}
fn set_text(h: HWND, value: &str) -> bool {
    let data = wide(value);
    data.len() < 32768
        && !value.contains(['\0', '\r', '\n'])
        && msg(h, WM_SETTEXT, 0, data.as_ptr() as isize) == Some(1)
        && text(h).as_deref() == Some(value)
}
fn child(h: HWND, kind: &str) -> Option<HWND> {
    let c = unsafe { FindWindowExW(h, null_mut(), wide(kind).as_ptr(), std::ptr::null()) };
    (!c.is_null()).then_some(c)
}
fn controls(h: HWND) -> Vec<HWND> {
    children::<false>(h)
}

fn children<const INITIALIZING: bool>(h: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect<const INITIALIZING: bool>(w: HWND, p: LPARAM) -> i32 {
        let values = unsafe { &mut *(p as *mut Vec<HWND>) };
        if INITIALIZING || unsafe { IsWindowVisible(w) } != 0 {
            values.push(w);
        }
        (values.len() < 512) as i32
    }
    let mut values = Vec::new();
    unsafe {
        EnumChildWindows(
            h,
            Some(collect::<INITIALIZING>),
            (&raw mut values) as LPARAM,
        );
    }
    values
}
fn unique(values: &[HWND], test: impl Fn(HWND) -> bool) -> Option<HWND> {
    let mut hits = values.iter().copied().filter(|&h| test(h));
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}
fn process(pid: u32, config: &Config) -> Option<(u64, String)> {
    if config.scoped && Some(pid) != config.test_pid && !window_context::peer(pid) {
        return None;
    }
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    let mut start = FILETIME::default();
    let mut end = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe {
        let valid = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0
            && GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) != 0;
        CloseHandle(h);
        valid
    };
    if !ok || !window_context::same_user_desktop_process(pid, start) {
        return None;
    }
    let exe = String::from_utf16(&buf[..len as usize]).ok()?;
    let name = Path::new(&exe).file_name()?.to_str()?.to_lowercase();
    if config.excluded.contains(&name) {
        return None;
    }
    Some((
        (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime),
        name,
    ))
}

// Chrome may foreground the dialog before it is visible or enabled.
// Only the class is needed to keep a bounded discovery timer alive.
pub(super) fn foreground_dialog(h: HWND) -> bool {
    #[cfg(test)]
    {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if tid != 0 && pid == std::process::id() {
            // A private desktop is not the input desktop. Verify its own
            // active dialog without activating or switching desktops.
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            return unsafe { GetGUIThreadInfo(tid, &mut info) != 0 && info.hwndActive == h };
        }
    }
    unsafe { GetForegroundWindow() == h }
}

pub(super) fn is_dialog(h: HWND) -> bool {
    !h.is_null() && class(h) == "#32770"
}
fn candidate(h: HWND) -> bool {
    is_dialog(h)
        && unsafe { IsWindowVisible(h) != 0 && IsWindowEnabled(h) != 0 && IsIconic(h) == 0 }
}

// The button and input arrangement is shared by classic Open and Save As.
// Treat an unrecognised action as native-only rather than guessing that it
// will just read an existing file.
fn action_caption(caption: &str) -> String {
    // A translated button often ends with an accelerator such as (&O).
    // Strip only a single-letter suffix. "Open and delete" is not Open.
    let plain = caption.replace('&', "").to_lowercase();
    let trimmed = plain.trim().trim_end_matches(['…', '.']).trim_end();
    if let Some(inner) = trimmed.strip_suffix([')', '）'])
        && let Some((label, key)) = inner.rsplit_once(['(', '（'])
        && key.len() == 1
        && key.as_bytes()[0].is_ascii_alphanumeric()
    {
        return label.trim_end().to_owned();
    }
    trimmed.to_owned()
}
fn classic_kind(caption: &str) -> Option<Kind> {
    let normalized = action_caption(caption);
    let any = |names: &[&str]| names.contains(&normalized.as_str());
    if any(&[
        "保存",
        "另存",
        "另存为",
        "另存為",
        "另存新檔",
        "儲存",
        "存储",
        "存檔",
        "存盘",
        "導出",
        "导出",
        "저장",
        "다른 이름으로 저장",
        "名前を付けて保存",
        "別名で保存",
        "書き出し",
        "save",
        "save as",
        "export",
        "enregistrer",
        "speichern",
        "guardar",
    ]) {
        Some(Kind::Save)
    } else if any(&[
        "打开",
        "開く",
        "打开文件",
        "開啟檔案",
        "选择文件",
        "選擇檔案",
        "開啟",
        "開き",
        "选择",
        "選擇",
        "選択",
        "上传",
        "上傳",
        "添付",
        "导入",
        "匯入",
        "열기",
        "선택",
        "업로드",
        "가져오기",
        "open",
        "open file",
        "open files",
        "select",
        "select file",
        "select files",
        "choose",
        "choose file",
        "choose files",
        "attach",
        "upload",
        "import",
        "ouvrir",
        "öffnen",
        "abrir",
    ]) {
        Some(Kind::Open)
    } else {
        None
    }
}

fn folder_action(caption: &str) -> bool {
    matches!(
        action_caption(caption).as_str(),
        "选择文件夹"
            | "选择文件夹位置"
            | "选取文件夹"
            | "选择目录"
            | "選擇資料夾"
            | "選取資料夾"
            | "選擇目錄"
            | "选择"
            | "選擇"
            | "确定"
            | "確定"
            | "ok"
            | "select folder"
            | "choose folder"
            | "select"
            | "choose"
            | "フォルダーの選択"
            | "フォルダーを選択"
            | "フォルダの選択"
            | "폴더 선택"
            | "sélectionner un dossier"
            | "ordner auswählen"
            | "seleccionar carpeta"
    )
}

// Localized breadcrumb prefixes and punctuation must not leak into the
// path. A virtual location may have no filesystem spelling at all.
fn folder_from_caption(caption: &str) -> Option<String> {
    let raw = caption.trim();
    let value = if Path::new(raw).is_absolute() {
        raw
    } else {
        let (_, tail) = raw.split_once([':', '：'])?;
        tail.trim()
    };
    Path::new(value).is_absolute().then(|| value.to_string())
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Identity {
    hwnd: isize,
    pid: u32,
    tid: u32,
    created: u64,
}

impl Identity {
    #[cfg(test)]
    pub(super) fn fixture(hwnd: isize) -> Self {
        Self {
            hwnd,
            pid: 101,
            tid: 202,
            created: 303,
        }
    }

    // A brokered file dialog (e.g. Chrome) can belong to another process.
    // Pin the actual owner, never a process name or whichever browser is open.
    pub(super) fn capture(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if hwnd.is_null() || tid == 0 || pid == 0 {
            return None;
        }
        Some(Self {
            hwnd: hwnd as isize,
            pid,
            tid,
            created: process(pid, &Config::default())?.0,
        })
    }

    pub(super) fn window(self) -> HWND {
        self.hwnd as HWND
    }
    pub(super) fn thread(self) -> (u32, u32) {
        (self.pid, self.tid)
    }
    pub(super) fn exists(self) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(self.window(), &mut pid) == self.tid && pid == self.pid }
    }
}

enum Layout {
    Folder,
    Classic,
    Save,
}

struct Form {
    pid: u32,
    tid: u32,
    ok: HWND,
    cancel: HWND,
    input: HWND,
    address: HWND,
    filter: HWND,
    layout: Layout,
}

// Only a verified standard browser folder dialog may opt into the
// upload-specific action. Do not extend the general folder verb list.
fn upload_caption(caption: &str) -> bool {
    matches!(
        action_caption(caption).as_str(),
        "上传"
            | "上传文件夹"
            | "上傳"
            | "上傳資料夾"
            | "upload"
            | "upload folder"
            | "アップロード"
            | "フォルダーをアップロード"
            | "업로드"
            | "폴더 업로드"
    )
}
// Match the actual top-level browser, respecting the same scope and
// exclusions as the final picker. Never enable observation globally.
pub(super) fn browser_window(h: HWND, cfg: &Config) -> Option<Identity> {
    if !cfg.auto
        || h.is_null()
        || class(h) != "Chrome_WidgetWin_1"
        || unsafe { IsWindowVisible(h) == 0 || IsIconic(h) != 0 || GetAncestor(h, GA_ROOT) != h }
    {
        return None;
    }
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
    if tid == 0 || pid == 0 || pid == std::process::id() {
        return None;
    }
    let (created, name) = process(pid, cfg)?;
    browser(&name).then_some(Identity {
        hwnd: h as isize,
        pid,
        tid,
        created,
    })
}

fn browser_owner(dialog: HWND, app: &str, config: &Config) -> bool {
    if !browser(app) {
        return false;
    }
    let owner = unsafe { GetWindow(dialog, GW_OWNER) };
    if owner.is_null()
        || class(owner) != "Chrome_WidgetWin_1"
        || unsafe {
            IsWindowEnabled(owner) != 0 || IsWindowVisible(owner) == 0 || IsIconic(owner) != 0
        }
    {
        return false;
    }
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(owner, &mut pid);
    }
    process(pid, config).is_some_and(|(_, name)| name == app)
        && unsafe { GetWindow(dialog, GW_OWNER) == owner }
}

impl Form {
    // A signature alone only permits temporary masking. All actual actions
    // still require the visible, enabled controls and a recognized caption.
    fn confirm(self, h: HWND, config: &Config) -> Option<Target> {
        let caption = text(self.ok)?;
        let (created, app) = process(self.pid, config)?;
        let upload_folder = matches!(self.layout, Layout::Folder)
            && upload_caption(&caption)
            && browser_owner(h, &app, config);
        let kind = match self.layout {
            Layout::Folder if folder_action(&caption) || upload_folder => Kind::Folder,
            Layout::Classic => classic_kind(&caption)?,
            Layout::Save if classic_kind(&caption) == Some(Kind::Save) => Kind::Save,
            _ => return None,
        };
        Some(Target {
            hwnd: h as isize,
            pid: self.pid,
            tid: self.tid,
            created,
            owner: unsafe { GetWindow(h, GW_OWNER) } as isize,
            ok: self.ok as isize,
            cancel: self.cancel as isize,
            input: self.input as isize,
            address: self.address as isize,
            filter: self.filter as isize,
            kind,
            upload_folder,
        })
    }
}

// The owner is always the window returned by GW_OWNER. Ordinary apps host
// their own dialog. Only known brokered browsers may split the two across
// processes, and then both identities and the browser window class must match.
fn browser(exe: &str) -> bool {
    matches!(exe, "chrome.exe" | "msedge.exe")
}

fn compatible_owner(
    dialog_pid: u32,
    dialog_created: u64,
    owner: Identity,
    owner_class: &str,
    dialog_app: &str,
    owner_app: &str,
) -> bool {
    if dialog_app != owner_app {
        return false;
    }
    if dialog_pid == owner.pid {
        return dialog_created == owner.created;
    }
    browser(dialog_app) && owner_class == "Chrome_WidgetWin_1"
}

impl Target {
    pub(super) fn caller(self) -> Option<Identity> {
        let hwnd = self.owner as HWND;
        if hwnd.is_null() || !self.exists() || unsafe { GetWindow(self.window(), GW_OWNER) } != hwnd
        {
            return None;
        }
        Identity::capture(hwnd)
    }

    pub(super) fn multi_owner(self, owner: Identity) -> Option<()> {
        if self.kind != Kind::Open
            || self.caller() != Some(owner)
            || unsafe { IsWindowEnabled(owner.window()) } != 0
        {
            return None;
        }
        let app = self.application()?;
        let owner_app = if self.pid == owner.pid {
            None
        } else {
            let (created, name) = process(owner.pid, &Config::default())?;
            if created != owner.created {
                return None;
            }
            Some(name)
        };
        if !compatible_owner(
            self.pid,
            self.created,
            owner,
            &class(owner.window()),
            &app,
            owner_app.as_deref().unwrap_or(&app),
        ) {
            return None;
        }
        Some(())
    }

    // Only inspect the real shell file list, not the navigation tree or
    // the history list of a combo box. Require an actual modal relationship.
    pub(super) fn shell_items(self, owner: Identity) -> Option<(isize, u32)> {
        self.multi_owner(owner)?;
        let fields = controls(self.window());
        let view = unique(&fields, |w| id(w) == 1121 && class(w) == "SHELLDLL_DefView")?;
        let list = unique(&fields, |w| parent(w) == view && class(w) == "DirectUIHWND")?;
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(list, &mut pid) };
        (pid == self.pid && tid == self.tid).then_some((list as isize, pid))
    }
    pub fn window(self) -> HWND {
        self.hwnd as HWND
    }
    pub fn probe(h: HWND, config: &Config) -> Option<Self> {
        if !candidate(h) {
            return None;
        }
        Self::inspect::<false>(h)?.confirm(h, config)
    }
    // Before WM_SHOWWINDOW the controls already exist, but IsWindowVisible
    // rejects the entire tree. Inspect class/ID/parent only; don't send
    // blocking text messages into a UI thread still creating the dialog.
    pub(super) fn preflight(h: HWND, config: &Config) -> Option<Identity> {
        if !foreground_dialog(h) {
            return None;
        }
        Self::signature(h, config)
    }

    // A disabled browser can still be the foreground window while a new
    // Save As broker constructs its controls. Only a proven child of this
    // exact owner is eligible, and only while it is still invisible.
    pub(super) fn constructing(owner: Identity, front: HWND, config: &Config) -> Option<Identity> {
        let hwnd = owner.window();
        if !config.auto || hwnd.is_null() || front != hwnd || unsafe { IsWindowEnabled(hwnd) != 0 }
        {
            return None;
        }
        let mut next = null_mut();
        let mut popup = None;
        for n in 0..64 {
            next = unsafe {
                FindWindowExW(
                    null_mut(),
                    next,
                    windows_sys::core::w!("#32770"),
                    std::ptr::null(),
                )
            };
            if next.is_null() {
                break;
            }
            if n == 63 {
                return None;
            }
            if unsafe { GetWindow(next, GW_OWNER) } == hwnd {
                if popup.is_some() {
                    return None;
                }
                popup = Some(next);
            }
        }
        let h = popup?;
        if unsafe { IsWindowVisible(h) != 0 } || !super::veil::supported(h) {
            return None;
        }
        let expected = Self::signature(h, config)?;
        let (created, app) = process(expected.pid, config)?;
        (expected.created == created
            && browser_owner(h, &app, config)
            && Identity::capture(hwnd) == Some(owner)
            && unsafe { GetWindow(h, GW_OWNER) == hwnd })
        .then_some(expected)
    }
    fn signature(h: HWND, config: &Config) -> Option<Identity> {
        if !config.auto || !is_dialog(h) || unsafe { IsIconic(h) != 0 || IsWindowEnabled(h) == 0 } {
            return None;
        }
        let form = Self::inspect::<true>(h)?;
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if tid == 0 || (tid, pid) != (form.tid, form.pid) {
            return None;
        }
        Some(Identity {
            hwnd: h as isize,
            pid,
            tid,
            created: process(pid, config)?.0,
        })
    }

    // A hidden modal owned by a verified browser may need to build the
    // shell controls for several frames. Only warm the renderer here.
    // This is deliberately insufficient to mask, show or submit anything.
    pub(super) fn warming_browser(h: HWND, cfg: &Config) -> bool {
        if !cfg.auto
            || !is_dialog(h)
            || !foreground_dialog(h)
            || unsafe { IsWindowVisible(h) != 0 || IsIconic(h) != 0 }
        {
            return false;
        }
        let owner = unsafe { GetWindow(h, GW_OWNER) };
        if owner.is_null() || class(owner) != "Chrome_WidgetWin_1" {
            return false;
        }
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
        }
        pid != 0 && process(pid, cfg).is_some_and(|(_, app)| browser_owner(h, &app, cfg))
    }

    fn inspect<const EARLY: bool>(h: HWND) -> Option<Form> {
        if h.is_null() {
            return None;
        }
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if tid == 0 || pid == 0 || pid == std::process::id() && !cfg!(test) {
            return None;
        }
        let ok = unsafe { GetDlgItem(h, IDOK) };
        let cancel = unsafe { GetDlgItem(h, IDCANCEL) };
        if class(ok) != "Button" || class(cancel) != "Button" {
            return None;
        }
        let values = children::<EARLY>(h);
        let address = unique(&values, |w| {
            id(w) == ADDRESS && class(w) == "Address Band Root"
        })?;
        // The shell view starts with control ID 0 and only receives 1121
        // near first paint. For masking only, recognize the standard common
        // dialog template plus its address band before the view loads.
        // A complete, visible shell view is always required for confirmation.
        let view_ready = values
            .iter()
            .any(|&w| id(w) == 1121 && class(w) == "SHELLDLL_DefView");
        // Open and folder selection use mutually exclusive input layouts.
        // Their navigation controls, unlike the edit controls, are shared.
        if !view_ready
            && (!EARLY
                || class(parent(address)) != "ReBarWindow32"
                || !values.iter().any(|&w| class(w) == "UpBand")
                || !values.iter().any(|&w| class(w) == "TravelBand"))
        {
            return None;
        }
        let (layout, input, filter) = if let Some(field) = unique(&values, |w| {
            id(w) == FOLDER && class(w) == "Edit" && parent(w) == h
        }) {
            (Layout::Folder, field, null_mut())
        } else if let Some(field) = unique(&values, |w| {
            id(w) == FILENAME
                && class(w) == "Edit"
                && class(parent(w)) == "ComboBox"
                && class(parent(parent(w))) == "ComboBoxEx32"
                && parent(parent(parent(w))) == h
        }) {
            let filter = unique(&values, |w| {
                id(w) == FILETYPE && class(w) == "ComboBox" && parent(w) == h
            })
            .unwrap_or(null_mut());
            // A custom save dialog can also use the classic Win32 layout.
            (Layout::Classic, field, filter)
        } else {
            let field = unique(&values, |w| {
                id(w) == 1001
                    && class(w) == "Edit"
                    && class(parent(w)) == "ComboBox"
                    && class(parent(parent(w))) == "FloatNotifySink"
                    && id(parent(w)) == 0
            })?;
            let filter = unique(&values, |w| {
                id(w) == 0
                    && class(w) == "ComboBox"
                    && class(parent(w)) == "FloatNotifySink"
                    && unsafe { GetWindowLongW(w, GWL_STYLE) } & 3 == 3
            })
            .unwrap_or(null_mut());
            (Layout::Save, field, filter)
        };
        let style = unsafe { GetWindowLongW(input, GWL_STYLE) };
        if style & (ES_PASSWORD | ES_READONLY | ES_MULTILINE) != 0
            || (!EARLY && unsafe { IsWindowEnabled(input) } == 0)
        {
            return None;
        }
        for c in [input, ok, cancel, filter, address] {
            if !c.is_null() {
                let mut other = 0;
                if unsafe { GetWindowThreadProcessId(c, &mut other) } != tid || other != pid {
                    return None;
                }
            }
        }
        Some(Form {
            pid,
            tid,
            ok,
            cancel,
            input,
            address,
            filter,
            layout,
        })
    }

    pub(super) fn identity(self) -> Identity {
        Identity {
            hwnd: self.hwnd,
            pid: self.pid,
            tid: self.tid,
            created: self.created,
        }
    }
    pub(super) fn browser_modal(self, config: &Config) -> bool {
        self.application()
            .is_some_and(|app| browser_owner(self.window(), &app, config))
    }
    pub(super) fn same_request(self, other: Self) -> bool {
        self.owner == other.owner
            && self.kind == other.kind
            && self.upload_folder == other.upload_folder
    }
    pub(super) fn same_dialog(self, other: Self) -> bool {
        self.identity() == other.identity()
    }
    pub(super) fn exists(self) -> bool {
        self.identity().exists()
    }
    pub fn active(self) -> bool {
        #[cfg(test)]
        if super::chrome_lab::private_active(self.window()) {
            return self.alive();
        }
        #[cfg(test)]
        if self.pid == std::process::id()
            && unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() }
                == self.window()
        {
            return self.alive();
        }
        unsafe { GetForegroundWindow() == self.window() && self.alive() }
    }
    pub fn alive(self) -> bool {
        let mut pid = 0;
        unsafe {
            IsWindowEnabled(self.window()) != 0
                && IsWindowVisible(self.window()) != 0
                && IsIconic(self.window()) == 0
                && GetWindowThreadProcessId(self.window(), &mut pid) == self.tid
                && pid == self.pid
                && IsChild(self.window(), self.input as HWND) != 0
        }
    }
    fn breadcrumb(self) -> Option<HWND> {
        let h = unique(&controls(self.address as HWND), |w| {
            id(w) == 1001
                && class(w) == "ToolbarWindow32"
                && class(parent(w)) == "Breadcrumb Parent"
        })?;
        Some(h)
    }
    // Probe once per read. Do not walk the same cross-process control
    // tree twice when the caller does not already hold a target.
    pub(super) fn sample(h: HWND, config: &Config) -> Option<Snapshot> {
        Self::probe(h, config)?.read_fields()
    }
    pub fn snapshot(self, config: &Config) -> Option<Snapshot> {
        if Target::probe(self.window(), config)? != self {
            return None;
        }
        self.read_fields()
    }
    pub(super) fn read_fields(self) -> Option<Snapshot> {
        // A timed-out breadcrumb is not an unsupported virtual folder.
        // Re-read a missing caption once on the same live browser dialog.
        // Never substitute a default path or re-send a user action.
        let location = || {
            self.breadcrumb()
                .and_then(text)
                .filter(|s| !s.trim().is_empty())
        };
        let address_caption = location().or_else(|| {
            if self.alive() && self.browser_modal(&Config::default()) {
                location()
            } else {
                None
            }
        });
        let folder = address_caption.as_deref().and_then(resolve_folder);
        let filter_caption = if self.filter != 0 {
            let combo = self.filter as HWND;
            let caption = text(combo)?;
            // IFileSaveDialog without SetFileTypes can still display an
            // empty combo. An unselected or still loading list is different.
            if caption.is_empty() && msg(combo, CB_GETCOUNT, 0, 0) == Some(0) {
                None
            } else {
                Some(caption)
            }
        } else {
            None
        };
        let mut filter = filter_caption.as_deref().and_then(parse_filter);
        let name = text(self.input as HWND)?;
        if self.kind == Kind::Open
            && filter.is_none()
            && filter_caption.as_deref().is_some_and(|s| !unrestricted(s))
            && self.application().as_deref().is_some_and(browser)
        {
            filter = filter_caption.as_deref().and_then(browser_images);
        }
        if self.kind == Kind::Save
            && filter.is_none()
            && let Some(caption) = filter_caption.as_deref()
            && !unrestricted(caption)
        {
            filter = save_type(caption, &name);
        }
        Some(Snapshot {
            target: self,
            text: name,
            filter,
            folder,
            address_caption,
            filter_caption,
        })
    }
    pub(super) fn application(self) -> Option<String> {
        let (created, name) = process(self.pid, &Config::default())?;
        (created == self.created).then_some(name)
    }

    // Dispatch one normal dialog button action. Its owner decides whether the
    // path is acceptable and owns any overwrite, access or validation prompt.
    // Never retry a timed-out button click: it may have opened a modal prompt.
    pub(super) fn apply(
        self,
        before: &Snapshot,
        selection: Option<&str>,
        config: &Config,
        fresh: impl Fn() -> bool,
        caller: Option<Identity>,
    ) -> bool {
        if !fresh() || !self.active() || self.snapshot(config).as_ref() != Some(before) {
            return false;
        }
        let (id, expected) = if let Some(path) = selection {
            if !fresh() || !self.fill(path) {
                return false;
            }
            let Some(mut updated) = self.snapshot(config) else {
                return false;
            };
            if updated.text != path {
                return false;
            }
            updated.text.clone_from(&before.text);
            if updated != *before {
                return false;
            }
            (IDOK, self.ok)
        } else {
            (IDCANCEL, self.cancel)
        };
        let button = unsafe { GetDlgItem(self.window(), id) };
        if button.is_null()
            || button as isize != expected
            || class(button) != "Button"
            || unsafe { IsWindowVisible(button) == 0 || IsWindowEnabled(button) == 0 }
            || !self.active()
            || !fresh()
        {
            return false;
        }
        if caller.is_some() && self.caller() != caller {
            return false;
        }
        let focus = caller.and_then(|owner| super::focus::prepare(self, owner));
        // Re-read at the last possible point, before handing off a user-selected file.
        if let Some(path) = selection
            && text(self.input as HWND).as_deref() != Some(path)
        {
            return false;
        }
        if !fresh() || !self.active() || unsafe { GetDlgItem(self.window(), id) } != button {
            return false;
        }
        let _ = msg(button, BM_CLICK, 0, 0);
        // Opening a file may legitimately bring up another app. Only cancel
        // can need an explicit correction after the native dialog disappears.
        if selection.is_none()
            && let Some(ticket) = focus
        {
            ticket.after_cancel();
        }
        true
    }
    pub fn fill(self, value: &str) -> bool {
        self.active() && class(self.input as HWND) == "Edit" && set_text(self.input as HWND, value)
    }
    // Enter address-edit mode in the *breadcrumb's* empty margin. No system
    // mouse/keyboard injection, no IDOK, and no Enter sent to a file name.
    pub fn navigate(self, path: &str) -> Option<()> {
        if !Path::new(path).is_absolute() || !self.active() {
            return None;
        }
        let bar = self.breadcrumb()?;
        let mut rect = RECT::default();
        if unsafe { GetClientRect(bar, &mut rect) } == 0 {
            return None;
        }
        let point = (((rect.bottom as isize / 2) << 16) | 0xffff) as LPARAM;
        msg(bar, WM_LBUTTONDOWN, 1, point)?;
        msg(bar, WM_LBUTTONUP, 0, point)?;
        let root = self.address as HWND;
        let combo = unique(&controls(root), |w| {
            class(w) == "ComboBoxEx32" && id(w) == ADDRESS
        })?;
        let edit = child(child(combo, "ComboBox")?, "Edit")?;
        if !self.active()
            || id(edit) != ADDRESS
            || unsafe { IsChild(root, edit) } == 0
            || !set_text(edit, path)
        {
            return None;
        }
        if !self.active() || unsafe { IsChild(root, edit) } == 0 {
            return None;
        }
        msg(edit, WM_KEYDOWN, VK_RETURN as usize, 0x001c0001)?;
        Some(())
    }
}
// All three kinds of dialog can expose a known-folder display name
// instead of a path. Resolve that folder only, respecting redirection.
// Never guess virtual locations ("Home", "This PC", libraries, etc.).
fn known_location(caption: &str) -> Option<windows_sys::core::GUID> {
    use windows_sys::Win32::UI::Shell::*;
    let label = if let Some((prefix, label)) = caption.trim().split_once([':', '：']) {
        if !matches!(
            prefix.trim().to_ascii_lowercase().as_str(),
            "地址"
                | "位址"
                | "address"
                | "アドレス"
                | "주소"
                | "adresse"
                | "dirección"
                | "endereço"
                | "indirizzo"
        ) {
            return None;
        }
        label.trim()
    } else {
        caption.trim()
    };
    Some(match label.to_ascii_lowercase().as_str() {
        "desktop" | "桌面" | "デスクトップ" | "바탕 화면" => FOLDERID_Desktop,
        "downloads" | "下载" | "下載" | "ダウンロード" | "다운로드" => {
            FOLDERID_Downloads
        }
        "documents" | "文档" | "文件" | "ドキュメント" | "문서" => FOLDERID_Documents,
        "pictures" | "图片" | "圖片" | "ピクチャ" | "사진" => FOLDERID_Pictures,
        "music" | "音乐" | "音樂" | "ミュージック" | "음악" => FOLDERID_Music,
        "videos" | "视频" | "影片" | "ビデオ" | "동영상" => FOLDERID_Videos,
        _ => return None,
    })
}

fn resolve_folder(caption: &str) -> Option<String> {
    folder_from_caption(caption).or_else(|| crate::files::known_folder(&known_location(caption)?))
}

// Some hosts only show a file type label. Accept a bare extension or
// require the suggested suffix and a known type label to agree. Never
// use an upload category to infer the format of a file being saved.
fn save_type(caption: &str, name: &str) -> Option<String> {
    let caption = caption.trim();
    if caption.is_empty() || caption.contains(['*', '?', ';', '|', '/', '\\']) {
        return None;
    }
    let raw = caption.strip_prefix('.').or_else(|| {
        let (_, tail) = caption.rsplit_once(['(', '（'])?;
        tail.strip_suffix([')', '）'])?.trim().strip_prefix('.')
    });
    if let Some(raw) = raw {
        if raw.is_empty()
            || !raw
                .chars()
                .all(|c| c.is_alphanumeric() || "_-.".contains(c))
        {
            return None;
        }
        return parse_filter(&format!("*.{raw}"));
    }
    let path = Path::new(name.trim_matches('"'));
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext.len() > 12 || !ext.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let label = caption.to_ascii_lowercase();
    let matched = match label.as_str() {
        "jpeg image" | "jpeg 图片" | "jpeg 图像" | "jpeg 影像" | "jpeg イメージ"
        | "jpeg 이미지" => matches!(ext.as_str(), "jpg" | "jpeg" | "jfif"),
        "png image" | "png 图片" | "png 图像" | "png 影像" | "png イメージ" | "png 이미지" => {
            ext == "png"
        }
        "文本文件" | "文字檔案" | "text documents" | "text document" | "text files"
        | "テキスト文書" | "텍스트 문서" => ext == "txt",
        "pdf document" | "pdf 文档" | "pdf 文件" | "pdf 文書" | "pdf 문서" => ext == "pdf",
        _ => [" file", " 文件", " 檔案", " ファイル", " 파일"]
            .iter()
            .any(|tail| label.strip_suffix(tail) == Some(ext.as_str())),
    };
    matched.then(|| format!("*.{ext}"))
}

// Chromium shortens the description for accept="image/*" even in the
// drop-down list. Recognize only the named image category, never "Custom
// Files", and offer a conservative subset of common raster formats.
fn browser_images(caption: &str) -> Option<String> {
    let (kind, masks) = caption.trim().split_once(['(', '（'])?;
    if !matches!(
        kind.trim().to_lowercase().as_str(),
        "图片文件"
            | "图像文件"
            | "圖片檔案"
            | "圖像檔案"
            | "image files"
            | "画像ファイル"
            | "이미지 파일"
    ) {
        return None;
    }
    let masks = masks.trim_end_matches([')', '）']).trim();
    let prefix = masks
        .strip_suffix("...")
        .or_else(|| masks.strip_suffix('…'))?;
    let mut seen = 0usize;
    for pattern in prefix.split(';').filter(|p| !p.is_empty()) {
        let ext = pattern.trim().strip_prefix("*.")?;
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "tif"
                | "tiff"
                | "jfif"
                | "pjp"
                | "pjpeg"
                | "apng"
                | "xbm"
                | "jxl"
                | "jpe"
                | "jpeg"
                | "heif"
                | "ico"
                | "webp"
                | "svg"
                | "svgz"
                | "jpg"
                | "heic"
                | "gif"
                | "bmp"
                | "avif"
                | "png"
                | "cur"
                | "x-icon"
        ) {
            return None;
        }
        seen += 1;
    }
    (seen >= 6).then(|| "*.jpg;*.jpeg;*.png;*.gif;*.bmp;*.webp;*.tif;*.tiff;*.ico;*.avif".into())
}

fn filter_tokens(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| c.is_whitespace() || "(),;|（）,，；".contains(c))
}

fn unrestricted(caption: &str) -> bool {
    let mut masks = filter_tokens(caption).filter(|s| s.contains(['*', '?']));
    match masks.next() {
        Some("*" | "*.*") => masks.next().is_none(),
        None => matches!(
            caption.trim().to_lowercase().as_str(),
            "all files"
                | "all types"
                | "所有文件"
                | "全部文件"
                | "所有檔案"
                | "すべてのファイル"
                | "모든 파일"
        ),
        _ => false,
    }
}
fn parse_filter(name: &str) -> Option<String> {
    let mut found = vec![];
    for suffix in filter_tokens(name) {
        if suffix == "*.*" || suffix == "*" {
            return None;
        }
        if let Some(ext) = suffix.strip_prefix("*.")
            && !ext.is_empty()
            && ext.len() < 64
            && ext.split('.').all(|p| !p.is_empty())
            && ext
                .chars()
                .all(|c| c.is_alphanumeric() || "_-.".contains(c))
        {
            let pattern = suffix.to_lowercase();
            if !found.contains(&pattern) {
                found.push(pattern);
                if found.len() > 32 {
                    return None;
                }
            }
        } else if suffix.contains(['*', '?']) {
            // A subset of a wildcard expression can reject valid files or
            // silently choose the wrong extension when saving.
            return None;
        }
    }
    if found.is_empty()
        && name
            .trim()
            .eq_ignore_ascii_case("Compressed (zipped) Folder")
    {
        found.push("*.zip".into());
    }
    (!found.is_empty()).then(|| found.join(";"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_dialog_actions_are_not_guessed() {
        for caption in [
            "另存为(&S)",
            "另存新檔",
            "名前を付けて保存",
            " &Export",
            "다른 이름으로 저장",
        ] {
            assert_eq!(classic_kind(caption), Some(Kind::Save));
        }
        for caption in ["&Open", "選擇(&O)", "開く", "열기", "上传", "导入"] {
            assert_eq!(classic_kind(caption), Some(Kind::Open));
        }
        for caption in [
            "",
            "确定",
            "Continue",
            "Remove",
            "Open & delete",
            "Save to account",
            "打开并提交",
            "SaveAndRun",
        ] {
            assert_eq!(classic_kind(caption), None);
        }
        assert!(folder_action("选择文件夹(&F)"));
        assert!(folder_action("Select &Folder"));
        assert!(!folder_action("Select and remove"));
        assert!(!folder_action("导入并覆盖"));
    }
    #[test]
    fn directory_upload_is_separate_from_a_generic_folder_choice() {
        for caption in [
            "上传",
            "上傳",
            "&Upload",
            "Upload folder",
            "アップロード",
            "업로드",
        ] {
            assert!(upload_caption(caption));
            assert!(!folder_action(caption));
        }
        for caption in [
            "Upload and publish",
            "重新上传",
            "上传并删除",
            "提交",
            "Open and publish",
            "Download",
            "",
        ] {
            assert!(!upload_caption(caption));
        }
        assert!(!browser_owner(
            std::ptr::null_mut(),
            "chrome.exe",
            &Config::default()
        ));
        assert!(!browser_owner(
            std::ptr::null_mut(),
            "unknown.exe",
            &Config::default()
        ));
    }
    #[test]
    fn localized_breadcrumbs_keep_physical_paths() {
        for v in [
            r"C:\资料",
            r"地址：C:\资料",
            r"Address: C:\资料",
            r"アドレス:　C:\资料",
        ] {
            assert_eq!(folder_from_caption(v).as_deref(), Some(r"C:\资料"));
        }
        assert_eq!(
            folder_from_caption(r"地址: \\server\share\file").as_deref(),
            Some(r"\\server\share\file")
        );
        assert!(folder_from_caption("地址: 此电脑").is_none());
    }
    #[test]
    fn proposed_names_never_change_the_destination_or_discard_a_group() {
        let dir = r"C:\测试";
        for name in [
            "report 01.pdf",
            r#""report 01.pdf""#,
            r"C:\测试\report 01.pdf",
        ] {
            assert_eq!(proposed_name(dir, name), Some("report 01.pdf"));
        }
        for raw in [
            "",
            " report.txt",
            "CON.txt",
            "../file",
            "*.txt",
            r#""a.txt" "b.txt""#,
            r"D:\other\file",
            r"C:relative",
            r"C:\测试\..",
        ] {
            assert_eq!(proposed_name(dir, raw), None);
        }
    }
    #[test]
    fn unrecognized_file_filters_are_not_equivalent_to_all_files() {
        for label in ["*.*", "All files (*)", "所有文件（*.*）", "모든 파일"] {
            assert!(unrestricted(label));
        }
        for label in [
            "",
            "JPEG image",
            "Data (Report*.txt)",
            "混合格式 (*.csv;*.x?)",
            "files (*.*;*.txt)",
        ] {
            assert!(!unrestricted(label));
            assert!(parse_filter(label).is_none());
        }
    }
    #[test]
    fn multiselect_owner_must_be_local_or_a_matching_browser_broker() {
        let owner = super::Identity::fixture(99);
        let accepts = |pid, created, class, app, parent| {
            super::compatible_owner(pid, created, owner, class, app, parent)
        };
        let browser = "Chrome_WidgetWin_1";
        assert!(accepts(101, 303, "Form", "test.exe", "test.exe"));
        assert!(!accepts(101, 304, "Form", "test.exe", "test.exe"));
        for app in ["msedge.exe", "chrome.exe"] {
            assert!(accepts(22, 99, browser, app, app));
            assert!(!accepts(22, 99, "Form", app, app));
        }
        assert!(!accepts(22, 99, browser, "msedge.exe", "chrome.exe"));
        assert!(!accepts(22, 99, browser, "test.exe", "test.exe"));
    }
    #[test]
    fn known_folders_follow_windows_localized_and_redirected_names() {
        use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Downloads};
        for (key, aliases) in [
            (
                FOLDERID_Downloads,
                &[
                    "地址: Downloads",
                    "Address: Downloads",
                    "地址：下载",
                    "位址：下載",
                    "アドレス: ダウンロード",
                    "주소: 다운로드",
                ][..],
            ),
            (
                FOLDERID_Desktop,
                &[
                    "地址: 桌面",
                    "Address: Desktop",
                    "デスクトップ",
                    "바탕 화면",
                ][..],
            ),
        ] {
            let expected = crate::files::known_folder(&key);
            for alias in aliases {
                assert!(super::known_location(alias).is_some());
                assert_eq!(super::resolve_folder(alias), expected);
            }
        }
        for unknown in [
            "地址: 此电脑",
            "Desktop backups",
            "地址: 快速访问",
            "地址: 下载\\子目录",
            "shell:Downloads",
            "C:Downloads",
            "地址: 图片库",
            "Home",
            "OneDrive",
        ] {
            assert_eq!(super::resolve_folder(unknown), None, "{unknown}");
        }
    }
    #[test]
    fn saving_prefers_exact_formats_and_does_not_infer_ambiguous_masks() {
        for (caption, name, mask) in [
            ("JPEG image", "Sample.JPG", "*.jpg"),
            ("PNG 文件", "截图.png", "*.png"),
            ("Word (.docx)", "文档", "*.docx"),
            (".tar.gz", "package", "*.tar.gz"),
            ("文本文件", "稿件.txt", "*.txt"),
            ("PDF document", r"C:\x\Doc.pdf", "*.pdf"),
        ] {
            assert_eq!(super::save_type(caption, name).as_deref(), Some(mask));
        }
        for (caption, name) in [
            ("JPEG image", "wrong.png"),
            ("图片文件", "image.jpg"),
            ("Files (draft?.zip)", "a.zip"),
            ("data (*.bad;*.txt)", "a.txt"),
            ("Text document", "pic.png"),
            ("Invalid (.zip,.exe)", "a.zip"),
            ("", "a.gif"),
        ] {
            assert!(super::save_type(caption, name).is_none(), "{caption}");
        }
    }
    #[test]
    fn browser_image_aliases_are_narrow() {
        let label = "图片文件 (*.tif;*.jfif;*.pjp;*.apng;*.xbm;*.jxl;*.jpe;*.jpeg;*.heif;*.ico;*.tiff;*.webp;*.svgz;*.jpg;*.heic...)";
        assert!(super::browser_images(label).unwrap().contains("*.png"));
        assert_eq!(
            super::browser_images(label),
            super::browser_images(&label.replace("图片文件", "图像文件"))
        );
        assert!(super::browser_images(&label.replace("图片文件", "自定义文件")).is_none());
        assert!(super::browser_images(&label.replace("*.tif;", "*.pdf;")).is_none());
        assert!(super::browser_images("图片文件 (*.jpeg;*.jpg)").is_none());
    }
    fn test_save_snapshot() -> super::Snapshot {
        super::Snapshot {
            target: super::Target {
                hwnd: 1,
                pid: 2,
                tid: 3,
                created: 4,
                owner: 5,
                ok: 6,
                cancel: 7,
                input: 8,
                address: 9,
                filter: 10,
                kind: Kind::Save,
                upload_folder: false,
            },
            folder: Some(r"C:\Samples".to_owned()),
            text: String::new(),
            filter: Some("*.png".into()),
            address_caption: None,
            filter_caption: Some("PNG (*.png)".into()),
        }
    }
    #[test]
    fn browser_save_waits_for_the_suggestion_without_delaying_named_files() {
        use super::super::AutoGate;
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut s = test_save_snapshot();
        let mut gate = AutoGate::default();
        for ms in [0, 35, 100] {
            assert!(!gate.browser_ready(s.target, Some(&s), start + Duration::from_millis(ms), 7));
            assert!(!gate.handled(s.target));
        }
        s.text = "Sample.png".into();
        assert!(!gate.browser_ready(s.target, Some(&s), start + Duration::from_millis(130), 7));
        assert!(gate.browser_ready(s.target, Some(&s), start + Duration::from_millis(150), 7));
        let mut named = AutoGate::default();
        assert!(!named.browser_ready(s.target, Some(&s), start, 8));
        assert!(named.browser_ready(s.target, Some(&s), start + Duration::from_millis(16), 8));
    }
    #[test]
    fn a_truly_unnamed_save_still_opens_and_an_edit_during_prefill_is_respected() {
        use super::super::AutoGate;
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut s = test_save_snapshot();
        let mut g = AutoGate::default();
        for ms in [0, 111, 230] {
            assert!(!g.browser_ready(s.target, Some(&s), start + Duration::from_millis(ms), 1));
        }
        assert!(g.browser_ready(s.target, Some(&s), start + Duration::from_millis(249), 1));
        let mut edit = AutoGate::default();
        assert!(!edit.browser_ready(s.target, Some(&s), start, 1));
        s.text = "Typed.png".into();
        assert!(!edit.browser_ready(s.target, Some(&s), start + Duration::from_millis(43), 2));
        assert!(edit.handled(s.target));
    }
    #[test]
    fn masked_browser_retries_cold_controls_but_requires_two_new_reads() {
        use super::super::AutoGate;
        use std::time::{Duration, Instant};
        let mut s = test_save_snapshot();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gate = AutoGate::default();
        assert!(!gate.browser_ready(s.target, Some(&s), start, 7));
        assert!(!gate.browser_ready(s.target, None, at(273), 7));
        s.text = "Photo.png".into();
        s.target.input = 18;
        assert!(!gate.browser_ready(s.target, Some(&s), at(439), 7));
        assert!(gate.browser_ready(s.target, Some(&s), at(468), 7));
        assert!(!gate.browser_ready(s.target, Some(&s), at(500), 7));
    }
    #[test]
    fn masked_browser_does_not_override_changed_input_owner_or_expired_request() {
        use super::super::AutoGate;
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut s = test_save_snapshot();
        s.text = "Photo.png".into();
        for change in 0..5 {
            let mut gate = AutoGate::default();
            assert!(!gate.browser_ready(s.target, Some(&s), now, 17));
            assert!(!gate.browser_ready(s.target, None, now + Duration::from_millis(240), 17));
            let mut next = s.clone();
            let mut input = 17;
            let mut delay = 440;
            match change {
                0 => input += 1,
                1 => next.target.owner += 1,
                2 => delay = 801,
                3 => next.text = "Edited.png".into(),
                _ => gate.interrupt(),
            }
            assert!(!gate.browser_ready(
                next.target,
                Some(&next),
                now + Duration::from_millis(delay),
                input
            ));
            assert!(gate.handled(s.target));
        }
    }
    #[test]
    fn prefill_can_settle_once_without_accepting_a_later_user_change() {
        use super::super::AutoGate;
        use std::time::{Duration, Instant};
        let mut empty = test_save_snapshot();
        let now = Instant::now();
        let mut gate = AutoGate::default();
        assert!(!gate.observe_with_input(&empty, now, Some(10)));
        empty.text = "suggested.png".into();
        assert!(!gate.observe_with_input(&empty, now + Duration::from_millis(1), Some(10)));
        assert!(gate.observe_with_input(&empty, now + Duration::from_millis(33), Some(10)));
        let mut edited = AutoGate::default();
        empty.text.clear();
        assert!(!edited.observe_with_input(&empty, now, Some(10)));
        empty.text = "edited.png".into();
        assert!(!edited.observe_with_input(&empty, now + Duration::from_millis(2), Some(11)));
        assert!(edited.handled(empty.target));
    }
    #[test]
    fn conservative_filter_extraction() {
        assert_eq!(
            parse_filter("ZIP archives (*.ZIP)").as_deref(),
            Some("*.zip")
        );
        assert_eq!(
            parse_filter("Images (*.png;*.jpeg;*.PNG)").as_deref(),
            Some("*.png;*.jpeg")
        );
        assert_eq!(
            parse_filter("压缩包（*.zip；*.7z）").as_deref(),
            Some("*.zip;*.7z")
        );
        assert_eq!(
            parse_filter("Compressed (zipped) Folder").as_deref(),
            Some("*.zip")
        );
        assert!(parse_filter("All files (*.*)").is_none());
        assert!(parse_filter("Plain text").is_none());
        for caption in [
            "Mixed (*.zip;*)",
            "Files (*.txt;*.doc?)",
            "Files (*.pdf;*.a..b)",
            "File (*.png; *.web*)",
        ] {
            assert!(parse_filter(caption).is_none(), "{caption}");
        }
    }
}

#[cfg(test)]
mod private_desktop;
