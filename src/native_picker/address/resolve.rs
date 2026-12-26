//! Address-bar input is a navigation proposal, not a committed tab.
//! Resolve and read it before replacing the previous view or its history.
use super::super::{Browser, Mode, PaneEvent, Row, Visit, data};
use crate::{
    files,
    i18n::t,
    picker::{self, Picker},
};
use gpui::{AppContext, Context, Focusable, Window};
use std::{
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
pub(in crate::native_picker) struct Address {
    owner: Option<Arc<()>>,
    typed: bool,
    distance: isize,
    pub(in crate::native_picker) notice: Option<String>,
    pub(in crate::native_picker) waiting: bool,
}
impl Address {
    pub(in crate::native_picker) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(in crate::native_picker) fn distance(&self) -> isize {
        if self.owner.is_some() {
            self.distance
        } else {
            0
        }
    }
    pub(in crate::native_picker) fn editing(&self) -> bool {
        self.typed
    }
    pub(in crate::native_picker) fn travelling(&self) -> bool {
        !self.typed && (self.owner.is_some() || self.notice.is_some())
    }
    pub(in crate::native_picker) fn checking(&self) -> bool {
        self.owner.is_some()
    }
    fn owns(&self, task: &Weak<()>) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|current| task.ptr_eq(&Arc::downgrade(current)))
    }
}

fn invalid() -> String {
    t("文件路径无效。", "Invalid file path.").to_owned()
}

fn address_error(err: std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::NotFound => t(
            "找不到该路径。请检查地址，或按 Esc 返回。",
            "Path not found. Check the address or press Esc to go back.",
        )
        .into(),
        std::io::ErrorKind::PermissionDenied => t(
            "没有权限读取此位置。",
            "You do not have permission to read this location.",
        )
        .into(),
        _ => err.to_string(),
    }
}

fn expand(text: &str) -> PathBuf {
    // Only expand common directory roots. A percent sign in a normal
    // filename, or a name unrelated to a folder, stays literal.
    let head = text.split(['\\', '/']).next().unwrap_or_default();
    let key = match head.to_ascii_uppercase().as_str() {
        "~" | "%USERPROFILE%" => "USERPROFILE",
        "%APPDATA%" => "APPDATA",
        "%LOCALAPPDATA%" => "LOCALAPPDATA",
        "%TEMP%" => "TEMP",
        "%TMP%" => "TMP",
        "%WINDIR%" => "WINDIR",
        "%SYSTEMROOT%" => "SYSTEMROOT",
        "%PROGRAMFILES%" => "PROGRAMFILES",
        "%PROGRAMFILES(X86)%" => "PROGRAMFILES(X86)",
        "%PROGRAMDATA%" => "PROGRAMDATA",
        "%PUBLIC%" => "PUBLIC",
        _ => return PathBuf::from(text),
    };
    if let Some(home) = std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        let mut raw = home.into_os_string();
        raw.push(&text[head.len()..]);
        return raw.into();
    }
    PathBuf::from(text)
}

fn resolve_path(base: &Path, text: &str) -> Result<PathBuf, String> {
    if text.is_empty() || text.contains(['"', '\0']) || text.encode_utf16().count() > 32767 {
        return Err(invalid());
    }
    let mut raw = expand(text);
    if let Some(Component::Prefix(pre)) = raw.components().next() {
        match pre.kind() {
            Prefix::Disk(_) if raw.as_os_str().len() == 2 => raw.push(r"\"),
            Prefix::Disk(_)
            | Prefix::UNC(..)
            | Prefix::VerbatimDisk(_)
            | Prefix::VerbatimUNC(..)
                if raw.is_absolute() => {}
            _ => return Err(invalid()),
        }
    }
    let path = base.join(raw);
    if !path.is_absolute() {
        return Err(invalid());
    }
    // Windows filename validation is shared with the picker, including its
    // device-name and stream restrictions. Resolve dot segments lexically.
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            Component::Normal(name) => {
                files::child_path(Path::new(""), name.to_str().ok_or_else(invalid)?)?;
                clean.push(name);
            }
            _ => clean.push(part.as_os_str()),
        }
    }
    picker::absolute(clean.to_str().ok_or_else(invalid)?)
}
fn single(text: &str) -> Result<&str, String> {
    let raw = text.trim();
    let name = if let Some(s) = raw.strip_prefix('"') {
        s.strip_suffix('"').ok_or_else(invalid)?
    } else {
        raw
    };
    if name.is_empty() || name.contains('"') {
        return Err(invalid());
    }
    Ok(name)
}
enum Request {
    Input(String),
    Directory {
        folder: String,
        reveal: Vec<String>,
        delta: isize,
    },
}
struct Listing {
    folder: String,
    reveal: Vec<String>,
    rows: Vec<Row>,
}

fn resolve(base: &Path, raw: &str, roots: &[String]) -> Result<PathBuf, String> {
    let path = resolve_path(base, single(raw)?)?;
    if !data::in_scope(path.to_str().ok_or_else(invalid)?, roots) {
        return Err(invalid());
    }
    if !roots.is_empty() {
        let dest = std::fs::canonicalize(&path).map_err(address_error)?;
        if !roots
            .iter()
            .any(|root| std::fs::canonicalize(root).is_ok_and(|v| dest.starts_with(v)))
        {
            return Err(invalid());
        }
    }
    Ok(path)
}

fn list(
    path: PathBuf,
    mode: Mode,
    picker: Option<&Picker>,
    hidden: bool,
    protected: bool,
    task: &Weak<()>,
) -> Result<Listing, String> {
    if task.strong_count() == 0 {
        return Err(String::new());
    }
    let file = std::fs::metadata(&path).map_err(address_error)?.is_file();
    let mut reveal = vec![];
    let folder = if file {
        if mode == Mode::Folder {
            return Err(t("请选择文件夹。", "Choose a folder.").into());
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?;
        if picker.is_some_and(|p| !p.matches(name)) {
            return Err(t(
                "文件类型不符合当前筛选条件。",
                "The file type does not match the current filter.",
            )
            .into());
        }
        reveal.push(path.to_str().ok_or_else(invalid)?.to_string());
        path.parent().ok_or_else(invalid)?
    } else {
        path.as_path()
    };
    if task.strong_count() == 0 {
        return Err(String::new());
    }
    let folder = folder.to_str().ok_or_else(invalid)?.to_string();
    let rows = data::list_files(&folder, picker, hidden, protected, &reveal, || {
        task.strong_count() == 0
    })?;
    if let Some(chosen) = reveal.first_mut() {
        let key = files::path_key(Path::new(chosen));
        let actual = rows
            .iter()
            .find(|r| !r.dir && r.path.eq_ignore_ascii_case(chosen))
            .or_else(|| {
                rows.iter()
                    .find(|r| !r.dir && files::path_key(Path::new(&r.path)) == key)
            })
            .ok_or_else(|| t("未找到该文件。", "File not found.").to_owned())?;
        *chosen = actual.path.clone();
    }
    Ok(Listing {
        folder,
        reveal,
        rows,
    })
}

static ACTIVE_READS: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE_READS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Browser {
    pub(in crate::native_picker) fn abandon_address(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.address.clear();
        let path = self.session.path.clone();
        self.location
            .update(cx, |field, cx| field.set_value(path, w, cx));
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(in crate::native_picker) fn submit_address(
        &mut self,
        raw: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving || self.creating || self.overwrite.is_some() || self.address.owner.is_some()
        {
            return;
        }
        if raw.trim().is_empty() {
            self.abandon_address(w, cx);
            return;
        }
        self.propose(Request::Input(raw), w, cx);
    }
    pub(in crate::native_picker) fn load_known(
        &mut self,
        folder: String,
        reveal: Vec<String>,
        delta: isize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.propose(
            Request::Directory {
                folder,
                reveal,
                delta,
            },
            w,
            cx,
        );
    }
    fn propose(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        let (typed, distance) = match &request {
            Request::Input(_) => (true, 0),
            Request::Directory { delta, .. } => (false, *delta),
        };
        let owner = Arc::new(());
        let token = Arc::downgrade(&owner);
        self.address = Address {
            owner: Some(owner),
            typed,
            distance,
            ..Default::default()
        };
        cx.notify();
        let generation = self.generation;
        let hidden = self.session.show_hidden;
        let protected = hidden && self.session.options.protected;
        let base = self.session.path.clone();
        let mode = self.session.mode;
        let roots = self.session.roots.clone();
        let picker = self.session.picker.clone();
        let watch = token.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            if watch.strong_count() == 0 {
                return;
            }
            let _ = this.update(cx, |s, cx| {
                if s.address.owns(&watch) {
                    s.address.waiting = true;
                    cx.notify();
                }
            });
            cx.background_executor()
                .timer(Duration::from_secs(12))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.address.owns(&watch) {
                    s.address.clear();
                    s.address.typed = typed;
                    s.address.notice = Some(
                        t(
                            "读取文件夹超时，请检查路径后重试。",
                            "Reading this folder timed out. Check the path and try again.",
                        )
                        .into(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn_in(w, async move |this, cx| {
            let task = token.clone();
            let result = cx
                .background_spawn(async move {
                    // Bound the number of filesystem calls that may outlive a cancelled
                    // address edit (e.g. a disconnected network drive).
                    if task.strong_count() == 0 {
                        return Err(String::new());
                    }
                    ACTIVE_READS
                        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                            (n < 4).then_some(n + 1)
                        })
                        .map_err(|_| {
                            t(
                                "正在读取其他路径，请稍后重试。",
                                "Other paths are still loading. Try again shortly.",
                            )
                            .to_owned()
                        })?;
                    let _slot = Slot;
                    match request {
                        Request::Input(raw) => {
                            let path = resolve(Path::new(&base), &raw, &roots)?;
                            list(path, mode, picker.as_deref(), hidden, protected, &task)
                        }
                        Request::Directory { folder, reveal, .. } => {
                            let rows = data::list_files(
                                &folder,
                                picker.as_deref(),
                                hidden,
                                protected,
                                &reveal,
                                || task.strong_count() == 0,
                            )?;
                            Ok(Listing {
                                folder,
                                reveal,
                                rows,
                            })
                        }
                    }
                })
                .await;
            let _ = this.update_in(cx, |s, w, cx| {
                if !s.address.owns(&token) {
                    return;
                }
                s.address.clear();
                if generation != s.generation
                    || !s.visible
                    || s.saving
                    || s.creating
                    || s.reading
                    || s.marquee.is_some()
                    || s.journal.modal()
                    || s.overwrite.is_some()
                    || s.ops.modal()
                    || s.bulk.modal()
                    || s.archives.modal()
                    || s.bin.modal()
                    || (typed && !s.location.read(cx).focus_handle(cx).is_focused(w))
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Listing {
                        folder,
                        reveal,
                        rows,
                    }) => {
                        if distance != 0 {
                            s.commit_history(distance, Some(rows), w, cx);
                            return;
                        }
                        if s.is_shelf_panel() {
                            cx.emit(PaneEvent::ShelfFolder(folder, reveal.into_iter().next()));
                            return;
                        }
                        if !s.source.is_empty() || !s.session.path.eq_ignore_ascii_case(&folder) {
                            s.remember(cx);
                        }
                        if mode == Mode::Save && !reveal.is_empty() {
                            s.typed = false;
                        }
                        s.change_location(
                            Visit {
                                path: folder,
                                source: String::new(),
                                search: Default::default(),
                                filter: String::new(),
                                selection: reveal,
                                position: Default::default(),
                            },
                            false,
                            Some(rows),
                            w,
                            cx,
                        );
                    }
                    Err(message) => {
                        s.address.typed = typed;
                        s.address.notice = Some(message);
                        if typed {
                            s.focus_input(&s.location, w, cx);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

/// The text field uses the same quoted list shown after Ctrl-clicking.
/// Unquoted spaces, commas and semicolons within a single name remain literal.
fn names(text: &str, multiple: bool) -> Result<Vec<&str>, String> {
    let mut rest = text.trim();
    if !multiple || !rest.starts_with('"') {
        return single(rest).map(|one| vec![one]);
    }
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (name, tail) = rest
            .strip_prefix('"')
            .and_then(|v| v.split_once('"'))
            .ok_or_else(invalid)?;
        if name.is_empty()
            || out.len() >= 2048
            || (!tail.is_empty() && !tail.starts_with(char::is_whitespace))
        {
            return Err(invalid());
        }
        out.push(name);
        rest = tail.trim_start();
    }
    Ok(out)
}
pub(in crate::native_picker) fn typed_paths(
    base: &Path,
    raw: &str,
    multiple: bool,
    roots: &[String],
) -> Result<Vec<String>, String> {
    if raw.encode_utf16().count() > 32767 {
        return Err(invalid());
    }
    let mut left = 1024 * 1024usize;
    names(raw, multiple)?
        .into_iter()
        .map(|s| {
            let path = resolve_path(base, s)?;
            let value = path.into_os_string().into_string().map_err(|_| invalid())?;
            left = left.checked_sub(value.len()).ok_or_else(invalid)?;
            if !data::in_scope(&value, roots) {
                return Err(invalid());
            }
            Ok(value)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{names, resolve_path, typed_paths};
    use std::path::Path;

    #[test]
    fn paths_handle_drive_roots_dot_segments_and_names_without_running_commands() {
        let base = Path::new(r"D:\Source");
        for (raw, want) in [
            (r"C:", r"C:\"),
            (r"..\Images\a, b.png", r"D:\Images\a, b.png"),
            (r"root\..\..\..\here", r"D:\here"),
            (r"\work\group", r"D:\work\group"),
            (r"\\host\share\folder\..\report", r"\\host\share\report"),
            (
                r"not a variable %TEMP%.jpg",
                r"D:\Source\not a variable %TEMP%.jpg",
            ),
            (r"~memo.txt", r"D:\Source\~memo.txt"),
        ] {
            assert_eq!(resolve_path(base, raw).unwrap(), Path::new(want), "{raw}");
        }
        for bad in [
            r"E:where",
            r"\\.\drive",
            r"file:name",
            "NUL.txt",
            r".\a.\b",
            "https://example.invalid/",
            "bad\0path",
        ] {
            assert!(resolve_path(base, bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn a_cancelled_history_load_cannot_commit_after_a_later_request() {
        let owner = std::sync::Arc::new(());
        let token = std::sync::Arc::downgrade(&owner);
        let mut state = super::Address {
            owner: Some(owner),
            distance: -2,
            ..Default::default()
        };
        assert!(state.owns(&token) && state.travelling());
        assert_eq!(state.distance(), -2);
        state.clear();
        assert_eq!(state.distance(), 0);
        assert_eq!(token.strong_count(), 0);
        state.owner = Some(std::sync::Arc::new(()));
        assert!(!state.owns(&token));
    }
    #[test]
    fn a_quoted_batch_is_never_reinterpreted_as_one_name() {
        let raw = r#""文件 1.txt" "D:\Team\Other.txt""#;
        assert!(names(raw, false).is_err());
        assert_eq!(
            names(raw, true).unwrap(),
            vec!["文件 1.txt", r"D:\Team\Other.txt"]
        );
        assert_eq!(
            names("file, with spaces;one", true).unwrap(),
            vec!["file, with spaces;one"]
        );
        for bad in [r#""a""b""#, r#""a" b"#, r#""a" "b"#, r#"a""#, r#""""#] {
            assert!(names(bad, true).is_err(), "{bad}");
        }
        assert!(typed_paths(Path::new(r"D:\Source"), raw, true, &[r"D:\Source".into()]).is_err());
        assert!(
            typed_paths(
                Path::new(r"D:\Source"),
                r"..\Elsewhere",
                false,
                &[r"D:\Source".into()]
            )
            .is_err()
        );
    }
}
