//! Stable GUI entry for one Quicker action. Never search for executables or
//! accept an executable path from a command line, the environment or a URL.
#![windows_subsystem = "windows"]
use std::{
    env,
    fs::{self, File},
    io::{self, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Command,
    ptr::{null, null_mut},
};
#[repr(C)]
struct Blob {
    len: u32,
    bytes: *mut u8,
}
#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut u8,
        prompt: *mut u8,
        flags: u32,
        output: *mut Blob,
    ) -> i32;
}

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptCreateHash(
        algorithm: usize,
        handle: *mut usize,
        object: *mut u8,
        object_len: u32,
        secret: *const u8,
        secret_len: u32,
        flags: u32,
    ) -> i32;
    fn BCryptHashData(handle: usize, input: *const u8, len: u32, flags: u32) -> i32;
    fn BCryptFinishHash(handle: usize, output: *mut u8, len: u32, flags: u32) -> i32;
    fn BCryptDestroyHash(handle: usize) -> i32;
}
struct Hash(usize);
impl Drop for Hash {
    fn drop(&mut self) {
        unsafe {
            BCryptDestroyHash(self.0);
        }
    }
}
fn sha256(file: &File, size: u64) -> io::Result<[u8; 32]> {
    // The Windows 10+ CNG pseudo-handle avoids opening a provider for each launch.
    const BCRYPT_SHA256_ALG_HANDLE: usize = 0x41;
    let mut raw = 0;
    if unsafe {
        BCryptCreateHash(
            BCRYPT_SHA256_ALG_HANDLE,
            &mut raw,
            null_mut(),
            0,
            null(),
            0,
            0,
        )
    } < 0
    {
        return Err(bad());
    }
    let hash = Hash(raw);
    let mut input = file.take(size + 1);
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if unsafe { BCryptHashData(hash.0, buffer.as_ptr(), n as u32, 0) } < 0 {
            return Err(bad());
        }
    }
    let mut digest = [0; 32];
    if input.limit() != 1 || unsafe { BCryptFinishHash(hash.0, digest.as_mut_ptr(), 32, 0) } < 0 {
        return Err(bad());
    }
    Ok(digest)
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(p: *mut u8) -> *mut u8;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(h: isize, text: *const u16, title: *const u16, flags: u32) -> i32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn open(path: &Path, limit: u64) -> io::Result<(File, u64)> {
    let f = File::options()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.file_attributes() & 0x1400 != 0 || !(1..=limit).contains(&m.len()) {
        return Err(bad());
    }
    Ok((f, m.len()))
}
fn unseal(mut data: Vec<u8>) -> io::Result<String> {
    let input = Blob {
        len: data.len() as u32,
        bytes: data.as_mut_ptr(),
    };
    let mut out = Blob {
        len: 0,
        bytes: null_mut(),
    };
    unsafe {
        if CryptUnprotectData(
            &input,
            null_mut(),
            null(),
            null_mut(),
            null_mut(),
            1,
            &mut out,
        ) == 0
            || out.bytes.is_null()
        {
            return Err(bad());
        }
        let raw = std::slice::from_raw_parts(out.bytes, out.len as usize).to_vec();
        LocalFree(out.bytes);
        String::from_utf8(raw).map_err(|_| bad())
    }
}
fn run() -> io::Result<()> {
    let here = env::current_exe()?;
    let dir = here.parent().ok_or_else(bad)?;
    let root = dir.parent().ok_or_else(bad)?;
    if [dir, root]
        .iter()
        .any(|p| !fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 0x400 == 0))
    {
        return Err(bad());
    }
    let (guard, size) = open(&dir.join("FileSkiff.target"), 8192)?;
    let mut config = Vec::with_capacity(size as usize);
    (&guard).take(size + 1).read_to_end(&mut config)?;
    if config.len() as u64 != size {
        return Err(bad());
    }
    let record = unseal(config)?;
    let fields = record.lines().collect::<Vec<_>>();
    let ["FileSkiff.Desktop/1", parent, name, hash, _launcher_hash] = fields.as_slice() else {
        return Err(bad());
    };
    if !root
        .to_str()
        .is_some_and(|p| p.eq_ignore_ascii_case(parent))
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || !name.starts_with("青屿文件管理器-")
        || !name
            .to_ascii_lowercase()
            .ends_with(&format!("-{}.exe", &hash[..8]))
        || name.contains(['\\', '/', ':', '\0'])
        || Path::new(name).file_name() != Some(std::ffi::OsStr::new(name))
    {
        return Err(bad());
    }
    let dest = root.join(name);
    // Both the target and the protected route stay locked until CreateProcess returns.
    let (file, size) = open(&dest, 128 * 1024 * 1024)?;
    let digest = sha256(&file, size)?;
    if digest
        .iter()
        .enumerate()
        .any(|(i, byte)| u8::from_str_radix(&hash[2 * i..2 * i + 2], 16) != Ok(*byte))
    {
        return Err(bad());
    }
    let mut command = Command::new(&dest);
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_none() {
        command.args(["--gpui", "--desktop-entry"]);
    }
    command.args(args).spawn()?;
    Ok(())
}
fn main() {
    if run().is_err() {
        let msg = wide(
            "无法验证或打开青屿，请从 Quicker 再运行一次青屿动作。\nFileSkiff could not verify or launch this copy. Run the FileSkiff action in Quicker again.",
        );
        unsafe {
            MessageBoxW(0, msg.as_ptr(), wide("FileSkiff").as_ptr(), 0x10);
        }
        std::process::exit(1);
    }
}
