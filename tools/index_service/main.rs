#![windows_subsystem = "windows"]
// A deliberately small stand-alone SCM executable. Its sole command is a
// fixed-length drive-letter request. It never opens a caller-provided path.
mod mft;
mod pipe;
mod protocol;
use pipe::H;
use std::{
    fs,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
    time::{Duration, Instant},
};

#[repr(C)]
struct Table {
    name: *mut u16,
    routine: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
}
#[repr(C)]
struct Status {
    kind: u32,
    state: u32,
    accept: u32,
    exit: u32,
    specific: u32,
    check: u32,
    hint: u32,
}
#[repr(C)]
struct Security {
    size: u32,
    descriptor: H,
    inherit: i32,
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn StartServiceCtrlDispatcherW(t: *const Table) -> i32;
    fn RegisterServiceCtrlHandlerW(name: *const u16, handler: unsafe extern "system" fn(u32)) -> H;
    fn SetServiceStatus(h: H, status: *const Status) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        s: *const u16,
        version: u32,
        sd: *mut H,
        size: *mut u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        mode: u32,
        flags: u32,
        max: u32,
        out: u32,
        input: u32,
        ms: u32,
        sa: *const Security,
    ) -> H;
    fn ConnectNamedPipe(h: H, over: *mut pipe::Overlap) -> i32;
    fn DisconnectNamedPipe(h: H) -> i32;
    fn LocalFree(h: H) -> H;
    fn SetEvent(h: H) -> i32;
    fn GetLastError() -> u32;
}
static STOP: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
static SCM: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn report(state: u32, error: u32) {
    let data = Status {
        kind: 0x10,
        state,
        accept: if state == 4 { 5 } else { 0 },
        exit: error,
        specific: 0,
        check: if state == 2 || state == 3 { 1 } else { 0 },
        hint: if state == 2 || state == 3 { 12000 } else { 0 },
    };
    unsafe {
        SetServiceStatus(SCM.load(Ordering::Acquire), &data);
    }
}
unsafe extern "system" fn control(code: u32) {
    if code == 1 || code == 5 {
        STOP.store(true, Ordering::Release);
        report(3, 0);
        let event = WAKE.load(Ordering::Acquire);
        if !event.is_null() {
            unsafe {
                SetEvent(event);
            }
        }
    }
}
fn listener() -> Result<OwnedHandle, u32> {
    let exe = std::env::current_exe().map_err(|_| 2u32)?;
    let sid = fs::read_to_string(exe.with_file_name("owner.sid")).map_err(|_| 2u32)?;
    if sid.len() > 184
        || !sid.starts_with("S-1-")
        || !sid[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return Err(1337);
    }
    // CreateFile also requests READ_ATTRIBUTES. Never grant CREATE_PIPE_INSTANCE.
    let dacl = wide(&format!(
        "D:P(A;;GA;;;SY)(A;;0x{:08x};;;{sid})",
        protocol::CLIENT_ACCESS
    ));
    let mut attrs = Security {
        size: size_of::<Security>() as u32,
        descriptor: null_mut(),
        inherit: 0,
    };
    let name = wide(protocol::PIPE);
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            dacl.as_ptr(),
            1,
            &mut attrs.descriptor,
            null_mut(),
        ) == 0
        {
            return Err(GetLastError());
        }
        // DUPLEX | FIRST_PIPE_INSTANCE | OVERLAPPED, byte mode, REJECT_REMOTE_CLIENTS.
        let h = CreateNamedPipeW(name.as_ptr(), 0x40080003, 8, 1, 65536, 128, 1000, &attrs);
        let error = GetLastError();
        LocalFree(attrs.descriptor);
        if h as isize == -1 {
            return Err(error);
        }
        Ok(OwnedHandle::from_raw_handle(h))
    }
}
fn serve(h: H, stop: H, recent: &mut [Option<Instant>; 26]) -> Result<(), u32> {
    let mut command = [0u8; 5];
    pipe::read(h, stop, &mut command, 3000)?;
    let drive = command[4];
    if command[..4] != protocol::MAGIC || !drive.is_ascii_uppercase() {
        return Err(87);
    }
    let last = &mut recent[(drive - b'A') as usize];
    let result = if last.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
        Err(170)
    } else {
        *last = Some(Instant::now());
        mft::plan(drive, &STOP)
    };
    let mut header = [0; protocol::HEADER];
    header[..4].copy_from_slice(&protocol::MAGIC);
    match result {
        Err(e) => {
            header[4..8].copy_from_slice(&e.to_le_bytes());
            pipe::write(h, stop, &header)?;
        }
        Ok((bins, count, serial)) => {
            if bins.len() != protocol::SLOTS {
                return Err(13);
            }
            header[8..16].copy_from_slice(&count.to_le_bytes());
            header[16..].copy_from_slice(&serial.to_le_bytes());
            pipe::write(h, stop, &header)?;
            pipe::write(h, stop, &bins)?;
        }
    }
    // Client signals complete receipt. A broken peer cannot hang a service stop.
    let mut ack = [0u8; 1];
    pipe::read(h, stop, &mut ack, 2000)
}
fn service() -> Result<(), u32> {
    let wake = pipe::event()?;
    // This handle and the handler live until the SCM dispatcher exits.
    let stop = wake.as_raw_handle();
    WAKE.store(stop, Ordering::Release);
    std::mem::forget(wake);
    let server = listener()?;
    let h = server.as_raw_handle();
    let mut recent = [None; 26];
    report(4, 0);
    while !STOP.load(Ordering::Acquire) {
        match pipe::run(h, stop, u32::MAX, |o| unsafe { ConnectNamedPipe(h, o) }) {
            Ok(_) | Err(535) => {
                let _ = serve(h, stop, &mut recent);
            }
            Err(995) if STOP.load(Ordering::Acquire) => break,
            Err(232) => {}
            Err(e) => return Err(e),
        }
        unsafe {
            DisconnectNamedPipe(h);
        }
    }
    Ok(())
}
unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let h = unsafe { RegisterServiceCtrlHandlerW(wide("FileSkiffIndex").as_ptr(), control) };
    if h.is_null() {
        return;
    }
    SCM.store(h, Ordering::Release);
    report(2, 0);
    let rc = service().err().unwrap_or(0);
    report(1, rc);
}
fn main() {
    if std::env::args_os().count() != 1 {
        std::process::exit(87);
    }
    let mut name = wide("FileSkiffIndex");
    let table = [
        Table {
            name: name.as_mut_ptr(),
            routine: Some(service_main),
        },
        Table {
            name: null_mut(),
            routine: None,
        },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        std::process::exit(1);
    }
}
