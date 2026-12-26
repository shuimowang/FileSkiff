//! Advisory work estimates only. Enumeration is not authorization to list a
//! directory. The application must discover every name with its own token.
use super::protocol::{SLOTS, slot};
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, u32>;
const INVALID_DATA: u32 = 13;
const INVALID_DRIVE: u32 = 15;
const NOT_SUPPORTED: u32 = 50;
const HANDLE_EOF: u32 = 38;
const ABORTED: u32 = 995;
const MEDIA_CHANGED: u32 = 1110;
const TIMEOUT: u32 = 1460;
const DRIVE_FIXED: u32 = 3;
const DIRECTORY: u32 = 0x10;
const REPARSE_POINT: u32 = 0x400;
const FSCTL_ENUM_USN_DATA: u32 = 0x0009_00b3;
const PAGE_BYTES: usize = 512 * 1024;
const LIMIT: Duration = Duration::from_secs(45);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetFileAttributesW(path: *const u16) -> u32;
    fn GetVolumeNameForVolumeMountPointW(path: *const u16, volume: *mut u16, n: u32) -> i32;
    fn GetVolumePathNamesForVolumeNameW(
        volume: *const u16,
        paths: *mut u16,
        n: u32,
        used: *mut u32,
    ) -> i32;
    fn QueryDosDeviceW(name: *const u16, target: *mut u16, n: u32) -> u32;
    fn GetVolumeInformationW(
        path: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_name: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_len: u32,
    ) -> i32;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        sharing: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: *mut c_void,
    ) -> *mut c_void;
    fn DeviceIoControl(
        handle: *mut c_void,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        used: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

fn error() -> u32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(13) as u32
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn terminated(buf: &[u16]) -> Result<String> {
    let n = buf.iter().position(|&ch| ch == 0).ok_or(INVALID_DATA)?;
    String::from_utf16(&buf[..n]).map_err(|_| INVALID_DATA)
}

fn mount_device(name: &str) -> Result<String> {
    let mut buf = [0u16; 1024];
    let n = unsafe { QueryDosDeviceW(wide(name).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 {
        return Err(error());
    }
    // Only the first entry is current. Reject SUBST, redirection and device
    // paths with a suffix such as a directory inside another volume.
    let target = terminated(buf.get(..n as usize).ok_or(INVALID_DATA)?)?;
    let suffix = target
        .strip_prefix(r"\Device\HarddiskVolume")
        .ok_or(NOT_SUPPORTED)?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return Err(NOT_SUPPORTED);
    }
    Ok(target)
}

fn guid_device(s: &str) -> Option<&str> {
    let guid = s.strip_prefix(r"\\?\Volume{")?.strip_suffix("}\\")?;
    if guid.len() != 36
        || !guid.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    {
        return None;
    }
    Some(&s[4..s.len() - 1])
}

#[derive(PartialEq, Eq)]
struct Volume {
    guid: String,
    serial: u32,
}

fn volume(letter: u8) -> Result<Volume> {
    if !letter.is_ascii_uppercase() {
        return Err(INVALID_DRIVE);
    }
    let drive = format!("{}:", char::from(letter));
    let device = mount_device(&drive)?;
    let root = wide(&format!("{drive}\\"));
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err(NOT_SUPPORTED);
    }
    let attrs = unsafe { GetFileAttributesW(root.as_ptr()) };
    if attrs == u32::MAX {
        return Err(error());
    }
    if attrs & (DIRECTORY | REPARSE_POINT) != DIRECTORY {
        return Err(NOT_SUPPORTED);
    }
    let mut guid = [0u16; 64];
    if unsafe { GetVolumeNameForVolumeMountPointW(root.as_ptr(), guid.as_mut_ptr(), 64) } == 0 {
        return Err(error());
    }
    let name = terminated(&guid)?;
    if mount_device(guid_device(&name).ok_or(INVALID_DATA)?)? != device {
        return Err(INVALID_DRIVE);
    }
    // Require a registered volume mount point, not just a DOS device alias.
    let mut mounts = vec![0u16; 16384];
    let mut used = 0;
    if unsafe {
        GetVolumePathNamesForVolumeNameW(
            guid.as_ptr(),
            mounts.as_mut_ptr(),
            mounts.len() as u32,
            &mut used,
        )
    } == 0
    {
        return Err(error());
    }
    let names = mounts.get(..used as usize).ok_or(INVALID_DATA)?;
    if !names.split(|&ch| ch == 0).any(|p| p == &root[..3]) {
        return Err(INVALID_DRIVE);
    }
    let mut serial = 0;
    let mut fs = [0u16; 16];
    if unsafe {
        GetVolumeInformationW(
            guid.as_ptr(),
            null_mut(),
            0,
            &mut serial,
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    } == 0
    {
        return Err(error());
    }
    if terminated(&fs)? != "NTFS" {
        return Err(NOT_SUPPORTED);
    }
    Ok(Volume { guid: name, serial })
}

fn read64(bytes: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        bytes
            .get(at..at + 8)
            .ok_or(INVALID_DATA)?
            .try_into()
            .map_err(|_| INVALID_DATA)?,
    ))
}

// RecordLength includes 8-byte padding. V2 and V3 have different parent
// offsets. Do not decode or copy the variable-length file name, the file's
// own reference, timestamps, sizes or security identifiers.
fn consume(buf: &[u8], previous: u64, buckets: &mut [u8], stop: &AtomicBool) -> Result<(u64, u64)> {
    let next = read64(buf, 0)?;
    if next <= previous || buckets.len() != SLOTS {
        return Err(INVALID_DATA);
    }
    let mut rest = &buf[8..];
    let mut count = 0u64;
    while !rest.is_empty() {
        if count % 256 == 0 && stop.load(Ordering::Acquire) {
            return Err(ABORTED);
        }
        let header: &[u8; 8] = rest.first_chunk().ok_or(INVALID_DATA)?;
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let (min, offset) = match u16::from_le_bytes([header[4], header[5]]) {
            2 => (60, 16),
            3 => (76, 24),
            _ => return Err(NOT_SUPPORTED),
        };
        if len < min || len % 8 != 0 || len > rest.len() {
            return Err(INVALID_DATA);
        }
        let (record, tail) = rest.split_at(len);
        if offset == 24 && read64(record, 32)? != 0 {
            return Err(NOT_SUPPORTED);
        }
        let parent = read64(record, offset)?;
        let bucket = buckets.get_mut(slot(parent)).ok_or(INVALID_DATA)?;
        *bucket = bucket.saturating_add(1);
        rest = tail;
        count += 1;
    }
    Ok((next, count))
}

#[repr(C)]
struct MftEnumDataV0 {
    start: u64,
    low_usn: i64,
    high_usn: i64,
}

// Retain a single aligned response page and erase it on all return paths.
struct Page(Vec<u64>);
impl Drop for Page {
    fn drop(&mut self) {
        for slot in &mut self.0 {
            unsafe { std::ptr::write_volatile(slot, 0) };
        }
    }
}

fn check(stop: &AtomicBool, start: Instant) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        Err(ABORTED)
    } else if start.elapsed() >= LIMIT {
        Err(TIMEOUT)
    } else {
        Ok(())
    }
}

pub(super) fn plan(letter: u8, stop: &AtomicBool) -> Result<(Vec<u8>, u64, u32)> {
    let started = Instant::now();
    check(stop, started)?;
    let mount = volume(letter)?;
    // A validated volume GUID without the trailing slash opens the volume.
    // The only operation on this handle is the documented MFT enumeration.
    let name = wide(mount.guid.trim_end_matches('\\'));
    let h = unsafe { CreateFileW(name.as_ptr(), 0x8000_0000, 7, null_mut(), 3, 0, null_mut()) };
    if h as isize == -1 {
        return Err(error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(h) };
    let mut page = Page(vec![0; PAGE_BYTES / 8]);
    let mut buckets = vec![0u8; SLOTS];
    let mut total = 0u64;
    let mut pages = 0u32;
    // No journal needs to be opened or created. Use the whole USN range,
    // including zero. If unsupported, propagate the actual Win32 failure.
    let mut request = MftEnumDataV0 {
        start: 0,
        low_usn: 0,
        high_usn: i64::MAX,
    };
    loop {
        check(stop, started)?;
        let mut used = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                FSCTL_ENUM_USN_DATA,
                (&raw const request).cast(),
                std::mem::size_of_val(&request) as u32,
                page.0.as_mut_ptr().cast(),
                PAGE_BYTES as u32,
                &mut used,
                null_mut(),
            )
        };
        if ok == 0 {
            let code = error();
            if code == HANDLE_EOF {
                break;
            }
            return Err(code);
        }
        check(stop, started)?;
        if used as usize > PAGE_BYTES {
            return Err(INVALID_DATA);
        }
        // The previous check bounds the initialized, borrowed data. No
        // buffer reference leaves this iteration or reaches IPC.
        let buf =
            unsafe { std::slice::from_raw_parts(page.0.as_ptr().cast::<u8>(), used as usize) };
        let (cursor, count) = consume(buf, request.start, &mut buckets, stop)?;
        request.start = cursor;
        total = total.checked_add(count).ok_or(INVALID_DATA)?;
        pages += 1;
        if pages % 8 == 0 {
            thread::sleep(Duration::from_millis(1));
        }
    }
    check(stop, started)?;
    if volume(letter)? != mount {
        return Err(MEDIA_CHANGED);
    }
    check(stop, started)?;
    if total == 0 {
        return Err(INVALID_DATA);
    }
    Ok((buckets, total, mount.serial))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(version: u16, id: u64) -> Vec<u8> {
        let (len, off) = if version == 2 { (64u32, 16) } else { (80, 24) };
        let mut item = vec![0; len as usize];
        item[..4].copy_from_slice(&len.to_le_bytes());
        item[4..6].copy_from_slice(&version.to_le_bytes());
        item[off..off + 8].copy_from_slice(&id.to_le_bytes());
        item
    }
    #[test]
    fn advisory_parent_counts_saturate_and_ignore_other_fields() {
        let id = 0x7234_0000_0001_0001;
        let mut page = 77u64.to_le_bytes().to_vec();
        for i in 0..300 {
            let mut item = record(if i % 2 == 0 { 2 } else { 3 }, id);
            item[8..16].copy_from_slice(&(i as u64).to_le_bytes());
            *item.last_mut().unwrap() = i as u8;
            page.extend(item);
        }
        let mut bins = vec![0u8; SLOTS];
        let stop = AtomicBool::new(false);
        assert_eq!(consume(&page, 0, &mut bins, &stop), Ok((77, 300)));
        assert_eq!(bins[slot(id)], 255);
        assert_eq!(bins.iter().filter(|&&v| v > 0).count(), 1);
    }
    #[test]
    fn malformed_unsupported_and_interrupted_pages_fail_closed() {
        let mut bins = vec![0u8; SLOTS];
        let stop = AtomicBool::new(false);
        let mut page = 22u64.to_le_bytes().to_vec();
        assert_eq!(consume(&page[..7], 0, &mut bins, &stop), Err(INVALID_DATA));
        assert_eq!(consume(&page, 22, &mut bins, &stop), Err(INVALID_DATA));
        page.extend(record(3, 123));
        assert_eq!(consume(&page[..70], 0, &mut bins, &stop), Err(INVALID_DATA));
        page[8 + 32] = 1;
        assert_eq!(consume(&page, 0, &mut bins, &stop), Err(NOT_SUPPORTED));
        page[12] = 4;
        assert_eq!(consume(&page, 0, &mut bins, &stop), Err(NOT_SUPPORTED));
        page[12] = 3;
        for len in [0u32, 16, 72, 79, 88] {
            page[8..12].copy_from_slice(&len.to_le_bytes());
            assert_eq!(consume(&page, 0, &mut bins, &stop), Err(INVALID_DATA));
        }
        stop.store(true, Ordering::Release);
        assert_eq!(plan(b'C', &stop), Err(ABORTED));
        assert!(bins.iter().all(|&b| b == 0));
    }
    #[test]
    fn accepts_only_a_drive_letter_and_exact_volume_guid() {
        for invalid in [0, b'0', b':', b'a', b'\\', 255] {
            assert!(matches!(volume(invalid), Err(INVALID_DRIVE)));
        }
        let name = r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\";
        assert_eq!(
            guid_device(name),
            Some(r"Volume{01234567-89ab-cdef-0123-456789abcdef}")
        );
        assert_eq!(guid_device(&format!("{name}subdir")), None);
        assert_eq!(guid_device(r"\\.\C:"), None);
        assert_eq!(guid_device(r"\\?\Volume{X}\"), None);
        assert_eq!(std::mem::size_of::<MftEnumDataV0>(), 24);
    }
}
