//! Local NTFS copies. The only object we rename or discard is a duplicate
//! of the new file handle Windows gives us, never a path we looked up later.
mod checkpoint;
mod recovery;
use checkpoint::Slot;
pub(super) use checkpoint::restored;
pub use checkpoint::set_copy_storage;
pub(super) use recovery::Recovery;

use super::{child_path, dissolve, history, identity, move_handle_no_replace, path_key, wide};
use crate::i18n::t;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::c_void,
    fs::File,
    io,
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, BorrowedHandle},
    },
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_LOCK_VIOLATION,
        ERROR_SHARING_VIOLATION, GENERIC_READ, HANDLE,
    },
    Storage::FileSystem::{
        COPY_FILE_FAIL_IF_EXISTS, CopyFileExW, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_INFO,
        FILE_DISPOSITION_INFO_EX, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_STREAM_INFO, FILE_TRAVERSE, FileDispositionInfo, FileDispositionInfoEx,
        FileStreamInfo, FlushFileBuffers, GetFileInformationByHandleEx,
        GetVolumeInformationByHandleW, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        SetFileInformationByHandle,
    },
};

const READ_WRITE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
const COMPLEX: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_SPARSE_FILE
    | FILE_ATTRIBUTE_COMPRESSED
    | FILE_ATTRIBUTE_ENCRYPTED
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

pub(super) fn regular(attributes: u32) -> bool {
    attributes & (COMPLEX | FILE_ATTRIBUTE_DIRECTORY) == 0
}

fn changed() -> String {
    t(
        "项目或所在目录已变化，已停止操作。",
        "The item or its folder changed. No action taken.",
    )
    .into()
}

pub(super) fn copy_error(error: io::Error) -> String {
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => t(
            "文件被占用，请关闭使用它的程序后重试。",
            "The file was in use. Close the app using it and retry.",
        ),
        Some(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) => t(
            "磁盘空间不足，请腾出空间后重试。",
            "Not enough disk space. Free up space and retry.",
        ),
        Some(ERROR_ACCESS_DENIED) => t(
            "访问被拒绝，请检查源文件和目标文件夹的权限。",
            "Access denied. Check permissions for the source file and destination folder.",
        ),
        _ => return error.to_string(),
    }
    .to_owned()
}

fn cancelled() -> String {
    t(
        "操作已取消或未全部完成。",
        "The operation was cancelled or only partially completed.",
    )
    .into()
}

// Only short-lived memory operations take these locks. The WebView can ask
// for progress and cancel even when all ordinary RPC workers are copying.
#[derive(Default)]
struct Current {
    completed: usize,
    position: usize,
    name: String,
    copied: u64,
    total: u64,
}
struct Task {
    id: u64,
    count: usize,
    cancelled: AtomicBool,
    current: Mutex<Current>,
    transferred: AtomicU64,
    control: Option<super::TransferControl>,
}
static ACTIVE: Mutex<Vec<Arc<Task>>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

pub fn cancel_copies() {
    for task in ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        task.request_cancel();
    }
}

pub fn copies_active() -> bool {
    !ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

struct Running(Arc<Task>);
impl Running {
    fn start(count: usize) -> Self {
        let task = Arc::new(Task {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            count,
            cancelled: AtomicBool::new(false),
            current: Mutex::default(),
            transferred: AtomicU64::new(0),
            control: super::transfer_control::current(),
        });
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(task.clone());
        Self(task)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|job| job.id != self.0.id);
    }
}

pub fn copy_status(args: &Value) -> Result<Value, String> {
    let cancel = args
        .get("cancel")
        .map(|id| id.as_u64().filter(|n| *n != 0).ok_or_else(cancelled))
        .transpose()?;
    let jobs = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(Value::Array(
        jobs.iter()
            .map(|job| {
                if cancel == Some(job.id) {
                    job.request_cancel();
                }
                let info = job.current.lock().unwrap_or_else(|e| e.into_inner());
                json!({"id":job.id,"name":info.name,"count":job.count,"completed":info.completed,"position":info.position,
            "bytes":info.copied.saturating_add(job.transferred.load(Ordering::Relaxed)),
            "totalBytes":info.total,"cancelled":job.cancelled.load(Ordering::Acquire)})
            })
            .collect(),
    ))
}

impl Task {
    fn request_cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(control) = &self.control {
            control.cancel();
        }
    }
    fn begin_item(&self, path: &Path, position: usize, completed: usize) {
        if let Some(control) = &self.control {
            control.item(path, position, completed);
        }
        let mut info = self.current.lock().unwrap_or_else(|e| e.into_inner());
        info.position = position;
        info.completed = completed;
        info.copied = info
            .copied
            .saturating_add(self.transferred.swap(0, Ordering::Relaxed));
        info.name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
    }

    fn check(&self) -> Result<(), String> {
        if self
            .control
            .as_ref()
            .is_some_and(|control| control.check().is_err())
        {
            self.cancelled.store(true, Ordering::Release);
        }
        if self.cancelled.load(Ordering::Acquire) {
            Err(cancelled())
        } else {
            Ok(())
        }
    }
}

fn ntfs(file: &File) -> bool {
    let mut name = [0u16; 16];
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    ok != 0 && name.starts_with(&[78, 84, 70, 83, 0])
}

// Marking a file delete-pending also prevents Windows from creating its
// alternate streams. Only arm crash cleanup for a single unnamed stream.
fn single_stream(file: &File) -> bool {
    let mut buf = [0u64; 16];
    let info = buf.as_mut_ptr().cast::<FILE_STREAM_INFO>();
    unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            info.cast(),
            std::mem::size_of_val(&buf) as u32,
        ) != 0
            && (*info).NextEntryOffset == 0
            && (*info).StreamNameLength == 14
    }
}

// A cross-volume destination may not support every named stream. Check the
// stream names and sizes on the actual handles before retiring any old name.
fn same_streams(a: &File, b: &File) -> bool {
    fn list(file: &File) -> Option<Vec<(Vec<u16>, i64)>> {
        let mut buf = vec![0u64; 8192];
        let len = size_of_val(buf.as_slice());
        let start = buf.as_mut_ptr().cast::<u8>();
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStreamInfo,
                start.cast(),
                len as u32,
            )
        } == 0
        {
            return None;
        }
        let mut entries = Vec::new();
        let mut offset = 0;
        while offset + size_of::<FILE_STREAM_INFO>() <= len {
            // The buffer and the beginning of each record are 8-byte aligned.
            let record = unsafe { &*start.add(offset).cast::<FILE_STREAM_INFO>() };
            let bytes = record.StreamNameLength as usize;
            let name = offset + std::mem::offset_of!(FILE_STREAM_INFO, StreamName);
            if bytes == 0 || bytes % 2 != 0 || bytes > len - name || record.StreamSize < 0 {
                return None;
            }
            let units =
                unsafe { std::slice::from_raw_parts(start.add(name).cast::<u16>(), bytes / 2) };
            entries.push((units.to_vec(), record.StreamSize));
            let next = record.NextEntryOffset as usize;
            if next == 0 {
                entries.sort_unstable();
                return Some(entries);
            }
            if next % 8 != 0 || next > len - offset || offset + next < name + bytes {
                return None;
            }
            offset += next;
        }
        None
    }
    if single_stream(a) {
        single_stream(b)
    } else {
        list(a).is_some_and(|streams| list(b).as_ref() == Some(&streams))
    }
}

pub(super) struct Stage {
    file: File,
    armed: bool,
    published: bool,
}

impl Stage {
    fn disposition(&self, delete: bool) -> bool {
        let op = FILE_DISPOSITION_INFO { DeleteFile: delete };
        unsafe {
            SetFileInformationByHandle(
                self.file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const op).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            ) != 0
        }
    }
    fn prepare_rename(&mut self) -> Result<(), String> {
        if self.armed && !self.disposition(false) {
            return Err(copy_error(io::Error::last_os_error()));
        }
        self.armed = false;
        // A delete-pending stream has zero links. Check for one link only
        // after disarming and immediately before publishing the retained file.
        if identity::identify(&self.file).is_none() {
            return Err(changed());
        }
        Ok(())
    }
    pub(super) fn publish(&mut self, dest: &Path) -> io::Result<()> {
        debug_assert!(!self.armed && !self.published);
        move_handle_no_replace(&self.file, &extended(dest))?;
        self.published = true;
        Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if self.published || self.armed || self.disposition(true) {
            return;
        }
        // A read-only source may have propagated the attribute to this
        // private staging handle. Never clear attributes on any other path.
        let flags = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        unsafe {
            SetFileInformationByHandle(
                self.file.as_raw_handle(),
                FileDispositionInfoEx,
                (&raw const flags).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            );
        }
    }
}

#[derive(Default)]
struct Outcome {
    stage: Option<Stage>,
    error: Option<String>,
    reported: u64,
}

enum Tracking<'a> {
    Batch(&'a Task),
    // The observer receives deltas across all streams and returns true to cancel.
    Compare(&'a (dyn Fn(u64) -> bool + Sync)),
}

struct Copy<'a> {
    tracking: Tracking<'a>,
    source: identity::Identity,
    length: u64,
    single_stream: bool,
    outcome: Mutex<Outcome>,
}

fn duplicate(handle: HANDLE) -> Result<File, String> {
    if handle.is_null() || handle as isize == -1 {
        return Err(changed());
    }
    // Windows owns the callback handles for the duration of the call.
    let borrowed = unsafe { BorrowedHandle::borrow_raw(handle) };
    borrowed
        .try_clone_to_owned()
        .map(File::from)
        .map_err(|e| e.to_string())
}

impl Copy<'_> {
    fn begin(&self, source: HANDLE, destination: HANDLE, total: i64) -> Result<Stage, String> {
        if identity::identify(&duplicate(source)?) != Some(self.source) {
            return Err(changed());
        }
        let file = duplicate(destination)?;
        if identity::identify(&file).is_none_or(|id| id == self.source) {
            return Err(changed());
        }
        let mut stage = Stage {
            file,
            armed: false,
            published: false,
        };
        if self.single_stream && total > 0 && total as u64 == self.length {
            stage.armed = stage.disposition(true);
        }
        if let Tracking::Batch(task) = self.tracking
            && total > 0
            && total as u64 > self.length
        {
            let mut current = task.current.lock().unwrap_or_else(|e| e.into_inner());
            current.total = current.total.saturating_add(total as u64 - self.length);
            if let Some(control) = &task.control {
                control.copy_size(current.total);
            }
        }
        Ok(stage)
    }
}

// CopyFileExW invokes this during its synchronous call; the context remains
// on the caller's stack. No allocation or UI dispatch on the chunk fast path.
unsafe extern "system" fn progress(
    total: i64,
    transferred: i64,
    stream_size: i64,
    stream_bytes: i64,
    stream: u32,
    _reason: u32,
    source: HANDLE,
    destination: HANDLE,
    data: *const c_void,
) -> u32 {
    let ctx = unsafe { &*data.cast::<Copy>() };
    let mut result = ctx.outcome.lock().unwrap_or_else(|e| e.into_inner());
    if result.stage.is_none() {
        match ctx.begin(source, destination, total) {
            Ok(stage) => result.stage = Some(stage),
            Err(e) => {
                result.error = Some(e);
                return PROGRESS_CANCEL;
            }
        }
    }
    let bytes = transferred.max(0) as u64;
    let stop = match ctx.tracking {
        Tracking::Batch(task) => {
            if task.control.as_ref().is_some_and(|c| c.progress(bytes)) {
                task.cancelled.store(true, Ordering::Release);
            }
            task.cancelled.load(Ordering::Acquire)
        }
        Tracking::Compare(report) => {
            let delta = bytes.saturating_sub(result.reported);
            result.reported = result.reported.max(bytes);
            report(delta)
        }
    };
    if stop {
        return PROGRESS_CANCEL;
    }
    // The retained first stream is flushed just once after CopyFileExW.
    if stream > 1 && stream_bytes == stream_size && unsafe { FlushFileBuffers(destination) } == 0 {
        result.error = Some(copy_error(io::Error::last_os_error()));
        return PROGRESS_CANCEL;
    }
    if let Tracking::Batch(task) = ctx.tracking {
        task.transferred.store(bytes, Ordering::Relaxed);
    }
    PROGRESS_CONTINUE
}

// Canonical disk paths only. The extended spelling also keeps CopyFileExW
// and FileRenameInfo independent of the legacy MAX_PATH setting.
pub(super) fn extended(path: &Path) -> PathBuf {
    let mut value = std::ffi::OsString::from(r"\\?\");
    value.push(path);
    PathBuf::from(value)
}

fn partial(dir: &Path) -> Result<PathBuf, String> {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    Ok(dir.join(format!(
        ".fileskiff-{:032x}.partial",
        u128::from_le_bytes(nonce)
    )))
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Input {
    path: PathBuf,
    identity: identity::Identity,
    parent: identity::Identity,
    stamp: i64,
    modified: u64,
    len: u64,
}
struct Directory {
    path: PathBuf,
    anchor: File,
    identity: identity::Identity,
    reserved: HashSet<String>,
    numbers: std::collections::HashMap<String, u32>,
}

impl Directory {
    fn open(path: &Path) -> Option<Self> {
        let path = identity::canonical(path)?;
        let anchor = identity::open(&path, FILE_TRAVERSE, READ_WRITE).ok()?;
        if !ntfs(&anchor) || anchor.metadata().ok()?.file_attributes() & COMPLEX != 0 {
            return None;
        }
        Some(Self {
            path,
            identity: identity::identify(&anchor)?,
            anchor,
            reserved: HashSet::new(),
            numbers: Default::default(),
        })
    }
    fn unchanged(&self) -> bool {
        identity::identify(&self.anchor).is_some_and(|id| identity::inspect(&self.path) == Some(id))
            && identity::canonical(&self.path).is_some()
    }
    fn publish(
        &mut self,
        task: &Task,
        part: &mut Stage,
        source: &Path,
        slot: Slot,
    ) -> Result<PathBuf, String> {
        let leaf = source.file_name().ok_or_else(changed)?;
        if !self.unchanged() {
            return Err(changed());
        }
        let start = self.numbers.entry(path_key(Path::new(leaf))).or_insert(1);
        let mut prepared = false;
        for n in *start..=100_000u32 {
            task.check()?;
            let candidate = if n == 1 {
                leaf.to_owned()
            } else {
                dissolve::numbered_name(leaf, false, n)
            };
            if n != 1 && self.reserved.contains(&path_key(Path::new(&candidate))) {
                continue;
            }
            let dest = child_path(&self.path, candidate.to_str().ok_or_else(changed)?)?;
            if !prepared {
                // A crash between this marker and the completion receipt must
                // never authorize a second copy of a file already published.
                slot.publishing()?;
                part.prepare_rename()?;
                prepared = true;
            }
            match part.publish(&dest) {
                Ok(()) => {
                    *start = n + 1;
                    return Ok(dest);
                }
                Err(e) if dissolve::is_collision(&e, &self.path, &candidate) => continue,
                Err(e) => return Err(copy_error(e)),
            }
        }
        Err(t(
            "无法分配可用的同名编号。",
            "Could not find an unused number for the duplicate name.",
        )
        .into())
    }
}

impl Input {
    fn verify(&self, source: &File) -> Result<(), String> {
        if identity::identify(source) != Some(self.identity)
            || identity::canonical(&self.path).as_ref() != Some(&self.path)
        {
            return Err(t("原项目已被替换。", "The original item was replaced.").into());
        }
        let meta = source.metadata().map_err(copy_error)?;
        if identity::change_time(source) != Some(self.stamp)
            || meta.last_write_time() != self.modified
            || !regular(meta.file_attributes())
            || meta.len() != self.len
        {
            return Err(t(
                "项目内容或修改时间已变化。",
                "The item contents or modification time changed.",
            )
            .into());
        }
        Ok(())
    }

    fn guard_parent(&self) -> Result<File, String> {
        let parent = self.path.parent().ok_or_else(changed)?;
        let guard = identity::open(parent, FILE_TRAVERSE, READ_WRITE)
            .ok()
            .filter(|handle| identity::identify(handle) == Some(self.parent))
            .ok_or_else(|| {
                t(
                    "来源目录已变化或无法访问。",
                    "The source folder changed or is unavailable.",
                )
                .to_owned()
            })?;
        Ok(guard)
    }

    fn dispatch(&self, dir: &mut Directory, task: &Task, slot: Slot) -> Result<PathBuf, String> {
        let outcome = partial(&dir.path).and_then(|stage| {
            let _pending = super::staging::Pending::track(&stage);
            self.copy(dir, task, &stage, slot)
        });
        slot.finish(&outcome);
        outcome
    }

    fn copy(
        &self,
        dir: &mut Directory,
        task: &Task,
        staging: &Path,
        slot: Slot,
    ) -> Result<PathBuf, String> {
        task.check()?;
        let _parent = self.guard_parent()?;
        let source =
            identity::open(&self.path, GENERIC_READ, FILE_SHARE_READ).map_err(copy_error)?;
        self.verify(&source)?;
        let meta = source.metadata().map_err(copy_error)?;
        if !dir.unchanged() {
            return Err(changed());
        }
        let mut part = stage_copy(
            &self.path,
            &source,
            staging,
            self.identity,
            self.stamp,
            &meta,
            Tracking::Batch(task),
        )?;
        dir.publish(task, &mut part, &self.path, slot)
    }
}

fn stage_copy(
    path: &Path,
    source: &File,
    staging: &Path,
    id: identity::Identity,
    stamp: i64,
    meta: &std::fs::Metadata,
    tracking: Tracking<'_>,
) -> Result<Stage, String> {
    let input = wide(extended(path));
    let output = wide(extended(staging));
    let ctx = Copy {
        tracking,
        source: id,
        length: meta.len(),
        single_stream: meta.file_attributes() & FILE_ATTRIBUTE_READONLY == 0
            && single_stream(source),
        outcome: Mutex::default(),
    };
    // Never overwrite an existing stage, even if its random name collided.
    // Keep native data-stream copying and never permit EFS decryption.
    let ok = unsafe {
        CopyFileExW(
            input.as_ptr(),
            output.as_ptr(),
            Some(progress),
            (&raw const ctx).cast(),
            ptr::null_mut(),
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    let error = io::Error::last_os_error();
    let outcome = ctx.outcome.into_inner().unwrap_or_else(|e| e.into_inner());
    match ctx.tracking {
        Tracking::Batch(task) => task.check()?,
        Tracking::Compare(report) if report(0) => return Err(cancelled()),
        _ => (),
    }
    if let Some(e) = outcome.error {
        return Err(e);
    }
    if ok == 0 {
        return Err(copy_error(error));
    }
    let part = outcome.stage.ok_or_else(changed)?;
    part.file.sync_all().map_err(copy_error)?;
    let result = part.file.metadata().map_err(copy_error)?;
    if result.len() != meta.len()
        || result.last_write_time() != meta.last_write_time()
        || identity::change_time(source) != Some(stamp)
    {
        return Err(changed());
    }
    Ok(part)
}

// Compare owns the pinned source and directory chain. Keep its operation
// separate from the batch recovery log and never choose a destination here.
pub(super) fn stage_for_sync(
    path: &Path,
    source: &File,
    dir: &Path,
    report: &(dyn Fn(u64) -> bool + Sync),
) -> Result<Stage, String> {
    let id = identity::identify(source).ok_or_else(changed)?;
    let stamp = identity::change_time(source).ok_or_else(changed)?;
    let meta = source.metadata().map_err(copy_error)?;
    let mut part = stage_copy(
        path,
        source,
        &partial(dir)?,
        id,
        stamp,
        &meta,
        Tracking::Compare(report),
    )?;
    part.prepare_rename()?;
    if !regular(part.file.metadata().map_err(copy_error)?.file_attributes())
        || !same_streams(source, &part.file)
    {
        return Err(changed());
    }
    Ok(part)
}

// Decide on the whole batch before the first write. A mixed batch keeps
// its Shell confirmation and progress UI. Never fall back after publication.
pub(super) fn run(
    paths: &[&Path],
    destination: &Path,
    entry: &mut history::Entry,
) -> Option<Result<Vec<String>, String>> {
    if !identity::local(destination) {
        return None;
    }
    let mut dir = Directory::open(destination)?;
    let running = Running::start(paths.len());
    let task = &running.0;
    entry.count = paths.len();
    entry.source = paths.first()?.to_str()?.to_owned();
    let plan = prepare(paths, &mut dir, task);
    if task.cancelled.load(Ordering::Acquire) {
        entry.cancelled = true;
        return Some(Err(cancelled()));
    }
    let inputs = plan?;
    let mut outputs = Vec::with_capacity(paths.len());
    let mut failures = Recovery::new(&dir, &inputs);
    for (index, item) in inputs.into_iter().enumerate() {
        task.begin_item(&item.path, index + 1, entry.completed);
        match item.dispatch(&mut dir, task, failures.slot(index + 1)) {
            Ok(output) => {
                entry.completed += 1;
                if let Some(control) = &task.control {
                    control.committed(entry.completed, item.len);
                }
                let path = output.to_string_lossy().into_owned();
                if entry.count == 1 {
                    entry.target.clone_from(&path);
                }
                outputs.push(path);
            }
            Err(reason) => {
                if task.cancelled.load(Ordering::Acquire) {
                    entry.cancelled = true;
                    // Explicit cancellation retires this initial batch.
                    let _ = failures.discard();
                    return Some(Err(summary(entry.completed, entry.count, &cancelled())));
                }
                failures.record(index + 1, item, reason);
            }
        }
    }
    if entry.completed != entry.count {
        let reason = failures.message(entry.completed, entry.count);
        entry.copy_failures = entry.count - entry.completed;
        entry.recovery = Some(failures);
        return Some(Err(reason));
    }
    let _ = failures.discard();
    Some(Ok(outputs))
}

fn summary(done: usize, total: usize, reason: &str) -> String {
    let text = crate::i18n::fmt!("复制未完成，已完成 {done}/{total} 项。",
        "Copy incomplete. {done} of {total} items copied."; done,total);
    format!("{text} {reason}")
}

fn prepare(paths: &[&Path], dir: &mut Directory, task: &Task) -> Option<Vec<Input>> {
    let mut inputs = Vec::with_capacity(paths.len());
    let mut total = 0u64;
    let mut volumes = HashSet::new();
    let mut parents = std::collections::HashMap::<PathBuf, identity::Identity>::new();
    for &path in paths {
        if task.check().is_err() || !identity::local(path) {
            return None;
        }
        let full = identity::canonical(path)?;
        let folder = full.parent()?;
        let parent = if let Some(id) = parents.get(folder) {
            *id
        } else {
            let id = identity::inspect(folder)?;
            parents.insert(folder.to_owned(), id);
            id
        };
        let name = path.file_name()?.to_str()?;
        child_path(&dir.path, name).ok()?;
        let handle = identity::open(path, 0, READ_WRITE | FILE_SHARE_DELETE).ok()?;
        let attrs = handle.metadata().ok()?;
        let identity = identity::identify(&handle)?;
        if !regular(attrs.file_attributes()) || (volumes.insert(identity.volume) && !ntfs(&handle))
        {
            return None;
        }
        let len = attrs.len();
        inputs.push(Input {
            path: full,
            identity,
            parent,
            stamp: identity::change_time(&handle)?,
            modified: attrs.last_write_time(),
            len,
        });
        total = total.checked_add(len)?;
        dir.reserved.insert(path_key(Path::new(name)));
    }
    task.current.lock().unwrap_or_else(|e| e.into_inner()).total = total;
    if let Some(control) = &task.control {
        control.copy_size(total);
    }
    Some(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::DELETE;

    #[test]
    fn sync_observer_cancellation_discards_only_the_staged_copy() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("source.bin");
        fs::write(&path, vec![42u8; 512 * 1024]).unwrap();
        let input = identity::open(&path, GENERIC_READ, FILE_SHARE_READ).unwrap();
        let total = AtomicU64::new(0);
        let result = stage_for_sync(&path, &input, temp.path(), &|bytes| {
            total.fetch_add(bytes, Ordering::Relaxed);
            total.load(Ordering::Relaxed) != 0
        });
        assert!(result.is_err());
        assert!(total.load(Ordering::Relaxed) > 0);
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        assert_eq!(fs::read(&path).unwrap(), vec![42u8; 512 * 1024]);
    }

    #[test]
    fn numbered_copies_keep_original_streams_and_conflicting_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let from = root.join("input");
        fs::create_dir(&from).unwrap();
        let src = from.join("旅行 🚃.txt");
        let numbered = from.join("旅行 🚃 (2).txt");
        let held = root.join("旅行 🚃.txt");
        let marker = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        let zone = |p: &Path| format!("{}:Zone.Identifier", p.display());
        fs::write(&src, b"content").unwrap();
        fs::write(zone(&src), marker).unwrap();
        fs::write(&numbered, b"").unwrap();
        fs::write(&held, b"keep").unwrap();
        let existing = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held)
            .unwrap();
        let mut entry = history::Entry::default();
        let paths = run(&[src.as_path(), numbered.as_path()], root, &mut entry)
            .unwrap()
            .unwrap();
        drop(existing);
        assert_eq!(entry.completed, 2);
        assert_eq!(Path::new(&paths[0]), root.join("旅行 🚃 (3).txt"));
        assert_eq!(Path::new(&paths[1]), root.join("旅行 🚃 (2).txt"));
        assert_eq!(fs::read(&held).unwrap(), b"keep");
        assert_eq!(fs::read(&src).unwrap(), b"content");
        assert_eq!(fs::read(&paths[0]).unwrap(), b"content");
        assert_eq!(fs::read(zone(Path::new(&paths[0]))).unwrap(), marker);
        assert_eq!(fs::read(&paths[1]).unwrap(), b"");
        assert_eq!(
            fs::metadata(&paths[0]).unwrap().last_write_time(),
            fs::metadata(src).unwrap().last_write_time()
        );
    }

    #[test]
    fn temp_collision_and_changed_source_fail_closed() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source.txt");
        fs::write(&path, b"first").unwrap();
        let mut dir = Directory::open(root.path()).unwrap();
        let run = Running::start(1);
        let input = prepare(&[path.as_path()], &mut dir, &run.0)
            .unwrap()
            .pop()
            .unwrap();
        let unrelated = root.path().join("someone.partial");
        fs::write(&unrelated, b"unrelated").unwrap();
        assert!(
            input
                .copy(&mut dir, &run.0, &unrelated, Slot::default())
                .is_err()
        );
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        fs::rename(&path, root.path().join("renamed.txt")).unwrap();
        fs::write(&path, b"first").unwrap();
        let stage = partial(root.path()).unwrap();
        assert!(
            input
                .copy(&mut dir, &run.0, &stage, Slot::default())
                .is_err()
        );
        assert!(!stage.exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
    }

    #[test]
    fn error_after_first_item_retains_just_the_completed_copy() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("good.dat");
        let busy = root.path().join("busy.dat");
        let to = root.path().join("to");
        fs::create_dir(&to).unwrap();
        fs::write(&good, b"keep").unwrap();
        fs::write(&busy, b"busy").unwrap();
        let _writer = fs::OpenOptions::new().write(true).open(&busy).unwrap();
        let mut entry = history::Entry::default();
        assert!(run(&[&good, &busy], &to, &mut entry).unwrap().is_err());
        assert_eq!((entry.completed, entry.count), (1, 2));
        assert_eq!(fs::read(to.join("good.dat")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(to).unwrap().count(), 1);
    }

    #[test]
    fn copy_error_explains_locks_permissions_and_space_without_hiding_unknown_errors() {
        let describe = |code| copy_error(io::Error::from_raw_os_error(code));
        assert_eq!(describe(32), describe(33));
        assert_eq!(describe(39), describe(112));
        for code in [32, 112, 5] {
            assert!(!describe(code).contains("os error"));
        }
        assert_eq!(describe(123), io::Error::from_raw_os_error(123).to_string());
    }

    #[test]
    fn cancel_only_discards_the_owned_stage() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("source.txt");
        fs::write(&src, b"source").unwrap();
        let source = File::open(&src).unwrap();
        let path = partial(root.path()).unwrap();
        let stage = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .open(&path)
            .unwrap();
        let one = Running::start(1);
        let other = Running::start(1);
        let ctx = Copy {
            tracking: Tracking::Batch(&one.0),
            source: identity::identify(&source).unwrap(),
            length: 6,
            single_stream: false,
            outcome: Mutex::default(),
        };
        let call = || unsafe {
            progress(
                6,
                1,
                6,
                1,
                1,
                0,
                source.as_raw_handle(),
                stage.as_raw_handle(),
                (&raw const ctx).cast(),
            )
        };
        assert_eq!(call(), PROGRESS_CONTINUE);
        copy_status(&json!({"cancel":one.0.id})).unwrap();
        assert_eq!(call(), PROGRESS_CANCEL);
        assert!(other.0.check().is_ok());
        drop(ctx);
        drop(stage);
        assert!(!path.exists());
        assert_eq!(fs::read(&src).unwrap(), b"source");
    }
}
