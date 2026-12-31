//! A picker returns one result. CLI calls are isolated processes. The resident
//! may reuse an idle renderer, always with a new request and native window.
//! Validation never executes an item or creates, truncates or replaces a chosen file.
pub(crate) mod wire;
pub(crate) mod worker;
use crate::background::Pairing;
use crate::{clean_path, files, i18n::t, launch};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    File,
    Folder,
    Save,
}

impl Mode {
    fn from_arg(name: &str) -> Option<Self> {
        match name {
            "--pick-file" => Some(Self::File),
            "--pick-folder" => Some(Self::Folder),
            "--save-file" => Some(Self::Save),
            _ => None,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Save => "save",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Picker {
    mode: Mode,
    multiple: bool,
    return_to_dialog: bool,
    name: String,
    source: String,
    initial: launch::Launch,
    // Leading dots anchor the match at an extension boundary, including .tar.gz.
    suffixes: Vec<String>,
    pending: Mutex<Option<Existing>>,
    save_places: Vec<String>,
    round: Option<Arc<worker::Round>>,
}

#[derive(Debug, PartialEq)]
struct Existing {
    path: PathBuf,
    created: u64,
    modified: u64,
    changed: Option<i64>,
    size: u64,
    identity: Option<[u8; 32]>,
}

fn filter(value: &str) -> Result<Vec<String>> {
    if matches!(value.trim(), "*" | "*.*") {
        return Ok(Vec::new());
    }
    let invalid = || "Use extension filters such as *.zip;*.7z or *.*".to_string();
    let mut result = Vec::new();
    for part in value.split(';') {
        let ext = part.trim().strip_prefix("*.").ok_or_else(invalid)?;
        if ext.split('.').any(|p| p.trim().is_empty() || p != p.trim())
            || files::child_path(Path::new(""), &format!("x.{ext}")).is_err()
        {
            return Err(invalid());
        }
        let suffix = format!(".{}", ext.to_lowercase());
        if !result.contains(&suffix) {
            result.push(suffix);
        }
    }
    Ok(result)
}

// Accept only absolute filesystem paths. Device namespaces, alternate data
// streams and ambiguous spellings cannot be represented by the picker UI.
pub(crate) fn absolute(text: &str) -> Result<PathBuf> {
    let path = Path::new(text);
    let invalid = || t("文件路径无效。", "Invalid file path.").to_string();
    if !path.is_absolute() || text.contains('\0') || text.encode_utf16().count() > 32767 {
        return Err(invalid());
    }
    let mut parts = path.components();
    match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share)
                if !server.is_empty() && !share.is_empty() => {}
            _ => return Err(invalid()),
        },
        _ => return Err(invalid()),
    }
    if parts.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(invalid());
        };
        files::child_path(Path::new(""), name.to_str().ok_or_else(invalid)?)?;
    }
    Ok(Path::new(&clean_path(path)).components().collect())
}

fn directory(path: &Path) -> Result<()> {
    if fs::metadata(path)
        .map_err(|e| format!("{} · {e}", path.display()))?
        .is_dir()
    {
        Ok(())
    } else {
        Err(t("请选择有效的文件夹。", "Choose an existing folder.").into())
    }
}

pub(crate) fn parse(args: &[String]) -> Result<Option<Arc<Picker>>> {
    parse_request(args, None, &[])
}
pub(crate) fn parse_request(
    args: &[String],
    round: Option<Arc<worker::Round>>,
    places: &[String],
) -> Result<Option<Arc<Picker>>> {
    // Help before a mode names a topic. After the picker command even a
    // missing option value followed by --help must return a picker error.
    let command = args
        .iter()
        .map(String::as_str)
        .take_while(|s| *s != "--")
        .map(|s| s.split('=').next().unwrap_or_default())
        .find(|flag| matches!(*flag, "--help" | "-h" | "/?") || Mode::from_arg(flag).is_some());
    if command.and_then(Mode::from_arg).is_none() {
        return Ok(None);
    }
    let mut it = args.iter().map(String::as_str).peekable();
    // The fixed console launcher prepends --cli to non-navigation operations.
    it.next_if_eq(&"--cli");
    let mut mode = None;
    let mut multiple = false;
    let mut source = "default".to_owned();
    let mut name = String::new();
    let mut suffixes = Vec::new();
    let mut roots = Vec::new();
    let mut initial_dir = None;
    let mut seen = HashSet::new();
    while let Some(token) = it.next() {
        let (key, inline) = token
            .split_once('=')
            .map_or((token, None), |(k, v)| (k, Some(v)));
        if key != "--index-root" && !seen.insert(key) {
            return Err(format!("Duplicate picker option {key}"));
        }
        let mut arg = || {
            inline
                .or_else(|| it.next().filter(|s| !s.starts_with("--")))
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .ok_or_else(|| format!("Missing value for {key}"))
        };
        match key {
            "--pick-file" | "--pick-folder" | "--save-file" if inline.is_none() => {
                if mode.is_some() {
                    return Err("Choose exactly one picker mode.".into());
                }
                mode = Mode::from_arg(key);
            }
            "--multiple" if inline.is_none() => multiple = true,
            "--close-on-stdin-eof" if inline.is_none() => {}
            "--index-root" => roots.extend([key.to_owned(), arg()?.to_owned()]),
            "--initial-dir" => initial_dir = Some(arg()?.to_owned()),
            "--name" => {
                name = arg()?.to_owned();
                files::child_path(Path::new(""), &name)?;
            }
            "--filter" => suffixes = filter(arg()?)?,
            "--source" => {
                source = arg()?.to_owned();
                if !matches!(
                    source.as_str(),
                    "shelf" | "search" | "recent" | "favorites" | "tabs" | "downloads"
                ) {
                    return Err("Choose a picker source: shelf, search, recent, favorites, tabs, downloads.".into());
                }
            }
            "--json" | "--no-dialog" if inline.is_none() => {}
            _ => return Err(format!("Invalid picker option {key}")),
        }
    }
    let mode = mode.ok_or("Expected --pick-file, --pick-folder or --save-file.")?;
    if multiple && mode != Mode::File {
        return Err("--multiple requires --pick-file.".into());
    }
    if mode == Mode::Folder && seen.contains("--filter") {
        return Err("--filter cannot be used with --pick-folder.".into());
    }
    if mode == Mode::Folder && !name.is_empty() {
        return Err("--name requires --pick-file or --save-file.".into());
    }
    if round.is_some() && seen.contains("--close-on-stdin-eof") {
        return Err("The resident already controls the picker lifetime.".into());
    }
    // Start the lifetime guard before parsing directory arguments: even
    // metadata on a disconnected share can block until Windows times out.
    #[cfg(not(test))]
    {
        prevent_inheritance();
        if seen.contains("--close-on-stdin-eof") {
            watch_caller()?;
        }
    }
    if let Some(dir) = initial_dir {
        roots.push(format!("--open={dir}"));
    }
    let initial = launch::parse(roots)?;
    if let Some(first) = initial.tabs.first() {
        if !first.selection.is_empty() {
            return Err("--initial-dir requires an existing folder.".into());
        }
        directory(Path::new(&first.folder))?;
    }
    Ok(Some(Arc::new(Picker {
        mode,
        multiple,
        return_to_dialog: round.is_some()
            || std::env::var_os("FILESKIFF_DIALOG_RETURN").as_deref()
                == Some(std::ffi::OsStr::new("1")),
        name,
        source,
        initial,
        suffixes,
        pending: Mutex::new(None),
        save_places: if round.is_some() {
            places
                .iter()
                .filter(|p| {
                    mode == Mode::Save && p.as_bytes().get(1) == Some(&b':') && absolute(p).is_ok()
                })
                .take(3)
                .cloned()
                .collect()
        } else {
            take_save_places(mode)
        },
        round,
    })))
}

impl Picker {
    pub(crate) fn save_places(&self) -> &[String] {
        if self
            .round
            .as_ref()
            .map_or(&CLEAR_SAVE_PLACES, |r| &r.clear)
            .load(Ordering::Acquire)
        {
            &[]
        } else {
            &self.save_places
        }
    }

    pub(crate) fn clear_save_places(&self) {
        if !self.save_places.is_empty() {
            self.round
                .as_ref()
                .map_or(&CLEAR_SAVE_PLACES, |r| &r.clear)
                .store(true, Ordering::Release);
        }
    }

    pub(crate) fn launch(&self) -> launch::Launch {
        launch::Launch {
            roots: self.initial.roots.clone(),
            tabs: self.initial.tabs.clone(),
            maximized: false,
        }
    }

    pub(crate) fn config(&self) -> Value {
        let filter = if self.suffixes.is_empty() {
            "*.*".into()
        } else {
            self.suffixes
                .iter()
                .map(|ext| format!("*{ext}"))
                .collect::<Vec<_>>()
                .join(";")
        };
        let direct = self.return_to_dialog && (self.round.is_some() || direct_dialog());
        let (app, upload) = self.round.as_ref().map_or_else(
            || {
                (
                    std::env::var("FILESKIFF_DIALOG_APP").ok(),
                    std::env::var_os("FILESKIFF_DIALOG_DIRECTORY_UPLOAD").as_deref()
                        == Some(std::ffi::OsStr::new("1")),
                )
            },
            |r| (Some(r.app.clone()), r.directory_upload),
        );
        json!({
            "mode":self.mode.key(), "multiple":self.multiple, "name":self.name,
            "source":self.source,"filter":filter,"returnToDialog":self.return_to_dialog,
            "directDialog":direct,
            "directoryUpload":self.mode==Mode::Folder && direct && upload,
            "dialogApp":app,
            "initialDir":self.initial.tabs.first().map_or("",|first| first.folder.as_str())
        })
    }

    // The browser passes files only. Leave directories visible for navigation.
    pub(crate) fn matches(&self, name: &str) -> bool {
        if self.mode == Mode::Folder {
            return false;
        }
        suffix_matches(name, &self.suffixes)
    }
    pub(crate) fn restrict_index(&self, q: &mut Value) {
        let filters = &mut q["filters"];
        if self.mode == Mode::Folder {
            filters["kind"] = "folder".into();
            return;
        }
        if self.suffixes.is_empty() {
            return;
        }
        filters["kind"] = "file".into();
        if self
            .suffixes
            .iter()
            .any(|s| s[1..].contains('.') || !s.is_ascii())
        {
            // Use exact compound and Unicode suffixes. Let the extension
            // index reject obvious mismatches on ordinary ASCII filters.
            filters["fileSuffixes"] = json!(self.suffixes);
        } else {
            filters["extensions"] =
                json!(self.suffixes.iter().map(|s| &s[1..]).collect::<Vec<_>>());
        }
    }
}

pub(crate) fn suffix_matches(name: &str, suffixes: &[String]) -> bool {
    if suffixes.is_empty() {
        return true;
    }
    // Most filters are ASCII even with non-ASCII filenames. Avoid
    // allocating and folding the entire path on every directory scan.
    if suffixes.iter().any(|s| {
        s.is_ascii()
            && name
                .get(name.len().saturating_sub(s.len())..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(s))
    }) {
        return true;
    }
    if name.is_ascii() {
        return false;
    }
    // Non-ASCII case mapping can even produce ASCII (e.g. Kelvin sign).
    // A dot is always an extension boundary and survives case folding.
    let Some(dot) = name.find('.') else {
        return false;
    };
    let tail = &name[dot..];
    if tail.is_ascii() {
        return false;
    }
    let folded = tail.to_lowercase();
    suffixes.iter().any(|s| folded.ends_with(s))
}

impl Picker {
    fn validate_type(&self, path: &Path) -> Result<()> {
        if !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| self.matches(name))
        {
            return Err(t(
                "文件类型不符合当前筛选条件。",
                "The file type does not match the current filter.",
            )
            .into());
        }
        Ok(())
    }

    // The host's suggestion is immutable. Recover its original spelling, even
    // when Unicode case folding changes byte offsets (e.g. İ -> i + dot).
    fn declared_suffix<'a>(&self, name: &'a str) -> Option<&'a str> {
        let folded = name.to_lowercase();
        let suffix = self
            .suffixes
            .iter()
            .filter(|s| folded.ends_with(s.as_str()))
            .max_by_key(|s| s.len())?;
        let dots = suffix.matches('.').count();
        let (start, _) = name.rmatch_indices('.').nth(dots - 1)?;
        Some(&name[start..])
    }

    // GPUI selection ranges use UTF-8 bytes. A dotfile or an incompatible
    // suggestion should be replaceable in one keystroke.
    pub(crate) fn save_stem(&self, text: &str) -> std::ops::Range<usize> {
        let Some(name) = Path::new(text)
            .file_name()
            .and_then(|v| v.to_str())
            .filter(|v| text.ends_with(*v))
        else {
            return 0..text.len();
        };
        let start = text.len() - name.len();
        let end = if self.suffixes.is_empty() {
            Path::new(name)
                .file_stem()
                .and_then(|v| v.to_str())
                .map(str::len)
        } else {
            self.declared_suffix(name).map(|s| name.len() - s.len())
        };
        start..start + end.filter(|n| *n > 0).unwrap_or(name.len())
    }

    // Share one rule between the preview line and the returned path. A
    // dotfile such as ".txt" already matches "*.txt" despite extension() == None.
    pub(crate) fn save_suffix(&self, path: &Path) -> Option<&str> {
        let first = self.suffixes.first()?;
        let name = path.file_name()?.to_str()?;
        if self.mode != Mode::Save || path.extension().is_some() || self.matches(name) {
            return None;
        }
        Some(self.declared_suffix(&self.name).unwrap_or(first))
    }

    fn save(&self, args: &Value) -> Result<Value> {
        let path = if args.get("name").is_some() || args.get("directory").is_some() {
            if args.get("paths").is_some() {
                return Err(t("文件路径无效。", "Invalid file path.").into());
            }
            let parent = absolute(crate::text(args, "directory")?)?;
            files::child_path(&parent, crate::text(args, "name")?)?
        } else {
            let paths = crate::strings(args, "paths")?;
            if paths.len() != 1 {
                return Err(single());
            }
            absolute(&paths[0])?
        };
        let parent = path.parent().ok_or_else(single)?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(single)?;
        let path = if let Some(ext) = self.save_suffix(&path) {
            files::child_path(parent, &format!("{name}{ext}"))?
        } else {
            path
        };
        self.validate_type(&path)?;
        if self.return_to_dialog {
            // Keep the user's name editable if Shell would expand or
            // reinterpret it. The resident validates the receipt again.
            dialog_filenames(std::slice::from_ref(&path))?;
        }
        directory(path.parent().ok_or_else(single)?)?;

        // A true boolean alone is not an overwrite confirmation. It must be a
        // second request for the same, unchanged file the user just reviewed.
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let previous = pending.take();
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        // On standalone Save, get attributes, file ID and change time from a
        // single read-attributes handle. Never open the file for writing or
        // hold the handle while waiting for a decision. The host application
        // still owns overwrite confirmation for native dialogs.
        let stat = if self.return_to_dialog {
            fs::symlink_metadata(&path).map(|meta| (None, meta))
        } else {
            files::identity::open(
                &path,
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            )
            .and_then(|file| file.metadata().map(|meta| (Some(file), meta)))
        };
        match stat {
            Ok((_, meta))
                if !meta.is_file()
                    || meta.file_attributes()
                        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                        != 0 =>
            {
                return Err(t(
                    "此名称已被文件夹或链接占用，请更换文件名。",
                    "A folder or link already uses this name. Choose another name.",
                )
                .into());
            }
            // The companion only proposes a name. The original Save As dialog
            // owns final confirmation and writing. Standalone clients retain
            // the existing two-step check, including an unchanged identity.
            Ok((None, _)) => {}
            Ok((Some(file), meta)) => {
                let now = Existing {
                    path: path.clone(),
                    created: meta.creation_time(),
                    modified: meta.last_write_time(),
                    changed: files::identity::change_time(&file),
                    size: meta.len(),
                    identity: files::identity::identify(&file).map(|id| id.fingerprint()),
                };
                if args["overwrite"] != true || previous.as_ref() != Some(&now) {
                    let changed = args["overwrite"] == true
                        && previous.as_ref().is_some_and(|p| p.path == path);
                    let question = json!({"confirmOverwrite":path,"changed":changed,"size":now.size,"modified":now.modified});
                    *pending = Some(now);
                    return Ok(question);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{} · {e}", path.display())),
        }
        Ok(json!({"paths":[path]}))
    }

    pub(crate) fn submit(&self, args: &Value) -> Result<Value> {
        if self.mode == Mode::Save {
            return self.save(args);
        }
        let requested = crate::strings(args, "paths")?;
        if requested.is_empty() || (!self.multiple && requested.len() != 1) {
            return Err(single());
        }
        let _sources = crate::shelf::hold(args, &requested)?;
        let mut paths = Vec::with_capacity(requested.len());
        let mut seen = std::collections::HashMap::<String, usize>::new();
        let by_id = self.multiple && requested.len() > 1;
        let mut identities = HashSet::new();
        for raw in requested {
            let path = absolute(&raw)?;
            // Case-sensitive directories can contain two distinct entries
            // whose folded keys match. Never silently drop one of them.
            let key = files::path_key(&path);
            if let Some(&i) = seen.get(&key) {
                let previous: &PathBuf = &paths[i];
                if previous == &path
                    || files::identity::inspect(&path)
                        .is_some_and(|id| files::identity::inspect(previous) == Some(id))
                {
                    continue;
                }
                return Err(files::ambiguous_selection());
            }
            if self.mode == Mode::Folder {
                directory(&path)?;
            } else {
                self.validate_type(&path)?;
                let m = fs::metadata(&path).map_err(|e| format!("{} · {e}", path.display()))?;
                if !m.is_file() {
                    return Err(t(
                        "请选择文件，或双击进入文件夹。",
                        "Select a file or double-click a folder to browse.",
                    )
                    .into());
                }
            }
            if by_id && files::identity::local(&path) {
                use windows_sys::Win32::Storage::FileSystem::{
                    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                };
                if let Ok(file) = files::identity::open(
                    &path,
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ) && let Some(id) = files::identity::picker_id(&file)
                    && !identities.insert(id.fingerprint())
                {
                    continue;
                }
            }
            seen.insert(key, paths.len());
            paths.push(path);
        }
        if self.return_to_dialog && self.mode == Mode::File {
            // Keep the picker open if Windows could interpret the selection
            // differently or if the file-name control cannot hold the batch.
            dialog_filenames(&paths)?;
        }
        Ok(json!({"paths":paths}))
    }
}

/// Windows' file name field uses a space-separated list of quoted absolute
/// paths. This is not a command line. Never put file names through a shell.
pub(crate) fn dialog_filenames(paths: &[PathBuf]) -> Result<String> {
    if paths.is_empty() {
        return Err(single());
    }
    let mut text = String::new();
    let multi = paths.len() > 1;
    let mut units = 0;
    let mut percents = 0;
    for path in paths {
        let name = path.to_str().ok_or_else(single)?;
        if !path.is_absolute()
            || name.contains(['\0', '\r', '\n', '"'])
            || path.file_name().is_none()
        {
            return Err(t("文件路径无效。", "Invalid file path.").into());
        }
        percents += name.matches('%').count();
        if percents > 1
            || path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            return Err(t("Windows 可能将此名称解析为其他文件。请按 F12 在系统窗口核对。","Windows may resolve this name to another file. Press F12 to check it in the system dialog.").into());
        }
        units += name.encode_utf16().count()
            + if multi {
                2 + usize::from(!text.is_empty())
            } else {
                0
            };
        if units > 32766 {
            return Err(t(
                "所选路径总长度超出系统窗口限制，请分批选择。",
                "The paths are too long for the system dialog. Select fewer files.",
            )
            .into());
        }
        if !text.is_empty() {
            text.push(' ');
        }
        if multi {
            text.push('"');
        }
        text.push_str(name);
        if multi {
            text.push('"');
        }
    }
    Ok(text)
}

pub(crate) fn matches_filter(mask: Option<&str>, paths: &[PathBuf]) -> bool {
    let Some(mask) = mask else { return true };
    filter(mask).is_ok_and(|rules| {
        paths.iter().all(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| suffix_matches(s, &rules))
        })
    })
}

fn single() -> String {
    t("请选择一个项目。", "Select exactly one item.").into()
}

// GetNamedPipeServerProcessId serializes with ReadFile on the synchronous
// stdin pipe. Query it only before starting the reader. The resident keeps
// its writer open until the picker exits, so even a metadata query at close
// would wait for our own exit. A missing identity must never block closing.
static RESIDENT: OnceLock<Option<u32>> = OnceLock::new();
static DISMISSING: AtomicBool = AtomicBool::new(false);
static CLEAR_SAVE_PLACES: AtomicBool = AtomicBool::new(false);

fn take_save_places(mode: Mode) -> Vec<String> {
    const KEY: &str = "FILESKIFF_DIALOG_SAVE_PLACES";
    let Ok(raw) = std::env::var(KEY) else {
        return Vec::new();
    };
    // SAFETY: This binary targets Windows. Remove only our private child
    // process variable before launching GPUI, preview workers or shell tools.
    unsafe { std::env::remove_var(KEY) };
    if mode != Mode::Save || handoff_pid().is_none() || !direct_dialog() || raw.len() > 12_288 {
        return Vec::new();
    }
    serde_json::from_str::<Vec<String>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.as_bytes().get(1) == Some(&b':') && absolute(p).is_ok())
        .take(3)
        .collect()
}

fn handoff_pid() -> Option<u32> {
    RESIDENT.get().copied().flatten()
}

// The opt-in picker lifetime pipe only signals that the caller is gone.
// It never carries commands, file names or an affirmative selection.
fn watch_caller() -> Result<()> {
    use std::io::Read;
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::Console::{GetStdHandle, STD_INPUT_HANDLE},
    };
    if unsafe { GetFileType(GetStdHandle(STD_INPUT_HANDLE)) } != FILE_TYPE_PIPE {
        return Err("--close-on-stdin-eof requires a redirected input pipe.".into());
    }
    if direct_dialog() {
        RESIDENT.get_or_init(crate::automation::trusted_host_pid);
    }
    std::thread::Builder::new()
        .name("picker-lifetime".into())
        .spawn(|| {
            let mut data = [0u8; 256];
            let mut pipe = io::stdin().lock();
            while let Ok(n) = pipe.read(&mut data) {
                if n == 0 {
                    break;
                }
            }
            drop(pipe);
            if direct_dialog() {
                crate::background::restore_on_disconnect(
                    Pairing::legacy().map(|p| p.origin.as_str()),
                );
                // The broker can destroy the dialog (dropping the lease)
                // before the browser re-enables its own window. The bounded
                // cancellation task already owns the terminal result.
                if DISMISSING.swap(true, Ordering::AcqRel) {
                    return;
                }
                return_native()
            }
            fail("caller_closed", "The caller closed the picker input pipe.");
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn prevent_inheritance() {
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    // Preview workers must not keep the caller’s pipes open.
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let handle = unsafe { GetStdHandle(which) };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn exit(body: Value, code: i32) -> ! {
    if direct_dialog() {
        if let Some(pair) = Pairing::legacy() {
            pair.return_focus(handoff_pid())
        }
    }
    write_result(body, code)
}
fn write_result(mut body: Value, code: i32) -> ! {
    if direct_dialog() && CLEAR_SAVE_PLACES.load(Ordering::Acquire) {
        body["clearSavePlaces"] = true.into();
    }
    let mut out = io::stdout().lock();
    if writeln!(out, "{body}").and_then(|_| out.flush()).is_err() {
        std::process::exit(8);
    }
    drop(out);
    std::process::exit(code);
}
pub(crate) fn finish(paths: &Value) {
    if !dismissing() {
        exit(json!({"ok":true,"cancelled":false,"paths":paths}), 0)
    }
}
pub(crate) fn dismissing() -> bool {
    DISMISSING.load(Ordering::Acquire)
}

// Keep pumping GPUI events while the caller leaves its modal loop. Only
// one close request may run, even if Escape and WM_CLOSE arrive together.
pub(crate) fn request_cancel() {
    if !direct_dialog() {
        cancel();
    }
    if DISMISSING.swap(true, Ordering::AcqRel) {
        return;
    }
    if std::thread::Builder::new().name("picker-dismiss".into()).spawn(|| {
        if Pairing::legacy().is_some_and(|p|p.dismiss(handoff_pid())) {
            write_result(json!({"ok":false,"cancelled":true,"error":"cancelled","paths":[],"nativeCancelSent":true}), 1)
        }
        cancel()
    }).is_err() {
        cancel();
    }
}
pub(crate) fn direct_dialog() -> bool {
    std::env::var_os("FILESKIFF_DIALOG_DIRECT").as_deref() == Some(std::ffi::OsStr::new("1"))
}

/// Leave the host's native dialog untouched. This must be distinct from
/// cancelling the entire open/save operation, including on startup failure.
pub(crate) fn return_native() -> ! {
    if !direct_dialog() {
        cancel();
    }
    exit(
        json!({"ok":false,"cancelled":false,"error":"use_system_dialog","paths":[]}),
        3,
    )
}

/// A distinct handoff, never a file selection or a request to press OK.
/// The resident owns the original dialog and validates the destination.
pub(crate) fn continue_native(folder: &str, name: Option<&str>) -> ! {
    if !direct_dialog() {
        cancel();
    }
    exit(
        json!({"ok":false,"cancelled":false,"error":"continue_in_system_dialog",
               "paths":[],"folder":folder,"name":name}),
        3,
    )
}

pub(crate) fn cancel() -> ! {
    exit(
        json!({"ok":false,"cancelled":true,"error":"cancelled","paths":[]}),
        1,
    )
}
pub(crate) fn fail(code: &str, message: &str) -> ! {
    exit(
        json!({"ok":false,"cancelled":false,"error":code,"message":message,"paths":[]}),
        if code == "invalid_argument" { 2 } else { 8 },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Run the real reader and cancellation path in a disposable child. The
    // parent deliberately retains its writer through exit, just like Pending.
    #[test]
    fn direct_picker_closes_with_a_live_lifetime_pipe() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        const PARENT: &str = "FILESKIFF_TEST_PICKER_PIPE_PARENT";
        if let Ok(id) = std::env::var(PARENT) {
            let id = id.parse::<u32>().unwrap();
            watch_caller().unwrap();
            // Let the reader block on the still-open pipe, then use exactly
            // the same handoff code that Escape and WM_CLOSE use.
            std::thread::sleep(Duration::from_millis(75));
            assert_eq!(handoff_pid(), Some(id));
            request_cancel();
            std::thread::sleep(Duration::from_secs(3));
            panic!("Asynchronous cancellation did not exit");
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "picker::tests::direct_picker_closes_with_a_live_lifetime_pipe",
                "--nocapture",
            ])
            .env(PARENT, std::process::id().to_string())
            .env("FILESKIFF_DIALOG_DIRECT", "1")
            .env_remove("FILESKIFF_DIALOG_ORIGIN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let writer = child.stdin.take().unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(5) {
                drop(writer);
                let _ = child.kill();
                let _ = child.wait();
                panic!("Picker was waiting for EOF during cancellation");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = child.wait_with_output().unwrap();
        drop(writer);
        assert_eq!(
            result.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("\"cancelled\":true"));
    }

    // The native broker can disappear before its app is re-enabled. Let
    // the parent close stdin after cancellation started. Its EOF must not
    // override the pending cancel with a "use system dialog" response.
    #[test]
    fn lifetime_eof_during_cancel_does_not_preempt_the_handoff() {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        const CHILD: &str = "FILESKIFF_TEST_EOF_DURING_DISMISS";
        if std::env::var_os(CHILD).is_some() {
            watch_caller().unwrap();
            assert!(!DISMISSING.swap(true, Ordering::AcqRel));
            println!("cancelling");
            std::thread::sleep(std::time::Duration::from_millis(260));
            assert!(dismissing());
            write_result(json!({"nativeCancelSent":true}), 1)
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "picker::tests::lifetime_eof_during_cancel_does_not_preempt_the_handoff",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("FILESKIFF_DIALOG_DIRECT", "1")
            .env_remove("FILESKIFF_DIALOG_ORIGIN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = io::BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(
            output
                .by_ref()
                .any(|line| line.unwrap().contains("cancelling"))
        );
        drop(child.stdin.take());
        let response = output.next().unwrap().unwrap();
        assert!(response.contains("nativeCancelSent"), "{response}");
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }

    fn parsed(args: &[&str]) -> Result<Option<Arc<Picker>>> {
        parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn picker(args: &[&str]) -> Arc<Picker> {
        parsed(args).unwrap().unwrap()
    }

    #[test]
    fn suffix_matching_agrees_with_unicode_lowercase_for_mixed_names() {
        let p = picker(&["--pick-file", "--filter", "*.zip;*.TAR.GZ;*.k;*.地图;*.Å"]);
        for name in [
            "文档.ZiP",
            "目录.7z",
            "a.K",
            "AÅ",
            "文档地图",
            "地图.地图",
            "hello.å",
            "₽.tar.GZ",
            "ab.c.ZIP",
            "半",
            "x",
            "",
        ] {
            let old = p.suffixes.iter().any(|s| name.to_lowercase().ends_with(s));
            assert_eq!(p.matches(name), old, "{name}");
        }
    }

    #[test]
    fn keeps_navigation_and_help_separate_from_the_picker() {
        for args in [
            &["--open", "--", "--pick-file"][..],
            &["--help", "--pick-folder"],
            &["--cli", "--version", "--json"],
            &["--select", "foo.txt", "--json"],
        ] {
            assert!(parsed(args).unwrap().is_none());
        }
        for bad in [
            &["--pick-file", "--save-file"][..],
            &["--pick-folder", "--multiple"],
            &["--save-file", "--multiple"],
            &["--pick-folder", "--name", "notepad.exe"],
            &["--pick-file", "--name", r"..\surprise.txt"],
            &["--save-file", "--name", "--help"],
            &["--save-file", "--index-root", "--help"],
            &["--save-file", "--name", r"..\escape.txt"],
            &["--save-file", "--name", "CON.txt"],
            &["--pick-file", "--reuse"],
            &["--pick-file", "--filter", "--json"],
            &["--pick-file", "--filter", "*.zip;"],
            &["--pick-file", "--filter", "*.txt;..\\*"],
            &["--pick-file", "--filter", "?.zip"],
            &["--pick-file", "--filter", "*.pdf;*.*"],
            &["--pick-folder", "--filter=*.zip"],
            &["--pick-file", "--source", "other"],
            &["--pick-file=", "--json"],
            &["--pick-file", "--json=false"],
            &["--pick-file", "--source=shelf", "--source=tabs"],
        ] {
            assert!(parsed(bad).is_err(), "{bad:?}");
        }
        let picker = parsed(&["--pick-file", "--name", "report 1.zip", "--filter", "*.zip"])
            .unwrap()
            .unwrap();
        assert_eq!(picker.config()["name"], "report 1.zip");
    }

    #[test]
    fn fixed_entry_and_initial_directory_are_scoped() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("素材, 中文 🖼");
        fs::create_dir(&folder).unwrap();
        let root = temp.path().to_str().unwrap();
        let dir = folder.to_str().unwrap();
        let file = folder.join("Example.pdf");
        fs::write(&file, []).unwrap();
        let file = file.to_str().unwrap();
        let p = picker(&[
            "--cli",
            "--multiple",
            "--pick-file",
            "--filter=*.PDF;*.pdf",
            "--source",
            "shelf",
            "--index-root",
            root,
            "--initial-dir",
            dir,
            "--json",
            "--no-dialog",
        ]);
        assert_eq!(p.config()["filter"], "*.pdf");
        assert_eq!(p.config()["mode"], "file");
        assert_eq!(p.config()["source"], "shelf");
        assert_eq!(p.config()["multiple"], true);
        assert!(Path::new(&p.launch().tabs[0].folder).is_dir());
        assert_eq!(
            files::path_key(Path::new(&p.launch().tabs[0].folder)),
            files::path_key(&folder)
        );
        assert_eq!(p.launch().roots.len(), 1);
        assert!(parsed(&["--pick-file", "--initial-dir", file]).is_err());
        for source in [
            "search",
            "shelf",
            "recent",
            "downloads",
            "favorites",
            "tabs",
        ] {
            let p = picker(&["--pick-file", "--source", source]);
            assert_eq!(p.config()["source"], source);
        }
    }

    #[test]
    fn filtered_multi_selection_checks_each_path_before_returning() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("中文 报告 😀.ZIP");
        let dir = temp.path().join("other");
        fs::create_dir(&dir).unwrap();
        let b = dir.join("résumé.tar.gz");
        let c = dir.join("bad.zip.exe");
        for f in [&a, &b, &c] {
            fs::write(f, b"sample").unwrap();
        }
        let p = picker(&["--pick-file", "--filter", "*.zip; *.TAR.GZ", "--multiple"]);
        assert!(p.matches("a.Tar.GZ"));
        assert!(!p.matches("a.gz"));
        assert!(!p.matches("notzip"));
        let link = dir.join("other.zip");
        fs::hard_link(&a, &link).unwrap();
        assert_eq!(
            p.submit(&json!({"paths":[a,link,b]})).unwrap()["paths"],
            json!([a, b])
        );
        let input = json!({"paths":[a,b,a]});
        assert_eq!(p.submit(&input).unwrap()["paths"], json!([a, b]));
        assert!(p.submit(&json!({"paths":[a,c]})).is_err());
        assert!(picker(&["--pick-file"]).submit(&input).is_err());
        assert!(
            picker(&["--pick-file"])
                .submit(&json!({"paths":[dir]}))
                .is_err()
        );
        assert_eq!(
            picker(&["--pick-file", "--filter", "*.*"])
                .submit(&json!({"paths":[c]}))
                .unwrap()["paths"],
            json!([c])
        );
        fs::remove_file(&b).unwrap();
        assert!(p.submit(&input).is_err());
        let p = picker(&["--pick-folder"]);
        assert!(!p.matches("a.txt"));
        assert_eq!(
            p.submit(&json!({"paths":[dir]})).unwrap()["paths"],
            json!([dir])
        );
        assert!(p.submit(&json!({"paths":[a]})).is_err());
    }

    #[test]
    fn shelf_selection_is_bound_to_the_paths_and_revision_shown() {
        let _store = crate::shelf::fixture();
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original.txt");
        let another = temp.path().join("another.txt");
        fs::write(&original, b"first").unwrap();
        fs::write(&another, b"second").unwrap();
        let snapshot = crate::shelf::request(&json!({"action":"add","paths":[original]})).unwrap();
        let row = &snapshot["items"][0];
        let p = picker(&["--pick-file", "--source", "shelf"]);
        let mut selection = json!({"paths":[row["path"]],"shelf":{"revision":snapshot["revision"],"ids":[row["id"]]}});
        assert_eq!(p.submit(&selection).unwrap()["paths"], selection["paths"]);
        selection["paths"] = json!([another]);
        assert!(p.submit(&selection).is_err());
        selection["paths"] = json!([row["path"]]);
        fs::write(&original, b"new content").unwrap();
        assert!(p.submit(&selection).is_err());
        crate::shelf::request(&json!({"action":"add","paths":[another]})).unwrap();
        assert!(p.submit(&selection).is_err());
    }

    #[test]
    fn companion_returns_existing_name_without_writing_or_bypassing_standalone_checks() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("已有文件.txt");
        std::fs::write(&file, b"unchanged").unwrap();
        let mut p = picker(&["--save-file", "--filter", "*.txt"]);
        let args = json!({"paths":[file]});
        assert_eq!(p.submit(&args).unwrap()["confirmOverwrite"], json!(file));
        Arc::get_mut(&mut p).unwrap().return_to_dialog = true;
        assert_eq!(p.config()["returnToDialog"], true);
        assert_eq!(p.submit(&args).unwrap()["paths"], args["paths"]);
        assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
        let folder = root.path().join("folder.txt");
        std::fs::create_dir(&folder).unwrap();
        assert!(p.submit(&json!({"paths":[folder]})).is_err());
        assert!(
            p.submit(&json!({"paths":[root.path().join("wrong.exe")]}))
                .is_err()
        );
    }

    #[test]
    fn save_suggestion_matches_dotfiles_and_compound_filters() {
        let p = picker(&["--save-file", "--filter", "*.txt;*.pdf"]);
        assert_eq!(p.save_suffix(Path::new(".txt")), None);
        assert_eq!(p.save_suffix(Path::new(".PDF")), None);
        assert_eq!(p.save_suffix(Path::new("notes")), Some(".txt"));
        assert_eq!(p.save_suffix(Path::new("report.txt")), None);
        assert_eq!(p.save_suffix(Path::new("report.exe")), None);
        assert_eq!(
            picker(&["--save-file", "--filter", "*.tar.gz"]).save_suffix(Path::new("base")),
            Some(".tar.gz")
        );
    }

    #[test]
    fn save_stem_and_result_keep_the_longest_legal_suggested_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("另一个目录");
        fs::create_dir(&other).unwrap();
        for (stem, suffix, filter) in [
            ("旅行照片", ".jpg", "*.png;*.jpg"),
            ("旅行资料", ".7z", "*.zip;*.7z"),
            ("旅行资料", ".tar.gz", "*.zip;*.tar.gz"),
            ("资料 🧳.v2", ".TAR.Gz", "*.gz;*.tar.gz;*.zip"),
            ("长名字", ".İ", "*.txt;*.i\u{307}"),
        ] {
            let name = format!("{stem}{suffix}");
            let p = picker(&["--save-file", "--filter", filter, "--name", &name]);
            assert_eq!(&name[p.save_stem(&name)], stem);
            let absolute = other.join(&name);
            let absolute = absolute.to_str().unwrap();
            assert_eq!(&absolute[p.save_stem(absolute)], stem);
            assert_eq!(p.save_suffix(Path::new("111")), Some(suffix));
            let target = other.join(format!("111{suffix}"));
            for args in [
                json!({"directory":other, "name":"111"}),
                json!({"paths":[other.join("111")]}),
                json!({"paths":[target]}),
            ] {
                assert_eq!(p.submit(&args).unwrap()["paths"], json!([target]));
            }
            assert!(!target.exists());
        }
    }

    #[test]
    fn save_explicit_extension_wins_and_confirmation_tracks_the_actual_path() {
        let dir = tempfile::tempdir().unwrap();
        let p = picker(&[
            "--save-file",
            "--name",
            "原图.jpg",
            "--filter",
            "*.png;*.jpg",
        ]);
        let jpg = dir.path().join("111.jpg");
        let png = dir.path().join("111.png");
        fs::write(&jpg, b"jpg").unwrap();
        fs::write(&png, b"png").unwrap();
        let implicit = json!({"paths":[dir.path().join("111")],"overwrite":true});
        let explicit = json!({"paths":[png],"overwrite":true});
        assert_eq!(p.submit(&implicit).unwrap()["confirmOverwrite"], json!(jpg));
        assert_eq!(p.submit(&explicit).unwrap()["confirmOverwrite"], json!(png));
        assert_eq!(p.submit(&explicit).unwrap()["paths"], json!([png]));
        assert_eq!(p.submit(&implicit).unwrap()["confirmOverwrite"], json!(jpg));
        assert_eq!(p.submit(&implicit).unwrap()["paths"], json!([jpg]));
        assert_eq!(fs::read(&jpg).unwrap(), b"jpg");
        assert_eq!(fs::read(&png).unwrap(), b"png");
        assert!(
            p.submit(&json!({"paths":[dir.path().join("111.exe")]}))
                .is_err()
        );
    }

    #[test]
    fn save_stem_respects_dotfiles_unrestricted_names_and_changed_filter() {
        let p = picker(&["--save-file", "--name", "photo.jpg", "--filter", "*.png"]);
        assert_eq!(p.save_stem("photo.jpg"), 0..9);
        assert_eq!(p.save_suffix(Path::new("111")), Some(".png"));
        assert_eq!(p.save_stem(".png"), 0..4);
        let all = picker(&["--save-file", "--name", "photo.jpg", "--filter", "*.*"]);
        assert_eq!(all.save_stem("photo.jpg"), 0..5);
        assert_eq!(all.save_stem(".gitignore"), 0..10);
        assert_eq!(all.save_suffix(Path::new("README")), None);
        let open = picker(&["--pick-file", "--name", "photo.jpg", "--filter", "*.jpg"]);
        assert_eq!(open.save_suffix(Path::new("111")), None);
    }

    #[test]
    fn overwrite_rechecks_edits_with_the_same_size_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("same.txt");
        fs::write(&file, b"first").unwrap();
        let p = picker(&["--save-file"]);
        let when = file.metadata().unwrap().modified().unwrap();
        let a = json!({"paths":[file]});
        let b = json!({"paths":[file],"overwrite":true});
        let start = p.submit(&a).unwrap();
        assert_eq!(start["size"], 5);
        assert_eq!(start["changed"], false);
        let first = p.pending.lock().unwrap().as_ref().unwrap().changed;
        std::thread::sleep(std::time::Duration::from_millis(24));
        fs::write(&file, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(when)
            .unwrap();
        let check = fs::File::open(&file).unwrap();
        let changed = files::identity::change_time(&check);
        drop(check);
        // Non-NTFS providers can return no independent change timestamp.
        if first.is_some() && first != changed {
            let recheck = p.submit(&b).unwrap();
            assert_eq!(recheck["confirmOverwrite"], json!(file));
            assert_eq!(recheck["changed"], true);
            assert_eq!(recheck["modified"], start["modified"]);
        }
        assert_eq!(p.submit(&b).unwrap()["paths"], json!([file]));
        assert_eq!(fs::read(&file).unwrap(), b"other");
    }

    #[test]
    fn save_returns_a_path_only_and_overwrite_is_specific_to_the_file() {
        let temp = tempfile::tempdir().unwrap();
        let p = picker(&["--save-file", "--filter", "*.zip;*.7z", "--name", "档案"]);
        let target = temp.path().join("档案.zip");
        let second = temp.path().join("Other.7z");
        let input = json!({"directory":temp.path(),"name":"档案"});
        let confirm = json!({"paths":[target],"overwrite":true});
        assert_eq!(p.submit(&input).unwrap()["paths"], json!([target]));
        assert!(!target.exists());
        fs::write(&target, "original").unwrap();
        fs::write(&second, "second").unwrap();
        // A fresh request cannot skip the prompt, even with overwrite=true.
        assert_eq!(
            p.submit(&confirm).unwrap()["confirmOverwrite"],
            json!(target)
        );
        assert_eq!(
            p.submit(&json!({"paths":[second],"overwrite":true}))
                .unwrap()["confirmOverwrite"],
            json!(second)
        );
        assert_eq!(p.submit(&input).unwrap()["confirmOverwrite"], json!(target));
        fs::write(&target, "updated since prompt").unwrap();
        assert_eq!(
            p.submit(&confirm).unwrap()["confirmOverwrite"],
            json!(target)
        );
        assert_eq!(p.submit(&confirm).unwrap()["paths"], json!([target]));
        assert_eq!(fs::read_to_string(&target).unwrap(), "updated since prompt");
        assert_eq!(fs::read_to_string(&second).unwrap(), "second");
        for name in [
            "sample.exe",
            "COM1.zip",
            "../a.zip",
            r"other\a.zip",
            "a.zip:bad",
            "..",
            "",
        ] {
            assert!(
                p.submit(&json!({"directory":temp.path(),"name":name}))
                    .is_err()
            );
        }
        assert!(
            p.submit(&json!({"directory":temp.path().join("missing"),"name":"test"}))
                .is_err()
        );
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }

    #[test]
    fn rejects_non_filesystem_targets_without_opening_or_writing_them() {
        for name in [
            r"sample.zip",
            r"\\.\pipe\bad",
            r"C:\..\temp",
            r"C:\aux.txt",
            r"C:\file.txt:ads",
            r"C:\bad?.txt",
            r"C:\bad.",
        ] {
            assert!(absolute(name).is_err(), "{name:?}");
        }
        assert_eq!(absolute(r"D:\").unwrap(), PathBuf::from(r"D:\"));
        assert_eq!(
            absolute(r"\\?\D:\folder\file.txt").unwrap(),
            PathBuf::from(r"D:\folder\file.txt")
        );
        assert_eq!(
            absolute(r"\\file-server\share\file.txt").unwrap(),
            PathBuf::from(r"\\file-server\share\file.txt")
        );
    }
}
