//! Opt-in command alias. Only a dedicated folder enters the user's PATH.
//! Keep the raw registry string (including variable references and empty fields).
use crate::i18n::t;
use crate::user_registry::{Key, Transaction, check, wide};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA},
    System::{
        Environment::ExpandEnvironmentStringsW,
        Registry::{REG_EXPAND_SZ, REG_SZ, RegDeleteValueW, RegQueryValueExW, RegSetValueExW},
    },
    UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    },
};
use windows_sys::core::w;

type Result<T> = std::result::Result<T, String>;
const LAUNCHER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fileskiff_command.exe"));
const ALIAS: &str = "fileskiff.exe";
const CONFIG: &str = "fileskiff.target";
// Version 2 also waits for --quicker-fm and forwards its standard streams.
// Version 1 remains usable for --open/--select until an explicit repair.
const OWNER: &str = "FileSkiff.Command/2";
const LEGACY_OWNER: &str = "FileSkiff.Command/1";
const MAX_UNITS: usize = 32767;

fn bad_path() -> String {
    t(
        "用户 PATH 格式异常或过长，未修改。",
        "The user PATH is malformed or too long. No changes made.",
    )
    .into()
}
fn conflict() -> String {
    t(
        "专用命令目录存在其他内容，未作更改。",
        "The command directory contains unrecognized data. No changes made.",
    )
    .into()
}
fn error(e: io::Error) -> String {
    crate::i18n::fmt!(
        "无法设置 fileskiff 命令：{e}",
        "Cannot configure the fileskiff command: {e}"; e
    )
}

#[derive(Debug, PartialEq)]
struct PathValue {
    kind: u32,
    text: String,
}
impl PathValue {
    fn read(key: &Key) -> Result<Self> {
        let mut buf = vec![0u16; MAX_UNITS];
        let mut size = (buf.len() * 2) as u32;
        let mut kind = 0;
        let result = unsafe {
            RegQueryValueExW(
                key.0,
                w!("Path"),
                null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(Self {
                kind: 0,
                text: String::new(),
            });
        }
        if result == ERROR_MORE_DATA {
            return Err(bad_path());
        }
        check(result)?;
        if !matches!(kind, REG_SZ | REG_EXPAND_SZ) || !size.is_multiple_of(2) {
            return Err(bad_path());
        }
        buf.truncate(size as usize / 2);
        if buf.last() == Some(&0) {
            buf.pop();
        }
        if buf.contains(&0) {
            return Err(bad_path());
        }
        let text = String::from_utf16(&buf).map_err(|_| bad_path())?;
        if text.matches('"').count() % 2 != 0 {
            return Err(bad_path());
        }
        Ok(Self { kind, text })
    }

    fn write(&self, key: &Key) -> Result<()> {
        if self.kind == 0 {
            return check(unsafe { RegDeleteValueW(key.0, w!("Path")) });
        }
        let raw = wide(&self.text);
        if raw.len() > MAX_UNITS {
            return Err(bad_path());
        }
        check(unsafe {
            RegSetValueExW(
                key.0,
                w!("Path"),
                0,
                self.kind,
                raw.as_ptr().cast(),
                (raw.len() * 2) as u32,
            )
        })
    }
}

// Split only outside quotes. Hold on to original spelling for removal.
fn segments(text: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    text.split(move |c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ';' && !quoted
    })
}

fn expand(s: &str) -> String {
    let raw = s.trim().trim_matches('"');
    if !raw.contains('%') {
        return raw.into();
    }
    let mut buffer = vec![0u16; MAX_UNITS];
    let len = unsafe {
        ExpandEnvironmentStringsW(wide(raw).as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
    } as usize;
    if len == 0 || len > buffer.len() {
        return raw.into();
    }
    String::from_utf16_lossy(&buffer[..len - 1])
}

fn normalized(s: &str, expand_vars: bool) -> String {
    let plain = if expand_vars {
        expand(s)
    } else {
        s.trim().trim_matches('"').to_owned()
    };
    plain
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_uppercase()
}

// Ownership metadata only, never a saved copy of the user's environment.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Origin {
    External,
    Absent,
    Empty,
    Appended,
    Delimited,
}
impl Origin {
    fn code(self) -> &'static str {
        match self {
            Self::External => "external",
            Self::Absent => "absent",
            Self::Empty => "empty",
            Self::Appended => "appended",
            Self::Delimited => "delimited",
        }
    }
}

fn append(value: &mut PathValue, dir: &str) -> Origin {
    let origin = if value.kind == 0 {
        value.kind = REG_EXPAND_SZ;
        Origin::Absent
    } else if value.text.is_empty() {
        Origin::Empty
    } else if value.text.ends_with(';') {
        Origin::Delimited
    } else {
        value.text.push(';');
        Origin::Appended
    };
    value.text.push_str(dir);
    origin
}

fn remove(value: &mut PathValue, dir: &str, origin: Origin) {
    if origin == Origin::External {
        return;
    }
    let mut items: Vec<_> = segments(&value.text).collect();
    // Remove at most one exact token. Keep all edits, including equivalent
    // user-written entries in a different spelling.
    if let Some(index) = items.iter().rposition(|s| *s == dir) {
        items.remove(index);
        if origin == Origin::Delimited && index == items.len() {
            items.push("");
        }
        if items.is_empty() && origin == Origin::Absent {
            value.kind = 0;
        }
        value.text = items.join(";");
    }
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
struct Registration {
    exe: PathBuf,
    dir: PathBuf,
}

#[derive(Default)]
struct Install {
    origin: Option<Origin>,
    target: Option<PathBuf>,
    current: bool,
    legacy: bool,
    conflict: bool,
    has_launcher: bool,
    created: bool,
}

fn is_link(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) => Ok(m.file_attributes() & 0x400 != 0),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(error(e)),
    }
}

// A private environment can have non-ASCII paths. Use the native process
// search list for an advisory warning, without running the other command.
fn shadowed(dir: &str) -> bool {
    let Some(env) = std::env::var_os("PATH") else {
        return false;
    };
    for path in std::env::split_paths(&env) {
        if normalized(&path.to_string_lossy(), false) == dir {
            break;
        }
        if !path.is_absolute() || path.to_string_lossy().starts_with(r"\\") {
            continue;
        }
        if let Some(std::path::Component::Prefix(p)) = path.components().next()
            && let std::path::Prefix::Disk(drive) = p.kind()
        {
            let root = [drive as u16, 58, 92, 0];
            if !matches!(
                unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) },
                3 | 6
            ) {
                continue;
            }
        } else {
            continue;
        }
        if [
            "fileskiff.exe",
            "fileskiff.com",
            "fileskiff.bat",
            "fileskiff.cmd",
            "fileskiff.ps1",
        ]
        .iter()
        .any(|command| path.join(command).is_file())
        {
            return true;
        }
    }
    false
}

impl Registration {
    fn inspect(&self) -> Result<Install> {
        let blocked = || {
            Ok(Install {
                conflict: true,
                ..Install::default()
            })
        };
        if self.exe.parent() == Some(&self.dir)
            || self
                .dir
                .ancestors()
                .take(2)
                .any(|path| is_link(path).unwrap_or(true))
        {
            return blocked();
        }
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Install::default()),
            Err(_) => return blocked(),
        };
        let mut config = false;
        let mut has_launcher = false;
        for entry in entries {
            let entry = entry.map_err(error)?;
            let meta = entry.metadata().map_err(error)?;
            if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
                return blocked();
            }
            match entry.file_name().to_str() {
                Some(CONFIG) if meta.len() <= 262144 => config = true,
                Some(ALIAS) if meta.len() <= 2 * 1024 * 1024 => has_launcher = true,
                _ => return blocked(),
            }
        }
        if !config {
            return if has_launcher {
                blocked()
            } else {
                Ok(Install::default())
            };
        }
        let Ok(info) = fs::read_to_string(self.dir.join(CONFIG)) else {
            return blocked();
        };
        let info: Vec<_> = info.lines().collect();
        if info.len() != 6
            || !matches!(info[0], OWNER | LEGACY_OWNER)
            || Path::new(info[4]) != self.dir
            || !matches!(info[5], "0" | "1")
            || !Path::new(info[1]).is_absolute()
            || info[2].len() != 64
            || !info[2].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return blocked();
        }
        let origin = match info[3] {
            "external" => Origin::External,
            "absent" => Origin::Absent,
            "empty" => Origin::Empty,
            "appended" => Origin::Appended,
            "delimited" => Origin::Delimited,
            _ => return blocked(),
        };
        if has_launcher && hash(&fs::read(self.dir.join(ALIAS)).map_err(error)?) != info[2] {
            return blocked();
        }
        Ok(Install {
            origin: Some(origin),
            target: Some(PathBuf::from(info[1])),
            current: has_launcher && Path::new(info[1]) == self.exe,
            legacy: info[0] == LEGACY_OWNER,
            has_launcher,
            created: info[5] == "1",
            conflict: false,
        })
    }

    fn apply(&self, key_path: &str, change: Option<bool>) -> Result<Value> {
        let dir = self.dir.to_str().ok_or_else(bad_path)?;
        if !self.dir.is_absolute() || dir.contains([';', '%', '"', '\n', '\r']) {
            return Err(bad_path());
        }
        let canonical = normalized(dir, false);
        let state = self.inspect()?;
        let tx = change.map(|_| Transaction::begin()).transpose()?;
        let key = Key::open(key_path, tx.as_ref())?.ok_or_else(bad_path)?;
        let mut value = PathValue::read(&key)?;
        let present = segments(&value.text)
            .any(|part| normalized(part, value.kind == REG_EXPAND_SZ) == canonical);
        let external = present
            && (state.origin.is_none()
                || state.origin == Some(Origin::External)
                || !segments(&value.text).any(|s| s == dir));
        let Some(enable) = change else {
            return Ok(json!({"directory":dir,"enabled":state.current&&present,
                "stale":state.origin.is_some()&&(!state.current||!present||state.legacy),"external":external,
                "conflict":state.conflict,"shadowed":shadowed(&canonical),
                "available":present && state.has_launcher && state.target.as_deref().is_some_and(Path::is_file)}));
        };
        if state.conflict {
            return Err(conflict());
        }
        let tx = tx.unwrap();
        if enable {
            let target = self.exe.to_str().ok_or_else(bad_path)?;
            if !self.exe.is_file() || !self.exe.is_absolute() || target.contains(['\n', '\r']) {
                return Err(bad_path());
            }
            let origin = if !present {
                let origin = append(&mut value, dir);
                value.write(&key)?;
                origin
            } else if external {
                Origin::External
            } else {
                state.origin.unwrap()
            };
            drop(key);
            if !state.current || state.legacy || !present || state.origin != Some(origin) {
                let created = state.created || !self.dir.try_exists().map_err(error)?;
                fs::create_dir_all(&self.dir).map_err(error)?;
                if is_link(&self.dir)? || is_link(self.dir.parent().ok_or_else(bad_path)?)? {
                    return Err(conflict());
                }
                let config = format!(
                    "{OWNER}\n{target}\n{}\n{}\n{dir}\n{}\n",
                    hash(LAUNCHER),
                    origin.code(),
                    u8::from(created)
                );
                let path = self.dir.join(CONFIG);
                let launcher = self.dir.join(ALIAS);
                let old = state
                    .origin
                    .map(|_| fs::read(&path))
                    .transpose()
                    .map_err(error)?;
                let old_bin = state
                    .has_launcher
                    .then(|| fs::read(&launcher))
                    .transpose()
                    .map_err(error)?;
                let replace_bin = old_bin.as_deref() != Some(LAUNCHER);
                // Preserve the previous values only in memory during the commit.
                // Never replace a file that was not present at inspection.
                install(&path, config.as_bytes(), old.is_some())?;
                if replace_bin && let Err(e) = install(&launcher, LAUNCHER, old_bin.is_some()) {
                    restore(&path, config.as_bytes(), old.as_deref())?;
                    return Err(e);
                }
                if let Err(e) = tx.commit() {
                    if replace_bin {
                        restore(&launcher, LAUNCHER, old_bin.as_deref())?;
                    }
                    restore(&path, config.as_bytes(), old.as_deref())?;
                    return Err(e);
                }
            } else {
                tx.commit()?;
            }
        } else if let Some(origin) = state.origin {
            if !external && present {
                remove(&mut value, dir, origin);
                value.write(&key)?;
            }
            drop(key);
            tx.commit()?;
            if state.has_launcher {
                fs::remove_file(self.dir.join(ALIAS)).map_err(error)?;
            }
            fs::remove_file(self.dir.join(CONFIG)).map_err(error)?;
            if state.created && !external {
                let _ = fs::remove_dir(&self.dir);
            }
        } else {
            drop(key);
            drop(tx);
        }
        self.apply(key_path, None)
    }
}

fn restore(path: &Path, installed: &[u8], prior: Option<&[u8]>) -> Result<()> {
    if is_link(path)? || fs::read(path).map_err(error)? != installed {
        return Err(conflict());
    }
    match prior {
        Some(data) => install(path, data, true),
        None => fs::remove_file(path).map_err(error),
    }
}

fn install(path: &Path, data: &[u8], owned: bool) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(error)?;
    file.write_all(data).map_err(error)?;
    file.as_file().sync_all().map_err(error)?;
    if owned {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    }
    .map_err(|e| error(e.error))?;
    Ok(())
}

// Serialize changes from multiple FileSkiff processes using this account.
struct ChangeLock(windows_sys::Win32::Foundation::HANDLE);
impl ChangeLock {
    fn acquire(dir: &Path) -> Result<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0},
            System::Threading::{CreateMutexW, WaitForSingleObject},
        };
        let name = wide(&format!(
            r"Local\FileSkiff.Path.{}",
            hash(dir.to_string_lossy().as_bytes())
        ));
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(error(io::Error::last_os_error()));
        }
        if !matches!(
            unsafe { WaitForSingleObject(handle, 2000) },
            WAIT_ABANDONED | WAIT_OBJECT_0
        ) {
            unsafe { CloseHandle(handle) };
            return Err(t(
                "其他窗口正在修改命令，请稍后重试。",
                "Another window is changing the command. Try again shortly.",
            )
            .into());
        }
        Ok(Self(handle))
    }
}
impl Drop for ChangeLock {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
fn registration(exe: &Path) -> Result<Registration> {
    let home = crate::files::local_app_data().ok_or_else(bad_path)?;
    if !matches!(home.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
        || is_link(&home)?
    {
        return Err(bad_path());
    }
    let registration = Registration {
        exe: exe.into(),
        dir: home.join("QingyuExplorer").join("Commands"),
    };
    Ok(registration)
}

// The Quicker action pins a version and an eight-digit executable digest.
// Only follow a newer build in the *same* action directory. A normal
// portable launch, downgrade, unrelated action or disabled alias is a no-op.
fn cache_version(path: &Path) -> Option<(&Path, semver::Version)> {
    if !crate::update::managed_path(path) {
        return None;
    }
    let name = path.file_name()?.to_str()?.strip_suffix(".exe")?;
    let (version, digest) = name.strip_prefix("青屿文件管理器-")?.rsplit_once('-')?;
    if digest.len() != 8 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let folder = path.parent()?;
    if !folder
        .parent()?
        .file_name()?
        .eq_ignore_ascii_case("action-data")
    {
        return None;
    }
    Some((folder, semver::Version::parse(version).ok()?))
}

impl Registration {
    fn follow_update(&self, key_path: &str) -> Result<bool> {
        let Some((current_root, version)) = cache_version(&self.exe) else {
            return Ok(false);
        };
        if version.to_string() != env!("CARGO_PKG_VERSION") || !self.dir.is_dir() {
            return Ok(false);
        }
        let _guard = ChangeLock::acquire(&self.dir)?;
        let installed = self.inspect()?;
        if installed.conflict || !installed.has_launcher || installed.current {
            return Ok(false);
        }
        let Some(previous) = installed.target.as_deref() else {
            return Ok(false);
        };
        let Some((old_root, old_version)) = cache_version(previous) else {
            return Ok(false);
        };
        if current_root != old_root || !version.cmp_precedence(&old_version).is_gt() {
            return Ok(false);
        }
        if !self.exe.is_file() || is_link(&self.exe)? || is_link(current_root)? {
            return Ok(false);
        }
        let key = Key::open(key_path, None)?.ok_or_else(bad_path)?;
        let raw = PathValue::read(&key)?;
        let dir = normalized(self.dir.to_str().ok_or_else(bad_path)?, false);
        if !segments(&raw.text).any(|part| normalized(part, raw.kind == REG_EXPAND_SZ) == dir) {
            return Ok(false);
        }
        // Keep the user's PATH and ownership flags. V2 is our managed
        // forwarder and must support the destination's exit/stdio protocol.
        // Never replace a legacy, unrecognized or externally changed alias.
        let file = self.dir.join(CONFIG);
        let prior = fs::read_to_string(&file).map_err(error)?;
        let mut lines: Vec<_> = prior.lines().collect();
        let launcher = self.dir.join(ALIAS);
        let previous_bin = fs::read(&launcher).map_err(error)?;
        let owner = if installed.legacy {
            LEGACY_OWNER
        } else {
            OWNER
        };
        if lines.len() != 6
            || lines[0] != owner
            || Path::new(lines[1]) != previous
            || hash(&previous_bin) != lines[2]
        {
            return Ok(false);
        }
        lines[1] = self.exe.to_str().ok_or_else(bad_path)?;
        let digest = hash(LAUNCHER);
        let replace = !installed.legacy && lines[2] != digest;
        if replace {
            lines[2] = &digest;
        }
        let next = lines.join("\n") + "\n";
        install(&file, next.as_bytes(), true)?;
        if replace && let Err(e) = install(&launcher, LAUNCHER, true) {
            restore(&file, next.as_bytes(), Some(prior.as_bytes()))?;
            return Err(e);
        }
        Ok(true)
    }
}

pub(crate) fn follow_quicker_update() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if cache_version(&exe).is_none() {
        return;
    }
    // Registration remains optional. A locked alias must not block opening
    // the file manager, and its settings page offers an explicit repair.
    if let Ok(reg) = registration(&exe) {
        let _ = reg.follow_update("Environment");
    }
}

// Unlike the interactive settings switch, uninstall never takes over a
// different installation's launcher, even when the old target is missing.
#[derive(Clone)]
pub(crate) struct Cleanup {
    exe: PathBuf,
    directory: PathBuf,
    config: crate::integration_cleanup::CheckedFile,
    helper: Option<crate::integration_cleanup::CheckedFile>,
}

pub(crate) struct StagedCleanup {
    _lock: ChangeLock,
    config: fs::File,
    helper: Option<fs::File>,
    directory: Option<fs::File>,
}

impl Registration {
    fn cleanup_plan(&self, key_path: &str, tx: Option<&Transaction>) -> Result<Option<Cleanup>> {
        use crate::integration_cleanup::CheckedFile;
        let _lock = ChangeLock::acquire(&self.dir)?;
        let state = self.inspect()?;
        if state.conflict {
            return Err(conflict());
        }
        if state.origin.is_none() {
            return Ok(None);
        }
        if state.target.as_ref() != Some(&self.exe) {
            return Err(conflict());
        }
        let (config, _config_lock) = CheckedFile::inspect(&self.dir.join(CONFIG))?;
        let helper = state
            .has_launcher
            .then(|| CheckedFile::inspect(&self.dir.join(ALIAS)))
            .transpose()?;
        let verified = self.inspect()?;
        if verified.conflict
            || verified.target != state.target
            || verified.has_launcher != state.has_launcher
        {
            return Err(conflict());
        }
        let key = Key::open(key_path, tx)?.ok_or_else(bad_path)?;
        PathValue::read(&key)?;
        Ok(Some(Cleanup {
            exe: self.exe.clone(),
            directory: self.dir.clone(),
            config,
            helper: helper.map(|v| v.0),
        }))
    }
}

pub(crate) fn cleanup(exe: &Path) -> Result<Option<Cleanup>> {
    registration(exe)?.cleanup_plan("Environment", None)
}

impl Cleanup {
    pub(crate) fn stage(&self, tx: &Transaction) -> Result<StagedCleanup> {
        let reg = registration(&self.exe)?;
        self.stage_at(&reg, "Environment", tx)
    }

    fn stage_at(
        &self,
        reg: &Registration,
        key_path: &str,
        tx: &Transaction,
    ) -> Result<StagedCleanup> {
        use crate::integration_cleanup::{CheckedFile, changed};
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
        if reg.dir != self.directory || reg.exe != self.exe {
            return Err(changed());
        }
        let lock = ChangeLock::acquire(&reg.dir)?;
        let config = self.config.pin()?;
        let helper = self.helper.as_ref().map(CheckedFile::pin).transpose()?;
        let state = reg.inspect()?;
        if state.conflict
            || state.has_launcher != helper.is_some()
            || state.target.as_ref() != Some(&self.exe)
        {
            return Err(changed());
        }
        let origin = state.origin.ok_or_else(changed)?;
        let key = Key::open(key_path, Some(tx))?.ok_or_else(bad_path)?;
        let mut value = PathValue::read(&key)?;
        let dir = self.directory.to_str().ok_or_else(bad_path)?;
        if origin != Origin::External && segments(&value.text).any(|token| token == dir) {
            remove(&mut value, dir, origin);
            value.write(&key)?;
        }
        // Preserve directories that predated registration or are still
        // referenced by user-written PATH tokens, including expanded forms.
        let retain = origin == Origin::External
            || !state.created
            || segments(&value.text).any(|part| {
                normalized(part, value.kind == REG_EXPAND_SZ) == normalized(dir, false)
            });
        let directory = if retain {
            None
        } else {
            crate::files::identity::open(&reg.dir, DELETE, FILE_SHARE_READ | FILE_SHARE_WRITE)
                .ok()
                .filter(|dir| {
                    crate::files::identity::stable(dir).is_some()
                        && dir.metadata().is_ok_and(|meta| meta.is_dir())
                })
        };
        Ok(StagedCleanup {
            _lock: lock,
            config,
            helper,
            directory,
        })
    }
}

impl StagedCleanup {
    pub(crate) fn finish(self) -> Result<()> {
        notify();
        self.remove_files()
    }
    fn remove_files(self) -> Result<()> {
        use crate::integration_cleanup::dispose;
        if let Some(helper) = self.helper {
            dispose(helper)?;
        }
        dispose(self.config)?;
        // Directory disposition is non-recursive. Any late-arriving file keeps it intact.
        if let Some(folder) = self.directory {
            let _ = dispose(folder);
        }
        Ok(())
    }
}

fn notify() {
    std::thread::spawn(|| unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            w!("Environment") as isize,
            SMTO_ABORTIFHUNG,
            200,
            std::ptr::null_mut(),
        );
    });
}

pub(crate) fn request(exe: &Path, change: Option<bool>) -> Result<Value> {
    let registration = registration(exe)?;
    let _guard = ChangeLock::acquire(&registration.dir)?;
    let state = registration.apply("Environment", change);
    if change.is_some() {
        // Notify Explorer so terminals started after this change see the new PATH.
        notify();
    }
    state
}

#[cfg(test)]
#[path = "path_entry_tests.rs"]
mod tests;
