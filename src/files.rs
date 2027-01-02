use crate::i18n::t;
use serde::Serialize;

pub(crate) mod bin;
pub(crate) mod compare;
mod copying;
mod desktop_conflict;
pub(crate) mod staging;
mod transfer_control;
pub use transfer_control::TransferControl;
pub(crate) use transfer_control::transfer_skipped;
mod dissolve;
pub(crate) mod drag;
mod history;
pub(crate) mod identity;
pub(crate) mod recycling;
pub(crate) mod shortcut;
pub use copying::{cancel_copies, copies_active, set_copy_storage};
pub use dissolve::dissolve;
#[cfg(test)]
pub(crate) use history::TEST_LOCK as HISTORY_TEST_LOCK;
pub(crate) use history::{can_review_copy, replay_history, track_batch_rename};
pub use history::{copy_failures, copy_retry, operations};
use std::{
    cmp::Ordering,
    collections::HashSet,
    env,
    ffi::{OsStr, OsString, c_void},
    fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    process::Command,
    ptr, slice,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering as AtomicOrdering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_HIDDEN: u32 = 0x02;
const ATTR_SYSTEM: u32 = 0x04;

#[derive(Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<i64>,
    pub extension: String,
    pub attributes: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Directory<T = Entry> {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<T>,
    pub omitted: usize,
}

#[derive(Debug, Serialize)]
pub struct Place {
    pub name: String,
    pub path: String,
    pub kind: &'static str,
    pub fixed: bool,
}

#[derive(Debug, Serialize)]
pub struct DriveSpace {
    pub available: u64,
    pub total: u64,
}

// Keep the native write timestamp until a consumer explicitly needs a
// serialized index entry. Formatting it for presentation loses precision.
pub(crate) struct DiskEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub write_ticks: u64,
    attributes: u32,
}

impl From<DiskEntry> for Entry {
    fn from(item: DiskEntry) -> Self {
        let extension = if item.is_dir {
            String::new()
        } else {
            Path::new(&item.name)
                .extension()
                .and_then(OsStr::to_str)
                .unwrap_or_default()
                .to_lowercase()
        };
        Self {
            name: item.name,
            path: item.path,
            is_dir: item.is_dir,
            size: item.size,
            modified: Some(
                ((i128::from(item.write_ticks) - 116_444_736_000_000_000) / 10_000) as i64,
            ),
            extension,
            attributes: item.attributes,
        }
    }
}

pub fn list_directory(
    path: &str,
    show_hidden: bool,
    show_protected: bool,
    revealed: &HashSet<&str>,
) -> Result<Directory, String> {
    let listing = list_matching(path, show_hidden, show_protected, revealed, |_, _, _| true)?;
    Ok(Directory {
        path: listing.path,
        parent: listing.parent,
        omitted: listing.omitted,
        entries: listing.entries.into_iter().map(Entry::from).collect(),
    })
}

// Reject rows the picker cannot use *before* allocating display names, sort
// keys and extensions. Directory order and hidden-file handling stay shared
// with the desktop and the main browser.
pub(crate) fn list_matching(
    path: &str,
    show_hidden: bool,
    show_protected: bool,
    revealed: &HashSet<&str>,
    include: impl Fn(bool, &str, &str) -> bool,
) -> Result<Directory<DiskEntry>, String> {
    list_until(path, show_hidden, show_protected, revealed, include, || {
        false
    })
}

fn open_folder_error(path: &Path, error: io::Error) -> String {
    use windows_sys::Win32::Foundation::{
        ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH, ERROR_DEVICE_NOT_CONNECTED,
        ERROR_NETWORK_UNREACHABLE, ERROR_NOT_READY,
    };
    let leaf = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let folder = if let Some((idx, _)) = leaf.char_indices().nth(64) {
        format!("{}…", &leaf[..idx])
    } else {
        leaf.to_string()
    };
    if matches!(
        error.raw_os_error().map(|e| e as u32),
        Some(
            ERROR_BAD_NETPATH
                | ERROR_BAD_NET_NAME
                | ERROR_DEVICE_NOT_CONNECTED
                | ERROR_NOT_READY
                | ERROR_NETWORK_UNREACHABLE
        )
    ) {
        return crate::i18n::fmt!("无法打开「{folder}」。请检查驱动器或网络连接。","Cannot open “{folder}”. Check the drive or network connection.";folder);
    }
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            crate::i18n::fmt!("找不到文件夹「{folder}」。它可能已被移动或删除。","Could not find “{folder}”. It may have been moved or deleted.";folder)
        }
        io::ErrorKind::PermissionDenied => {
            crate::i18n::fmt!("没有权限读取文件夹「{folder}」。","You do not have permission to read “{folder}”.";folder)
        }
        _ => {
            crate::i18n::fmt!("无法读取文件夹：{error}","Could not read the folder: {error}";error)
        }
    }
}

pub(crate) fn list_until(
    path: &str,
    show_hidden: bool,
    show_protected: bool,
    revealed: &HashSet<&str>,
    include: impl Fn(bool, &str, &str) -> bool,
    cancelled: impl Fn() -> bool,
) -> Result<Directory<DiskEntry>, String> {
    if cancelled() {
        return Err(String::new());
    }
    let path = absolute(path)?;
    let listing = fs::read_dir(path).map_err(|error| open_folder_error(path, error))?;
    let mut rows = Vec::new();
    let mut omitted = 0;
    for row in listing {
        // A superseded request must not finish scanning, sorting or publish
        // an incomplete directory as if it were the full listing.
        if cancelled() {
            return Err(String::new());
        }
        let Ok(row) = row else {
            omitted += 1;
            continue;
        };
        let Ok(meta) = row.metadata() else {
            omitted += 1;
            continue;
        };
        let attributes = meta.file_attributes();
        let hidden = attributes & ATTR_HIDDEN != 0
            && (!show_hidden || (!show_protected && attributes & ATTR_SYSTEM != 0));
        if hidden && revealed.is_empty() {
            continue;
        }
        // DirEntry::path already contains the leaf. Reuse its owned buffer
        // instead of making another full path and requesting the name twice.
        // The JSON/GUI transport represents Unicode. Skip an undecodable name rather
        // than presenting a lossy path that might select a different file.
        let Ok(path_text) = row.path().into_os_string().into_string() else {
            omitted += 1;
            continue;
        };
        if hidden && !revealed.contains(path_text.as_str()) {
            continue;
        }
        let name = Path::new(&path_text)
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| t("无法读取文件名。", "Could not read the file name."))?;
        let is_dir = attributes & ATTR_DIRECTORY != 0;
        if !include(is_dir, name, &path_text) {
            continue;
        }
        let key = name.to_lowercase();
        rows.push((
            key,
            DiskEntry {
                name: name.to_owned(),
                path: path_text,
                is_dir,
                size: if is_dir { None } else { Some(meta.len()) },
                write_ticks: meta.last_write_time(),
                attributes,
            },
        ));
    }
    if cancelled() {
        return Err(String::new());
    }
    rows.sort_unstable_by(|(ka, a), (kb, b)| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| natural(ka, kb))
            .then_with(|| a.name.cmp(&b.name))
    });
    // Lowercase keys are scratch space, not part of the returned listing.
    let entries = rows.into_iter().map(|(_, entry)| entry).collect();
    Ok(Directory {
        path: path.to_string_lossy().into_owned(),
        parent: path.parent().and_then(Path::to_str).map(ToOwned::to_owned),
        entries,
        omitted,
    })
}

pub(crate) fn timestamp_millis(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).ok(),
        Err(error) => i64::try_from(error.duration().as_millis())
            .ok()
            .map(|time| -time),
    }
}

pub(crate) fn natural(a: &str, b: &str) -> Ordering {
    let mut a = a.as_bytes();
    let mut b = b.as_bytes();
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let n = a
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(a.len());
            let m = b
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(b.len());
            let av = &a[a[..n].iter().position(|&c| c != b'0').unwrap_or(n)..n];
            let bv = &b[b[..m].iter().position(|&c| c != b'0').unwrap_or(m)..m];
            let result = av
                .len()
                .cmp(&bv.len())
                .then_with(|| av.cmp(bv))
                .then_with(|| n.cmp(&m));
            if result != Ordering::Equal {
                return result;
            }
            a = &a[n..];
            b = &b[m..];
        } else {
            let result = x.cmp(y);
            if result != Ordering::Equal {
                return result;
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}

pub fn locations() -> Vec<Place> {
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures,
        FOLDERID_Profile,
    };
    let mut result = Vec::new();
    for (name, kind, id) in [
        (t("桌面", "Desktop"), "desktop", FOLDERID_Desktop),
        (t("下载", "Downloads"), "downloads", FOLDERID_Downloads),
        (t("文档", "Documents"), "documents", FOLDERID_Documents),
        (t("图片", "Pictures"), "pictures", FOLDERID_Pictures),
        (t("用户目录", "Home"), "home", FOLDERID_Profile),
    ] {
        if let Some(path) = known_folder(&id) {
            result.push(Place {
                name: name.to_owned(),
                path,
                kind,
                fixed: false,
            });
        }
    }
    let drives = unsafe { GetLogicalDrives() };
    let system_drive = env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned());
    for index in 0..26 {
        if drives & (1 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index as u8) as char;
        let volume = format!("{letter}:");
        let kind = if volume.eq_ignore_ascii_case(&system_drive) {
            "systemDrive"
        } else {
            "drive"
        };
        let path = format!("{volume}\\");
        let fixed = unsafe { GetDriveTypeW(wide(&path).as_ptr()) } == 3;
        result.push(Place {
            name: crate::i18n::fmt!("磁盘 ({volume})", "Drive ({volume})"; volume),
            path,
            kind,
            fixed,
        });
    }
    result
}

// FOLDERID_LocalAppData. Persistent command registrations must never use
// an environment override or the temporary fallback used by test profiles.
pub(crate) fn local_app_data() -> Option<PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData).map(PathBuf::from)
}

pub(crate) fn known_folder(id: &windows_sys::core::GUID) -> Option<String> {
    use windows_sys::Win32::UI::Shell::{KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};
    let mut value = ptr::null_mut();
    // Avoid contacting a redirected folder solely to resolve its label.
    let result = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, ptr::null_mut(), &mut value)
    };
    if result < 0 || value.is_null() {
        return None;
    }
    let path = unsafe { read_os_string(value).into_string().ok() };
    unsafe { CoTaskMemFree(value.cast()) };
    path
}

// UI labels are deliberately separate from locations(). Indexing, help
// and launch resolution should never wait on volume metadata.
pub(crate) fn drive_label(entry: &Place) -> String {
    let fallback = || entry.name.clone();
    let [letter, b':', b'\\'] = *entry.path.as_bytes() else {
        return fallback();
    };
    if !letter.is_ascii_alphabetic()
        || !entry.fixed
        || !matches!(entry.kind, "drive" | "systemDrive")
    {
        return fallback();
    }
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    let mut name = [0u16; 261];
    // Check again in case a drive letter was reassigned after enumeration.
    let success = unsafe {
        GetDriveTypeW(root.as_ptr()) == 3
            && windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW(
                root.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
            ) != 0
    };
    if !success {
        return fallback();
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or_default();
    volume_caption(&name[..end], letter).unwrap_or_else(fallback)
}
fn volume_caption(raw: &[u16], letter: u8) -> Option<String> {
    let s = String::from_utf16(raw).ok()?;
    let s = s.trim();
    if s.is_empty()
        || s.chars().any(|ch| {
            ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(format!("{s} ({}:)", letter as char))
}

pub fn drive_space(path: &str) -> Result<DriveSpace, String> {
    let root = absolute(path)?;
    let mut available = 0;
    let mut total = 0;
    let wide = wide(root.as_os_str());
    if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, ptr::null_mut()) }
        == 0
    {
        return Err(crate::i18n::fmt!(
            "磁盘容量暂不可用：{}",
            "Drive space unavailable: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(DriveSpace {
        available: available.min(total),
        total,
    })
}

pub fn open(path: &str) -> Result<(), String> {
    let path = absolute(path)?;
    shell_open(path.as_os_str(), path.parent())
}

pub(crate) fn shell_open(target: &OsStr, parent: Option<&Path>) -> Result<(), String> {
    let _apartment = Apartment::enter()?;
    let file = wide(target);
    let verb = wide("open");
    let folder = parent.map(|dir| wide(dir.as_os_str()));
    let folder_ptr = folder
        .as_ref()
        .map_or(ptr::null(), |folder| folder.as_ptr());
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            folder_ptr,
            1,
        )
    };
    if result > 32 {
        Ok(())
    } else {
        Err(crate::i18n::fmt!(
            "Windows 无法打开该项目（{result}）。",
            "Windows could not open this item (code {result})."; result
        ))
    }
}

pub fn show_properties(path: &str) -> Result<(), String> {
    let file = wide(absolute(path)?.as_os_str());
    let _apartment = Apartment::enter()?;
    if unsafe { SHObjectProperties(ptr::null_mut(), 2, file.as_ptr(), ptr::null()) } != 0 {
        Ok(())
    } else {
        Err(t(
            "Windows 无法显示该项目的属性。",
            "Windows could not display the properties of this item.",
        )
        .to_owned())
    }
}

pub fn choose_folder(owner: isize, initial: &str) -> Result<Option<String>, String> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        BFFM_INITIALIZED, BFFM_SETSELECTIONW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
        BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListEx,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

    unsafe extern "system" fn start_folder(
        hwnd: HWND,
        message: u32,
        _value: LPARAM,
        initial: LPARAM,
    ) -> i32 {
        if message == BFFM_INITIALIZED && initial != 0 {
            unsafe { SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, initial) };
        }
        0
    }

    let _apartment = Apartment::enter()?;
    let selected = absolute(initial)
        .ok()
        .filter(|path| path.is_dir())
        .map(wide);
    let caption = wide(t("选择目标文件夹", "Choose destination folder"));
    let mut display_name = [0u16; 260];
    let info = BROWSEINFOW {
        hwndOwner: owner as HWND,
        pszDisplayName: display_name.as_mut_ptr(),
        lpszTitle: caption.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: Some(start_folder),
        lParam: selected
            .as_ref()
            .map_or(0, |value| value.as_ptr() as LPARAM),
        ..BROWSEINFOW::default()
    };
    let item = unsafe { SHBrowseForFolderW(&info) };
    if item.is_null() {
        return Ok(None);
    }
    let mut buffer = vec![0u16; 32768];
    let ok = unsafe {
        let ok = SHGetPathFromIDListEx(item, buffer.as_mut_ptr(), buffer.len() as u32, 0);
        CoTaskMemFree(item.cast());
        ok
    };
    if ok == 0 {
        return Err(t(
            "无法读取所选文件夹的路径。",
            "Could not read the selected folder path.",
        )
        .to_owned());
    }
    let end = buffer
        .iter()
        .position(|&character| character == 0)
        .unwrap_or(buffer.len());
    Ok(Some(crate::clean_path(Path::new(&OsString::from_wide(
        &buffer[..end],
    )))))
}

pub fn open_terminal(path: &str, kind: &str) -> Result<(), String> {
    let context = absolute(path)?;
    if !context.is_dir() {
        return Err(t(
            "当前文件夹不可访问。",
            "The current folder is inaccessible.",
        )
        .to_owned());
    }
    let system = PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32");
    let terminal = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|local| local.join("Microsoft").join("WindowsApps").join("wt.exe"));
    let explicit_terminal = matches!(kind, "terminal" | "wt" | "windowsTerminal");
    if explicit_terminal || matches!(kind, "" | "auto" | "default") {
        if let Some(candidate) = terminal.filter(|path| path.exists()) {
            let launched = Command::new(candidate)
                .args(["-w", "new", "new-tab", "-d", "."])
                .current_dir(context)
                .spawn();
            if launched.is_ok() {
                return Ok(());
            }
            if explicit_terminal {
                return launched.map(|_| ()).map_err(|error| {
                    crate::i18n::fmt!(
                        "无法打开 Windows Terminal：{error}",
                        "Could not open Windows Terminal: {error}"; error
                    )
                });
            }
        } else if explicit_terminal {
            return Err(t(
                "Windows Terminal 暂不可用。",
                "Windows Terminal is unavailable.",
            )
            .to_owned());
        }
    }
    let process = if kind.eq_ignore_ascii_case("cmd") {
        if path.starts_with("\\\\") {
            return Err(t(
                "此网络路径请使用 PowerShell 或 Windows Terminal 打开。",
                "Open this network path in PowerShell or Windows Terminal.",
            )
            .to_owned());
        }
        Command::new(system.join("cmd.exe"))
            .arg("/d")
            .current_dir(context)
            .spawn()
    } else {
        Command::new(
            system
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe"),
        )
        .args([
            "-NoLogo",
            "-NoExit",
            "-Command",
            "Set-Location -LiteralPath $env:QINGYU_TERMINAL_CWD",
        ])
        .env("QINGYU_TERMINAL_CWD", context)
        .current_dir(context)
        .spawn()
    };
    process.map(|_| ()).map_err(|error| {
        crate::i18n::fmt!(
            "无法打开终端：{error}",
            "Could not open the terminal: {error}"; error
        )
    })
}

/// Validate *before* absolute(), stat, or opening an identity handle. The
/// ordinary Win32 parser can silently retarget "name." or "name " to "name".
/// Check parent segments too, including paths received from the command line.
pub(crate) fn ensure_literal_path(path: &Path) -> Result<(), String> {
    for component in path.components() {
        if let std::path::Component::Normal(name) = component
            && matches!(name.as_encoded_bytes().last(), Some(b'.' | b' '))
        {
            return Err(crate::i18n::fmt!(
                "「{}」末尾有空格或句点，无法安全区分同名项目。操作已停止。",
                "“{}” ends in a space or period. Stopped to avoid using another item.",
                name.to_string_lossy()
            ));
        }
    }
    Ok(())
}

fn absolute(value: &str) -> Result<&Path, String> {
    let path = Path::new(value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(t(
            "请选择有效的绝对文件路径。",
            "Choose a valid absolute file path.",
        )
        .to_owned());
    }
    ensure_literal_path(path)?;
    Ok(path)
}

pub(crate) fn child_path(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let units = name.encode_utf16().count();
    if units > 255 {
        return Err(
            crate::i18n::fmt!("名称过长（{units}/255 个 UTF-16 单元）","Name too long ({units}/255 UTF-16 units)";units),
        );
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| suffix.chars().count() == 1 && "123456789¹²³".contains(suffix));
    if name.trim().is_empty()
        || name.ends_with(['.', ' '])
        || device
        || name
            .chars()
            .any(|c| c < '\u{20}' || "<>:\"/\\|?*".contains(c))
    {
        return Err(t(
            "请输入有效的 Windows 文件名。",
            "Enter a valid Windows file name.",
        )
        .to_owned());
    }
    Ok(parent.join(name))
}

pub fn rename(path: &str, name: &str) -> Result<String, String> {
    rename_checked(path, name, None)
}

#[derive(PartialEq, Eq)]
pub(crate) struct RenameStamp {
    identity: Option<identity::Identity>,
    created: u64,
    kind: fs::FileType,
}

impl RenameStamp {
    fn read(file: &fs::File) -> Result<Self, String> {
        let meta = file.metadata().map_err(|err| err.to_string())?;
        Ok(Self {
            identity: identity::identify(file),
            created: meta.creation_time(),
            kind: meta.file_type(),
        })
    }

    pub(crate) fn capture(path: &str) -> Result<Self, String> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let file = identity::open(
            absolute(path)?,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .map_err(|err| err.to_string())?;
        Self::read(&file)
    }
}

pub(crate) fn rename_checked(
    path: &str,
    name: &str,
    expected: Option<&RenameStamp>,
) -> Result<String, String> {
    let source = absolute(path)?;
    history::track("rename", path, name, 1, |entry| {
        rename_item(source, name, expected, entry)
    })
}

fn rename_item(
    source: &Path,
    name: &str,
    expected: Option<&RenameStamp>,
    entry: &mut history::Entry,
) -> Result<String, String> {
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
    let parent = source.parent().ok_or_else(|| {
        t(
            "驱动器根目录不能在这里重命名。",
            "You cannot rename a drive root here.",
        )
        .to_owned()
    })?;
    let target = child_path(parent, name)?;
    entry.target = target.to_string_lossy().into_owned();
    if source.as_os_str() == target.as_os_str() {
        entry.noop = true;
        return Ok(entry.target.clone());
    }
    let fail = |error| name_error(t("重命名", "rename this item"), error);
    // Keep the same file open from identity verification through publication.
    // Resolve only the parent so a link itself, never its target, is renamed.
    let destination = fs::canonicalize(parent).map_err(fail)?.join(name);
    let file = identity::open(source, DELETE, FILE_SHARE_READ | FILE_SHARE_WRITE).map_err(fail)?;
    if let Some(before) = expected
        && RenameStamp::read(&file)? != *before
    {
        return Err(t(
            "此路径的项目已变化或无法核实，请重新选择。",
            "The item changed or could not be verified. Select it again.",
        )
        .to_owned());
    }
    entry.prepare(source, &target);
    move_handle_no_replace(&file, &destination).map_err(fail)?;
    entry.completed = 1;
    Ok(entry.target.clone())
}

pub(crate) fn move_handle_no_replace(file: &fs::File, destination: &Path) -> io::Result<()> {
    rename_handle(file, destination, None)
}

// Only a verified desktop replacement may use the replace flags. All other
// operations, including publishing recovery data, still refuse collisions.
fn rename_handle(
    file: &fs::File,
    destination: &Path,
    approved: Option<&desktop_conflict::Pinned>,
) -> io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::io::AsRawHandle,
    };
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_RENAME_INFO, FileRenameInfo, FileRenameInfoEx, SetFileInformationByHandle,
        },
    };

    let name = wide(destination);
    let name_offset = offset_of!(FILE_RENAME_INFO, FileName);
    let record_size =
        (name_offset + name.len() * size_of::<u16>()).max(size_of::<FILE_RENAME_INFO>());
    let size = u32::try_from(record_size)
        .map_err(|_| io::Error::other(t("目标路径过长。", "The destination path is too long.")))?;
    let mut buffer = vec![0usize; record_size.div_ceil(size_of::<usize>())];
    let record = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // A zeroed header leaves ReplaceIfExists false and RootDirectory null.
    // The allocated record includes the full filename and a terminating NUL.
    unsafe {
        (*record).FileNameLength = (name.len() - 1) as u32 * size_of::<u16>() as u32;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            record.cast::<u8>().add(name_offset).cast::<u16>(),
            name.len(),
        );
        let class = if let Some(old) = approved {
            old.validate(destination)?;
            // FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS:
            // one atomic rename with the checked destination handle open.
            // Never ignore the read-only attribute or fall back to deletion.
            (*record).Anonymous.Flags = 0x01 | 0x02;
            FileRenameInfoEx
        } else {
            FileRenameInfo
        };
        SetFileInformationByHandle(HANDLE(file.as_raw_handle()), class, record.cast(), size)
    }
    .map_err(win32_io_error)
}

fn win32_io_error(error: windows::core::Error) -> io::Error {
    let hresult = error.code().0 as u32;
    if hresult & 0xffff_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((hresult & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}

fn name_error(operation: &str, error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => t(
            "此文件夹中已有同名项目，请换一个名称。",
            "An item with this name already exists in this folder. Choose a different name.",
        )
        .into(),
        io::ErrorKind::PermissionDenied => crate::i18n::fmt!(
            "没有权限在此处{operation}，请检查文件夹权限。",
            "You do not have permission to {operation} here. Check the folder permissions."; operation
        ),
        _ if error.raw_os_error() == Some(32) => t(
            "项目正在使用中，请先关闭占用它的程序。",
            "This item is in use. Close the app that is using it first.",
        )
        .into(),
        _ => {
            crate::i18n::fmt!("无法{operation}：{error}", "Could not {operation}: {error}"; operation, error)
        }
    }
}

pub fn new_folder(parent: &str, name: &str) -> Result<String, String> {
    let target = child_path(absolute(parent)?, name)?;
    fs::create_dir(&target)
        .map_err(|error| name_error(t("创建文件夹", "create a folder"), error))?;
    Ok(target.to_string_lossy().into_owned())
}

pub(crate) fn ambiguous_selection() -> String {
    t(
        "所选路径仅大小写不同，无法确认是同一项。请分开操作。",
        "The selected paths differ only in case and cannot be verified as one item. Process them separately.",
    ).into()
}

fn selection(paths: &[String]) -> Result<Vec<&Path>, String> {
    selection_roots(paths, |path| {
        // A dangling link can itself be a transfer source.
        fs::symlink_metadata(path).map(|_| ()).map_err(|error| {
            crate::i18n::fmt!(
                "所选项目已变化或无法访问：{error}",
                "A selected item changed or is inaccessible: {error}"; error
            )
        })
    })
    .map(|entries| entries.into_iter().map(|(path, _)| path).collect())
}

// Keep each original index for recycle retry tokens, even after deduplication.
// A folded key alone must never decide which source (or subtree) is discarded.
fn selection_roots(
    paths: &[String],
    validate: impl Fn(&Path) -> Result<(), String>,
) -> Result<Vec<(&Path, usize)>, String> {
    let mut rows = Vec::new();
    let mut seen = std::collections::HashMap::<String, &Path>::new();
    let same_item = |a: &Path, b: &Path| {
        a == b || identity::inspect(a).is_some_and(|id| identity::inspect(b) == Some(id))
    };
    for (index, value) in paths.iter().enumerate() {
        let path = absolute(value)?;
        if path.parent().is_none() {
            return Err(t(
                "驱动器根目录不能作为批量文件操作的项目。",
                "Drive roots cannot be included in batch operations.",
            )
            .to_owned());
        }
        let key = path_key(path);
        if let Some(known) = seen.get(&key) {
            if !same_item(path, known) {
                return Err(ambiguous_selection());
            }
        } else {
            validate(path)?;
            seen.insert(key, path);
            rows.push((path, index));
        }
    }
    if rows.is_empty() {
        return Err(t("请先选择项目。", "Select an item first.").to_owned());
    }
    // Selecting a directory and a descendant schedules that tree just once.
    let mut roots = Vec::with_capacity(rows.len());
    'items: for (path, index) in rows {
        for ancestor in path.ancestors().skip(1) {
            if let Some(known) = seen.get(&path_key(ancestor)) {
                if !same_item(ancestor, known) {
                    return Err(ambiguous_selection());
                }
                continue 'items;
            }
        }
        roots.push((path, index));
    }
    Ok(roots)
}

pub(crate) fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

pub fn transfer(
    paths: &[String],
    destination: &str,
    move_files: bool,
) -> Result<Vec<String>, String> {
    let kind = if move_files { "move" } else { "copy" };
    history::track(
        kind,
        paths.first().map_or("", String::as_str),
        destination,
        paths.len(),
        |entry| transfer_items(paths, destination, move_files, entry),
    )
}

fn transfer_items(
    paths: &[String],
    destination: &str,
    move_files: bool,
    entry: &mut history::Entry,
) -> Result<Vec<String>, String> {
    let destination = absolute(destination)?;
    let destination_real = fs::canonicalize(destination).map_err(|error| {
        crate::i18n::fmt!(
            "找不到目标文件夹：{error}",
            "Could not find the destination folder: {error}"; error
        )
    })?;
    if !destination_real.is_dir() {
        return Err(t(
            "目标位置必须是文件夹。",
            "The destination must be a folder.",
        )
        .to_owned());
    }
    let mut paths = selection(paths)?;
    let control = transfer_control::current();
    let mut regular_copy = !move_files;
    for source in &paths {
        if let Some(control) = &control
            && let Err(e) = control.check()
        {
            entry.cancelled = true;
            return Err(e);
        }
        let source_type = fs::symlink_metadata(source)
            .map_err(|error| error.to_string())?
            .file_attributes();
        regular_copy &= copying::regular(source_type);
        if source_type & ATTR_DIRECTORY != 0 {
            let original = fs::canonicalize(source).ok();
            if [Some(source.to_path_buf()), original]
                .iter()
                .flatten()
                .any(|original| {
                    [destination, destination_real.as_path()]
                        .iter()
                        .any(|target| {
                            target
                                .ancestors()
                                .any(|ancestor| path_key(ancestor) == path_key(original))
                        })
                })
            {
                return Err(t(
                    "无法把文件夹放到它自己或子目录里。",
                    "You cannot place a folder inside itself or one of its subfolders.",
                )
                .to_owned());
            }
        }
    }
    if move_files {
        let dest_key = path_key(&destination_real);
        paths.retain(|path| {
            path.parent()
                .and_then(|parent| fs::canonicalize(parent).ok())
                .is_none_or(|parent| path_key(&parent) != dest_key)
        });
        if paths.is_empty() {
            entry.noop = true;
            return Ok(Vec::new());
        }
    }
    let replacements = if let Some(control) = &control {
        match control.plan(&mut paths, destination, move_files) {
            Ok(items) => items,
            Err(e) => {
                entry.cancelled = control.is_cancelled();
                return Err(e);
            }
        }
    } else {
        Vec::new()
    };
    if paths.is_empty() && replacements.is_empty() {
        entry.noop = true;
        return Ok(Vec::new());
    }
    let total = paths.len() + replacements.len();
    let result = transfer_new_items(
        &paths,
        destination,
        move_files,
        regular_copy,
        entry,
        control.as_ref(),
    );
    if replacements.is_empty() {
        return result;
    }
    entry.batch_with_replacement(total, destination);
    let mut outputs = result?;
    for replacement in replacements {
        let target = replacement.apply()?;
        if total == 1 {
            entry.target.clone_from(&target);
        }
        entry.completed += 1;
        outputs.push(target);
    }
    Ok(outputs)
}

fn transfer_new_items(
    paths: &[&Path],
    destination: &Path,
    move_files: bool,
    regular_copy: bool,
    entry: &mut history::Entry,
    control: Option<&TransferControl>,
) -> Result<Vec<String>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if move_files
        && let Some(control) = control
        && let Some(result) = control.local_move(paths, destination, entry)
    {
        entry.cancelled = result.is_err() && control.is_cancelled();
        return result;
    }
    if regular_copy && let Some(outcome) = copying::run(paths, destination, entry) {
        return outcome;
    }
    if let [source] = paths
        && move_files
        && let Some(leaf) = source.file_name()
    {
        entry.prepare(source, &destination.join(leaf));
    }
    if let Some(control) = control {
        let result = control.shell(paths, destination, move_files, entry);
        entry.cancelled |= result.is_err() && control.is_cancelled();
        return result;
    }
    shell_operation(paths, Some(destination), move_files, entry, None)
}

pub fn recycle(paths: &[String], retry: Option<&[String]>) -> Result<serde_json::Value, String> {
    recycling::run(paths, retry)
}

pub fn copy_text(text: &str) -> Result<(), String> {
    copy_text_if(text, || true)
}

pub(crate) fn copy_text_if(text: &str, valid: impl Fn() -> bool) -> Result<(), String> {
    if text.contains('\0') {
        return Err(t(
            "剪贴板文本含有无效字符。",
            "Clipboard text contains invalid characters.",
        )
        .to_owned());
    }
    let bytes: Vec<u8> = wide(text).into_iter().flat_map(u16::to_le_bytes).collect();
    Clipboard::write_if(&[(13, bytes)], valid)
}

pub(crate) fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub(crate) fn copy_picture(
    png: Vec<u8>,
    dib: Vec<u8>,
    sequence: u32,
    stop: &dyn Fn() -> bool,
) -> Result<(), String> {
    const CF_DIBV5: u32 = 17;
    let format = unsafe { RegisterClipboardFormatW(wide("PNG").as_ptr()) };
    if format == 0 {
        return Err(crate::i18n::fmt!(
            "无法写入剪贴板：{}",
            "Could not write to the clipboard: {}",
            io::Error::last_os_error()
        ));
    }
    // Never let an earlier decode replace a newer copy from another window.
    Clipboard::write_if(&[(format, png), (CF_DIBV5, dib)], || {
        !stop() && sequence != 0 && clipboard_sequence() == sequence
    })
}

fn drop_files<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<u8> {
    let mut drop_data = vec![0u8; 20];
    drop_data[0] = 20; // DROPFILES.pFiles
    drop_data[16] = 1; // DROPFILES.fWide
    for path in paths {
        drop_data.extend(
            wide(path.as_os_str())
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
    }
    drop_data.extend([0, 0]);
    drop_data
}

pub fn copy_file_paths(paths: &[String], cut: bool) -> Result<(), String> {
    let drop_data = drop_files(selection(paths)?);
    let preferred = wide("Preferred DropEffect");
    let format = unsafe { RegisterClipboardFormatW(preferred.as_ptr()) };
    if format == 0 {
        return Err(crate::i18n::fmt!(
            "无法写入文件剪贴板：{}",
            "Could not copy files to the clipboard: {}",
            io::Error::last_os_error()
        ));
    }
    Clipboard::write(&[
        (15, drop_data),
        (format, (if cut { 2u32 } else { 1 }).to_le_bytes().to_vec()),
    ])
}

pub fn paste(destination: &str) -> Result<Vec<String>, String> {
    history::track("paste", "", destination, 0, |entry| {
        let (paths, cut, sequence) = Clipboard::read_files()?;
        paste_files(destination, &paths, cut, sequence, entry)
    })
}

// Share the exact immutable selection with the checks and operation. Do not
// keep the system clipboard open while a transfer waits or is paused.
pub(crate) struct Paste {
    pub(crate) paths: std::sync::Arc<[String]>,
    pub(crate) cut: bool,
    sequence: u32,
}
pub(crate) fn paste_snapshot() -> Result<Paste, String> {
    let (paths, cut, sequence) = Clipboard::read_files()?;
    Ok(Paste {
        paths: paths.into(),
        cut,
        sequence,
    })
}
impl Paste {
    pub(crate) fn apply(self, destination: &str) -> Result<Vec<String>, String> {
        history::track("paste", "", destination, self.paths.len(), |entry| {
            paste_files(destination, &self.paths, self.cut, self.sequence, entry)
        })
    }
}

fn paste_files(
    destination: &str,
    paths: &[String],
    cut: bool,
    sequence: u32,
    entry: &mut history::Entry,
) -> Result<Vec<String>, String> {
    entry.source = paths.first().cloned().unwrap_or_default();
    entry.count = paths.len();
    let targets = transfer_items(paths, destination, cut, entry)?;
    if cut && !targets.is_empty() && !transfer_control::current().is_some_and(|c| c.has_skipped()) {
        // Do not clear newly copied data while a shell operation was in flight.
        if let Ok(guard) = Clipboard::open() {
            if unsafe { GetClipboardSequenceNumber() } == sequence {
                unsafe { EmptyClipboard() };
            }
            drop(guard);
        }
    }
    Ok(targets)
}

type Ptr = *mut c_void;

struct Clipboard(Ptr);

impl Clipboard {
    fn open() -> Result<Self, String> {
        let class = wide("STATIC");
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                -3isize as Ptr,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if window.is_null() {
            return Err(crate::i18n::fmt!(
                "无法创建剪贴板窗口：{}",
                "Could not create the clipboard window: {}",
                io::Error::last_os_error()
            ));
        }
        for _ in 0..8 {
            if unsafe { OpenClipboard(window) } != 0 {
                return Ok(Self(window));
            }
            thread::sleep(Duration::from_millis(20));
        }
        let error = io::Error::last_os_error();
        unsafe { DestroyWindow(window) };
        Err(crate::i18n::fmt!(
            "剪贴板当前被占用：{error}",
            "The clipboard is in use: {error}"; error
        ))
    }

    fn write(formats: &[(u32, Vec<u8>)]) -> Result<(), String> {
        Self::write_if(formats, || true)
    }

    fn write_if(formats: &[(u32, Vec<u8>)], valid: impl Fn() -> bool) -> Result<(), String> {
        let blocks = formats
            .iter()
            .map(|(_, bytes)| GlobalBlock::new(bytes))
            .collect::<Result<Vec<_>, _>>()?;
        let _clipboard = Self::open()?;
        if !valid() {
            return Err(t(
                "剪贴板内容已变化，请重新复制。",
                "The clipboard changed. Copy again.",
            )
            .into());
        }
        if unsafe { EmptyClipboard() } == 0 {
            return Err(crate::i18n::fmt!(
                "无法更新剪贴板：{}",
                "Could not update the clipboard: {}",
                io::Error::last_os_error()
            ));
        }
        for ((format, _), block) in formats.iter().zip(blocks) {
            if unsafe { SetClipboardData(*format, block.0) }.is_null() {
                return Err(crate::i18n::fmt!(
                    "无法写入剪贴板：{}",
                    "Could not write to the clipboard: {}",
                    io::Error::last_os_error()
                ));
            }
            std::mem::forget(block); // Windows owns a successfully transferred memory block.
        }
        Ok(())
    }

    fn read_files() -> Result<(Vec<String>, bool, u32), String> {
        let _clipboard = Self::open()?;
        let drop = unsafe { GetClipboardData(15) };
        if drop.is_null() {
            return Err(t("剪贴板里没有文件。", "There are no files on the clipboard.").to_owned());
        }
        let count = unsafe { DragQueryFileW(drop, u32::MAX, ptr::null_mut(), 0) };
        if count == 0 || count > 100_000 {
            return Err(t(
                "剪贴板文件列表为空或过大。",
                "The clipboard file list is empty or too large.",
            )
            .to_owned());
        }
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            let length = unsafe { DragQueryFileW(drop, index, ptr::null_mut(), 0) };
            if length == 0 || length > 32_767 {
                return Err(t(
                    "剪贴板中存在无效路径。",
                    "The clipboard contains an invalid path.",
                )
                .to_owned());
            }
            let mut name = vec![0u16; length as usize + 1];
            if unsafe { DragQueryFileW(drop, index, name.as_mut_ptr(), length + 1) } != length {
                return Err(t(
                    "剪贴板中的路径已变化。",
                    "A path on the clipboard has changed.",
                )
                .to_owned());
            }
            paths.push(String::from_utf16(&name[..length as usize]).map_err(|_| {
                t(
                    "剪贴板中存在无法读取的文件名。",
                    "The clipboard contains an unreadable file name.",
                )
            })?);
        }
        let name = wide("Preferred DropEffect");
        let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
        let block = if format == 0 {
            ptr::null_mut()
        } else {
            unsafe { GetClipboardData(format) }
        };
        let mut cut = false;
        if !block.is_null() && unsafe { GlobalSize(block) } >= 4 {
            let bits = unsafe { GlobalLock(block) };
            if !bits.is_null() {
                cut = unsafe { ptr::read_unaligned(bits.cast::<u32>()) } & 2 != 0;
                unsafe { GlobalUnlock(block) };
            }
        }
        Ok((paths, cut, unsafe { GetClipboardSequenceNumber() }))
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
            DestroyWindow(self.0);
        }
    }
}

struct GlobalBlock(Ptr);

impl GlobalBlock {
    fn new(bytes: &[u8]) -> Result<Self, String> {
        let block = Self(unsafe { GlobalAlloc(2, bytes.len()) });
        if block.0.is_null() {
            return Err(t(
                "无法为剪贴板分配内存。",
                "Could not allocate memory for the clipboard.",
            )
            .to_owned());
        }
        let address = unsafe { GlobalLock(block.0) };
        if address.is_null() {
            return Err(t("无法访问剪贴板内存。", "Could not access clipboard memory.").to_owned());
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), address.cast::<u8>(), bytes.len());
            GlobalUnlock(block.0);
        }
        Ok(block)
    }
}

impl Drop for GlobalBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GlobalFree(self.0) };
        }
    }
}

#[derive(PartialEq, Eq)]
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
    Guid(a, b, c, d)
}
const FILE_OPERATION_CLASS: Guid = guid(
    0x3ad05575,
    0x8857,
    0x4850,
    [0x92, 0x77, 0x11, 0xb8, 0x5b, 0xdb, 0x8e, 0x09],
);
const FILE_OPERATION_ID: Guid = guid(
    0x947aab5f,
    0x0a5c,
    0x4c13,
    [0xb4, 0xd6, 0x4b, 0xf7, 0x83, 0x6f, 0xc9, 0xf8],
);
const SHELL_ITEM_ID: Guid = guid(
    0x43826d1e,
    0xe718,
    0x42ee,
    [0xbc, 0x55, 0xa1, 0xe2, 0x61, 0xc3, 0x7b, 0xfe],
);
const SINK_ID: Guid = guid(
    0x04b0f1a7,
    0x9490,
    0x44bc,
    [0x96, 0xe1, 0x42, 0x96, 0xa3, 0x12, 0x52, 0xe2],
);
const UNKNOWN_ID: Guid = guid(0x00000000, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self, String> {
        check(unsafe { CoInitializeEx(ptr::null_mut(), 2) })?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct ComPtr(Ptr);
impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let table = unsafe { *self.0.cast::<*const Unknown>() };
            unsafe { ((*table).release)(self.0) };
        }
    }
}

#[repr(C)]
struct Unknown {
    query: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> i32,
    add_ref: unsafe extern "system" fn(Ptr) -> u32,
    release: unsafe extern "system" fn(Ptr) -> u32,
}

#[repr(C)]
struct Operation {
    unknown: Unknown,
    advise: unsafe extern "system" fn(Ptr, Ptr, *mut u32) -> i32,
    unadvise: unsafe extern "system" fn(Ptr, u32) -> i32,
    flags: unsafe extern "system" fn(Ptr, u32) -> i32,
    before_move: [usize; 8],
    move_item: unsafe extern "system" fn(Ptr, Ptr, Ptr, *const u16, Ptr) -> i32,
    move_items: usize,
    copy_item: unsafe extern "system" fn(Ptr, Ptr, Ptr, *const u16, Ptr) -> i32,
    copy_items: usize,
    delete_item: unsafe extern "system" fn(Ptr, Ptr, Ptr) -> i32,
    delete_items: usize,
    new_item: usize,
    perform: unsafe extern "system" fn(Ptr) -> i32,
    aborted: unsafe extern "system" fn(Ptr, *mut i32) -> i32,
}

#[repr(C)]
struct ShellItem {
    unknown: Unknown,
    bind_to_handler: usize,
    get_parent: usize,
    display_name: unsafe extern "system" fn(Ptr, u32, *mut *mut u16) -> i32,
}

fn shell_item(path: &Path) -> Result<ComPtr, String> {
    let native = wide(path.as_os_str());
    let mut out = ptr::null_mut();
    check(unsafe {
        SHCreateItemFromParsingName(native.as_ptr(), ptr::null_mut(), &SHELL_ITEM_ID, &mut out)
    })?;
    if out.is_null() {
        Err(t(
            "Windows 无法识别所选项目。",
            "Windows could not identify the selected item.",
        )
        .to_owned())
    } else {
        Ok(ComPtr(out))
    }
}

fn shell_operation(
    paths: &[&Path],
    destination: Option<&Path>,
    move_files: bool,
    entry: &mut history::Entry,
    recycle: Option<&recycling::Progress>,
) -> Result<Vec<String>, String> {
    entry.count = paths.len();
    if let Some(source) = paths.first() {
        entry.source = source.to_string_lossy().into_owned();
    }
    // File operations use a worker STA, independent of the main UI dispatcher.
    let _com = Apartment::enter()?;
    let mut raw = ptr::null_mut();
    check(unsafe {
        CoCreateInstance(
            &FILE_OPERATION_CLASS,
            ptr::null_mut(),
            1,
            &FILE_OPERATION_ID,
            &mut raw,
        )
    })?;
    if raw.is_null() {
        return Err(t(
            "Windows 文件操作组件不可用。",
            "Windows file operations are unavailable.",
        )
        .to_owned());
    }
    let _operation = ComPtr(raw);
    let operation = unsafe { &**raw.cast::<*const Operation>() };
    let recycle_only = destination.is_none();
    debug_assert_eq!(recycle_only, recycle.is_some());
    let mut flags = 0x2000
        | 0x20000000
        | if recycle_only {
            0x00080000 | 0x0010 | 0x4000 | 0x0400 | 0x00100000
        } else {
            0x0008 | 0x00200000
        };
    if recycle.is_some_and(|r| !r.system_dialog) {
        // Hide only the redundant progress window. Keep the existing recycle
        // contract, including FOF_WANTNUKEWARNING and the PreDelete veto.
        flags |= windows_sys::Win32::UI::Shell::FOF_SILENT;
    }
    check(unsafe { (operation.flags)(raw, flags) })?;
    let folder = destination.map(shell_item).transpose()?;
    let checkpoint = |entry: &mut history::Entry| {
        if recycle.is_some_and(recycling::Progress::stopping) {
            entry.cancelled = true;
            return check(0x800704c7_u32 as i32);
        }
        Ok(())
    };
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        checkpoint(entry)?;
        items.push(shell_item(path)?);
    }
    let sink = SinkRef(Box::into_raw(Box::new(Sink {
        table: &SINK_TABLE,
        refs: AtomicU32::new(1),
        recycle_only,
        refused: AtomicBool::new(false),
        first_error: AtomicI32::new(0),
        targets: Mutex::new(Vec::new()),
        // Recycling owns its pending roots and sizes in one shared table.
        pending: Mutex::new(if recycle_only {
            HashSet::new()
        } else {
            paths.iter().map(|p| path_key(p)).collect()
        }),
        recycle: recycle.cloned(),
        transfer: if recycle_only {
            None
        } else {
            transfer_control::current()
        },
        deleting: Mutex::new(std::collections::HashMap::new()),
    })));
    let mut cookie = 0;
    check(unsafe { (operation.advise)(raw, sink.0.cast(), &mut cookie) })?;
    let result = (|| {
        for item in &items {
            checkpoint(entry)?;
            let status = unsafe {
                match &folder {
                    None => (operation.delete_item)(raw, item.0, ptr::null_mut()),
                    Some(folder) if move_files => {
                        (operation.move_item)(raw, item.0, folder.0, ptr::null(), ptr::null_mut())
                    }
                    Some(folder) => {
                        (operation.copy_item)(raw, item.0, folder.0, ptr::null(), ptr::null_mut())
                    }
                }
            };
            check(status)?;
        }
        checkpoint(entry)?;
        let status = unsafe { (operation.perform)(raw) };
        if status == 1
            && let Some(batch) = recycle
        {
            batch.rejected(None);
        }
        let result = unsafe { &*sink.0 };
        if result.refused.load(AtomicOrdering::Relaxed) {
            return Err(t(
                "此位置或项目无法使用回收站，已停止操作。",
                "This item or location cannot use the Recycle Bin. The operation was stopped.",
            )
            .to_owned());
        }
        let error = result.first_error.load(AtomicOrdering::Relaxed);
        let code = if error < 0 { error } else { status };
        entry.cancelled = matches!(code as u32, 0x800704c7 | 0x80270000 | 0x80004004);
        check(code)?;
        let mut aborted = 0;
        check(unsafe { (operation.aborted)(raw, &mut aborted) })?;
        if aborted != 0 {
            entry.cancelled = true;
            return Err(t(
                "操作已取消或未全部完成。",
                "The operation was cancelled or only partially completed.",
            )
            .to_owned());
        }
        let paths = result.targets.lock().map_err(|_| {
            t(
                "文件操作结果不可用。",
                "The result of the file operation is unavailable.",
            )
        })?;
        Ok(paths.clone())
    })();
    unsafe { (operation.unadvise)(raw, cookie) };
    // Keep top-level progress even if PerformOperations returned an error.
    let report = unsafe { &*sink.0 };
    if let Some(batch) = recycle {
        entry.completed = batch.snapshot().completed;
    } else if let Ok(pending) = report.pending.lock() {
        entry.completed = paths.len().saturating_sub(pending.len());
    }
    if let Some(destination) = destination
        && let Ok(targets) = report.targets.lock()
    {
        let folder = path_key(destination);
        let mut roots = targets.iter().filter(|p| {
            Path::new(p)
                .parent()
                .is_some_and(|parent| path_key(parent) == folder)
        });
        if entry.count == 1
            && let Some(path) = roots.next()
        {
            entry.target.clone_from(path);
            entry.completed = 1;
        }
    }
    if !recycle_only && result.is_ok() && entry.completed < entry.count {
        entry.cancelled = true;
        // Never clear a cut clipboard after a partial Shell result.
        return Err(t(
            "操作已取消或未全部完成。",
            "The operation was cancelled or only partially completed.",
        )
        .into());
    }
    result
}

#[repr(C)]
struct Sink {
    table: *const SinkTable,
    refs: AtomicU32,
    recycle_only: bool,
    refused: AtomicBool,
    first_error: AtomicI32,
    targets: Mutex<Vec<String>>,
    pending: Mutex<HashSet<String>>,
    recycle: Option<recycling::Progress>,
    transfer: Option<TransferControl>,
    deleting: Mutex<std::collections::HashMap<usize, PathBuf>>,
}

struct SinkRef(*mut Sink);
impl Drop for SinkRef {
    fn drop(&mut self) {
        unsafe { sink_release(self.0.cast()) };
    }
}

#[repr(C)]
struct SinkTable {
    unknown: Unknown,
    start: unsafe extern "system" fn(Ptr) -> i32,
    finish: unsafe extern "system" fn(Ptr, i32) -> i32,
    pre_rename: unsafe extern "system" fn(Ptr, u32, Ptr, *const u16) -> i32,
    post_rename: unsafe extern "system" fn(Ptr, u32, Ptr, *const u16, i32, Ptr) -> i32,
    pre_move: unsafe extern "system" fn(Ptr, u32, Ptr, Ptr, *const u16) -> i32,
    post_move: unsafe extern "system" fn(Ptr, u32, Ptr, Ptr, *const u16, i32, Ptr) -> i32,
    pre_copy: unsafe extern "system" fn(Ptr, u32, Ptr, Ptr, *const u16) -> i32,
    post_copy: unsafe extern "system" fn(Ptr, u32, Ptr, Ptr, *const u16, i32, Ptr) -> i32,
    pre_delete: unsafe extern "system" fn(Ptr, u32, Ptr) -> i32,
    post_delete: unsafe extern "system" fn(Ptr, u32, Ptr, i32, Ptr) -> i32,
    pre_new: unsafe extern "system" fn(Ptr, u32, Ptr, *const u16) -> i32,
    post_new:
        unsafe extern "system" fn(Ptr, u32, Ptr, *const u16, *const u16, u32, i32, Ptr) -> i32,
    progress: unsafe extern "system" fn(Ptr, u32, u32) -> i32,
    reset: unsafe extern "system" fn(Ptr) -> i32,
    pause: unsafe extern "system" fn(Ptr) -> i32,
    resume: unsafe extern "system" fn(Ptr) -> i32,
}

static SINK_TABLE: SinkTable = SinkTable {
    unknown: Unknown {
        query: sink_query,
        add_ref: sink_add_ref,
        release: sink_release,
    },
    start: sink_ignore,
    finish: sink_finish,
    pre_rename: sink_pre_named,
    post_rename: sink_post_rename,
    pre_move: sink_pre_transfer,
    post_move: sink_post_transfer,
    pre_copy: sink_pre_transfer,
    post_copy: sink_post_transfer,
    pre_delete: sink_pre_delete,
    post_delete: sink_post_delete,
    pre_new: sink_pre_named,
    post_new: sink_post_new,
    progress: sink_progress,
    reset: sink_ignore,
    pause: sink_ignore,
    resume: sink_ignore,
};

unsafe extern "system" fn sink_query(this: Ptr, id: *const Guid, out: *mut Ptr) -> i32 {
    if id.is_null() || out.is_null() {
        return 0x80004003_u32 as i32;
    }
    unsafe { *out = ptr::null_mut() };
    if unsafe { *id != UNKNOWN_ID && *id != SINK_ID } {
        return 0x80004002_u32 as i32;
    }
    unsafe {
        *out = this;
        sink_add_ref(this);
    }
    0
}
unsafe extern "system" fn sink_add_ref(this: Ptr) -> u32 {
    unsafe { &*this.cast::<Sink>() }
        .refs
        .fetch_add(1, AtomicOrdering::Relaxed)
        + 1
}
unsafe extern "system" fn sink_release(this: Ptr) -> u32 {
    let old = unsafe { &*this.cast::<Sink>() }
        .refs
        .fetch_sub(1, AtomicOrdering::AcqRel);
    if old == 1 {
        unsafe { drop(Box::from_raw(this.cast::<Sink>())) };
    }
    old.saturating_sub(1)
}
unsafe fn shell_path(item: Ptr) -> Option<String> {
    if item.is_null() {
        return None;
    }
    let vtable = unsafe { &**item.cast::<*const ShellItem>() };
    let mut name = ptr::null_mut();
    if unsafe { (vtable.display_name)(item, 0x80058000, &mut name) } < 0 || name.is_null() {
        return None;
    }
    let path = unsafe { read_os_string(name) }.into_string().ok();
    unsafe { CoTaskMemFree(name.cast()) };
    path
}

unsafe fn completed(this: Ptr, source: Ptr) {
    let sink = unsafe { &*this.cast::<Sink>() };
    // Shell callbacks can include descendants. Only requested roots count.
    if let Some(path) = unsafe { shell_path(source) }
        && let Ok(mut pending) = sink.pending.lock()
    {
        pending.remove(&path_key(Path::new(&path)));
    }
}

unsafe fn observe(this: Ptr, status: i32, created: Ptr) -> i32 {
    let sink = unsafe { &*this.cast::<Sink>() };
    if status < 0 {
        let _ = sink.first_error.compare_exchange(
            0,
            status,
            AtomicOrdering::Relaxed,
            AtomicOrdering::Relaxed,
        );
    } else if !sink.recycle_only
        && let Some(path) = unsafe { shell_path(created) }
        && let Ok(mut targets) = sink.targets.lock()
    {
        targets.push(path);
    }
    0
}
unsafe extern "system" fn sink_pre_delete(this: Ptr, flags: u32, source: Ptr) -> i32 {
    let sink = unsafe { &*this.cast::<Sink>() };
    // TSF_DELETE_RECYCLE_IF_POSSIBLE must be set on every shell deletion.
    if sink.recycle_only && flags & 0x80 == 0 {
        sink.refused.store(true, AtomicOrdering::Relaxed);
        return 0x80004004_u32 as i32;
    }
    // After recycling, GetDisplayName can fail or identify the $Recycle.Bin
    // destination. Remember the source while it still exists.
    if let Some(batch) = &sink.recycle {
        let name = unsafe { shell_path(source) }.map(PathBuf::from);
        if !batch.retry_matches(name.as_deref()) {
            batch.rejected(name.as_deref());
            // E_CHANGED_STATE. Record the veto even if the provider translates
            // a callback failure into a generic abort when Perform returns.
            let error = 0x8000000c_u32 as i32;
            unsafe { observe(this, error, ptr::null_mut()) };
            return error;
        }
        if !batch.starting(name.as_deref()) {
            let stopped = 0x800704c7_u32 as i32;
            unsafe { observe(this, stopped, ptr::null_mut()) };
            return stopped;
        }
        if let Some(name) = name
            && let Ok(mut deleting) = sink.deleting.lock()
        {
            deleting.insert(source as usize, name);
        }
    }
    0
}
unsafe extern "system" fn sink_ignore(_: Ptr) -> i32 {
    0
}
unsafe extern "system" fn sink_progress(this: Ptr, total: u32, done: u32) -> i32 {
    let sink = unsafe { &*this.cast::<Sink>() };
    if let Some(batch) = &sink.recycle {
        batch.units(total, done);
    }
    0
}
unsafe extern "system" fn sink_pre_named(_: Ptr, _: u32, _: Ptr, _: *const u16) -> i32 {
    0
}
unsafe extern "system" fn sink_pre_transfer(
    this: Ptr,
    _: u32,
    source: Ptr,
    _: Ptr,
    _: *const u16,
) -> i32 {
    let sink = unsafe { &*this.cast::<Sink>() };
    if let Some(control) = &sink.transfer
        && let Some(path) = unsafe { shell_path(source) }
        && let Ok(pending) = sink.pending.lock()
        && pending.contains(&path_key(Path::new(&path)))
    {
        control.shell_progress(Path::new(&path), pending.len());
    }
    0
}
unsafe extern "system" fn sink_finish(this: Ptr, status: i32) -> i32 {
    let sink = unsafe { &*this.cast::<Sink>() };
    if status == 1
        && let Some(batch) = &sink.recycle
    {
        batch.rejected(None);
    }
    unsafe { observe(this, status, ptr::null_mut()) }
}
unsafe extern "system" fn sink_post_delete(
    this: Ptr,
    _: u32,
    source: Ptr,
    status: i32,
    created: Ptr,
) -> i32 {
    let sink = unsafe { &*this.cast::<Sink>() };
    if let Some(batch) = &sink.recycle {
        let original = sink
            .deleting
            .lock()
            .ok()
            .and_then(|mut names| names.remove(&(source as usize)));
        let path = original.or_else(|| unsafe { shell_path(source) }.map(PathBuf::from));
        // Providers do not always expose a destination for S_OK. Never
        // upgrade S_FALSE, a skip, or an error just because a path vanished.
        if status == 0 || (status > 1 && !created.is_null()) {
            if let Some(path) = path {
                batch.completed(&path);
            }
        } else {
            batch.rejected(path.as_deref());
        }
    }
    unsafe { observe(this, status, ptr::null_mut()) }
}
unsafe extern "system" fn sink_post_rename(
    this: Ptr,
    _: u32,
    _: Ptr,
    _: *const u16,
    status: i32,
    created: Ptr,
) -> i32 {
    unsafe { observe(this, status, created) }
}
unsafe extern "system" fn sink_post_transfer(
    this: Ptr,
    _: u32,
    source: Ptr,
    _: Ptr,
    _: *const u16,
    status: i32,
    created: Ptr,
) -> i32 {
    if status >= 0 && !created.is_null() && !unsafe { &*this.cast::<Sink>() }.recycle_only {
        unsafe { completed(this, source) };
    }
    unsafe { observe(this, status, created) }
}
unsafe extern "system" fn sink_post_new(
    this: Ptr,
    _: u32,
    _: Ptr,
    _: *const u16,
    _: *const u16,
    _: u32,
    status: i32,
    created: Ptr,
) -> i32 {
    unsafe { observe(this, status, created) }
}

fn check(code: i32) -> Result<(), String> {
    if code >= 0 {
        return Ok(());
    }
    let hr = code as u32;
    if matches!(hr, 0x800704c7 | 0x80270000 | 0x80004004) {
        return Err(t(
            "操作已取消或未全部完成。",
            "The operation was cancelled or only partially completed.",
        )
        .to_owned());
    }
    if hr >> 16 == 0x8007 {
        return Err(crate::i18n::fmt!(
            "Windows 文件操作失败：{}",
            "Windows file operation failed: {}",
            io::Error::from_raw_os_error((hr & 0xffff) as i32)
        ));
    }
    let hr = format!("{hr:08X}");
    Err(crate::i18n::fmt!(
        "Windows 文件操作失败（0x{hr}）。",
        "Windows file operation failed (0x{hr})."; hr
    ))
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}
unsafe fn read_os_string(text: *const u16) -> OsString {
    let mut length = 0;
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
        OsString::from_wide(slice::from_raw_parts(text, length))
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetDiskFreeSpaceExW(
        path: *const u16,
        available: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
    fn GlobalAlloc(flags: u32, bytes: usize) -> Ptr;
    fn GlobalFree(handle: Ptr) -> Ptr;
    fn GlobalLock(handle: Ptr) -> Ptr;
    fn GlobalUnlock(handle: Ptr) -> i32;
    fn GlobalSize(handle: Ptr) -> usize;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        owner: Ptr,
        operation: *const u16,
        file: *const u16,
        args: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
    fn SHObjectProperties(
        owner: Ptr,
        object_type: u32,
        object: *const u16,
        page: *const u16,
    ) -> i32;
    fn SHCreateItemFromParsingName(
        path: *const u16,
        bind: Ptr,
        id: *const Guid,
        out: *mut Ptr,
    ) -> i32;
    fn DragQueryFileW(drop: Ptr, index: u32, file: *mut u16, size: u32) -> u32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Ptr, apartment: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: Ptr,
        context: u32,
        id: *const Guid,
        object: *mut Ptr,
    ) -> i32;
    fn CoTaskMemFree(memory: Ptr);
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        extended: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Ptr,
        menu: Ptr,
        instance: Ptr,
        parameter: Ptr,
    ) -> Ptr;
    fn DestroyWindow(window: Ptr) -> i32;
    fn OpenClipboard(window: Ptr) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn GetClipboardData(format: u32) -> Ptr;
    fn SetClipboardData(format: u32, handle: Ptr) -> Ptr;
    fn GetClipboardSequenceNumber() -> u32;
}

#[cfg(test)]
mod drive_tests {
    use super::{Place, drive_label, volume_caption};
    #[test]
    fn keep_the_letter_and_reject_non_displayable_volume_labels() {
        assert_eq!(
            volume_caption(&"  创作 🧭  ".encode_utf16().collect::<Vec<_>>(), b'R').as_deref(),
            Some("创作 🧭 (R:)")
        );
        assert_eq!(volume_caption(&[0xd800], b'X'), None);
        for label in ["", "   ", "abc\u{202e}def", "a\nb"] {
            assert_eq!(
                volume_caption(&label.encode_utf16().collect::<Vec<_>>(), b'X'),
                None
            );
        }
        for (path, fixed) in [
            (r"\\offline.invalid\share\", true),
            (r"X:\not-a-root", true),
            (r"C:\", false),
        ] {
            let d = Place {
                name: "fallback".into(),
                path: path.into(),
                kind: "drive",
                fixed,
            };
            assert_eq!(drive_label(&d), "fallback");
        }
    }
}
