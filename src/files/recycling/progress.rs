//! The Shell reports units of work, not file sizes. Track logical sizes of
//! requested roots separately and credit them once, only after confirmation.
use crate::{files::path_key, i18n::t};
use std::{
    collections::HashMap,
    fs::Metadata,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Default, Clone)]
pub(crate) struct Snapshot {
    pub name: String,
    pub total: usize,
    pub checked: usize,
    pub completed: usize,
    pub failed: usize,
    pub bytes: u64,
    pub total_bytes: u64,
    /// Includes roots whose metadata has not been checked yet.
    pub unknown: usize,
    pub completed_unknown: usize,
    pub estimated: bool,
    pub shell_fraction: Option<f32>,
    pub stopping: bool,
}

struct Pending {
    bytes: Option<u64>,
    started: bool,
    rejected: bool,
}

#[derive(Default)]
struct State {
    view: Snapshot,
    estimates: HashMap<String, u64>,
    pending: HashMap<String, Pending>,
    retry: HashMap<String, (PathBuf, String)>,
    unmatched_rejection: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Progress {
    state: Arc<Mutex<State>>,
    pub(in crate::files) system_dialog: bool,
}

impl Progress {
    pub(super) fn system_dialog() -> Self {
        Self {
            system_dialog: true,
            ..Default::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.lock().view.clone()
    }

    /// Only complete folder-size snapshots belong here. A partial scan is a
    /// lower bound and must not be presented as the size of an entire tree.
    pub(crate) fn estimate(&self, path: &str, bytes: u64) {
        let mut state = self.lock();
        if state.view.total == 0 {
            state.estimates.insert(path_key(Path::new(path)), bytes);
        }
    }

    pub(crate) fn cancel(&self) {
        self.lock().view.stopping = true;
    }

    pub(in crate::files) fn stopping(&self) -> bool {
        self.lock().view.stopping
    }

    pub(super) fn begin(&self, total: usize) -> Result<(), String> {
        let mut state = self.lock();
        if state.view.total != 0 {
            return Err(t(
                "文件操作尚未结束，请稍后再试。",
                "Wait for the current file operation to finish.",
            )
            .into());
        }
        state.view.total = total;
        state.view.unknown = total;
        Ok(())
    }

    pub(super) fn checking(&self, path: &Path) -> bool {
        let mut state = self.lock();
        if state.view.stopping {
            return false;
        }
        state.view.name = path.to_string_lossy().into_owned();
        true
    }

    pub(super) fn checked(&self, path: &Path, meta: Option<&Metadata>, eligible: bool) {
        let key = path_key(path);
        let mut state = self.lock();
        // Never follow a junction or charge the size of a shortcut's target.
        let bytes = meta.and_then(|m| {
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                None
            } else if m.is_dir() {
                let estimate = state.estimates.remove(&key);
                state.view.estimated |= estimate.is_some();
                estimate
            } else {
                Some(m.len())
            }
        });
        let s = &mut state.view;
        s.checked += 1;
        if let Some(n) = bytes {
            s.total_bytes = s.total_bytes.saturating_add(n);
            s.unknown = s.unknown.saturating_sub(1);
        }
        if eligible {
            state.pending.insert(
                key,
                Pending {
                    bytes,
                    started: false,
                    rejected: false,
                },
            );
        } else {
            s.failed += 1;
        }
    }

    pub(super) fn guard_retry(&self, path: &Path, token: &str) {
        self.lock()
            .retry
            .insert(path_key(path), (path.to_owned(), token.to_owned()));
    }

    /// A queued retry is not authorization to delete a replacement. Reject
    /// unidentifiable or unexpected sources. Never hold the UI lock over I/O.
    pub(in crate::files) fn retry_matches(&self, path: Option<&Path>) -> bool {
        let state = self.lock();
        if state.retry.is_empty() {
            return true;
        }
        let Some(path) = path else { return false };
        let Some((requested, token)) = state.retry.get(&path_key(path)).cloned() else {
            return false;
        };
        drop(state);
        super::stamp_as(path, &requested).as_ref() == Some(&token)
    }

    /// Stop before a new Shell item, never in the middle of a committed move.
    pub(in crate::files) fn starting(&self, path: Option<&Path>) -> bool {
        let mut state = self.lock();
        if state.view.stopping {
            return false;
        }
        if let Some(path) = path {
            state.view.name = path.to_string_lossy().into_owned();
            if let Some(root) = state.pending.get_mut(&path_key(path)) {
                root.started = true;
            }
        }
        true
    }

    pub(in crate::files) fn completed(&self, path: &Path) {
        let mut state = self.lock();
        let key = path_key(path);
        if state.pending.get(&key).is_some_and(|root| root.rejected) {
            return;
        }
        if let Some(root) = state.pending.remove(&key) {
            let s = &mut state.view;
            s.completed += 1;
            if let Some(bytes) = root.bytes {
                s.bytes = s.bytes.saturating_add(bytes);
            } else {
                s.completed_unknown += 1;
            }
        }
    }

    pub(in crate::files) fn rejected(&self, path: Option<&Path>) {
        let mut state = self.lock();
        if let Some(path) = path
            && let Some(root) = state.pending.get_mut(&path_key(path))
        {
            root.rejected = true;
        } else {
            // An unmatched failure cannot be assigned to one root. Explicit
            // successes still count, but do not infer others from absence.
            state.unmatched_rejection = true;
        }
    }

    pub(super) fn confirm_missing(&self, path: &Path) -> bool {
        let state = self.lock();
        if state.unmatched_rejection
            || state
                .pending
                .get(&path_key(path))
                .is_none_or(|p| p.rejected)
        {
            return false;
        }
        drop(state);
        if std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            self.completed(path);
            return true;
        }
        false
    }

    pub(in crate::files) fn units(&self, total: u32, done: u32) {
        self.lock().view.shell_fraction =
            (total != 0).then(|| done.min(total) as f32 / total as f32);
    }

    pub(super) fn pending(&self, path: &Path) -> Option<bool> {
        self.lock()
            .pending
            .get(&path_key(path))
            .map(|root| root.started)
    }

    pub(super) fn failed(&self, path: &Path) {
        let mut state = self.lock();
        if state.pending.remove(&path_key(path)).is_some() {
            state.view.failed += 1;
        }
    }

    pub(super) fn finish(&self) -> Snapshot {
        let mut state = self.lock();
        let pending = std::mem::take(&mut state.pending);
        let estimates = std::mem::take(&mut state.estimates);
        let retry = std::mem::take(&mut state.retry);
        let result = state.view.clone();
        // Do not keep large maps alive with the last frame of the dialog.
        drop(state);
        drop((pending, estimates, retry));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_confirmed_roots_contribute_sizes_and_unknown_is_not_empty() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("测试 file.txt");
        let cached = temp.path().join("cached");
        let unknown = temp.path().join("unknown");
        let empty = temp.path().join("empty");
        fs::write(&file, b"abc").unwrap();
        for path in [&cached, &unknown, &empty] {
            fs::create_dir(path).unwrap();
        }
        let ui = Progress::default();
        let worker = ui.clone();
        ui.estimate(cached.to_str().unwrap(), 100);
        ui.estimate(empty.to_str().unwrap(), 0);
        // A stale folder estimate cannot override a regular file's metadata.
        ui.estimate(file.to_str().unwrap(), 500);
        worker.begin(4).unwrap();
        assert_eq!(ui.snapshot().unknown, 4);
        for root in [&file, &cached, &unknown, &empty] {
            worker.checked(root, Some(&fs::symlink_metadata(root).unwrap()), true);
        }
        let s = ui.snapshot();
        assert_eq!(
            (s.total, s.checked, s.total_bytes, s.unknown),
            (4, 4, 103, 1)
        );
        assert!(s.estimated);
        assert!(worker.starting(Some(&cached)));
        worker.completed(&cached.join("child"));
        worker.units(80, 40);
        let s = ui.snapshot();
        assert_eq!(s.name, cached.to_str().unwrap());
        assert_eq!(s.shell_fraction, Some(0.5));
        assert_eq!((s.completed, s.bytes), (0, 0));
        worker.completed(&cached);
        worker.completed(&cached);
        worker.completed(&empty);
        let s = ui.snapshot();
        assert_eq!((s.completed, s.bytes, s.completed_unknown), (2, 100, 0));
        worker.completed(&unknown);
        worker.completed(&file);
        worker.units(0, 1);
        let s = worker.finish();
        assert_eq!(s.shell_fraction, None);
        assert_eq!((s.completed, s.bytes, s.completed_unknown), (4, 103, 1));
    }

    #[test]
    fn stop_allows_an_in_flight_confirmation_but_keeps_the_next_item_pending() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let next = temp.path().join("next");
        let ui = Progress::default();
        let worker = ui.clone();
        worker.begin(2).unwrap();
        for file in [&first, &next] {
            fs::write(file, b"abc").unwrap();
            worker.checked(file, Some(&fs::symlink_metadata(file).unwrap()), true);
        }
        assert!(worker.starting(Some(&first)));
        assert_eq!(worker.pending(&first), Some(true));
        ui.cancel();
        worker.completed(&first);
        assert!(!worker.starting(Some(&next)));
        assert_eq!(worker.pending(&next), Some(false));
        let s = ui.snapshot();
        assert_eq!((s.completed, s.bytes, s.failed), (1, 3, 0));
        assert!(s.stopping);
    }
}
