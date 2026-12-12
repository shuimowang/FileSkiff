use super::{Result, display};
use crate::i18n::t;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr, slice,
};

const MAX_PASSWORD_CHARS: usize = 65_536;
const MAX_RECORD: u64 = 1024 * 1024;
const ENTROPY: &str = "QingyuExplorer.ArchivePasswords.v1/";
const NO_UI: u32 = 1;

#[repr(C)]
struct FileId {
    volume: u64,
    low: u64,
    high: u64,
}

#[repr(C)]
struct FileTimes {
    created: i64,
    accessed: i64,
    written: i64,
    changed: i64,
    attributes: u32,
}

#[repr(C)]
struct Blob {
    length: u32,
    data: *mut u8,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: isize,
        class: i32,
        info: *mut std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn LocalFree(memory: *mut u8) -> *mut u8;
    fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *const u8,
        prompt: *const u8,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *const u8,
        prompt: *const u8,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}

pub(super) fn key(file: &File, path: &Path) -> Result<String> {
    let identity = file_info::<FileId>(file, 18);
    let times = file_info::<FileTimes>(file, 0);
    if let (Some(identity), Some(times)) = (identity, times) {
        if (identity.low != 0 || identity.high != 0) && times.changed != 0 {
            let root = path
                .ancestors()
                .filter(|p| !p.as_os_str().is_empty())
                .last()
                .map(|path| path.to_string_lossy().to_uppercase())
                .unwrap_or_default();
            let stamp = format!(
                "file-v1|{root}|{:016X}|{:016X}{:016X}|{}|{}|{}|{}",
                identity.volume,
                identity.high,
                identity.low,
                times.created,
                times.written,
                times.changed,
                file.metadata().map_err(display)?.len()
            );
            return Ok(format!("{:X}", Sha256::digest(stamp.as_bytes())));
        }
    }
    let mut file = file;
    file.seek(SeekFrom::Start(0)).map_err(display)?;
    let mut sha = Sha256::new();
    io::copy(&mut file, &mut sha).map_err(display)?;
    file.seek(SeekFrom::Start(0)).map_err(display)?;
    Ok(format!("{:X}", sha.finalize()))
}

fn file_info<T>(file: &File, class: i32) -> Option<T> {
    let mut info: std::mem::MaybeUninit<T> = std::mem::MaybeUninit::uninit();
    let rc = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as isize,
            class,
            info.as_mut_ptr().cast(),
            size_of::<T>() as u32,
        )
    };
    (rc != 0).then(|| unsafe { info.assume_init() })
}

pub(super) fn move_file(source: &Path, destination: &Path, replace: bool) -> io::Result<()> {
    fn wide(path: &Path) -> Vec<u16> {
        let text = path.as_os_str().encode_wide().collect::<Vec<_>>();
        let cwd_relative = !path.is_absolute();
        let mut wide = Vec::with_capacity(text.len() + 9);
        if text.starts_with(&[92, 92, 63, 92])
            || text.starts_with(&[92, 92, 46, 92])
            || cwd_relative
        {
            wide.extend(text);
        } else if text.starts_with(&[92, 92]) {
            wide.extend(r"\\?\UNC\".encode_utf16());
            wide.extend(text.into_iter().skip(2));
        } else {
            wide.extend(r"\\?\".encode_utf16());
            wide.extend(text);
        }
        wide.push(0);
        wide
    }
    let source = wide(source);
    let destination = wide(destination);
    let flags = if replace { 1 | 8 } else { 0 };
    let result = unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), flags) };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) struct Vault(PathBuf);

impl Vault {
    pub fn new(home: &Path) -> Self {
        Self(home.join("ArchivePasswords"))
    }
    fn record(&self, key: &str) -> PathBuf {
        self.0.join(format!("{key}.bin"))
    }
    pub fn contains(&self, key: &str) -> bool {
        self.record(key).is_file()
    }

    pub fn load(&self, key: &str) -> Result<Option<Secret>> {
        let file = match File::open(self.record(key)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(display(error)),
        };
        let mut cipher = Vec::new();
        file.take(MAX_RECORD + 1)
            .read_to_end(&mut cipher)
            .map_err(display)?;
        if cipher.is_empty() || cipher.len() as u64 > MAX_RECORD {
            return Err(t(
                "保存的密码记录已损坏。",
                "The saved password record is damaged.",
            )
            .into());
        }
        let output = protect(&cipher, key, true)?;
        let bytes = output.as_ref();
        if bytes.is_empty() || bytes.len() > MAX_PASSWORD_CHARS * 2 || bytes.len() % 2 != 0 {
            return Err(t(
                "保存的密码记录已损坏。",
                "The saved password record is damaged.",
            )
            .into());
        }
        let units = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        let mut password = Secret(String::new());
        for ch in char::decode_utf16(units) {
            password.0.push(ch.map_err(|_| {
                t(
                    "保存的密码不是有效的 UTF-16。",
                    "Invalid UTF-16 in the saved password.",
                )
                .to_string()
            })?);
        }
        Ok(Some(password))
    }

    pub fn save(&self, key: &str, password: &str) -> Result<()> {
        let mut plain = SecretBytes(password.encode_utf16().flat_map(u16::to_le_bytes).collect());
        if plain.0.is_empty() || plain.0.len() > 2 * MAX_PASSWORD_CHARS {
            return Err(t("密码长度不受支持。", "Unsupported password length.").into());
        }
        let cipher = protect(&plain.0, key, false)?;
        wipe(&mut plain.0);
        fs::create_dir_all(&self.0).map_err(display)?;
        let mut named = tempfile::NamedTempFile::new_in(&self.0).map_err(display)?;
        named.write_all(cipher.as_ref()).map_err(display)?;
        named.as_file().sync_all().map_err(display)?;
        let partial = named.into_temp_path();
        move_file(&partial, &self.record(key), true).map_err(display)
    }

    pub fn forget(&self, key: &str) -> Result<bool> {
        match fs::remove_file(self.record(key)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(display(error)),
        }
    }
}

pub(super) struct Secret(String);
impl Secret {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        // Zero is valid UTF-8 and the string is never used again.
        wipe(unsafe { self.0.as_mut_vec() });
    }
}

struct SecretBytes(Vec<u8>);
impl Drop for SecretBytes {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        unsafe {
            ptr::write_volatile(b, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

struct DpapiOutput {
    value: Blob,
    sensitive: bool,
}
impl AsRef<[u8]> for DpapiOutput {
    fn as_ref(&self) -> &[u8] {
        if self.value.data.is_null() {
            &[]
        } else {
            unsafe { slice::from_raw_parts(self.value.data, self.value.length as usize) }
        }
    }
}
impl Drop for DpapiOutput {
    fn drop(&mut self) {
        if !self.value.data.is_null() {
            if self.sensitive {
                wipe(unsafe {
                    slice::from_raw_parts_mut(self.value.data, self.value.length as usize)
                });
            }
            unsafe {
                LocalFree(self.value.data);
            }
        }
    }
}

fn protect(bytes: &[u8], key: &str, decrypt: bool) -> Result<DpapiOutput> {
    let input = Blob {
        length: bytes.len() as u32,
        data: bytes.as_ptr().cast_mut(),
    };
    let context = format!("{ENTROPY}{key}");
    let entropy = Blob {
        length: context.len() as u32,
        data: context.as_ptr().cast_mut(),
    };
    let mut output = DpapiOutput {
        value: Blob {
            length: 0,
            data: ptr::null_mut(),
        },
        sensitive: decrypt,
    };
    let result = unsafe {
        if decrypt {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                NO_UI,
                &mut output.value,
            )
        } else {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                NO_UI,
                &mut output.value,
            )
        }
    };
    if result == 0 {
        Err(display(io::Error::last_os_error()))
    } else {
        Ok(output)
    }
}
