//! The optional Windows archive component exposes the libarchive reader ABI.
//! Restrict format registration to RAR, and let the common index and extraction
//! code validate paths, enforce limits, and create all output files.

use super::{BUFFER, Job, MAX_FILES, Member, Result, Visitor, display};
use crate::i18n::t;
use std::{
    collections::HashSet,
    ffi::c_void,
    fs::File,
    io::{Read, Seek, Write},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::{
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        SystemInformation::GetSystemDirectoryW,
    },
};

type Handle = *mut c_void;
type ReadBlock = unsafe extern "C" fn(Handle, Handle, *mut *const c_void) -> isize;
type Notify = unsafe extern "C" fn(Handle, Handle) -> i32;
type Skip = unsafe extern "C" fn(Handle, Handle, i64) -> i64;

fn unavailable() -> &'static str {
    t(
        "此版本的 Windows 没有可用的 RAR 组件，请使用其他解压工具。",
        "This version of Windows has no compatible RAR reader. Use another archive app.",
    )
}

fn encrypted() -> &'static str {
    t(
        "Windows 自带的 RAR 组件不支持加密压缩包，请用支持密码的解压工具打开。",
        "The Windows RAR reader cannot open encrypted archives. Use an archive app that supports passwords.",
    )
}

struct Library(HMODULE);

impl Library {
    fn load() -> Result<Self> {
        let mut path = [0u16; 32768];
        let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
        let suffix: Vec<u16> = "\\archiveint.dll\0".encode_utf16().collect();
        if length == 0 || length + suffix.len() > path.len() {
            return Err(unavailable().into());
        }
        path[length..length + suffix.len()].copy_from_slice(&suffix);
        // Specify both the absolute path and the dependency search scope.
        let module =
            unsafe { LoadLibraryExW(path.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(unavailable().into());
        }
        Ok(Self(module))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

// Keep the DLL alive for exactly as long as its typed entry points. Missing
// symbols on older Windows versions only disable the RAR feature.
macro_rules! reader_api {
    ($($name:ident: fn($($arg:ty),*) -> $ret:ty;)+) => {
        struct Api {
            _library: Library,
            $($name: unsafe extern "C" fn($($arg),*) -> $ret,)+
        }
        impl Api {
            fn load() -> Result<Self> {
                let library = Library::load()?;
                Ok(Self {
                    $($name: {
                        let symbol = concat!(stringify!($name), "\0");
                        let address = unsafe { GetProcAddress(library.0, symbol.as_ptr()) }
                            .ok_or_else(unavailable)?;
                        unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize,
                                 unsafe extern "C" fn($($arg),*) -> $ret>(address) }
                    },)+
                    _library: library,
                })
            }
        }
    };
}

reader_api! {
    archive_read_new: fn() -> Handle;
    archive_read_free: fn(Handle) -> i32;
    archive_read_support_format_rar: fn(Handle) -> i32;
    archive_read_support_format_rar5: fn(Handle) -> i32;
    archive_read_open2: fn(Handle, Handle, Option<Notify>, ReadBlock, Option<Skip>, Option<Notify>) -> i32;
    archive_read_next_header: fn(Handle, *mut Handle) -> i32;
    archive_read_has_encrypted_entries: fn(Handle) -> i32;
    archive_read_data: fn(Handle, *mut c_void, usize) -> isize;
    archive_entry_is_encrypted: fn(Handle) -> i32;
    archive_entry_pathname_w: fn(Handle) -> *const u16;
    archive_entry_symlink_w: fn(Handle) -> *const u16;
    archive_entry_hardlink_w: fn(Handle) -> *const u16;
    archive_entry_filetype: fn(Handle) -> u16;
    archive_entry_size_is_set: fn(Handle) -> i32;
    archive_entry_size: fn(Handle) -> i64;
}

struct Input<'a> {
    source: &'a mut File,
    job: &'a Job,
    buffer: Vec<u8>,
    error: Option<std::io::Error>,
}

unsafe extern "C" fn read_block(_: Handle, client: Handle, out: *mut *const c_void) -> isize {
    // archive_read_open2 borrows the boxed Input, retained until archive_read_free.
    // The allocation returned through out is valid until the next read.
    let input = unsafe { &mut *client.cast::<Input<'_>>() };
    match input.job.reader(&mut input.source).read(&mut input.buffer) {
        Ok(n) => {
            unsafe {
                *out = input.buffer.as_ptr().cast();
            }
            n as isize
        }
        Err(error) => {
            input.error = Some(error);
            -1
        }
    }
}

struct Reader<'a> {
    api: Api,
    handle: Handle,
    input: Box<Input<'a>>,
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.archive_read_free)(self.handle);
        }
    }
}

impl<'a> Reader<'a> {
    fn open(source: &'a mut File, job: &'a Job) -> Result<Self> {
        source.rewind().map_err(display)?;
        let api = Api::load()?;
        let handle = unsafe { (api.archive_read_new)() };
        if handle.is_null() {
            return Err(unavailable().into());
        }
        let mut input = Box::new(Input {
            source,
            job,
            buffer: vec![0; BUFFER],
            error: None,
        });
        let client = ptr::from_mut(input.as_mut()).cast();
        let reader = Self { api, handle, input };
        unsafe {
            if (reader.api.archive_read_support_format_rar)(handle) != 0
                || (reader.api.archive_read_support_format_rar5)(handle) != 0
            {
                return Err(unavailable().into());
            }
            if (reader.api.archive_read_open2)(handle, client, None, read_block, None, None) != 0 {
                return Err(reader.failure());
            }
        }
        Ok(reader)
    }

    fn failure(&self) -> String {
        if let Some(error) = &self.input.error {
            return error.to_string();
        }
        if unsafe { (self.api.archive_read_has_encrypted_entries)(self.handle) } > 0 {
            return encrypted().into();
        }
        t("Windows 无法读取此 RAR 压缩包，文件可能已损坏或使用了不支持的压缩方式。",
          "Windows cannot read this RAR archive. It may be damaged or use an unsupported compression method.").into()
    }

    fn next(&mut self, ordinal: usize) -> Result<Option<Member>> {
        self.input.job.check()?;
        let mut entry = ptr::null_mut();
        let api = &self.api;
        let status = unsafe { (api.archive_read_next_header)(self.handle, &mut entry) };
        if status == 1 {
            return Ok(None);
        } // ARCHIVE_EOF
        if status != 0 || entry.is_null() {
            return Err(self.failure());
        }
        if ordinal >= MAX_FILES {
            return Err(t(
                "压缩包包含过多条目。",
                "The archive contains too many entries.",
            )
            .into());
        }
        // Entry and string pointers are owned by the reader until the next header.
        unsafe {
            if (api.archive_entry_is_encrypted)(entry) != 0 {
                return Err(encrypted().into());
            }
            let kind = (api.archive_entry_filetype)(entry);
            if !matches!(kind, 0o040000 | 0o100000)
                || !(api.archive_entry_symlink_w)(entry).is_null()
                || !(api.archive_entry_hardlink_w)(entry).is_null()
            {
                return Err(t(
                    "RAR 包含链接或特殊文件，无法安全解压。",
                    "This RAR contains links or special files and cannot be safely extracted.",
                )
                .into());
            }
            let size = (api.archive_entry_size)(entry);
            if size < 0 || (api.archive_entry_size_is_set)(entry) == 0 {
                return Err(t("RAR 条目缺少大小。", "Missing RAR entry size.").into());
            }
            let name = (api.archive_entry_pathname_w)(entry);
            if name.is_null() {
                return Err(self.failure());
            }
            let len = (0..=2048)
                .find(|i| *name.add(*i) == 0)
                .ok_or_else(|| t("RAR 路径过长。", "A path in this RAR archive is too long."))?;
            let path = String::from_utf16(std::slice::from_raw_parts(name, len))
                .map_err(|_| t("RAR 文件名无效。", "Invalid RAR entry name."))?;
            Ok(Some(Member {
                ordinal,
                path,
                is_dir: kind == 0o040000,
                size: size as u64,
                encrypted: false,
            }))
        }
    }

    fn copy_to(&mut self, output: &mut dyn Write) -> Result<()> {
        let mut buffer = [0u8; BUFFER];
        loop {
            self.input.job.check()?;
            let n = unsafe {
                (self.api.archive_read_data)(self.handle, buffer.as_mut_ptr().cast(), buffer.len())
            };
            if n < 0 {
                return Err(self.failure());
            }
            if n == 0 {
                return Ok(());
            }
            output.write_all(&buffer[..n as usize]).map_err(display)?;
        }
    }
}

pub(super) fn list(source: &mut File, job: &Job) -> Result<Vec<Member>> {
    let mut reader = Reader::open(source, job)?;
    let mut members = Vec::new();
    while let Some(member) = reader.next(members.len())? {
        members.push(member);
    }
    Ok(members)
}

pub(super) fn visit(
    source: &mut File,
    ids: &HashSet<usize>,
    job: &Job,
    visitor: &mut Visitor<'_>,
) -> Result<usize> {
    let mut reader = Reader::open(source, job)?;
    let mut count = 0;
    for ordinal in 0.. {
        let Some(member) = reader.next(ordinal)? else {
            break;
        };
        if !member.is_dir && ids.contains(&ordinal) {
            // In a solid RAR5 stream an empty entry can share the next compressed
            // block. Asking Windows to decode that entry would consume the block.
            if member.size == 0 {
                visitor(ordinal, &mut |_| Ok(()))?;
            } else {
                visitor(ordinal, &mut |output| reader.copy_to(output))?;
            }
            count += 1;
            if count == ids.len() {
                break;
            }
        }
    }
    Ok(count)
}
