//! Synchronous HTTPS for the update worker. GitHub redirects release assets to
//! signed CDN URLs, so check the destination before following each redirect.
use crate::i18n::t;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, String> {
        if raw.is_null() {
            Err(network_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn timeout() -> String {
    t(
        "连接 GitHub 超时，请稍后重试。",
        "GitHub timed out. Try again later.",
    )
    .into()
}

fn network_error() -> String {
    let code = std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or_default() as u32;
    match code {
        ERROR_WINHTTP_TIMEOUT => timeout(),
        ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY => t(
            "无法验证 GitHub 的安全连接。",
            "Could not verify the secure connection to GitHub.",
        )
        .into(),
        _ => crate::i18n::fmt!(
            "无法连接 GitHub，请检查网络或代理设置（错误 {code}）。",
            "Cannot reach GitHub. Check your connection or proxy settings (error {code})."; code
        ),
    }
}

fn check(ok: i32) -> Result<(), String> {
    if ok == 0 {
        Err(network_error())
    } else {
        Ok(())
    }
}

fn invalid_url() -> String {
    t(
        "更新地址无效或不受信任。",
        "Invalid or untrusted update URL.",
    )
    .into()
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && path
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'#'))
}

fn redirect(location: &str) -> Result<(&str, &str), String> {
    let url = location.strip_prefix("https://").ok_or_else(invalid_url)?;
    let (host, path) = url.split_at(url.find('/').ok_or_else(invalid_url)?);
    if !matches!(
        host,
        "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    ) || !valid_path(path)
    {
        return Err(invalid_url());
    }
    Ok((host, path))
}

fn location(request: &Handle) -> Result<String, String> {
    let mut buffer = vec![0u16; 16 * 1024];
    let mut bytes = size_of_val(buffer.as_slice()) as u32;
    // WinHttpQueryHeaders returns the UTF-16 byte count excluding the NUL.
    check(unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_LOCATION,
            null(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
            null_mut(),
        )
    })?;
    String::from_utf16(&buffer[..bytes as usize / 2]).map_err(|_| invalid_url())
}

pub(super) fn get(
    host: &str,
    path: &str,
    max_bytes: u64,
    mut write: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    if !matches!(host, "api.github.com" | "github.com") || !valid_path(path) {
        return Err(invalid_url());
    }
    let api = host == "api.github.com";
    let deadline = Instant::now() + Duration::from_secs(if api { 30 } else { 600 });
    let agent = wide(concat!("FileSkiff/", env!("CARGO_PKG_VERSION")));
    let session = Handle::new(unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        )
    })?;
    check(unsafe {
        WinHttpSetTimeouts(
            session.0,
            5_000,
            8_000,
            8_000,
            if api { 12_000 } else { 35_000 },
        )
    })?;

    let mut destination = None;
    for hop in 0..=3 {
        let (server, resource) = match destination.as_deref() {
            Some(url) => redirect(url)?,
            None => (host, path),
        };
        let connection = Handle::new(unsafe {
            WinHttpConnect(
                session.0,
                wide(server).as_ptr(),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            )
        })?;
        // Keep WinHTTP's normal certificate checks. The escaped query must
        // remain byte-for-byte intact for GitHub's signed asset redirects.
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(
                connection.0,
                null(),
                wide(resource).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE | WINHTTP_FLAG_ESCAPE_DISABLE,
            )
        })?;
        let disable =
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        let mut status: u32 = 0;
        let mut size = size_of_val(&status) as u32;
        unsafe {
            check(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&disable as *const u32).cast(),
                size_of_val(&disable) as u32,
            ))?;
            check(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
            check(WinHttpReceiveResponse(request.0, null_mut()))?;
            check(WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut status as *mut u32).cast(),
                &mut size,
                null_mut(),
            ))?;
        }
        match status {
            200 => {}
            301 | 302 | 303 | 307 | 308 if !api && hop < 3 => {
                destination = Some(location(&request)?);
                continue;
            }
            403 | 429 if api => {
                return Err(t(
                    "GitHub 暂时限制了请求，请稍后重试。",
                    "GitHub is limiting requests. Try again later.",
                )
                .into());
            }
            _ => {
                return Err(crate::i18n::fmt!(
                    "GitHub 请求失败（HTTP {status}）。",
                    "GitHub returned HTTP {status}."; status
                ));
            }
        }

        let mut buffer = vec![0u8; 64 * 1024];
        let mut remaining = max_bytes;
        loop {
            if Instant::now() > deadline {
                return Err(timeout());
            }
            let mut count = 0;
            check(unsafe {
                WinHttpReadData(
                    request.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut count,
                )
            })?;
            if count == 0 {
                return Ok(());
            }
            remaining = remaining.checked_sub(u64::from(count)).ok_or_else(|| {
                t(
                    "GitHub 返回的数据超过大小限制。",
                    "GitHub response exceeds the size limit.",
                )
            })?;
            write(&buffer[..count as usize])?;
        }
    }
    Err(invalid_url())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_https_release_hosts_and_preserves_signatures() {
        let host = "release-assets.githubusercontent.com";
        let resource = "/github-production-release-asset/file?sig=a%2Bb%3D&v=1";
        assert_eq!(
            redirect(&format!("https://{host}{resource}")).unwrap(),
            (host, resource)
        );
        for url in [
            "http://release-assets.githubusercontent.com/file",
            "https://objects.githubusercontent.com.evil.invalid/file",
            "https://objects.githubusercontent.com@other.invalid/file",
            "https://release-assets.githubusercontent.com//other.invalid/file",
            "https://objects.githubusercontent.com/file\r\nX-Header: 1",
        ] {
            assert!(redirect(url).is_err());
        }
    }
}
