//! Optional MFT scheduling service. Only the ordinary FileSkiff process can
//! enumerate names or open the per-user index. The service returns coarse
//! preallocation and queue weights, never names, paths or usable file IDs.
pub(crate) mod install;
#[path = "../../tools/index_service/pipe.rs"]
mod pipe;
#[path = "../../tools/index_service/protocol.rs"]
pub(crate) mod protocol;

use serde_json::{Value, json};
use std::{
    ffi::c_void,
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::null_mut,
    sync::Arc,
};

const SERVICE_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/FileSkiffIndex.exe"));

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetNamedPipeServerProcessId(pipe: *mut c_void, pid: *mut u32) -> i32;
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        n: u32,
        serial: *mut u32,
        max: *mut u32,
        flags: *mut u32,
        fs: *mut u16,
        size: u32,
    ) -> i32;
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
}

fn serial(letter: u8) -> Option<u32> {
    if !letter.is_ascii_uppercase() {
        return None;
    }
    let root = [letter as u16, 58, 92, 0];
    let mut kind = [0u16; 16];
    let mut serial = 0u32;
    let ok = unsafe {
        GetDriveTypeW(root.as_ptr()) == 3
            && GetVolumeInformationW(
                root.as_ptr(),
                null_mut(),
                0,
                &mut serial,
                null_mut(),
                null_mut(),
                kind.as_mut_ptr(),
                16,
            ) != 0
    };
    (ok && kind[..5] == [78, 84, 70, 83, 0]).then_some(serial)
}

pub(crate) fn status() -> Result<Value, String> {
    let mut info = install::status()?;
    let bits = unsafe { GetLogicalDrives() };
    let drives = (0..26u8)
        .filter(|&n| bits & (1 << n) != 0 && serial(b'A' + n).is_some())
        .map(|n| format!("{}:", (b'A' + n) as char))
        .collect::<Vec<_>>();
    info["available"] = json!(info["available"] != false && !drives.is_empty());
    info["drives"] = json!(drives);
    info["enabled"] = json!(info["owner"] == true && info["installed"] == true);
    Ok(info)
}

pub(crate) fn set(enable: bool, hwnd: isize) -> Result<(), String> {
    install::set(enable, hwnd)
}
pub(crate) fn elevated(enable: bool) -> Result<(), String> {
    install::elevated(enable)
}

pub(crate) fn remove_if_owned() -> Result<(), String> {
    if !install::owns_files() {
        return Ok(());
    }
    let s = install::status()?;
    if s["installed"] == true && s["owner"] == true {
        set(false, 0)?;
        let after = install::status()?;
        if after["installed"] == true && after["owner"] == true {
            return Err(crate::i18n::t(
                "未能移除索引服务。",
                "Could not remove the index service.",
            )
            .into());
        }
    }
    Ok(())
}

pub(crate) fn enabled() -> bool {
    install::status().is_ok_and(|s| s["installed"] == true && s["owner"] == true)
}

pub(crate) fn hints(root: &Path) -> Result<(Arc<Vec<u8>>, u64), u32> {
    let raw = root.as_os_str().to_str().ok_or(87u32)?.as_bytes();
    if raw.len() != 3 || &raw[1..] != b":\\" {
        return Err(50);
    }
    let drive = raw[0].to_ascii_uppercase();
    let before = serial(drive).ok_or(50u32)?;
    let pid = install::running_pid().ok_or(1062u32)?;
    let mut attempts = 0;
    let file = loop {
        match OpenOptions::new()
            .access_mode(protocol::CLIENT_ACCESS)
            .custom_flags(0x40000000)
            .security_qos_flags(0x00010000)
            .open(protocol::PIPE)
        {
            Ok(file) => break file,
            Err(e) if attempts < 15 && matches!(e.raw_os_error(), Some(2 | 231)) => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e.raw_os_error().unwrap_or(1) as u32),
        }
    };
    let h = file.as_raw_handle();
    let mut remote = 0;
    if unsafe { GetNamedPipeServerProcessId(h, &mut remote) } == 0 || remote != pid {
        return Err(5);
    }
    let mut request = [0u8; 5];
    request[..4].copy_from_slice(&protocol::MAGIC);
    request[4] = drive;
    pipe::write(h, null_mut(), &request)?;
    let mut header = [0; protocol::HEADER];
    pipe::read(h, null_mut(), &mut header, 50_000)?;
    if header[..4] != protocol::MAGIC {
        return Err(13);
    }
    let rc = u32::from_le_bytes(header[4..8].try_into().unwrap());
    if rc != 0 {
        let _ = pipe::write(h, null_mut(), &[0]);
        return Err(rc);
    }
    let count = u64::from_le_bytes(header[8..16].try_into().unwrap());
    let id = u32::from_le_bytes(header[16..20].try_into().unwrap());
    let mut table = vec![0; protocol::SLOTS];
    pipe::read(h, null_mut(), &mut table, 5000)?;
    pipe::write(h, null_mut(), &[1])?;
    if count == 0 || id != before || serial(drive) != Some(id) {
        return Err(13);
    }
    Ok((Arc::new(table), count))
}
