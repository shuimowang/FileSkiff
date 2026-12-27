//! Per-request accelerator for large selections. Never persist entries
//! across invocations or recursively enumerate a parent directory.
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

const MIN_RUN: usize = 12;
const MAX_READ: usize = 40_000;
const MAX_NAMES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Probe {
    parent: PathBuf,
    run: usize,
    inspected: usize,
    names: HashMap<OsString, u32>,
}
impl Probe {
    pub(super) fn exact(&mut self, path: &Path, remaining: usize) -> Option<u32> {
        let parent = path.parent()?;
        let name = path.file_name()?;
        if parent != self.parent {
            self.names.clear();
            self.parent = parent.to_owned();
            self.run = 0;
        }
        self.run += 1;
        // Do not penalize single paths, scattered inputs or sparse batches
        // in very large folders. Only inspect a bounded prefix, once per run.
        if self.run == MIN_RUN && remaining >= 20 && self.inspected < MAX_READ {
            self.populate(remaining);
        }
        self.names.remove(name)
    }
    fn populate(&mut self, remaining: usize) {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        // Only enumerate local, non-redirected folders. The regular per-path
        // lookup handles links, short aliases, case changes and every miss.
        if !crate::files::identity::local(&self.parent)
            || crate::files::identity::canonical(&self.parent).is_none()
        {
            return;
        }
        let Ok(entries) = fs::read_dir(&self.parent) else {
            return;
        };
        let cap = (MAX_READ - self.inspected).min(remaining.saturating_mul(2).max(128));
        let mut bytes = 0usize;
        for entry in entries.take(cap) {
            self.inspected += 1;
            let Ok(entry) = entry else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            let attrs = meta.file_attributes();
            if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue;
            }
            let name = entry.file_name();
            bytes = bytes.saturating_add(name.len());
            if bytes > MAX_NAMES {
                break;
            }
            self.names.insert(name, attrs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_runs_and_nonmatching_spellings_use_the_individual_probe() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Alpha.txt");
        fs::write(&file, b"original").unwrap();
        let mut probe = Probe::default();
        for _ in 0..MIN_RUN - 1 {
            assert!(probe.exact(&file, 100).is_none());
        }
        assert_eq!(probe.inspected, 0);
        assert!(probe.exact(&dir.path().join("alpha.txt"), 100).is_none());
        if crate::files::identity::canonical(dir.path()).is_some() {
            assert!(probe.exact(&file, 100).is_some());
            assert!(probe.exact(&file, 100).is_none());
        }
        assert!(probe.exact(&dir.path().join("missing.txt"), 100).is_none());
        assert_eq!(fs::read(file).unwrap(), b"original");
    }
}
