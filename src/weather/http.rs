//! Bounded synchronous calls run only on a short-lived background worker.
//! Neither a search phrase nor a saved layout can change the host or path.
use super::Error;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
fn handle(raw: *mut c_void) -> Result<Handle, Error> {
    if raw.is_null() {
        Err(Error::Offline)
    } else {
        Ok(Handle(raw))
    }
}
fn check(ok: i32) -> Result<(), Error> {
    if ok == 0 { Err(Error::Offline) } else { Ok(()) }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(super) enum Api {
    City,
    Forecast,
}
pub(super) fn get(api: Api, args: &str) -> Result<Vec<u8>, Error> {
    let (domain, route) = match api {
        Api::City => ("geocoding-api.open-meteo.com", "/v1/search"),
        Api::Forecast => ("api.open-meteo.com", "/v1/forecast"),
    };
    if args.len() > 1800
        || !args
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._&%+,-=".contains(&b))
    {
        return Err(Error::Invalid);
    }
    let ua = wide(concat!(
        "FileSkiff/",
        env!("CARGO_PKG_VERSION"),
        " (+https://github.com/shuimowang/FileSkiff)"
    ));
    let deadline = Instant::now() + Duration::from_secs(16);
    unsafe {
        let session = handle(WinHttpOpen(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        check(WinHttpSetTimeouts(session.0, 3500, 4500, 4500, 7000))?;
        let connect = handle(WinHttpConnect(
            session.0,
            wide(domain).as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let request = handle(WinHttpOpenRequest(
            connect.0,
            null(),
            wide(&format!("{route}?{args}")).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_ESCAPE_DISABLE,
        ))?;
        let disabled =
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        check(WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&disabled as *const u32).cast(),
            size_of::<u32>() as u32,
        ))?;
        check(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
        check(WinHttpReceiveResponse(request.0, null_mut()))?;
        let mut code = 0u32;
        let mut size = size_of::<u32>() as u32;
        check(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut code as *mut u32).cast(),
            &mut size,
            null_mut(),
        ))?;
        match code {
            200 => {}
            429 | 403 => return Err(Error::Limited),
            400..500 => return Err(Error::Invalid),
            _ => return Err(Error::Offline),
        }
        let mut dst = Vec::with_capacity(8192);
        let mut chunk = [0u8; 8192];
        loop {
            if Instant::now() >= deadline {
                return Err(Error::Offline);
            }
            let mut n = 0;
            check(WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut n,
            ))?;
            if n == 0 {
                return Ok(dst);
            }
            if dst.len() + n as usize > 128 * 1024 {
                return Err(Error::Invalid);
            }
            dst.extend_from_slice(&chunk[..n as usize]);
        }
    }
}
