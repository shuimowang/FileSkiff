//! Only the Quicker action that launched this process can own these caches.
//! Nothing here accepts a directory, executable path, or glob from the UI.
//! A release hash is necessary but never sufficient to remove a file.
use crate::{
    files::{self, identity},
    shell_menu,
    user_registry::{Key, Transaction, wide},
};
use semver::Version;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{Interface, PCWSTR};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STREAM_INFO, FILE_TRAVERSE,
        FileDispositionInfo, FileStreamInfo, GetFileInformationByHandleEx,
        SetFileInformationByHandle,
    },
    System::{
        Com::CoTaskMemFree,
        ProcessStatus::K32EnumProcesses,
        Registry::{REG_EXPAND_SZ, REG_SZ, RegQueryValueExW},
        Threading::{
            CreateMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW, ReleaseMutex, WaitForSingleObject,
        },
    },
    UI::Shell::{
        FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
        FOLDERID_UserPinned, SHGetKnownFolderPath,
    },
};

pub(crate) mod desktop;

const MAX_EXE: u64 = 128 * 1024 * 1024;
const PREFIX: &str = "青屿文件管理器-";
const LEGACY: &str = "青屿文件管理器.exe";

// Pinned Quicker releases predating the local, per-account receipts. A
// development build with the same version number does not qualify.
#[rustfmt::skip]
const RELEASES: &[(&str, u64, &str)] = &[
    ("1.7.2", 70914560, "01ac8b7fda7ea5f14390087b7fb43f3056bc0084672df623dca144cc4c53732c"),
    ("1.8.3", 70973440, "f50679a36880d28f1bf3575932895caff2141ff2d22a95277582817749885be1"),
    ("1.8.5", 74992128, "93c51de04cb6230f52abd628e715f00770ca0faa98b28f7f90bfed5cd565b72b"),
    ("1.8.7", 75023360, "b4ea55a77f0a19fe962770343a6285d14106f313f8d3a03150982b79e23f15c0"),
    ("1.8.8", 75019776, "b11c21f4988d9d171283fc2b646a3fce1476d8137011d635971fbe91a7ef60df"),
    ("2.0.0-preview.1", 77148672, "bea0963357996bd4b82b6bd12521eabd4f0cbab3b40d839410a50e8fbf20d975"),
    ("2.0.0-preview.2", 79301632, "bf1b2447e4fcb41f78c8e872e6ebf5c0d3db4fe3d3842ee823b8549432e4a630"),
    ("2.0.0-preview.3", 11778560, "f94b5f077d8e975a4537a36b4bdb5727030ec8da9ad5f312d3cd9bdaa959b638"),
    ("2.0.0-preview.4", 11952640, "2c7e700c62289bcf3fbd7dbf490bf88b98e98679804bca5c29ac904ff14e51f4"),
    ("2.0.0-preview.5", 11954176, "f899a005f95a45789d14ed2d4dabf4d995cb7d7755592c5c9a0ccb41d19fa35a"),
    ("2.0.0-preview.6", 11954688, "3159b3eddf392b8f006ba299fe4d3318d8261535fa11c9c4607ff08eab610177"),
    ("2.0.0-preview.7", 11993600, "8568986d767ddf7d0ec96346d15789edf168b1ae5677f096e3b9a048d5076211"),
    ("2.0.0-preview.8", 11998208, "6e0e18082eb6044524940be330c236d71e3713a23e1dc8c366503267a55e9a15"),
    ("2.0.0-preview.9", 12099072, "6fd19355e126066cd88694e2f114bbbf8aac39a569569397781c1b7b49c29974"),
    ("2.0.0-preview.11", 7391744, "592736afb60efb84da6cbcac4dc9dfd6012129a4882f55dd7025a9f1fd0d8773"),
    ("2.0.0-preview.12", 7492096, "3ab795ff92a4be9809713b549b314df281941df75394fb011ff0cd7ad4a86d9d"),
    // The initial and reissued preview.13 packages have different bytes.
    ("2.0.0-preview.13", 7872000, "007544b2c9d3d7046fd1c6086e00f8133dc3c01506c96eab1c9db0c1bedea506"),
    ("2.0.0-preview.13", 7874048, "15aac3bde0049f5400640767a672324bebac3b767229037115a4c9855426fb1c"),
    ("2.0.0-preview.14", 8260096, "db3fb814ddd71f066e1daf8db26775df1bce0f41487552fb6c75b074fad1d812"),
    ("2.0.0-preview.15", 8454656, "28677af18bf90d45b06654cab2dd72eee714edeadbdde78de26c425f6f5876a9"),
    ("2.0.0-preview.16", 8526848, "ed64743e58b579dce8abd34fd53dd04537e6cd9365092f260b3f458391b4fbef"),
];

#[derive(Serialize)]
pub(crate) struct Package {
    pub id: String,
    pub name: String,
    pub path: String,
    pub version: String,
    pub bytes: u64,
    pub eligible: bool,
    pub reason: &'static str,
}

#[derive(Default, Serialize)]
pub(crate) struct Report {
    pub removed: usize,
    pub bytes: u64,
    pub skipped: usize,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn denied() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}

fn valid_dir(path: &Path) -> bool {
    if !path.is_absolute() || !identity::local(path) {
        return false;
    }
    let mut here = PathBuf::new();
    for part in path.components() {
        if matches!(part, std::path::Component::ParentDir) {
            return false;
        }
        here.push(part);
        if matches!(part, std::path::Component::Normal(_))
            && !fs::symlink_metadata(&here).is_ok_and(|m| {
                m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            })
        {
            return false;
        }
    }
    identity::canonical(path).is_some()
}

fn pin_dir(path: &Path) -> io::Result<File> {
    if !valid_dir(path) {
        return Err(denied());
    }
    let f = identity::open(path, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)?;
    identity::identify(&f).ok_or_else(denied)?;
    Ok(f)
}

fn action_dir(folder: &Path) -> bool {
    let Some(id) = folder.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let guid = id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    guid && folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|s| s.eq_ignore_ascii_case("action-data"))
        && folder
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|s| s.eq_ignore_ascii_case("Quicker"))
}

fn package_name(name: &str) -> Option<(Version, Option<&str>)> {
    let raw = name.strip_prefix(PREFIX)?.strip_suffix(".exe")?;
    let (version, prefix) = match raw.rsplit_once('-') {
        Some((version, prefix))
            if prefix.len() == 8 && prefix.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            (version, Some(prefix))
        }
        _ => (raw, None),
    };
    let version = Version::parse(version).ok()?;
    version.build.is_empty().then_some((version, prefix))
}

struct CacheLock(OwnedHandle);
impl CacheLock {
    fn take(folder: &Path) -> io::Result<Self> {
        let name = wide(&format!(
            r"Local\FileSkiff.Cache.{}",
            digest(files::path_key(folder).as_bytes())
        ));
        let raw = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !matches!(
            unsafe { WaitForSingleObject(raw, 0) },
            WAIT_OBJECT_0 | WAIT_ABANDONED
        ) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(Self(handle))
    }
}
impl Drop for CacheLock {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

// Reject named data streams as well as hard links. The default stream's
// digest alone would not account for other data attached to this file.
fn single_stream(file: &File) -> bool {
    let mut record = [0u64; 32];
    unsafe {
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            record.as_mut_ptr().cast(),
            size_of_val(&record) as u32,
        ) == 0
        {
            return false;
        }
        let stream = record.as_ptr().cast::<FILE_STREAM_INFO>();
        let default: Vec<u16> = "::$DATA".encode_utf16().collect();
        (*stream).NextEntryOffset == 0
            && (*stream).StreamNameLength as usize == default.len() * 2
            && std::slice::from_raw_parts(
                (&raw const (*stream).StreamName).cast::<u16>(),
                default.len(),
            ) == default
    }
}

fn regular(path: &Path, deleting: bool) -> io::Result<File> {
    let file = if deleting {
        identity::open(path, FILE_READ_DATA | DELETE, 0)?
    } else {
        identity::open(path, FILE_READ_DATA, FILE_SHARE_READ)?
    };
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || identity::identify(&file).is_none()
        || !single_stream(&file)
    {
        return Err(denied());
    }
    Ok(file)
}

fn hash_exe(file: &File) -> io::Result<String> {
    let size = file.metadata()?.len();
    if size == 0 || size > MAX_EXE {
        return Err(denied());
    }
    let before = identity::change_time(file).ok_or_else(denied)?;
    let mut sha = Sha256::new();
    if io::copy(&mut file.take(size + 1), &mut sha)? != size
        || identity::change_time(file) != Some(before)
    {
        return Err(denied());
    }
    Ok(format!("{:x}", sha.finalize()))
}

// Use the same locked handle that supplied the bytes. Plain Windows
// disposition (no POSIX flags) refuses a loaded image, even during a race.
fn dispose(file: File) -> io::Result<()> {
    if identity::identify(&file).is_none() || !single_stream(&file) {
        return Err(denied());
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    drop(file);
    Ok(())
}

fn protect(data: &[u8], seal: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        if seal {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(result)
}

fn receipt_path(path: &Path, sha: &str) -> PathBuf {
    path.with_file_name(format!(".FileSkiff-{sha}.receipt"))
}
fn receipt_data(path: &Path, sha: &str) -> String {
    format!("FileSkiff.Quicker.1\n{sha}\n{}", files::path_key(path))
}

fn verified_receipt(path: &Path, sha: &str, delete: bool) -> io::Result<File> {
    let file = regular(&receipt_path(path, sha), delete)?;
    if file.metadata()?.len() > 8192 {
        return Err(denied());
    }
    let mut data = Vec::new();
    (&file).take(8193).read_to_end(&mut data)?;
    if protect(&data, false)? != receipt_data(path, sha).as_bytes() {
        return Err(denied());
    }
    Ok(file)
}

fn remember(path: &Path, sha: &str) -> io::Result<()> {
    let proof = receipt_path(path, sha);
    if proof.try_exists()? {
        return verified_receipt(path, sha, false).map(drop);
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(denied)?)?;
    temp.write_all(&protect(receipt_data(path, sha).as_bytes(), true)?)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(proof).map_err(|e| e.error)?;
    Ok(())
}

// A read-only inventory of direct references, collected once per sweep.
// Do not resolve links or open their targets (which may be offline).
#[derive(Default)]
struct References {
    running: HashSet<String>,
    paths: Vec<String>,
}

fn query_string(path: &str, value: &str) -> io::Result<String> {
    let Some(key) = Key::open(path, None).map_err(io::Error::other)? else {
        return Ok(String::new());
    };
    let mut buffer = vec![0u16; 32768];
    let mut size = (buffer.len() * 2) as u32;
    let mut kind = 0;
    match unsafe {
        RegQueryValueExW(
            key.0,
            wide(value).as_ptr(),
            null(),
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    } {
        ERROR_FILE_NOT_FOUND => Ok(String::new()),
        ERROR_SUCCESS if matches!(kind, REG_SZ | REG_EXPAND_SZ) && size.is_multiple_of(2) => {
            String::from_utf16(&buffer[..size as usize / 2]).map_err(|_| denied())
        }
        _ => Err(denied()),
    }
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut ptr = null_mut();
    unsafe {
        if SHGetKnownFolderPath(id, 0x4000, null_mut(), &mut ptr) < 0 || ptr.is_null() {
            return None;
        }
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let result = String::from_utf16(std::slice::from_raw_parts(ptr, len))
            .ok()
            .map(PathBuf::from);
        CoTaskMemFree(ptr.cast());
        result
    }
}

fn running() -> io::Result<HashSet<String>> {
    let mut ids = vec![0u32; 16384];
    let capacity = (ids.len() * 4) as u32;
    let mut used = 0;
    if unsafe { K32EnumProcesses(ids.as_mut_ptr(), capacity, &mut used) } == 0 || used >= capacity {
        return Err(denied());
    }
    let mut set = HashSet::new();
    let mut path = vec![0u16; 32768];
    for &pid in &ids[..used as usize / 4] {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            continue;
        }
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut len = path.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
        } != 0
        {
            let candidate = String::from_utf16_lossy(&path[..len as usize]);
            if candidate.contains("青屿文件管理器") {
                set.insert(files::path_key(Path::new(&candidate)));
            }
        }
    }
    Ok(set)
}

fn link_target(path: &Path) -> windows::core::Result<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let persist: IPersistFile = link.cast()?;
        persist.Load(PCWSTR(wide(&path.to_string_lossy()).as_ptr()), STGM_READ)?;
        let mut buf = vec![0u16; 32768];
        let mut fields = String::new();
        if link
            .GetPath(&mut buf, null_mut(), SLGP_RAWPATH.0 as u32)
            .is_ok()
        {
            fields = String::from_utf16_lossy(buf.split(|c| *c == 0).next().unwrap_or_default());
        }
        buf.fill(0);
        if link.GetArguments(&mut buf).is_ok() {
            fields.push('\n');
            fields.push_str(&String::from_utf16_lossy(
                buf.split(|c| *c == 0).next().unwrap_or_default(),
            ));
        }
        Ok(fields)
    }
}

impl References {
    fn scan(root: &Path) -> io::Result<Self> {
        let mut refs = Self {
            running: running()?,
            ..Default::default()
        };
        refs.integration()?;
        if let Some(target) = desktop::referenced(root)? {
            refs.paths.push(target);
        }
        let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if ok.is_err() {
            return Err(denied());
        }
        let mut budget = 4096usize;
        let mut folders = vec![(root.to_owned(), 0)];
        for (id, depth) in [
            (&FOLDERID_Desktop, 0),
            (&FOLDERID_PublicDesktop, 0),
            (&FOLDERID_Programs, 6),
            (&FOLDERID_CommonPrograms, 6),
            (&FOLDERID_UserPinned, 4),
        ] {
            if let Some(path) = known_folder(id) {
                folders.push((path, depth));
            }
        }
        let result = folders
            .into_iter()
            .try_for_each(|(path, depth)| refs.links(&path, depth, &mut budget));
        unsafe { CoUninitialize() };
        result.map(|_| refs)
    }

    fn integration(&mut self) -> io::Result<()> {
        // A moved or customized directory command may still reference an old package.
        self.paths.push(
            query_string(r"Software\Classes\Directory\shell\open\command", "")?.to_lowercase(),
        );
        for (key, name) in shell_menu::references() {
            self.paths.push(query_string(&key, name)?.to_lowercase());
        }
        for class in [r"Directory\Background", "Directory", "Drive"] {
            let key = format!(r"Software\Classes\{class}\shell\FileSkiff.OpenHere");
            self.paths.push(query_string(&key, "Icon")?.to_lowercase());
            self.paths
                .push(query_string(&format!(r"{key}\command"), "")?.to_lowercase());
        }
        for alias in ["FileSkiff.exe", LEGACY] {
            self.paths.push(
                query_string(
                    &format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{alias}"),
                    "",
                )?
                .to_lowercase(),
            );
        }
        let path = files::local_app_data()
            .ok_or_else(denied)?
            .join(r"QingyuExplorer\Commands\fileskiff.target");
        match fs::symlink_metadata(&path) {
            Ok(info)
                if info.is_file()
                    && info.len() <= 262144
                    && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 =>
            {
                self.paths.push(fs::read_to_string(&path)?.to_lowercase());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(denied()),
        }
        Ok(())
    }

    fn links(&mut self, folder: &Path, depth: u8, budget: &mut usize) -> io::Result<()> {
        if !identity::local(folder) {
            return Ok(());
        }
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for result in entries {
            let entry = result?;
            let path = entry.path();
            let meta = entry.metadata()?;
            if meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) != 0
            {
                continue;
            }
            if meta.is_dir() && depth > 0 {
                self.links(&path, depth - 1, budget)?;
            } else if meta.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            {
                *budget = budget.checked_sub(1).ok_or_else(denied)?;
                if meta.len() > 4 * 1024 * 1024 {
                    return Err(denied());
                }
                match link_target(&path) {
                    Ok(target) if target.contains("青屿文件管理器") => {
                        self.paths.push(target.to_lowercase());
                    }
                    // A locked standard pin might still name an old executable.
                    // Unrelated or malformed shortcuts must not block cleanup.
                    Err(_) if desktop::standard_name(&path) && File::open(&path).is_err() => {
                        return Err(denied());
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn reason(&self, path: &Path) -> Option<&'static str> {
        let name = path.file_name()?.to_str()?.to_lowercase();
        if self.running.contains(&files::path_key(path)) {
            return Some("busy");
        }
        self.paths
            .iter()
            .any(|reference| {
                reference.lines().any(|line| {
                    if !line.contains(&name) {
                        return false;
                    }
                    // A desktop shortcut may point to a standalone copy with
                    // the same name. Exclude it only for a confirmed different
                    // local path. Ambiguous arguments still protect the file.
                    let raw = line.trim().trim_matches('"');
                    let other = Path::new(raw);
                    if other.is_absolute()
                        && identity::local(other)
                        && other
                            .file_name()
                            .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(&name)))
                        && let (Ok(a), Ok(b)) = (fs::canonicalize(path), fs::canonicalize(other))
                    {
                        return files::path_key(&a) == files::path_key(&b);
                    }
                    true
                })
            })
            .then_some("referenced")
    }
}
struct Cache {
    folder: PathBuf,
    exe: PathBuf,
    sha: String,
    version: Version,
    _root: File,
    _lock: CacheLock,
}
struct Candidate {
    path: PathBuf,
    version: Version,
    prefix: Option<String>,
}

impl Candidate {
    // Automatic menu migration and cache cleanup must recognize the same
    // release hashes or account-bound receipts. A short digest alone never
    // authorizes either operation.
    fn proof(
        &self,
        known: &[(&str, u64, &str)],
        size: u64,
        sha: &str,
        deleting: bool,
    ) -> io::Result<Option<File>> {
        if self
            .prefix
            .as_ref()
            .is_some_and(|p| !sha[..8].eq_ignore_ascii_case(p))
        {
            return Err(denied());
        }
        let version = self.version.to_string();
        if known.iter().any(|(v, _, _)| *v == version) {
            if known
                .iter()
                .any(|(v, len, hash)| *v == version && *len == size && *hash == sha)
            {
                return Ok(None);
            }
            return Err(denied());
        }
        if self.prefix.is_none() {
            return Err(denied());
        }
        verified_receipt(&self.path, sha, deleting).map(Some)
    }
}

// Keep read-only, non-delete-sharing handles open through transaction commit.
// Drop them before the cleanup pass tries to acquire its exclusive locks.
struct MenuPin {
    path: PathBuf,
    file: File,
    stamp: i64,
    _receipt: Option<File>,
}

impl MenuPin {
    fn valid(&self) -> bool {
        identity::identify(&self.file).is_some_and(|id| identity::inspect(&self.path) == Some(id))
            && identity::change_time(&self.file) == Some(self.stamp)
            && single_stream(&self.file)
    }
}

impl Cache {
    fn record_start(&self, expected: &str) -> io::Result<bool> {
        if !self.sha.eq_ignore_ascii_case(expected) {
            return Ok(false);
        }
        remember(&self.exe, &self.sha)?;
        Ok(true)
    }

    fn pin_previous(
        &self,
        package: &Candidate,
        known: &[(&str, u64, &str)],
    ) -> io::Result<MenuPin> {
        // Never use a registry string as a path to open. Only direct siblings
        // enumerated in this exact action folder are eligible.
        if package.path.parent() != Some(self.folder.as_path())
            || !package.version.cmp_precedence(&self.version).is_lt()
            || package
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(package_name)
                != Some((package.version.clone(), package.prefix.as_deref()))
        {
            return Err(denied());
        }
        let file = regular(&package.path, false)?;
        let stamp = identity::change_time(&file).ok_or_else(denied)?;
        let sha = hash_exe(&file)?;
        let receipt = package.proof(known, file.metadata()?.len(), &sha, false)?;
        Ok(MenuPin {
            path: package.path.clone(),
            file,
            stamp,
            _receipt: receipt,
        })
    }

    fn pin_current(&self, expected: &str) -> io::Result<MenuPin> {
        let file = regular(&self.exe, false)?;
        let stamp = identity::change_time(&file).ok_or_else(denied)?;
        if !self.sha.eq_ignore_ascii_case(expected) || hash_exe(&file)? != self.sha {
            return Err(denied());
        }
        Ok(MenuPin {
            path: self.exe.clone(),
            file,
            stamp,
            _receipt: Some(verified_receipt(&self.exe, &self.sha, false)?),
        })
    }

    fn menu_root(&self, local: &Path) -> bool {
        self.folder.parent() == Some(local.join(r"Quicker\action-data").as_path())
            && valid_dir(&self.folder)
            && identity::identify(&self._root)
                .is_some_and(|id| identity::inspect(&self.folder) == Some(id))
    }

    fn follow_menu(&self, expected: &str) -> Result<bool, String> {
        let Some(local) = files::local_app_data() else {
            return Ok(false);
        };
        if !self.menu_root(&local) {
            return Ok(false);
        }
        let mut upgrades = Vec::new();
        for package in self.candidates().map_err(|e| e.to_string())? {
            if package.path.parent() == Some(self.folder.as_path())
                && let Some(plan) = shell_menu::Upgrade::for_package(&package.path)?
                && let Ok(pin) = self.pin_previous(&package, RELEASES)
            {
                upgrades.push((plan, pin));
            }
        }
        if upgrades.is_empty() {
            return Ok(false);
        }
        let current = self.pin_current(expected).map_err(|e| e.to_string())?;
        let tx = Transaction::begin()?;
        for (plan, _) in &upgrades {
            plan.stage(&self.exe, &tx)?;
        }
        if !self.menu_root(&local)
            || !current.valid()
            || upgrades.iter().any(|(_, pin)| !pin.valid())
        {
            // Dropping an uncommitted transaction rolls back every staged value.
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    fn lone_version(&self, version: &Version, except: &Path) -> io::Result<bool> {
        for found in fs::read_dir(&self.folder)? {
            let found = found?;
            if found.path() == except {
                continue;
            }
            let name = found.file_name();
            let Some(name) = name.to_str() else { continue };
            if package_name(&name.to_ascii_lowercase()).is_some_and(|(v, _)| v == *version) {
                return Ok(false);
            }
            if name == version.to_string()
                && found.metadata()?.is_dir()
                && (found.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    || found.path().join(LEGACY).try_exists()?)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn forget(&self) -> io::Result<bool> {
        let Ok(receipt) = verified_receipt(&self.exe, &self.sha, true) else {
            return Ok(false);
        };
        dispose(receipt)?;
        let path = self.folder.join(format!(".{PREFIX}{}.lock", self.version));
        if let Ok(lock) = regular(&path, true)
            && lock.metadata().is_ok_and(|m| m.len() == 0)
            && self.lone_version(&self.version, &self.exe).unwrap_or(false)
        {
            let _ = dispose(lock);
        }
        Ok(true)
    }
    fn current() -> io::Result<Option<Self>> {
        let exe = std::env::current_exe()?;
        Self::open(
            &exe,
            &Version::parse(env!("CARGO_PKG_VERSION")).expect("package version"),
        )
    }

    fn open(exe: &Path, build: &Version) -> io::Result<Option<Self>> {
        let Some(folder) = exe.parent().filter(|p| action_dir(p)) else {
            return Ok(None);
        };
        let Some((version, Some(short))) = exe
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(package_name)
        else {
            return Ok(None);
        };
        if &version != build {
            return Ok(None);
        }
        let guard = pin_dir(folder)?;
        let lock = CacheLock::take(folder)?;
        let file = regular(exe, false)?;
        let sha = hash_exe(&file)?;
        if !sha[..8].eq_ignore_ascii_case(short) {
            return Ok(None);
        }
        Ok(Some(Self {
            folder: folder.into(),
            exe: exe.into(),
            sha,
            version,
            _root: guard,
            _lock: lock,
        }))
    }

    fn candidates(&self) -> io::Result<Vec<Candidate>> {
        let mut rows = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let metadata = entry.metadata()?;
            let (path, version, prefix) = if metadata.is_dir() {
                let Ok(version) = Version::parse(name) else {
                    continue;
                };
                if !version.build.is_empty()
                    || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                {
                    continue;
                }
                let path = entry.path().join(LEGACY);
                if fs::symlink_metadata(&path).is_err() {
                    continue;
                }
                (path, version, None)
            } else {
                let Some((version, prefix)) = package_name(name) else {
                    continue;
                };
                (entry.path(), version, prefix.map(str::to_owned))
            };
            if version.cmp_precedence(&self.version).is_lt() {
                rows.push(Candidate {
                    path,
                    version,
                    prefix,
                });
                if rows.len() > 256 {
                    return Err(denied());
                }
            }
        }
        Ok(rows)
    }

    fn scan(
        &self,
        mode: Mode<'_>,
        known: &[(&str, u64, &str)],
        references: impl FnOnce() -> io::Result<References>,
    ) -> io::Result<(Vec<Package>, Report)> {
        let candidates = self.candidates()?;
        let mut report = Report::default();
        let mut packages = Vec::new();
        let refs = std::cell::OnceCell::new();
        let busy_on_error = std::cell::OnceCell::new();
        let mut load_refs = Some(references);
        for candidate in &candidates {
            let path = &candidate.path;
            let name = path
                .strip_prefix(&self.folder)
                .map_err(|_| denied())?
                .to_string_lossy()
                .into_owned();
            let mut item = Package {
                id: String::new(),
                name,
                version: candidate.version.to_string(),
                path: path.to_string_lossy().into_owned(),
                bytes: 0,
                eligible: false,
                reason: "",
            };
            let outcome = (|| -> Result<(), &'static str> {
                let parent = path.parent().ok_or("protected")?;
                let _legacy = if parent != self.folder {
                    Some(pin_dir(parent).map_err(|_| "protected")?)
                } else {
                    None
                };
                let meta = fs::symlink_metadata(path).map_err(|_| "protected")?;
                item.bytes = meta.len();
                if !meta.is_file()
                    || meta.file_attributes()
                        & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE)
                        != 0
                {
                    return Err("protected");
                }
                let pinned = known.iter().any(|(v, _, _)| *v == item.version);
                if (pinned
                    && !known
                        .iter()
                        .any(|(v, size, _)| *v == item.version && *size == item.bytes))
                    || (!pinned && candidate.prefix.is_none())
                {
                    return Err("unverified");
                }
                let lock_path = self
                    .folder
                    .join(format!(".青屿文件管理器-{}.lock", item.version));
                let deleting = !matches!(mode, Mode::List);
                let lock = match regular(&lock_path, deleting) {
                    Ok(f) if f.metadata().is_ok_and(|m| m.len() == 0) => Some(f),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    _ => return Err("busy"),
                };
                let file = regular(path, deleting).map_err(|_| "busy")?;
                let sha = hash_exe(&file).map_err(|_| "unverified")?;
                let receipt = candidate
                    .proof(known, item.bytes, &sha, deleting)
                    .map_err(|_| "unverified")?;
                let stamp = identity::change_time(&file).ok_or("protected")?;
                item.id = digest(format!("{}\n{sha}\n{stamp}", item.path).as_bytes());
                if let Mode::Selected(ids) = mode
                    && !ids.contains(&item.id)
                {
                    return Err("protected");
                }
                let refs = refs.get_or_init(|| load_refs.take().expect("single scan")());
                let Ok(refs) = refs else {
                    // Even if a locked shortcut prevents the full inventory,
                    // the cleanup page can still identify a running window.
                    if matches!(mode, Mode::List)
                        && busy_on_error
                            .get_or_init(running)
                            .as_ref()
                            .is_ok_and(|paths| paths.contains(&files::path_key(path)))
                    {
                        return Err("busy");
                    }
                    return Err("protected");
                };
                if let Some(reason) = refs.reason(path) {
                    return Err(reason);
                }
                if deleting {
                    if !valid_dir(parent) || identity::change_time(&file) != Some(stamp) {
                        return Err("protected");
                    }
                    dispose(file).map_err(|_| "busy")?;
                    report.removed += 1;
                    report.bytes += item.bytes;
                    if let Some(proof) = receipt {
                        let _ = dispose(proof);
                    }
                    if let Some(lock) = lock
                        && self.lone_version(&candidate.version, path).unwrap_or(false)
                    {
                        let _ = dispose(lock);
                    }
                }
                Ok(())
            })();
            item.eligible = outcome.is_ok();
            item.reason = outcome.err().unwrap_or("");
            packages.push(item);
        }
        report.skipped = match mode {
            Mode::Selected(ids) => ids.len().saturating_sub(report.removed),
            _ => packages.iter().filter(|p| !p.eligible).count(),
        };
        Ok((packages, report))
    }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    List,
    Automatic,
    Selected(&'a [String]),
}

fn after_start(expected: &str) -> Result<Report, String> {
    // Reacquire only after standby has finished its own cache verification.
    let Some(cache) = Cache::current().map_err(|e| e.to_string())? else {
        return Ok(Report::default());
    };
    if !cache.sha.eq_ignore_ascii_case(expected)
        || verified_receipt(&cache.exe, &cache.sha, false).is_err()
    {
        return Ok(Report::default());
    }
    // This runs on the post-start worker, only after a verified Quicker launch.
    // If migration fails the normal reference scan still protects the old EXE.
    // Only migrate shortcuts after the WebView reports a successful launch.
    // A skipped link remains a reference and protects its previous package.
    let _ = desktop::follow(&cache, expected);
    if cache.follow_menu(expected).unwrap_or(false) {
        shell_menu::notify();
    }
    cache
        .scan(Mode::Automatic, RELEASES, || {
            References::scan(&cache.folder)
        })
        .map(|(_, report)| report)
        .map_err(|e| e.to_string())
}

pub(crate) fn list() -> Result<Vec<Package>, String> {
    let Some(cache) = Cache::current().map_err(|e| e.to_string())? else {
        return Ok(Vec::new());
    };
    cache
        .scan(Mode::List, RELEASES, || References::scan(&cache.folder))
        .map(|(items, _)| items)
        .map_err(|e| e.to_string())
}

pub(crate) fn remove(ids: &[String]) -> Result<Report, String> {
    if ids.is_empty() {
        return Ok(Report::default());
    }
    let Some(cache) = Cache::current().map_err(|e| e.to_string())? else {
        return Ok(Report {
            skipped: ids.len(),
            ..Default::default()
        });
    };
    cache
        .scan(Mode::Selected(ids), RELEASES, || {
            References::scan(&cache.folder)
        })
        .map(|(_, report)| report)
        .map_err(|e| e.to_string())
}

pub(crate) fn forget_current_receipt() -> Result<bool, String> {
    let Some(cache) = Cache::current().map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    desktop::uninstall(&cache).map_err(|e| e.to_string())?;
    cache.forget().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    const GUID: &str = "7cfe5b5a-2323-44fc-97c6-7fe1e62fe549";
    const CURRENT: &str = "2.0.0-preview.20";
    const OLD: &str = "2.0.0-preview.9";
    const CONTENT: &[u8] = b"private temporary fixture";

    #[test]
    fn different_builds_of_the_same_release_are_verified_individually() {
        let sample = Sample::new();
        let folder = &sample.cache.folder;
        let version = "2.0.0-preview.13";
        assert_eq!(RELEASES.iter().filter(|(v, _, _)| *v == version).count(), 2);
        let a = folder.join(format!("{PREFIX}{version}.exe"));
        let b = named(folder, version, b"reissue");
        let lock = folder.join(format!(".{PREFIX}{version}.lock"));
        let proof = [(version, 5, "first"), (version, 7, "reissue")]
            .map(|(version, size, text)| (version, size, digest(text.as_bytes())));
        let catalog = proof.each_ref().map(|(v, n, s)| (*v, *n, s.as_str()));
        fs::write(&a, "first").unwrap();
        fs::write(&b, "reissue").unwrap();
        fs::write(&lock, []).unwrap();
        let scan = |mode| {
            sample
                .cache
                .scan(mode, &catalog, || Ok(References::default()))
                .unwrap()
        };
        let rows = scan(Mode::List).0;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|p| p.eligible));
        let first_id = rows
            .iter()
            .find(|p| p.path == a.to_string_lossy())
            .unwrap()
            .id
            .clone();
        let selected = [first_id];
        assert_eq!(scan(Mode::Selected(&selected)).1.removed, 1);
        assert!(!a.exists() && b.exists() && lock.exists());
        assert_eq!(scan(Mode::Automatic).1.removed, 1);
        assert!(!b.exists() && !lock.exists());
    }

    #[test]
    fn cleanup_of_current_receipt_requires_full_digest_and_preserves_shared_locks() {
        let sample = Sample::new();
        let cache = &sample.cache;
        let proof = receipt_path(&cache.exe, &cache.sha);
        let lock = cache.folder.join(format!(".{PREFIX}{CURRENT}.lock"));
        fs::write(&lock, []).unwrap();
        let wrong = format!("{}{}", &cache.sha[..8], "0".repeat(56));
        assert!(!cache.record_start(&wrong).unwrap());
        assert!(!cache.forget().unwrap());
        assert!(!proof.exists() && lock.exists());
        cache.record_start(&cache.sha).unwrap();
        let another = named(&cache.folder, CURRENT, b"second build");
        fs::write(&another, b"second build").unwrap();
        assert!(cache.forget().unwrap());
        assert!(!proof.exists() && lock.exists());
        fs::remove_file(&another).unwrap();
        cache.record_start(&cache.sha).unwrap();
        fs::write(&lock, b"do not remove").unwrap();
        cache.forget().unwrap();
        assert_eq!(fs::read(&lock).unwrap(), b"do not remove");
        fs::write(&lock, []).unwrap();
        cache.record_start(&cache.sha).unwrap();
        let held = regular(&lock, true).unwrap();
        cache.forget().unwrap();
        drop(held);
        assert!(lock.exists());
        cache.record_start(&cache.sha).unwrap();
        cache.forget().unwrap();
        assert!(!lock.exists() && !proof.exists());
        assert_eq!(fs::read(&cache.exe).unwrap(), b"new");
    }

    #[test]
    fn temporary_shell_link_protects_its_target() {
        let sample = Sample::new();
        let path = sample.old();
        fs::write(&path, CONTENT).unwrap();
        let name = sample.cache.folder.join("personal.lnk");
        let mut refs = References::default();
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(PCWSTR(wide(path.to_str().unwrap()).as_ptr()))
                    .unwrap();
                let persist: IPersistFile = link.cast().unwrap();
                persist
                    .Save(PCWSTR(wide(name.to_str().unwrap()).as_ptr()), true)
                    .unwrap();
            }
            let mut budget = 20;
            refs.links(&sample.cache.folder, 0, &mut budget).unwrap();
            CoUninitialize();
        }
        let (rows, report) = sample.run(Mode::Automatic, refs);
        assert_eq!(report.removed, 0);
        assert_eq!(rows[0].reason, "referenced");
        assert!(path.exists() && name.exists());
    }

    #[test]
    fn process_image_is_seen() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        if std::env::var_os("FILESKIFF_PACKAGE_HOLD_TEST").is_some() {
            let _ = io::stdin().read_exact(&mut [0u8]);
            return;
        }
        let sample = Sample::new();
        let path = sample.old();
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        let mut child = Command::new(&path)
            .args(["--exact", "packages::tests::process_image_is_seen"])
            .env("FILESKIFF_PACKAGE_HOLD_TEST", "1")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let found = running();
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert!(found.unwrap().contains(&files::path_key(&path)));
    }

    fn named(folder: &Path, version: &str, content: &[u8]) -> PathBuf {
        folder.join(format!("{PREFIX}{version}-{}.exe", &digest(content)[..8]))
    }
    struct Sample {
        cache: Cache,
        _dir: TempDir,
    }
    impl Sample {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir
                .path()
                .join(r"盘符 和 空格\Quicker\action-data")
                .join(GUID);
            fs::create_dir_all(&folder).unwrap();
            let current = named(&folder, CURRENT, b"new");
            fs::write(&current, b"new").unwrap();
            let cache = Cache::open(&current, &Version::parse(CURRENT).unwrap())
                .unwrap()
                .unwrap();
            Self { cache, _dir: dir }
        }
        fn old(&self) -> PathBuf {
            self.cache.folder.join(format!("{PREFIX}{OLD}.exe"))
        }
        fn install_lock(&self) -> PathBuf {
            self.cache.folder.join(format!(".{PREFIX}{OLD}.lock"))
        }
        fn run(&self, mode: Mode<'_>, refs: References) -> (Vec<Package>, Report) {
            self.cache
                .scan(
                    mode,
                    &[(OLD, CONTENT.len() as u64, &digest(CONTENT))],
                    || Ok(refs),
                )
                .unwrap()
        }
    }

    #[test]
    fn menu_follows_only_verified_older_siblings_in_the_real_action_root() {
        let sample = Sample::new();
        let cache = &sample.cache;
        let local = sample._dir.path().join("盘符 和 空格");
        assert!(cache.menu_root(&local));
        assert!(!cache.menu_root(sample._dir.path()));
        assert!(cache.pin_current(&cache.sha).is_err());
        assert!(cache.record_start(&cache.sha).unwrap());
        assert!(cache.pin_current(&cache.sha).unwrap().valid());
        assert!(cache.pin_current(&"0".repeat(64)).is_err());

        let old = named(&cache.folder, "2.0.0-preview.19", CONTENT);
        fs::write(&old, CONTENT).unwrap();
        let mut candidate = cache.candidates().unwrap().pop().unwrap();
        assert!(cache.pin_previous(&candidate, RELEASES).is_err());
        remember(&old, &digest(CONTENT)).unwrap();
        let held = cache.pin_previous(&candidate, RELEASES).unwrap();
        assert!(held.valid());
        assert!(fs::rename(&old, old.with_extension("moved")).is_err());
        drop(held);
        let other = cache
            .folder
            .with_file_name("44444444-2222-3333-4444-123456789abc");
        fs::create_dir(&other).unwrap();
        candidate.path = other.join(old.file_name().unwrap());
        fs::write(&candidate.path, CONTENT).unwrap();
        remember(&candidate.path, &digest(CONTENT)).unwrap();
        assert!(cache.pin_previous(&candidate, RELEASES).is_err());
        candidate.path = old.clone();
        fs::write(&old, b"same size untrusted file!").unwrap();
        assert!(cache.pin_previous(&candidate, RELEASES).is_err());
        for version in [CURRENT, "2.0.0-preview.21"] {
            let copy = named(&cache.folder, version, CONTENT);
            fs::write(&copy, CONTENT).unwrap();
            // An existing receipt for this digest belongs to the old path.
            let previous = Candidate {
                path: copy,
                version: Version::parse(version).unwrap(),
                prefix: Some(digest(CONTENT)[..8].to_owned()),
            };
            assert!(cache.pin_previous(&previous, RELEASES).is_err());
        }
    }

    #[test]
    fn only_verified_older_files_in_the_exact_action() {
        let sample = Sample::new();
        let old = sample.old();
        let folder = &sample.cache.folder;
        fs::write(&old, CONTENT).unwrap();
        fs::write(sample.install_lock(), []).unwrap();
        let other = folder.parent().unwrap().join("second-action");
        fs::create_dir(&other).unwrap();
        let sibling = other.join(old.file_name().unwrap());
        let newer = named(folder, "2.0.0-preview.21", CONTENT);
        let same = named(folder, CURRENT, CONTENT);
        let foreign = folder.join("other.exe");
        let staging = folder.join("stage.download.exe");
        let preserved = [sibling, newer, same, foreign, staging];
        for path in &preserved {
            fs::write(path, CONTENT).unwrap();
        }
        let (list, _) = sample.run(Mode::List, References::default());
        assert_eq!(list.len(), 1);
        assert!(list[0].eligible, "{}", list[0].reason);
        assert!(old.is_file());
        let ids = [list[0].id.clone()];
        let (_, report) = sample.run(Mode::Selected(&ids), References::default());
        assert_eq!(report.removed, 1);
        assert_eq!(report.bytes, CONTENT.len() as u64);
        assert!(!old.exists() && !sample.install_lock().exists());
        for path in preserved {
            assert_eq!(fs::read(path).unwrap(), CONTENT);
        }
        assert_eq!(fs::read(&sample.cache.exe).unwrap(), b"new");
    }

    #[test]
    fn same_length_replacement_links_and_locked_install_are_retained() {
        let sample = Sample::new();
        let old = sample.old();
        fs::write(&old, CONTENT).unwrap();
        let (items, _) = sample.run(Mode::List, References::default());
        let ids = [items[0].id.clone()];
        fs::write(&old, vec![42; CONTENT.len()]).unwrap();
        assert_eq!(
            sample
                .run(Mode::Selected(&ids), References::default())
                .1
                .skipped,
            1
        );
        assert!(old.exists());
        fs::write(&old, CONTENT).unwrap();
        let link = sample.cache.folder.join("hardlink");
        fs::hard_link(&old, &link).unwrap();
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        fs::remove_file(&link).unwrap();
        let lock = sample.install_lock();
        fs::write(&lock, []).unwrap();
        let held = regular(&lock, true).unwrap();
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        drop(held);
        let held = File::open(&old).unwrap();
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        drop(held);
        fs::write(old.with_extension("exe:keep"), b"unrelated").unwrap();
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        assert_eq!(fs::read(&old).unwrap(), CONTENT);
    }

    #[test]
    fn same_name_in_another_folder_is_not_a_cache_reference() {
        let sample = Sample::new();
        let old = sample.old();
        fs::write(&old, CONTENT).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join(old.file_name().unwrap());
        fs::write(&other, CONTENT).unwrap();
        let mut refs = References::default();
        refs.paths.push(crate::clean_path(&other).to_lowercase());
        assert!(refs.reason(&old).is_none());
        refs.paths.push(files::path_key(&old));
        assert_eq!(refs.reason(&old), Some("referenced"));
    }

    #[test]
    fn protected_references_and_missing_inventory_fail_closed() {
        let sample = Sample::new();
        let old = sample.old();
        fs::write(&old, CONTENT).unwrap();
        let mut refs = References::default();
        refs.running.insert(files::path_key(&old));
        assert_eq!(sample.run(Mode::Automatic, refs).0[0].reason, "busy");
        let mut refs = References::default();
        refs.paths
            .push(format!(r#""{}" --open "%1\.""#, files::path_key(&old)));
        assert_eq!(sample.run(Mode::Automatic, refs).0[0].reason, "referenced");
        let released = [(OLD, CONTENT.len() as u64, digest(CONTENT))];
        let refs_missing = sample
            .cache
            .scan(
                Mode::Automatic,
                &[(OLD, CONTENT.len() as u64, &released[0].2)],
                || Err(denied()),
            )
            .unwrap();
        assert_eq!(refs_missing.1.removed, 0);
        assert!(old.exists());
    }

    #[test]
    fn receipts_are_account_bound_and_cannot_be_reused_at_another_path() {
        let sample = Sample::new();
        let other = Sample::new();
        let sha = digest(CONTENT);
        let a = named(&sample.cache.folder, "2.0.0-preview.18", CONTENT);
        let b = named(&other.cache.folder, "2.0.0-preview.18", CONTENT);
        for path in [&a, &b] {
            fs::write(path, CONTENT).unwrap();
        }
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        remember(&a, &sha).unwrap();
        remember(&a, &sha).unwrap();
        fs::copy(receipt_path(&a, &sha), receipt_path(&b, &sha)).unwrap();
        assert_eq!(
            other.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            1
        );
        assert!(!a.exists() && !receipt_path(&a, &sha).exists());
        assert!(b.exists() && receipt_path(&b, &sha).exists());
    }

    #[test]
    fn mismatched_prefix_unknown_release_and_foreign_cache_are_ignored() {
        let sample = Sample::new();
        let wrong = sample
            .cache
            .folder
            .join(format!("{PREFIX}{OLD}-12345678.exe"));
        fs::write(&wrong, CONTENT).unwrap();
        let other = sample
            .cache
            .folder
            .join(format!("{PREFIX}2.0.0-preview.13.exe"));
        fs::write(&other, CONTENT).unwrap();
        assert_eq!(
            sample.run(Mode::Automatic, References::default()).1.removed,
            0
        );
        assert!(wrong.exists() && other.exists());
        assert!(!action_dir(Path::new(r"D:\Downloads")));
        assert!(!action_dir(Path::new(r"D:\Quicker\action-data\test")));
        assert!(
            Cache::open(&wrong, &Version::parse(OLD).unwrap())
                .unwrap()
                .is_none()
        );
        assert!(
            Cache::open(&sample.cache.exe, &Version::parse(OLD).unwrap())
                .unwrap()
                .is_none()
        );
        let root = sample.cache.folder.clone();
        assert!(
            std::thread::spawn(move || CacheLock::take(&root).is_err())
                .join()
                .unwrap()
        );
    }
}
