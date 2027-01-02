//! Per-operation control for the native task centre. Only the work executed by
//! run() inherits this context. CopyFileEx receives the handle explicitly so
//! its callback never reaches into the UI or relies on its calling thread.
use super::{
    desktop_conflict::{self, Choice, Replacement},
    history, identity, path_key, shell_operation,
};
use crate::i18n::t;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

#[derive(Default)]
struct State {
    started: bool,
    finished: bool,
    paused: bool,
    #[cfg(test)]
    pause_on_chunk: bool,
    cancelled: bool,
    shell: bool,
    name: String,
    position: usize,
    count: usize,
    completed: usize,
    copied: u64,
    transferred: u64,
    total: u64,
    conflict: Option<Value>,
    answer: Option<bool>,
    all: Option<bool>,
    skipped: HashSet<String>,
    may_number: HashSet<String>,
    recovery: Option<u64>,
}

#[derive(Default)]
struct Shared {
    desktop: Option<desktop_conflict::Prompt>,
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Clone, Default)]
pub struct TransferControl(Arc<Shared>);

thread_local! {
    static CURRENT: RefCell<Option<TransferControl>> = const {RefCell::new(None)};
}

pub(super) fn current() -> Option<TransferControl> {
    CURRENT.with_borrow(Clone::clone)
}

// Called by the journal only after it assigned an actual record ID. Queue
// IDs, source names and completion order are not sufficient to match batches.
pub(super) fn bind_recovery(id: u64) {
    if let Some(control) = current() {
        control.lock().recovery = Some(id);
    }
}

pub(crate) fn transfer_skipped(path: &str) -> bool {
    current().is_some_and(|c| c.lock().skipped.contains(&path_key(Path::new(path))))
}

fn cancelled() -> String {
    t(
        "操作已取消或未全部完成。",
        "The operation was cancelled or only partially completed.",
    )
    .into()
}

pub(super) fn describe(meta: &fs::Metadata) -> String {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
    };
    let label = if meta.file_attributes() & super::ATTR_DIRECTORY != 0 {
        t("文件夹", "Folder").to_owned()
    } else if meta.len() < 1024 {
        format!("{} B", meta.len())
    } else {
        let mut n = meta.len() as f64;
        let mut unit = "B";
        for suffix in ["KB", "MB", "GB", "TB", "PB", "EB"] {
            n /= 1024.;
            unit = suffix;
            if n < 1024. {
                break;
            }
        }
        format!("{n:.1} {unit}")
    };
    let ticks = meta.last_write_time();
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        {
            return label;
        }
    }
    format!(
        "{label} · {:04}-{:02}-{:02} {:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
    )
}

fn changed() -> String {
    t(
        "项目或所在目录已变化，已停止操作。",
        "The item or its folder changed. No action taken.",
    )
    .into()
}

struct Scope<'a>(&'a TransferControl, Option<TransferControl>);
impl Drop for Scope<'_> {
    fn drop(&mut self) {
        CURRENT.replace(self.1.take());
        let mut s = self.0.lock();
        s.finished = true;
        s.paused = false;
        s.shell = false;
        s.conflict = None;
        self.0.0.wake.notify_all();
    }
}

impl TransferControl {
    pub(crate) fn desktop() -> Self {
        Self::with_prompt(desktop_conflict::ask)
    }

    pub(super) fn with_prompt(ask: desktop_conflict::Prompt) -> Self {
        Self(Arc::new(Shared {
            desktop: Some(ask),
            ..Default::default()
        }))
    }
    pub(crate) fn recovery(&self) -> Option<u64> {
        self.lock().recovery
    }
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn run(
        &self,
        operation: impl FnOnce() -> Result<Vec<String>, String>,
    ) -> Result<Vec<String>, String> {
        {
            let mut s = self.lock();
            if s.started {
                return Err(t(
                    "文件操作尚未结束，请稍后再试。",
                    "Wait for the current file operation to finish.",
                )
                .into());
            }
            s.started = true;
        }
        let _scope = Scope(self, CURRENT.replace(Some(self.clone())));
        self.check()?;
        let result = operation();
        if result.is_ok() {
            // A late cancellation may have raced the final atomic rename.
            // Never claim a published item was rolled back.
            self.lock().cancelled = false;
        }
        result
    }
    pub fn status(&self) -> Value {
        let s = self.lock();
        let enabled = !s.finished && !s.cancelled && !s.shell;
        let conflict = &s.conflict;
        json!({
            "name":s.name,"position":s.position,"count":s.count,"completed":s.completed,
            "copied":s.copied,"total":s.total,"transferred":s.transferred,
            "paused":s.paused,"cancelled":s.cancelled,"skipped":s.skipped.len(),
            "canPause":enabled,"canCancel":enabled,"shell":s.shell,"conflict":conflict,
        })
    }
    pub fn pause(&self, paused: bool) {
        let mut s = self.lock();
        if !s.shell && !s.finished && !s.cancelled {
            s.paused = paused;
            self.0.wake.notify_all();
        }
    }
    pub fn cancel(&self) {
        let mut s = self.lock();
        if !s.finished && !s.shell {
            s.cancelled = true;
            s.paused = false;
            s.conflict = None;
            self.0.wake.notify_all();
        }
    }
    pub fn resolve(&self, decision: &str, all: bool) {
        let mut s = self.lock();
        if s.conflict.is_none() {
            return;
        }
        match decision {
            "skip" | "keep" => {
                s.answer = Some(decision == "keep");
                if all {
                    s.all = s.answer;
                }
            }
            "cancel" => {
                s.cancelled = true;
                s.paused = false;
            }
            _ => return,
        }
        s.conflict = None;
        self.0.wake.notify_all();
    }

    fn wait<'a>(&self, mut state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        while !state.cancelled && (state.paused || state.conflict.is_some()) {
            state = self.0.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state
    }
    pub(super) fn check(&self) -> Result<(), String> {
        if self.wait(self.lock()).cancelled {
            Err(cancelled())
        } else {
            Ok(())
        }
    }
    fn conflict(
        &self,
        path: &Path,
        target: &Path,
        existing: Option<&fs::Metadata>,
    ) -> Result<bool, String> {
        let s = self.wait(self.lock());
        if s.cancelled {
            return Err(cancelled());
        }
        if let Some(keep) = s.all {
            return Ok(keep);
        }
        drop(s);
        // Read once on the worker. Polling the conflict never performs I/O.
        let source_info = fs::symlink_metadata(path)
            .as_ref()
            .map(describe)
            .unwrap_or_default();
        let target_info = existing.map(describe).unwrap_or_default();
        let details = json!({"source":path,"target":target,"sourceInfo":source_info,"targetInfo":target_info});
        let mut s = self.wait(self.lock());
        if s.cancelled {
            return Err(cancelled());
        }
        s.answer = None;
        s.conflict = Some(details);
        self.0.wake.notify_all();
        s = self.wait(s);
        s.answer
            .take()
            .filter(|_| !s.cancelled)
            .ok_or_else(cancelled)
    }
    // Ask before creating a staging file. A second root with the same leaf
    // also conflicts, even when neither destination exists on disk yet.
    pub(super) fn plan(
        &self,
        paths: &mut Vec<&Path>,
        destination: &Path,
        moving: bool,
    ) -> Result<Vec<Replacement>, String> {
        let mut desktop = self
            .0
            .desktop
            .map(|ask| desktop_conflict::Batch::new(ask, moving, paths.len() > 1));
        self.lock().count = paths.len();
        let mut keep = Vec::with_capacity(paths.len());
        let mut names = HashSet::new();
        let mut checked = vec![];
        let parent = identity::inspect(destination);
        for (i, &source) in paths.iter().enumerate() {
            self.check()?;
            let leaf = source.file_name().ok_or_else(changed)?;
            let target = destination.join(leaf);
            let name = path_key(Path::new(leaf));
            let existing = match fs::symlink_metadata(&target) {
                Ok(meta) => Some(meta),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(super::copying::copy_error(e)),
            };
            let repeated = names.contains(&name);
            if repeated || existing.is_some() {
                self.item(source, i + 1, 0);
                let original = identity::inspect(source);
                let choice = if let Some(batch) = desktop.as_mut() {
                    batch.decide(source, &target, existing.as_ref(), repeated, parent)?
                } else if self.conflict(source, &target, existing.as_ref())? {
                    Choice::Keep
                } else {
                    Choice::Skip
                };
                match choice {
                    Choice::Skip => {
                        self.lock().skipped.insert(path_key(source));
                        continue;
                    }
                    Choice::Cancel => {
                        // No file has been touched during planning. Closing
                        // the dialog should not look like a failed transfer.
                        paths.clear();
                        return Ok(vec![]);
                    }
                    Choice::Replace => {
                        names.insert(name);
                        continue;
                    }
                    Choice::Keep => {}
                }
                if let Some(id) = original {
                    checked.push((source, id));
                }
            }
            names.insert(name);
            keep.push(source);
        }
        if parent.is_some() && identity::inspect(destination) != parent {
            return Err(changed());
        }
        for (source, id) in checked {
            if identity::inspect(source) != Some(id) {
                return Err(changed());
            }
        }
        *paths = keep;
        self.check()?;
        if let Some(batch) = desktop {
            self.lock().may_number = batch.numbered;
            Ok(batch.replacements)
        } else {
            Ok(vec![])
        }
    }
    pub(super) fn item(&self, path: &Path, position: usize, completed: usize) {
        let mut s = self.lock();
        s.name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        s.position = position;
        s.completed = completed;
        s.transferred = 0;
    }
    pub(super) fn copy_size(&self, total: u64) {
        self.lock().total = total;
    }
    pub(super) fn add_stream_bytes(&self, additional: u64) {
        let mut s = self.lock();
        s.total = s.total.saturating_add(additional);
    }
    pub(super) fn progress(&self, bytes: u64) -> bool {
        let mut s = self.lock();
        s.transferred = bytes;
        #[cfg(test)]
        if std::mem::take(&mut s.pause_on_chunk) {
            s.paused = true;
            self.0.wake.notify_all();
        }
        self.wait(s).cancelled
    }
    pub(super) fn committed(&self, completed: usize, length: u64) {
        let mut s = self.lock();
        s.completed = completed;
        s.copied = s.copied.saturating_add(s.transferred.max(length));
        s.transferred = 0;
    }
    pub(super) fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }
    pub(super) fn may_number(&self, source: &Path) -> bool {
        self.0.desktop.is_none() || self.lock().may_number.contains(&path_key(source))
    }
    pub(super) fn has_skipped(&self) -> bool {
        !self.lock().skipped.is_empty()
    }

    // Windows owns any confirmation UI and cancellation during this call.
    // Never pause a Shell COM callback while it holds Shell-internal locks.
    pub(super) fn shell(
        &self,
        paths: &[&Path],
        target: &Path,
        moving: bool,
        entry: &mut history::Entry,
    ) -> Result<Vec<String>, String> {
        self.check()?;
        entry.count = paths.len();
        entry.source = paths[0].to_string_lossy().into_owned();
        self.item(paths[0], 1, 0);
        {
            let mut s = self.wait(self.lock());
            if s.cancelled {
                return Err(cancelled());
            }
            s.shell = true;
        }
        let result = shell_operation(paths, Some(target), moving, entry, None);
        let mut s = self.lock();
        s.completed = entry.completed;
        s.cancelled = entry.cancelled;
        s.shell = false;
        s.finished = true;
        result
    }
    pub(super) fn shell_progress(&self, name: &Path, left: usize) {
        let mut s = self.lock();
        s.name = name
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        s.completed = s.count.saturating_sub(s.skipped.len() + left);
        s.position = (s.completed + 1).min(s.count);
    }
}

// Same-volume moves are atomic renames, not copy-and-delete. Restrict this
// fast path to stable ordinary local file identities. If any precondition
// fails the entire untouched batch remains eligible for the Shell.
struct Rename {
    path: PathBuf,
    parent: identity::Identity,
    id: identity::Identity,
    folder: bool,
}
impl TransferControl {
    pub(super) fn local_move(
        &self,
        paths: &[&Path],
        target: &Path,
        entry: &mut history::Entry,
    ) -> Option<Result<Vec<String>, String>> {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        };
        let target = identity::canonical(target)?;
        let guard =
            identity::open(&target, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE).ok()?;
        let destination = identity::stable(&guard)?;
        let mut plan = Vec::with_capacity(paths.len());
        let mut reserved = HashSet::new();
        for &source in paths {
            if let Err(e) = self.check() {
                return Some(Err(e));
            }
            let path = identity::canonical(source)?;
            let attrs = path.symlink_metadata().ok()?.file_attributes();
            if !super::copying::regular(attrs & !super::ATTR_DIRECTORY) {
                return None;
            }
            let id = identity::inspect(&path)?;
            let parent = identity::inspect(path.parent()?)?;
            if id.volume != destination.volume || parent.volume != id.volume {
                return None;
            }
            let name = path.file_name()?.to_str()?;
            super::child_path(&target, name).ok()?;
            reserved.insert(path_key(Path::new(name)));
            plan.push(Rename {
                path,
                id,
                parent,
                folder: attrs & super::ATTR_DIRECTORY != 0,
            });
        }
        entry.count = plan.len();
        entry.source = paths.first()?.to_string_lossy().into_owned();
        let mut outputs = Vec::with_capacity(plan.len());
        for (i, item) in plan.iter().enumerate() {
            self.item(&item.path, i + 1, i);
            let result = self.rename(item, &target, destination, &reserved, entry);
            match result {
                Ok(output) => {
                    entry.completed += 1;
                    self.committed(entry.completed, 0);
                    let result = output.to_string_lossy().into_owned();
                    if entry.count == 1 {
                        entry.target.clone_from(&result)
                    }
                    outputs.push(result);
                }
                Err(e) => return Some(Err(e)),
            }
        }
        Some(Ok(outputs))
    }

    fn rename(
        &self,
        item: &Rename,
        target: &Path,
        destination: identity::Identity,
        reserved: &HashSet<String>,
        entry: &mut history::Entry,
    ) -> Result<PathBuf, String> {
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        };
        self.check()?;
        let source = &item.path;
        let parent = source.parent().ok_or_else(changed)?;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let anchor =
            identity::open(parent, FILE_TRAVERSE, share).map_err(super::copying::copy_error)?;
        let file = identity::open(source, DELETE, share).map_err(super::copying::copy_error)?;
        if identity::identify(&anchor) != Some(item.parent)
            || identity::identify(&file) != Some(item.id)
        {
            return Err(changed());
        }
        let name = source.file_name().ok_or_else(changed)?;
        for n in 1..=100_000 {
            self.check()?;
            let candidate = if n == 1 {
                name.to_owned()
            } else {
                super::dissolve::numbered_name(name, item.folder, n)
            };
            if n != 1 && reserved.contains(&path_key(Path::new(&candidate))) {
                continue;
            }
            let output = super::child_path(target, candidate.to_str().ok_or_else(changed)?)?;
            if entry.count == 1 {
                entry.prepare(source, &output)
            }
            if identity::inspect(target) != Some(destination)
                || identity::canonical(target).is_none()
                || identity::canonical(source).as_ref() != Some(source)
            {
                return Err(changed());
            }
            match super::move_handle_no_replace(&file, &output) {
                Ok(()) => return Ok(output),
                Err(e) if super::dissolve::is_collision(&e, target, &candidate) => {
                    if !self.may_number(source) {
                        return Err(changed());
                    }
                    continue;
                }
                Err(e) => return Err(super::copying::copy_error(e)),
            }
        }
        Err(t(
            "无法分配可用的同名编号。",
            "Could not find an unused number for the duplicate name.",
        )
        .to_owned())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{self, transfer_items};
    use std::{
        thread,
        time::{Duration, Instant},
    };

    fn wait_for(c: &TransferControl, condition: impl Fn(&State) -> bool) {
        let limit = Instant::now() + Duration::from_secs(8);
        let mut s = c.lock();
        while !condition(&s) && !s.finished && Instant::now() < limit {
            s =
                c.0.wake
                    .wait_timeout(s, Duration::from_millis(100))
                    .unwrap()
                    .0;
        }
        let matched = condition(&s);
        drop(s);
        if !matched {
            c.cancel();
        }
        assert!(matched, "Unexpected status: {}", c.status());
    }

    fn transfer(
        c: &TransferControl,
        values: Vec<PathBuf>,
        dest: &Path,
        moving: bool,
    ) -> thread::JoinHandle<Result<Vec<String>, String>> {
        let c = c.clone();
        let strings = values
            .into_iter()
            .map(|p| p.to_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        let destination = dest.to_str().unwrap().to_owned();
        thread::spawn(move || {
            c.run(|| {
                transfer_items(
                    &strings,
                    &destination,
                    moving,
                    &mut history::Entry::default(),
                )
            })
        })
    }

    #[test]
    fn decisions_are_scoped_and_never_replace_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let to = root.join("目标");
        fs::create_dir(&to).unwrap();
        let mut sources = vec![];
        for n in ["demo.txt", "demo (2).txt", "existing.txt"] {
            fs::write(root.join(n), b"new").unwrap();
            sources.push(root.join(n));
        }
        for n in ["demo.txt", "existing.txt"] {
            fs::write(to.join(n), b"original").unwrap();
        }
        let ctl = TransferControl::new();
        let worker = transfer(&ctl, sources.clone(), &to, false);
        wait_for(&ctl, |s| s.conflict.is_some());
        assert_eq!(ctl.status()["conflict"]["source"], json!(sources[0]));
        assert!(
            ctl.status()["conflict"]["sourceInfo"]
                .as_str()
                .unwrap()
                .starts_with("3 B · ")
        );
        assert!(
            ctl.status()["conflict"]["targetInfo"]
                .as_str()
                .unwrap()
                .starts_with("8 B · ")
        );
        ctl.pause(true);
        ctl.resolve("keep", true);
        assert!(ctl.status()["paused"] == true && !to.join("demo (2).txt").exists());
        ctl.pause(false);
        let out = worker.join().unwrap().unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(fs::read(to.join("demo.txt")).unwrap(), b"original");
        assert_eq!(fs::read(to.join("existing.txt")).unwrap(), b"original");
        assert_eq!(fs::read(to.join("demo (3).txt")).unwrap(), b"new");
        assert_eq!(fs::read(to.join("existing (2).txt")).unwrap(), b"new");
        let status = ctl.status();
        assert_eq!(status["completed"], 3);
        assert_eq!(status["copied"], 9);
        assert_eq!(status["transferred"], 0);
        assert_eq!(status["canCancel"], false);
        let next = TransferControl::new();
        let worker = transfer(&next, sources, &to, true);
        wait_for(&next, |s| s.conflict.is_some());
        next.resolve("skip", true);
        assert!(worker.join().unwrap().unwrap().is_empty());
        assert_eq!(next.status()["skipped"], 3);
        assert_eq!(fs::read(root.join("demo.txt")).unwrap(), b"new");
        assert_eq!(fs::read_dir(to).unwrap().count(), 5);
    }

    #[test]
    fn paused_conflict_cancellation_does_not_touch_sources_or_other_jobs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let to = root.join("to");
        fs::create_dir(&to).unwrap();
        fs::write(to.join("a"), b"old").unwrap();
        fs::write(root.join("a"), b"a").unwrap();
        fs::write(root.join("b"), b"b").unwrap();
        let c = TransferControl::new();
        let worker = transfer(&c, vec![root.join("a")], &to, true);
        wait_for(&c, |s| s.conflict.is_some());
        c.pause(true);
        let other = TransferControl::new();
        let another = transfer(&other, vec![root.join("b")], &to, false);
        assert_eq!(another.join().unwrap().unwrap().len(), 1);
        c.cancel();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(c.status()["cancelled"], true);
        assert_eq!(other.status()["cancelled"], false);
        assert_eq!(fs::read(root.join("a")).unwrap(), b"a");
        assert_eq!(fs::read(to.join("a")).unwrap(), b"old");
        assert_eq!(fs::read(to.join("b")).unwrap(), b"b");
        assert_eq!(fs::read_dir(to).unwrap().count(), 2);
        assert!(current().is_none());
    }

    #[test]
    fn real_copy_callback_cancels_and_releases_only_its_own_stage() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("large.dat");
        let to = temp.path().join("dst");
        fs::create_dir(&to).unwrap();
        let marker = to.join("unrelated.partial");
        fs::write(&marker, b"unrelated").unwrap();
        fs::write(&source, vec![29u8; 1024 * 1024]).unwrap();
        let c = TransferControl::new();
        c.lock().pause_on_chunk = true;
        let worker = transfer(&c, vec![source.clone()], &to, false);
        wait_for(&c, |s| s.paused);
        assert_eq!(c.status()["total"], 1024 * 1024);
        c.cancel();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(c.status()["cancelled"], true);
        assert_eq!(fs::metadata(&source).unwrap().len(), 1024 * 1024);
        assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
        assert_eq!(fs::read_dir(&to).unwrap().count(), 1);
    }

    #[test]
    fn changed_source_after_conflict_is_not_moved() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("源.txt");
        let dest = temp.path().join("to");
        fs::create_dir(&dest).unwrap();
        fs::write(&src, b"original").unwrap();
        fs::write(dest.join("源.txt"), b"target").unwrap();
        let c = TransferControl::new();
        let worker = transfer(&c, vec![src.clone()], &dest, true);
        wait_for(&c, |s| s.conflict.is_some());
        fs::rename(&src, temp.path().join("saved")).unwrap();
        fs::write(&src, b"replacement").unwrap();
        c.resolve("keep", false);
        assert!(worker.join().unwrap().is_err());
        assert_eq!(fs::read(src).unwrap(), b"replacement");
        assert_eq!(fs::read_dir(dest).unwrap().count(), 1);
    }

    #[test]
    fn a_collision_renamed_move_can_be_undone_without_touching_the_other_file() {
        let _guard = files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let source = root.join("report.txt");
        let dest = root.join("out");
        fs::create_dir(&dest).unwrap();
        fs::write(&source, b"move").unwrap();
        fs::write(dest.join("report.txt"), b"old").unwrap();
        let current = source.to_str().unwrap().to_owned();
        let to = dest.to_str().unwrap().to_owned();
        let ctrl = TransferControl::new();
        let copy = ctrl.clone();
        let worker = thread::spawn(move || copy.run(|| files::transfer(&[current], &to, true)));
        wait_for(&ctrl, |s| s.conflict.is_some());
        ctrl.resolve("keep", false);
        let result = worker.join().unwrap().unwrap();
        assert_eq!(Path::new(&result[0]), dest.join("report (2).txt"));
        let state = files::operations(&json!({"action":"status"})).unwrap();
        assert_eq!(state["items"][0]["id"], state["undoId"]);
        files::operations(&json!({"action":"undo","id":state["undoId"]})).unwrap();
        assert_eq!(fs::read(&source).unwrap(), b"move");
        assert_eq!(fs::read(dest.join("report.txt")).unwrap(), b"old");
        assert_eq!(fs::read_dir(dest).unwrap().count(), 1);
        files::operations(&json!({"action":"clear"})).unwrap();
    }
}
