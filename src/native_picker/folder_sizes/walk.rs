//! Background, interruptible logical sizes. Keep only the ancestors of the
//! current directory. Opening children by name relative to their parent
//! prevents a concurrently replaced junction from redirecting later reads.
use std::{
    fs::{File, OpenOptions},
    mem::{offset_of, size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_DIRECTORY_INFORMATION, FILE_OPEN_NO_RECALL, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, FileDirectoryInformation, NtOpenFile,
            NtQueryDirectoryFile,
        },
    },
    Win32::{
        Foundation::{OBJ_CASE_INSENSITIVE, STATUS_NO_MORE_FILES, UNICODE_STRING},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, GetDriveTypeW, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

const SHARE: u32 = FILE_SHARE_DELETE | FILE_SHARE_READ | FILE_SHARE_WRITE;
const SKIP: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const DEPTH: usize = 128;
const BATCH: usize = 2048;
const QUANTUM: Duration = Duration::from_millis(24);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Progress {
    Continue { bytes: u64 },
    Complete { bytes: u64, partial: bool },
    Unavailable,
    Cancelled,
}

fn safe_stamp(file: &File) -> Option<u64> {
    let m = file.metadata().ok()?;
    (m.is_dir() && m.file_attributes() & SKIP == 0).then(|| m.last_write_time())
}

fn child(parent: &File, name: &[u16], list: bool) -> Option<File> {
    if name.is_empty()
        || name == [46]
        || name == [46, 46]
        || name.iter().any(|&c| matches!(c, 0 | 47 | 58 | 92))
    {
        return None;
    }
    let len = u16::try_from(size_of_val(name)).ok()?;
    let unicode = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: name.as_ptr().cast_mut(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut ios = IO_STATUS_BLOCK::default();
    let mut handle = null_mut();
    let access = SYNCHRONIZE | FILE_READ_ATTRIBUTES | if list { FILE_LIST_DIRECTORY } else { 0 };
    // SAFETY: one counted component only, with the name buffer and parent
    // alive through this synchronous call. Sharing includes rename/delete.
    let status = unsafe {
        NtOpenFile(
            &mut handle,
            access,
            &attrs,
            &mut ios,
            SHARE,
            // FILE_DIRECTORY_FILE rejects FILE_OPEN_NO_RECALL on Windows.
            // Keep the no-recall guarantee and verify the opened object is
            // an ordinary directory with safe_stamp before enumerating it.
            FILE_OPEN_NO_RECALL | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
        )
    };
    if status != 0 || handle.is_null() {
        return None;
    }
    // SAFETY: NtOpenFile returned an owned handle, transferred exactly once.
    let file = unsafe { File::from_raw_handle(handle) };
    safe_stamp(&file)?;
    Some(file)
}

fn open(path: &Path, list: bool) -> Option<File> {
    let mut parts = path.components();
    let Component::Prefix(p) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(drive) = p.kind() else {
        return None;
    };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    let root = [drive as u16, 58, 92, 0];
    // SAFETY: root is a terminated local drive designator. Exclude UNC,
    // mapped network, optical and unavailable drives before probing any item.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) {
        return None;
    }
    let mut parts = parts.peekable();
    let mut file = OpenOptions::new()
        .access_mode(
            FILE_READ_ATTRIBUTES
                | if list && parts.peek().is_none() {
                    FILE_LIST_DIRECTORY
                } else {
                    0
                },
        )
        .share_mode(SHARE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(format!("{}:\\", char::from(drive)))
        .ok()?;
    safe_stamp(&file)?;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return None;
        };
        file = child(
            &file,
            &name.encode_wide().collect::<Vec<_>>(),
            list && parts.peek().is_none(),
        )?;
    }
    Some(file)
}

// No enumeration for a cached entry. The timestamp is a hint for the
// directory's immediate children, not a guarantee about deeper mutations.
pub(super) fn stamp(path: &Path) -> Option<u64> {
    safe_stamp(&open(path, false)?)
}

struct Frame {
    file: File,
    // 8 KiB per level; 64-bit alignment for FILE_DIRECTORY_INFORMATION.
    page: Box<[u64; 1024]>,
    next: usize,
    used: usize,
    started: bool,
}

enum Entry {
    Skip,
    Directory(File),
    Bytes(u64),
    Partial,
}

impl Frame {
    fn new(file: File) -> Self {
        Self {
            file,
            page: Box::new([0; 1024]),
            next: 0,
            used: 0,
            started: false,
        }
    }
    fn advance(&mut self, descend: bool) -> Result<Option<Entry>, ()> {
        if self.next == self.used {
            let mut ios = IO_STATUS_BLOCK::default();
            let cap = size_of_val(self.page.as_ref());
            // SAFETY: synchronous directory handle; the aligned, writable
            // buffer and status block remain alive through the whole query.
            let status = unsafe {
                NtQueryDirectoryFile(
                    self.file.as_raw_handle(),
                    null_mut(),
                    None,
                    null(),
                    &mut ios,
                    self.page.as_mut_ptr().cast(),
                    cap as u32,
                    FileDirectoryInformation,
                    false,
                    null(),
                    !self.started,
                )
            };
            if status == STATUS_NO_MORE_FILES {
                return Ok(None);
            }
            if status != 0 || ios.Information == 0 || ios.Information > cap {
                return Err(());
            }
            self.started = true;
            self.next = 0;
            self.used = ios.Information;
        }
        // Read the variable-length record as bytes. Never assume the buffer
        // beyond Information belongs to the current enumeration.
        let data =
            unsafe { std::slice::from_raw_parts(self.page.as_ptr().cast::<u8>(), self.used) };
        let record = data.get(self.next..).ok_or(())?;
        const NAME: usize = offset_of!(FILE_DIRECTORY_INFORMATION, FileName);
        if record.len() < NAME {
            return Err(());
        }
        let field = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap());
        let next = field(0) as usize;
        let len = field(offset_of!(FILE_DIRECTORY_INFORMATION, FileNameLength)) as usize;
        if len == 0
            || !len.is_multiple_of(2)
            || len > record.len() - NAME
            || (next != 0 && (!next.is_multiple_of(8) || next < NAME + len || next >= record.len()))
        {
            return Err(());
        }
        self.next = if next == 0 {
            self.used
        } else {
            self.next + next
        };
        let name = &record[NAME..NAME + len];
        if name == [46, 0] || name == [46, 0, 46, 0] {
            return Ok(Some(Entry::Skip));
        }
        let flags = field(offset_of!(FILE_DIRECTORY_INFORMATION, FileAttributes));
        if flags & SKIP != 0 {
            return Ok(Some(Entry::Partial));
        }
        if flags & FILE_ATTRIBUTE_DIRECTORY == 0 {
            const END: usize = offset_of!(FILE_DIRECTORY_INFORMATION, EndOfFile);
            let size = i64::from_le_bytes(record[END..END + 8].try_into().unwrap());
            return Ok(Some(
                u64::try_from(size).map_or(Entry::Partial, Entry::Bytes),
            ));
        }
        if !descend {
            return Ok(Some(Entry::Partial));
        }
        // SAFETY: the page is 8-aligned, every checked offset above is
        // aligned to 8 and the file name is an even number of UTF-16 bytes.
        let name = unsafe { std::slice::from_raw_parts(name.as_ptr().cast::<u16>(), len / 2) };
        Ok(Some(
            child(&self.file, name, true).map_or(Entry::Partial, Entry::Directory),
        ))
    }
}

pub(super) struct Scan {
    frames: Vec<Frame>,
    bytes: u64,
    partial: bool,
    terminal: Option<Progress>,
}
impl Scan {
    pub(super) fn new(path: &Path) -> Self {
        let mut result = Self {
            frames: vec![],
            bytes: 0,
            partial: false,
            terminal: None,
        };
        match open(path, true) {
            Some(file) => result.frames.push(Frame::new(file)),
            None => result.terminal = Some(Progress::Unavailable),
        }
        result
    }
    fn finish(&mut self, result: Progress) -> Progress {
        self.frames.clear();
        self.terminal = Some(result);
        result
    }
    pub(super) fn step(&mut self, cancel: impl Fn() -> bool) -> Progress {
        self.step_with_limit(cancel, BATCH)
    }
    fn step_with_limit(&mut self, cancel: impl Fn() -> bool, steps: usize) -> Progress {
        if let Some(state) = self.terminal {
            return state;
        }
        let start = Instant::now();
        for i in 0..steps {
            if cancel() {
                return self.finish(Progress::Cancelled);
            }
            if i != 0 && start.elapsed() >= QUANTUM {
                break;
            }
            let depth = self.frames.len();
            let Some(frame) = self.frames.last_mut() else {
                break;
            };
            match frame.advance(depth < DEPTH) {
                Ok(Some(Entry::Directory(file))) => self.frames.push(Frame::new(file)),
                Ok(Some(Entry::Bytes(n))) => {
                    if let Some(total) = self.bytes.checked_add(n) {
                        self.bytes = total
                    } else {
                        self.partial = true
                    }
                }
                Ok(Some(Entry::Skip)) => {}
                Ok(Some(Entry::Partial)) => self.partial = true,
                Ok(None) => {
                    self.frames.pop();
                }
                Err(()) => {
                    if depth == 1 && !frame.started {
                        return self.finish(Progress::Unavailable);
                    }
                    self.partial = true;
                    self.frames.pop();
                }
            }
        }
        if self.frames.is_empty() {
            self.finish(Progress::Complete {
                bytes: self.bytes,
                partial: self.partial,
            })
        } else {
            Progress::Continue { bytes: self.bytes }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Progress, SKIP, Scan, stamp};
    use std::{
        fs::{self, File, OpenOptions},
        os::windows::{
            ffi::OsStrExt,
            fs::{OpenOptionsExt, symlink_dir},
        },
        path::Path,
    };
    use tempfile::tempdir;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, SetFileAttributesW,
    };
    fn finish(mut scan: Scan) -> Progress {
        for _ in 0..4096 {
            let result = scan.step(|| false);
            if !matches!(result, Progress::Continue { .. }) {
                assert!(scan.frames.is_empty());
                assert_eq!(scan.step(|| false), result);
                return result;
            }
        }
        panic!("background scan did not finish")
    }

    #[test]
    fn empty_missing_and_non_local_are_distinct() {
        let root = tempdir().unwrap();
        assert!(stamp(root.path()).is_some());
        assert_eq!(
            finish(Scan::new(root.path())),
            Progress::Complete {
                bytes: 0,
                partial: false
            }
        );
        let file = root.path().join("ordinary");
        fs::write(&file, "data").unwrap();
        for p in [
            file.as_path(),
            &root.path().join("missing"),
            Path::new("relative"),
            Path::new(r"\\invalid\never\query"),
            Path::new(r"C:relative"),
        ] {
            assert_eq!(stamp(p), None);
            assert_eq!(finish(Scan::new(p)), Progress::Unavailable);
        }
    }

    #[test]
    fn logical_size_counts_hidden_and_locked_files_across_pages() {
        let root = tempdir().unwrap();
        let folder = root.path().join("项目 🏝️").join("archive");
        fs::create_dir_all(&folder).unwrap();
        fs::write(root.path().join("one"), b"a").unwrap();
        let hidden = folder.join("隐藏");
        fs::write(&hidden, b"hidden").unwrap();
        let wide: Vec<u16> = hidden.as_os_str().encode_wide().chain([0]).collect();
        assert_ne!(
            unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) },
            0
        );
        let locked = folder.join("locked");
        File::create(&locked).unwrap().set_len(1027).unwrap();
        let _lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        for i in 0..64u64 {
            let path = folder.join(format!("{i:03} {}", "字".repeat(80)));
            File::create(path).unwrap().set_len(i).unwrap();
        }
        let mut scan = Scan::new(root.path());
        let first = scan.step_with_limit(|| false, 4);
        assert!(matches!(first, Progress::Continue { .. }));
        assert_eq!(
            finish(scan),
            Progress::Complete {
                bytes: 1 + 6 + 1027 + (0..64).sum::<u64>(),
                partial: false
            }
        );
    }

    #[test]
    fn cancellation_releases_live_enumerations() {
        let root = tempdir().unwrap();
        let folder = root.path().join("sample");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("f"), b"data").unwrap();
        let mut scan = Scan::new(&folder);
        assert!(matches!(
            scan.step_with_limit(|| false, 1),
            Progress::Continue { .. }
        ));
        assert_eq!(scan.step(|| true), Progress::Cancelled);
        assert!(scan.frames.is_empty());
        fs::rename(folder, root.path().join("renamed")).unwrap();
    }

    #[test]
    fn unsafe_subtrees_are_never_enumerated() {
        for attr in [
            FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert_ne!(attr & SKIP, 0);
        }
        let root = tempdir().unwrap();
        let target = tempdir().unwrap();
        let link = root.path().join("external");
        fs::write(root.path().join("local.txt"), b"local").unwrap();
        fs::create_dir(target.path().join("sub")).unwrap();
        fs::write(target.path().join("other.txt"), b"not included").unwrap();
        // Windows may disallow unprivileged symlink creation on this host.
        if let Err(err) = symlink_dir(target.path(), &link) {
            assert!(
                matches!(err.raw_os_error(), Some(1314 | 5 | 1 | 50)),
                "{err}"
            );
            return;
        }
        assert_eq!(stamp(&link.join("sub")), None);
        assert_eq!(finish(Scan::new(&link)), Progress::Unavailable);
        assert_eq!(
            finish(Scan::new(root.path())),
            Progress::Complete {
                bytes: 5,
                partial: true
            }
        );
    }
}
