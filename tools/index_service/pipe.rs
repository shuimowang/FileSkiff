//! Bounded Windows overlapped pipe I/O shared by both ends of the planner.
//! The service waits indefinitely *only* for an idle connection.
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
pub type H = *mut c_void;
#[repr(C)]
pub struct Overlap {
    internal: usize,
    high: usize,
    offset: [u32; 2],
    event: H,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(sa: H, manual: i32, set: i32, name: *const u16) -> H;
    fn WaitForMultipleObjects(n: u32, hs: *const H, all: i32, ms: u32) -> u32;
    fn GetOverlappedResult(h: H, over: *mut Overlap, n: *mut u32, wait: i32) -> i32;
    fn CancelIoEx(h: H, over: *mut Overlap) -> i32;
    fn ReadFile(h: H, buf: *mut u8, len: u32, n: *mut u32, over: *mut Overlap) -> i32;
    fn WriteFile(h: H, buf: *const u8, len: u32, n: *mut u32, over: *mut Overlap) -> i32;
    fn GetLastError() -> u32;
}

pub fn event() -> Result<OwnedHandle, u32> {
    let h = unsafe { CreateEventW(null_mut(), 1, 0, null()) };
    if h.is_null() {
        Err(unsafe { GetLastError() })
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }
}

pub fn run(h: H, stop: H, ms: u32, op: impl FnOnce(*mut Overlap) -> i32) -> Result<usize, u32> {
    let event = event()?;
    let mut o = Overlap {
        internal: 0,
        high: 0,
        offset: [0; 2],
        event: event.as_raw_handle(),
    };
    let mut bytes = 0;
    unsafe {
        if op(&mut o) == 0 {
            let error = GetLastError();
            if error != 997 {
                return Err(error);
            }
            let handles = [o.event, stop];
            let ready =
                WaitForMultipleObjects(if stop.is_null() { 1 } else { 2 }, handles.as_ptr(), 0, ms);
            if ready != 0 {
                CancelIoEx(h, &mut o);
                // Keep the event, OVERLAPPED and buffer alive through cancellation.
                GetOverlappedResult(h, &mut o, &mut bytes, 1);
                return Err(if ready == 258 { 1460 } else { 995 });
            }
        }
        if GetOverlappedResult(h, &mut o, &mut bytes, 0) == 0 {
            return Err(GetLastError());
        }
    }
    Ok(bytes as usize)
}

pub fn read(h: H, stop: H, mut dst: &mut [u8], ms: u32) -> Result<(), u32> {
    let start = std::time::Instant::now();
    while !dst.is_empty() {
        let left = ms.saturating_sub(start.elapsed().as_millis() as u32);
        if left == 0 {
            return Err(1460);
        }
        let n = run(h, stop, left, |o| unsafe {
            ReadFile(h, dst.as_mut_ptr(), dst.len() as u32, null_mut(), o)
        })?;
        if n == 0 || n > dst.len() {
            return Err(109);
        }
        dst = &mut dst[n..];
    }
    Ok(())
}
pub fn write(h: H, stop: H, data: &[u8]) -> Result<(), u32> {
    let n = run(h, stop, 5000, |o| unsafe {
        WriteFile(h, data.as_ptr(), data.len() as u32, null_mut(), o)
    })?;
    if n != data.len() {
        return Err(109);
    }
    Ok(())
}
