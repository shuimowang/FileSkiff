//! One private, local pipe per standby process. The payload is never routed
//! through the filesystem. Only other windows of this build and user can
//! read the log or edit a rule. UI operations stay in their own process.
use super::{Profile, Result, unavailable};
use crate::{automation::transport, monitor::Monitor, window_context};
use serde_json::Value;
use std::{
    fs::OpenOptions,
    io::{self, BufReader},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    sync::Arc,
    thread,
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, GetLastError, HWND},
    Storage::FileSystem::{FlushFileBuffers, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT},
    System::Pipes::{
        ConnectNamedPipe, DisconnectNamedPipe, GetNamedPipeClientProcessId,
        GetNamedPipeServerProcessId, WaitNamedPipeW,
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

fn name(pid: u32, hwnd: HWND) -> String {
    format!(r"\\.\pipe\FileSkiff.Monitor.1.{pid}.{:x}", hwnd as usize)
}

pub(super) fn listen(profile: &Profile, hwnd: HWND) -> Result<Arc<Monitor>> {
    let mut pipe =
        transport::private_pipe(&name(std::process::id(), hwnd)).map_err(|_| unavailable())?;
    let monitor = Arc::new(Monitor::new(profile.monitor_path(), hwnd as isize));
    let weak = Arc::downgrade(&monitor);
    thread::Builder::new()
        .name("fileskiff-monitor-control".into())
        .spawn(move || {
            let handle = pipe.as_raw_handle();
            loop {
                let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0
                    || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                if !connected {
                    if unsafe { DisconnectNamedPipe(handle) } == 0 {
                        break;
                    }
                    continue;
                }
                let Some(service) = weak.upgrade() else { break };
                let mut pid = 0;
                if unsafe { GetNamedPipeClientProcessId(handle, &mut pid) } != 0
                    && window_context::peer(pid)
                    && let Ok(message) =
                        transport::read::<Value>(&mut BufReader::new(&pipe), 1024 * 1024)
                    && matches!(
                        message["action"].as_str(),
                        Some("status" | "save" | "remove" | "clear")
                    )
                {
                    let reply = service.request(&message);
                    if transport::write(&mut pipe, &reply).is_ok() {
                        unsafe {
                            FlushFileBuffers(handle);
                        }
                    }
                }
                unsafe {
                    DisconnectNamedPipe(handle);
                }
            }
        })
        .map_err(|_| unavailable())?;
    Ok(monitor)
}

pub(super) fn request(hwnd: HWND, args: &Value) -> Result<Value> {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 || !window_context::peer(pid) {
        return Err(unavailable());
    }
    let endpoint = name(pid, hwnd);
    let mut options = OpenOptions::new();
    let pipe = options
        .read(true)
        .write(true)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION);
    // A prior client may have received its last byte just before disconnect.
    let mut stream = pipe
        .open(&endpoint)
        .or_else(|err| {
            if err.raw_os_error() != Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) {
                return Err(err);
            }
            if unsafe { WaitNamedPipeW(super::wide(&endpoint).as_ptr(), 1800) } == 0 {
                return Err(io::Error::last_os_error());
            }
            pipe.open(&endpoint)
        })
        .map_err(|_| unavailable())?;
    let mut server = 0;
    if unsafe { GetNamedPipeServerProcessId(stream.as_raw_handle(), &mut server) } == 0
        || server != pid
        || !Profile::owner(hwnd)
    {
        return Err(unavailable());
    }
    transport::write(&mut stream, args).map_err(|_| unavailable())?;
    transport::read::<Result<Value>>(&mut BufReader::new(stream), 64 * 1024 * 1024)
        .map_err(|_| unavailable())?
}
