//! Bounded, read-only NTFS journal replay for the Qingyu index.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString, c_void};
use std::io;
use std::mem::{align_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

const QUERY_USN_JOURNAL: u32 = 0x0009_00f4;
const READ_USN_JOURNAL: u32 = 0x0009_00bb;
const READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x0009_03ab;
const READ_ATTRIBUTES: u32 = 0x80;
const GENERIC_READ: u32 = 0x8000_0000;
const SHARE_ALL: u32 = 7;
const OPEN_EXISTING: u32 = 3;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const DIRECTORY: u32 = 0x10;
const REPARSE_POINT: u32 = 0x400;
const MAX_JOURNAL_SPAN: i64 = 64 * 1024 * 1024;
const MAX_RECORDS: usize = 100_000;
const MAX_DIRECTORIES: usize = 4096;
const MAX_ALIASES: u32 = 256;
const MAX_PATH: usize = 32_768;

const CREATED: u32 = 0x100;
const DELETED: u32 = 0x200;
const SECURITY_CHANGED: u32 = 0x800;
const RENAMED_FROM: u32 = 0x1000;
const RENAMED_TO: u32 = 0x2000;
const BASIC_INFO_CHANGED: u32 = 0x8000;
const HARD_LINK_CHANGED: u32 = 0x1_0000;
const REPARSE_CHANGED: u32 = 0x10_0000;
const CLOSE: u32 = 0x8000_0000;
const DIRECTORY_CHANGES: u32 =
    CREATED | DELETED | SECURITY_CHANGED | RENAMED_FROM | RENAMED_TO | REPARSE_CHANGED;
const FILE_CHANGES: u32 =
    0x77 | BASIC_INFO_CHANGED | SECURITY_CHANGED | REPARSE_CHANGED | 0x86_0000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Checkpoint {
    pub(crate) volume: String,
    pub(crate) root_id: u64,
    pub(crate) journal_id: u64,
    pub(crate) first_usn: i64,
    pub(crate) next_usn: i64,
    pub(crate) lowest_valid_usn: i64,
    pub(crate) read_context: String,
}

impl Checkpoint {
    fn can_read_through(&self, end: &Self) -> bool {
        self.volume == end.volume
            && self.root_id == end.root_id
            && self.read_context == end.read_context
            && self.journal_id != 0
            && self.journal_id == end.journal_id
            && self.next_usn >= end.first_usn.max(end.lowest_valid_usn)
            && end
                .next_usn
                .checked_sub(self.next_usn)
                .is_some_and(|size| (0..=MAX_JOURNAL_SPAN).contains(&size))
    }
}

#[derive(Debug, Default)]
pub(crate) struct ReplayPlan {
    pub(crate) directories: Vec<PathBuf>,
    pub(crate) subtrees: Vec<PathBuf>,
    pub(crate) reparse: Vec<PathBuf>,
    pub(crate) links: Vec<LinkRefresh>,
}

#[derive(Debug)]
pub(crate) struct LinkRefresh {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    pub(crate) modified_unix_ms: Option<i64>,
    pub(crate) attributes: u32,
}

#[derive(Debug)]
struct Record {
    file_id: u64,
    parent_id: u64,
    usn: i64,
    reason: u32,
    attributes: u32,
}

pub(crate) struct Journal {
    root: PathBuf,
    drive: PathBuf,
    serial: u32,
    identity: String,
    root_id: u64,
    drive_id: u64,
    read_context: String,
    drive_handle: OwnedHandle,
    privileged_handle: Option<OwnedHandle>,
}

impl Journal {
    pub(crate) fn open(root: &Path) -> Option<Self> {
        let root = dos_path(root)?;
        let drive = root.components().take(2).collect::<PathBuf>();
        let drive_wide = wide(drive.as_os_str());
        let mut fs_type = [0u16; 16];
        let mut serial = 0;
        let ntfs = unsafe {
            GetVolumeInformationW(
                drive_wide.as_ptr(),
                null_mut(),
                0,
                &mut serial,
                null_mut(),
                null_mut(),
                fs_type.as_mut_ptr(),
                fs_type.len() as u32,
            )
        };
        if ntfs == 0 || terminated(&fs_type)? != [78, 84, 70, 83] {
            return None;
        }
        let mut guid = [0u16; 80];
        if unsafe {
            GetVolumeNameForVolumeMountPointW(
                drive_wide.as_ptr(),
                guid.as_mut_ptr(),
                guid.len() as u32,
            )
        } == 0
        {
            return None;
        }
        let identity = format!(
            "{}{serial:08X}",
            String::from_utf16(terminated(&guid)?).ok()?
        );
        let drive_handle = open_path(&drive, 0).ok()?;
        let drive_info = file_info(&drive_handle)?;
        if drive_info.serial != serial || !drive_info.regular_directory() {
            return None;
        }
        let root_id = if equal_path(&root, &drive) {
            drive_info.id()
        } else {
            let handle = open_path(&root, 0).ok()?;
            let info = file_info(&handle)?;
            if !info.regular_directory()
                || info.serial != serial
                || !equal_path(&final_path(&handle)?, &root)
            {
                return None;
            }
            info.id()
        };

        let (read_context, elevated) = token_context()?;
        let privileged_handle = if elevated {
            let mut device = vec![92, 92, 46, 92];
            device.extend(drive.as_os_str().encode_wide().take(2));
            device.push(0);
            create_handle(&device, GENERIC_READ, 0).ok()
        } else {
            None
        };
        Some(Self {
            root,
            drive,
            identity,
            serial,
            root_id,
            drive_id: drive_info.id(),
            read_context,
            drive_handle,
            privileged_handle,
        })
    }

    pub(crate) fn checkpoint(&self) -> Option<Checkpoint> {
        // Rechecking the named root rejects deleted/replaced folders and drive-letter remaps.
        let handle = open_path(&self.root, 0).ok()?;
        let info = file_info(&handle)?;
        if !info.regular_directory()
            || info.id() != self.root_id
            || info.serial != self.serial
            || !equal_path(&final_path(&handle)?, &self.root)
        {
            return None;
        }
        let mut output = [0u8; 128];
        let size = self
            .privileged_handle
            .as_ref()
            .and_then(|raw| device_io(raw, QUERY_USN_JOURNAL, &[], &mut output).ok())
            .or_else(|| device_io(&self.drive_handle, QUERY_USN_JOURNAL, &[], &mut output).ok())?;
        if size < 56 {
            return None;
        }
        let checkpoint = Checkpoint {
            volume: self.identity.clone(),
            root_id: self.root_id,
            journal_id: u64_at(&output, 0),
            first_usn: u64_at(&output, 8) as i64,
            next_usn: u64_at(&output, 16) as i64,
            lowest_valid_usn: u64_at(&output, 24) as i64,
            read_context: self.read_context.clone(),
        };
        (checkpoint.first_usn >= 0
            && checkpoint.lowest_valid_usn >= 0
            && checkpoint.can_read_through(&checkpoint))
        .then_some(checkpoint)
    }

    pub(crate) fn plan(
        &self,
        prior: &Checkpoint,
        end: &Checkpoint,
        stop: &AtomicBool,
    ) -> Option<ReplayPlan> {
        if stop.load(Ordering::Relaxed)
            || end.root_id != self.root_id
            || end.volume != self.identity
            || end.read_context != self.read_context
            || !prior.can_read_through(end)
        {
            return None;
        }
        let records = self.changes(prior, end, stop)?;
        let mut builder = Planner::from_records(self, &records);
        builder.apply(&records, stop)?;
        let result = builder.finish();
        let current = self.checkpoint()?;
        (current.journal_id == end.journal_id && current.next_usn >= end.next_usn).then_some(result)
    }

    fn changes(
        &self,
        prior: &Checkpoint,
        end: &Checkpoint,
        stop: &AtomicBool,
    ) -> Option<Vec<Record>> {
        let mut records = Vec::new();
        let mut cursor = prior.next_usn;
        if cursor == end.next_usn {
            return Some(records);
        }
        // READ_USN_JOURNAL_DATA_V1. Zero timeout and wait count make the read nonblocking
        // once it catches the cursor captured above.
        let mut input = [0u8; 48];
        input[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        input[32..40].copy_from_slice(&end.journal_id.to_le_bytes());
        input[40] = 2;
        input[42] = 2;
        let mut output = vec![0u8; 256 * 1024];
        let mut input_size = input.len();
        let mut privileged = self.privileged_handle.as_ref();
        while cursor < end.next_usn {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            input[..8].copy_from_slice(&cursor.to_le_bytes());
            let (handle, code) = match privileged {
                Some(handle) => (handle, READ_USN_JOURNAL),
                None => (&self.drive_handle, READ_UNPRIVILEGED_USN_JOURNAL),
            };
            let used = match device_io(handle, code, &input[..input_size], &mut output) {
                Ok(used) => used,
                Err(1 | 5 | 50) if privileged.is_some() => {
                    privileged = None;
                    input_size = input.len();
                    continue;
                }
                Err(87) if input_size == input.len() => {
                    input_size = 40;
                    continue;
                }
                Err(_) => return None,
            };
            let output = output.get(..used)?;
            if output.len() < 8 {
                return None;
            }
            let next = u64_at(output, 0) as i64;
            if next <= cursor {
                return None;
            }
            let mut previous = cursor - 1;
            let mut position = 8;
            while position < output.len() {
                let (record, length) = parse_record(&output[position..])?;
                if record.usn <= previous || record.usn >= next {
                    return None;
                }
                if record.usn >= end.next_usn {
                    break;
                }
                if records.len() >= MAX_RECORDS {
                    return None;
                }
                previous = record.usn;
                records.push(record);
                position += length;
            }
            cursor = next;
        }
        Some(records)
    }

    fn open_id(&self, id: u64) -> Result<OwnedHandle, u32> {
        if id == 0 {
            return Err(87);
        }
        let mut descriptor = FileId {
            size: size_of::<FileId>() as u32,
            kind: 0,
            id,
            reserved: 0,
        };
        let raw = unsafe {
            OpenFileById(
                self.drive_handle.as_raw_handle(),
                &mut descriptor,
                READ_ATTRIBUTES,
                SHARE_ALL,
                null(),
                BACKUP_SEMANTICS | OPEN_REPARSE_POINT,
            )
        };
        own_handle(raw)
    }

    fn resolve_directory(&self, id: u64) -> Result<PathBuf, u32> {
        if id == self.drive_id {
            return Ok(self.drive.clone());
        }
        let handle = self.open_id(id)?;
        let info = self.matches_file(&handle, id).ok_or(5u32)?;
        if info.attributes & DIRECTORY == 0 {
            return Err(5);
        }
        let path = final_path(&handle).ok_or(5u32)?;
        if !within(&path, &self.drive) {
            return Err(5);
        }
        Ok(path)
    }

    fn matches_file(&self, handle: &OwnedHandle, expected: u64) -> Option<FileInformation> {
        let info = file_info(handle)?;
        (info.id() == expected && info.serial == self.serial).then_some(info)
    }

    fn aliases(&self, id: u64, force_refresh: bool) -> Option<Vec<LinkRefresh>> {
        let handle = self.open_id(id).ok()?;
        let before = self.matches_file(&handle, id)?;
        if before.links == 1 && !force_refresh {
            return Some(Vec::new());
        }
        if before.links == 0
            || before.links > MAX_ALIASES
            || before.attributes & (DIRECTORY | REPARSE_POINT) != 0
        {
            return None;
        }
        let path = final_path(&handle)?;
        if !within(&path, &self.drive) {
            return None;
        }

        let native = extended(&path);
        let mut buffer = vec![0u16; 512];
        let handle_find = loop {
            let capacity = buffer.len() as u32;
            let mut length = capacity;
            let found =
                unsafe { FindFirstFileNameW(native.as_ptr(), 0, &mut length, buffer.as_mut_ptr()) };
            if found as isize != -1 {
                break FindHandle(found);
            }
            if error_code() != 234 || length <= capacity || length as usize > MAX_PATH {
                return None;
            }
            buffer.resize(length as usize, 0);
        };

        let mut seen = HashSet::new();
        let mut relevant = Vec::new();
        loop {
            let relative = terminated(&buffer)?;
            if relative.len() < 2
                || relative[0] != 92
                || relative[1] == 92
                || relative.contains(&58)
            {
                return None;
            }
            let mut combined: Vec<u16> = self.drive.as_os_str().encode_wide().take(2).collect();
            combined.extend(relative);
            let alias = dos_path(&PathBuf::from(OsString::from_wide(&combined)))?;
            if !seen.insert(alias.clone()) || seen.len() > before.links as usize {
                return None;
            }
            let alias_handle = open_path(&alias, READ_ATTRIBUTES).ok()?;
            if !before.same_data(&self.matches_file(&alias_handle, id)?) {
                return None;
            }
            if within(&alias, &self.root) {
                relevant.push(alias);
            }

            loop {
                buffer.fill(0);
                let capacity = buffer.len() as u32;
                let mut length = capacity;
                let found =
                    unsafe { FindNextFileNameW(handle_find.0, &mut length, buffer.as_mut_ptr()) };
                if found != 0 {
                    break;
                }
                match error_code() {
                    38 => {
                        let after = self.matches_file(&handle, id)?;
                        if seen.len() != after.links as usize || !before.same_data(&after) {
                            return None;
                        }
                        return Some(
                            relevant
                                .into_iter()
                                .map(|path| LinkRefresh {
                                    path,
                                    size: after.size(),
                                    modified_unix_ms: after.modified(),
                                    attributes: after.attributes,
                                })
                                .collect(),
                        );
                    }
                    234 if length > capacity && length as usize <= MAX_PATH => {
                        buffer.resize(length as usize, 0)
                    }
                    _ => return None,
                }
            }
        }
    }
}

struct Planner<'a> {
    journal: &'a Journal,
    parents: HashMap<u64, HashSet<u64>>,
    directory_deleted: HashSet<u64>,
    created: HashSet<u64>,
    link_changed: HashSet<u64>,
    resolved: HashMap<u64, Result<PathBuf, u32>>,
    reachable: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
    subtrees: HashSet<PathBuf>,
    reparse: HashSet<PathBuf>,
    links: Vec<LinkRefresh>,
}

impl<'a> Planner<'a> {
    fn from_records(journal: &'a Journal, records: &[Record]) -> Self {
        let mut parents: HashMap<u64, HashSet<u64>> = HashMap::new();
        let mut directory_deleted = HashSet::new();
        let mut created = HashSet::new();
        let mut link_changed = HashSet::new();
        for record in records.iter().filter(|r| r.reason & !CLOSE != 0) {
            if record.attributes & DIRECTORY != 0 {
                parents
                    .entry(record.file_id)
                    .or_default()
                    .insert(record.parent_id);
                if record.reason & DELETED != 0 {
                    directory_deleted.insert(record.file_id);
                }
            }
            if record.reason & CREATED != 0 {
                created.insert(record.file_id);
            }
            if record.reason & HARD_LINK_CHANGED != 0 {
                link_changed.insert(record.file_id);
            }
        }
        Self {
            journal,
            parents,
            directory_deleted,
            created,
            link_changed,
            resolved: HashMap::new(),
            reachable: HashSet::new(),
            directories: HashSet::new(),
            subtrees: HashSet::new(),
            reparse: HashSet::new(),
            links: Vec::new(),
        }
    }

    fn apply(&mut self, records: &[Record], stop: &AtomicBool) -> Option<()> {
        let mut touched = HashSet::new();
        let mut checked_links = HashSet::new();
        let mut checked_directories = HashSet::new();
        for record in records.iter().filter(|r| r.reason & !CLOSE != 0) {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if touched.insert(record.parent_id) {
                self.touch_parent(record.parent_id, &mut Vec::new())?;
            }
            if record.attributes & DIRECTORY != 0 {
                if record.reason & DIRECTORY_CHANGES != 0
                    && checked_directories.insert(record.file_id)
                {
                    match self.resolve(record.file_id) {
                        Ok(path) => self.add(path, true)?,
                        Err(2 | 3) => {}
                        Err(_) if self.directory_deleted.contains(&record.file_id) => {}
                        Err(_) => return None,
                    }
                }
            } else {
                let link_change = self.link_changed.contains(&record.file_id);
                let possibly_linked =
                    record.reason & FILE_CHANGES != 0 && !self.created.contains(&record.file_id);
                if (link_change || possibly_linked) && checked_links.insert(record.file_id) {
                    let aliases = self.journal.aliases(record.file_id, link_change)?;
                    for alias in aliases {
                        let parent = alias.path.parent()?.to_owned();
                        self.parents_reachable(&parent)?;
                        self.directories.insert(parent);
                        self.links.push(alias);
                    }
                }
            }
            if self.directories.len() + self.subtrees.len() + self.reparse.len() + self.links.len()
                > MAX_DIRECTORIES
            {
                return None;
            }
        }
        Some(())
    }

    fn resolve(&mut self, id: u64) -> Result<PathBuf, u32> {
        self.resolved
            .entry(id)
            .or_insert_with(|| self.journal.resolve_directory(id))
            .clone()
    }

    fn touch_parent(&mut self, id: u64, stack: &mut Vec<u64>) -> Option<()> {
        let missing = match self.resolve(id) {
            Ok(path) => return self.add(path, false),
            Err(2 | 3) => true,
            Err(_) => false,
        };
        // NTFS can return ERROR_INVALID_PARAMETER for a stale file reference. Only
        // follow its old parents when the retained journal proves it was deleted.
        if !(self.directory_deleted.contains(&id) || missing)
            || stack.len() >= 32
            || stack.contains(&id)
        {
            return None;
        }
        let ancestors = self.parents.get(&id)?.clone();
        stack.push(id);
        for ancestor in ancestors {
            self.touch_parent(ancestor, stack)?;
        }
        stack.pop();
        Some(())
    }

    fn add(&mut self, path: PathBuf, subtree: bool) -> Option<()> {
        if !within(&path, &self.journal.root) {
            return Some(());
        }
        let metadata = std::fs::symlink_metadata(&path).ok()?;
        if metadata.file_attributes() & DIRECTORY == 0 {
            return None;
        }
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            if equal_path(&path, &self.journal.root) {
                return None;
            }
            let parent = path.parent()?.to_owned();
            self.parents_reachable(&parent)?;
            self.reparse.insert(path);
            self.directories.insert(parent);
        } else {
            self.parents_reachable(&path)?;
            if subtree {
                self.subtrees.insert(path);
            } else {
                self.directories.insert(path);
            }
        }
        Some(())
    }

    fn parents_reachable(&mut self, folder: &Path) -> Option<()> {
        let mut checked = Vec::new();
        let mut item = folder;
        loop {
            if self.reachable.contains(item) {
                break;
            }
            if !within(item, &self.journal.root) {
                return None;
            }
            let metadata = std::fs::symlink_metadata(item).ok()?;
            if metadata.file_attributes() & (DIRECTORY | REPARSE_POINT) != DIRECTORY {
                return None;
            }
            checked.push(item.to_owned());
            if equal_path(item, &self.journal.root) {
                // A Windows directory can opt into case-sensitive names. Compare
                // the file reference as well to reject a different sibling that
                // happens to compare equal under ordinary Windows path rules.
                let handle = open_path(item, 0).ok()?;
                let anchor = file_info(&handle)?;
                if !anchor.regular_directory()
                    || anchor.id() != self.journal.root_id
                    || anchor.serial != self.journal.serial
                {
                    return None;
                }
                break;
            }
            item = item.parent()?;
        }
        self.reachable.extend(checked);
        Some(())
    }

    fn finish(self) -> ReplayPlan {
        let mut directories: Vec<_> = self.directories.into_iter().collect();
        let mut subtrees: Vec<_> = self
            .subtrees
            .iter()
            .filter(|path| {
                !path
                    .ancestors()
                    .skip(1)
                    .any(|parent| self.subtrees.contains(parent))
            })
            .cloned()
            .collect();
        let mut reparse: Vec<_> = self.reparse.into_iter().collect();
        directories.sort_by_key(|p| p.as_os_str().len());
        subtrees.sort_by_key(|p| p.as_os_str().len());
        reparse.sort_by_key(|p| p.as_os_str().len());
        ReplayPlan {
            directories,
            subtrees,
            reparse,
            links: self.links,
        }
    }
}

fn parse_record(buffer: &[u8]) -> Option<(Record, usize)> {
    if buffer.len() < 60 {
        return None;
    }
    let length = u32_at(buffer, 0) as usize;
    if length < 60 || length > buffer.len() || !length.is_multiple_of(8) || u16_at(buffer, 4) != 2 {
        return None;
    }
    let name_bytes = u16_at(buffer, 56) as usize;
    let name_offset = u16_at(buffer, 58) as usize;
    // Unprivileged USN requests can omit names entirely. Use the parent file ID instead.
    if name_bytes != 0
        && (!name_bytes.is_multiple_of(2)
            || name_offset < 60
            || !name_offset.is_multiple_of(2)
            || name_offset + name_bytes > length)
    {
        return None;
    }
    let file_id = u64_at(buffer, 8);
    let parent_id = u64_at(buffer, 16);
    if file_id == 0 || parent_id == 0 {
        return None;
    }
    Some((
        Record {
            file_id,
            parent_id,
            usn: u64_at(buffer, 24) as i64,
            reason: u32_at(buffer, 40),
            attributes: u32_at(buffer, 52),
        },
        length,
    ))
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}
fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}
fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn error_code() -> u32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(1) as u32
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn terminated(value: &[u16]) -> Option<&[u16]> {
    value.iter().position(|&c| c == 0).map(|end| &value[..end])
}

fn dos_path(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
        _ => return None,
    };
    if components.next()? != Component::RootDir {
        return None;
    }
    let mut result = PathBuf::from(format!("{}:\\", letter as char));
    for component in components {
        let Component::Normal(name) = component else {
            return None;
        };
        if name.encode_wide().any(|c| c == 0 || c == 58) {
            return None;
        }
        result.push(name);
    }
    Some(result)
}

fn extended(path: &Path) -> Vec<u16> {
    [92, 92, 63, 92]
        .into_iter()
        .chain(path.as_os_str().encode_wide())
        .chain(Some(0))
        .collect()
}

fn compare(left: &[u16], right: &[u16]) -> bool {
    left.len() == right.len()
        && (left.is_empty()
            || unsafe {
                CompareStringOrdinal(
                    left.as_ptr(),
                    left.len() as i32,
                    right.as_ptr(),
                    right.len() as i32,
                    1,
                )
            } == 2)
}

fn equal_path(left: &Path, right: &Path) -> bool {
    let l: Vec<_> = left.as_os_str().encode_wide().collect();
    let r: Vec<_> = right.as_os_str().encode_wide().collect();
    compare(&l, &r)
}

fn within(path: &Path, root: &Path) -> bool {
    let path: Vec<_> = path.as_os_str().encode_wide().collect();
    let root: Vec<_> = root.as_os_str().encode_wide().collect();
    path.get(..root.len()).is_some_and(|p| compare(p, &root))
        && (path.len() == root.len()
            || root.last() == Some(&92)
            || path.get(root.len()) == Some(&92))
}

fn own_handle(raw: *mut c_void) -> Result<OwnedHandle, u32> {
    if raw.is_null() || raw as isize == -1 {
        return Err(error_code());
    }
    // A successful Win32 open transfers this handle to the caller.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn open_path(path: &Path, access: u32) -> Result<OwnedHandle, u32> {
    create_handle(
        &extended(path),
        access,
        BACKUP_SEMANTICS | OPEN_REPARSE_POINT,
    )
}

fn create_handle(path: &[u16], access: u32, flags: u32) -> Result<OwnedHandle, u32> {
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            SHARE_ALL,
            null_mut(),
            OPEN_EXISTING,
            flags,
            0,
        )
    };
    own_handle(raw as *mut c_void)
}

fn final_path(handle: &OwnedHandle) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 512];
    loop {
        let used = unsafe {
            GetFinalPathNameByHandleW(
                handle.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if used == 0 || used > MAX_PATH {
            return None;
        }
        if used < buffer.len() {
            return dos_path(&PathBuf::from(OsString::from_wide(&buffer[..used])));
        }
        buffer.resize(used + 1, 0);
    }
}

fn device_io(
    handle: &OwnedHandle,
    code: u32,
    input: &[u8],
    output: &mut [u8],
) -> Result<usize, u32> {
    let mut used = 0;
    let result = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            code,
            if input.is_empty() {
                null()
            } else {
                input.as_ptr().cast()
            },
            input.len() as u32,
            output.as_mut_ptr().cast(),
            output.len() as u32,
            &mut used,
            null_mut(),
        )
    };
    if result == 0 {
        return Err(error_code());
    }
    Ok(used as usize)
}

#[repr(C)]
#[derive(Default)]
struct FileInformation {
    attributes: u32,
    creation_low: u32,
    creation_high: u32,
    access_low: u32,
    access_high: u32,
    write_low: u32,
    write_high: u32,
    serial: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    id_high: u32,
    id_low: u32,
}

impl FileInformation {
    fn id(&self) -> u64 {
        (u64::from(self.id_high) << 32) | u64::from(self.id_low)
    }
    fn size(&self) -> u64 {
        (u64::from(self.size_high) << 32) | u64::from(self.size_low)
    }
    fn regular_directory(&self) -> bool {
        self.id() != 0 && self.attributes & (DIRECTORY | REPARSE_POINT) == DIRECTORY
    }
    fn same_data(&self, other: &Self) -> bool {
        self.attributes == other.attributes
            && self.links == other.links
            && self.size() == other.size()
            && self.write_low == other.write_low
            && self.write_high == other.write_high
    }
    fn modified(&self) -> Option<i64> {
        let time = (u64::from(self.write_high) << 32) | u64::from(self.write_low);
        (time != 0).then_some(((i128::from(time) - 116_444_736_000_000_000) / 10_000) as i64)
    }
}

fn file_info(handle: &OwnedHandle) -> Option<FileInformation> {
    let mut info = FileInformation::default();
    (unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } != 0).then_some(info)
}

#[repr(C)]
struct FileId {
    size: u32,
    kind: u32,
    id: u64,
    reserved: u64,
}

struct FindHandle(*mut c_void);
impl Drop for FindHandle {
    fn drop(&mut self) {
        unsafe {
            FindClose(self.0);
        }
    }
}

// Replays are valid only for the account and access token that built the snapshot.
fn token_context() -> Option<(String, bool)> {
    const TOKEN_QUERY: u32 = 8;
    let mut raw = null_mut();
    let thread_token = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) };
    if thread_token == 0
        && (error_code() != 1008
            || unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0)
    {
        return None;
    }
    let token = own_handle(raw).ok()?;
    let mut digest = Sha256::new();
    for (class, list) in [(1, false), (2, true), (11, true), (25, false), (30, true)] {
        let bytes = token_bytes(&token, class)?;
        let items = bytes.sids(list)?;
        digest.update([class as u8]);
        digest.update((items.len() as u32).to_le_bytes());
        for item in items {
            digest.update((item.len() as u32).to_le_bytes());
            digest.update(item);
        }
    }
    // Effective privileges also change the folders the current process can see.
    let privileges = token_bytes(&token, 3)?;
    let bytes = privileges.bytes();
    let count = u32_at(bytes.get(..4)?, 0) as usize;
    let records = bytes.get(4..4usize.checked_add(count.checked_mul(12)?)?)?;
    let mut records = records.as_chunks::<12>().0.to_vec();
    records.sort_unstable();
    for item in records {
        digest.update(item);
    }
    let elevated = token_bytes(&token, 20)?;
    let elevated = u32_at(elevated.bytes().get(..4)?, 0) != 0;
    digest.update([elevated as u8]);
    let container = token_bytes(&token, 29)?;
    digest.update(container.bytes().get(..4)?);
    Some((format!("{:x}", digest.finalize()), elevated))
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SidAndAttributes {
    sid: *const u8,
    attributes: u32,
}

struct TokenBytes {
    storage: Vec<usize>,
    bytes: usize,
}

impl TokenBytes {
    fn bytes(&self) -> &[u8] {
        // The data is initialized by GetTokenInformation and still belongs to this allocation.
        unsafe { std::slice::from_raw_parts(self.storage.as_ptr().cast(), self.bytes) }
    }

    fn sids(&self, list: bool) -> Option<Vec<Vec<u8>>> {
        let bytes = self.bytes();
        let (count, offset) = if list {
            (
                u32_at(bytes.get(..4)?, 0) as usize,
                align_of::<SidAndAttributes>(),
            )
        } else {
            (1, 0)
        };
        if count == 0 {
            return Some(Vec::new());
        }
        let entries = bytes
            .get(offset..offset.checked_add(count.checked_mul(size_of::<SidAndAttributes>())?)?)?;
        let mut result = Vec::with_capacity(count);
        for i in 0..count {
            // storage uses native pointer alignment, and the entries were size checked above.
            let entry = unsafe { entries.as_ptr().cast::<SidAndAttributes>().add(i).read() };
            let start = (entry.sid as usize).checked_sub(bytes.as_ptr() as usize)?;
            let header = bytes.get(start..start.checked_add(8)?)?;
            let size = 8 + 4 * header[1] as usize;
            let mut data = bytes.get(start..start.checked_add(size)?)?.to_vec();
            data.extend(entry.attributes.to_le_bytes());
            result.push(data);
        }
        result.sort_unstable();
        Some(result)
    }
}

fn token_bytes(token: &OwnedHandle, class: u32) -> Option<TokenBytes> {
    let mut size = 0;
    unsafe {
        GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size);
    }
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    let mut used = 0;
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            storage.as_mut_ptr().cast(),
            size,
            &mut used,
        )
    };
    (ok != 0 && used <= size).then_some(TokenBytes {
        storage,
        bytes: used as usize,
    })
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        path: *const u16,
        access: u32,
        sharing: u32,
        security: *mut c_void,
        open: u32,
        flags: u32,
        template: isize,
    ) -> isize;
    fn GetVolumeInformationW(
        root: *const u16,
        label: *mut u16,
        label_size: u32,
        serial: *mut u32,
        component: *mut u32,
        flags: *mut u32,
        fs: *mut u16,
        fs_size: u32,
    ) -> i32;
    fn GetVolumeNameForVolumeMountPointW(root: *const u16, name: *mut u16, length: u32) -> i32;
    fn OpenFileById(
        volume: *mut c_void,
        id: *mut FileId,
        access: u32,
        share: u32,
        security: *const c_void,
        flags: u32,
    ) -> *mut c_void;
    fn GetFileInformationByHandle(handle: *mut c_void, info: *mut FileInformation) -> i32;
    fn GetFinalPathNameByHandleW(
        handle: *mut c_void,
        name: *mut u16,
        length: u32,
        flags: u32,
    ) -> u32;
    fn DeviceIoControl(
        handle: *mut c_void,
        code: u32,
        input: *const c_void,
        input_size: u32,
        output: *mut c_void,
        output_size: u32,
        used: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn FindFirstFileNameW(
        path: *const u16,
        flags: u32,
        length: *mut u32,
        name: *mut u16,
    ) -> *mut c_void;
    fn FindNextFileNameW(handle: *mut c_void, length: *mut u32, name: *mut u16) -> i32;
    fn FindClose(handle: *mut c_void) -> i32;
    fn CompareStringOrdinal(
        left: *const u16,
        left_len: i32,
        right: *const u16,
        right_len: i32,
        ignore_case: i32,
    ) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn GetCurrentThread() -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn OpenThreadToken(
        thread: *mut c_void,
        access: u32,
        open_as_self: i32,
        token: *mut *mut c_void,
    ) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        class: u32,
        output: *mut c_void,
        length: u32,
        written: *mut u32,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_or_future_journal_records() {
        let mut data = [0u8; 64];
        data[..4].copy_from_slice(&64u32.to_le_bytes());
        data[4..6].copy_from_slice(&2u16.to_le_bytes());
        data[8..16].copy_from_slice(&17u64.to_le_bytes());
        data[16..24].copy_from_slice(&5u64.to_le_bytes());
        let (record, length) = parse_record(&data).unwrap();
        assert_eq!((record.file_id, record.parent_id, length), (17, 5, 64));
        assert!(parse_record(&data[..63]).is_none());
        data[4] = 3;
        assert!(parse_record(&data).is_none());
        data[4] = 2;
        data[56] = 8;
        data[58] = 60;
        assert!(parse_record(&data).is_none());
    }

    #[test]
    fn rejects_checkpoints_outside_retained_history_or_identity() {
        let start = Checkpoint {
            volume: "volume".into(),
            root_id: 17,
            journal_id: 42,
            first_usn: 1,
            next_usn: 10,
            lowest_valid_usn: 1,
            read_context: "context".into(),
        };
        let mut end = start.clone();
        end.next_usn = 20;
        assert!(start.can_read_through(&end));
        end.lowest_valid_usn = 11;
        assert!(!start.can_read_through(&end));
        end.lowest_valid_usn = 1;
        end.read_context = "other account".into();
        assert!(!start.can_read_through(&end));
        end.read_context = start.read_context.clone();
        end.root_id = 18;
        assert!(!start.can_read_through(&end));
    }

    #[test]
    fn accepts_only_paths_below_the_component_boundary() {
        assert!(within(Path::new(r"D:\Tést\child"), Path::new(r"d:\tÉst")));
        assert!(within(Path::new(r"D:\Tést"), Path::new(r"D:\")));
        assert!(!within(Path::new(r"D:\test-child"), Path::new(r"D:\test")));
        assert!(dos_path(Path::new(r"\\server\share")).is_none());
        assert!(dos_path(Path::new(r"D:\test\..\other")).is_none());
    }
}
