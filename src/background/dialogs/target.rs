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
fn text(h: HWND) -> Option<String> {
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
    unsafe extern "system" fn collect(w: HWND, p: LPARAM) -> i32 {
        let values = unsafe { &mut *(p as *mut Vec<HWND>) };
        if unsafe { IsWindowVisible(w) } != 0 {
            values.push(w);
        }
        (values.len() < 512) as i32
    }
    let mut values = Vec::new();
    unsafe {
        EnumChildWindows(h, Some(collect), (&raw mut values) as LPARAM);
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
fn classic_kind(caption: &str) -> Option<Kind> {
    let caption = caption.replace('&', "").to_lowercase();
    let title = caption.trim_start();
    let any = |prefixes: &[&str]| prefixes.iter().any(|p| title.starts_with(p));
    if any(&[
        "保存",
        "另存",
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
        "export",
        "enregistrer",
        "speichern",
        "guardar",
    ]) {
        Some(Kind::Save)
    } else if any(&[
        "打开",
        "開啟",
        "開く",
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
        "select",
        "choose",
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
impl Target {
    pub fn window(self) -> HWND {
        self.hwnd as HWND
    }
    pub fn probe(h: HWND, config: &Config) -> Option<Self> {
        if !candidate(h) {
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
        let values = controls(h);
        let address = unique(&values, |w| {
            id(w) == ADDRESS && class(w) == "Address Band Root"
        })?;
        if !values
            .iter()
            .any(|&w| id(w) == 1121 && class(w) == "SHELLDLL_DefView")
        {
            return None;
        }
        let (kind, input, filter) = if let Some(field) = unique(&values, |w| {
            id(w) == FOLDER && class(w) == "Edit" && parent(w) == h
        }) {
            (Kind::Folder, field, null_mut())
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
            (classic_kind(&text(ok)?)?, field, filter)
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
            (Kind::Save, field, filter)
        };
        let style = unsafe { GetWindowLongW(input, GWL_STYLE) };
        if style & (ES_PASSWORD | ES_READONLY | ES_MULTILINE) != 0
            || unsafe { IsWindowEnabled(input) } == 0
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
        Some(Self {
            hwnd: h as isize,
            pid,
            tid,
            created: process(pid, config)?.0,
            owner: unsafe { GetWindow(h, GW_OWNER) } as isize,
            ok: ok as isize,
            cancel: cancel as isize,
            input: input as isize,
            address: address as isize,
            filter: filter as isize,
            kind,
        })
    }
    pub(super) fn same_dialog(self, other: Self) -> bool {
        (self.hwnd, self.pid, self.tid, self.created)
            == (other.hwnd, other.pid, other.tid, other.created)
    }
    pub(super) fn exists(self) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(self.window(), &mut pid) == self.tid && pid == self.pid }
    }
    pub fn active(self) -> bool {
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
    pub fn snapshot(self, config: &Config) -> Option<Snapshot> {
        if Target::probe(self.window(), config)? != self {
            return None;
        }
        let address_caption = self.breadcrumb().and_then(text);
        let folder = address_caption.as_deref().and_then(folder_from_caption);
        let filter_caption = if self.filter != 0 {
            Some(text(self.filter as HWND)?)
        } else {
            None
        };
        let filter = filter_caption.as_deref().and_then(parse_filter);
        let name = text(self.input as HWND)?;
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
        // Re-read at the last possible point, before handing off a user-selected file.
        if let Some(path) = selection
            && text(self.input as HWND).as_deref() != Some(path)
        {
            return false;
        }
        if !self.active() || !fresh() {
            return false;
        }
        let _ = msg(button, BM_CLICK, 0, 0);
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
fn parse_filter(name: &str) -> Option<String> {
    let mut found = vec![];
    for suffix in name.split(|c: char| c.is_whitespace() || "(),;|（）,，；".contains(c)) {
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
    (!found.is_empty() && found.len() <= 32).then(|| found.join(";"))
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
        for caption in ["", "确定", "Continue", "Remove"] {
            assert_eq!(classic_kind(caption), None);
        }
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
