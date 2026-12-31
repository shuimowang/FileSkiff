//! Per-profile high-water mark for the main window's upgrade notice.
use super::{CURRENT, Version};
use crate::{files::identity, preferences::WriteLock, profile_cleanup::plain_stream};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ};

pub(crate) const FILE_NAME: &str = "release-seen.txt";
const PREFIX: &str = "FileSkiff.ReleaseSeen/1\n";
const MAX_BYTES: u64 = 512;

fn read(file: &File) -> Option<Version> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES || !plain_stream(file, false) {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 != meta.len() {
        return None;
    }
    Version::parse(text.strip_prefix(PREFIX)?).ok()
}

pub(crate) fn owns(file: &File) -> bool {
    read(file).is_some()
}

/// Pass the installation state captured before setup can save its first settings.
/// Record fresh installs too so dismissing setup never triggers a delayed notice.
pub(crate) fn claim(storage: &Path, existing_install: bool) -> bool {
    advance(storage, CURRENT).is_some() && existing_install
}

// Only the process that successfully publishes a higher version may show it.
// Unknown or unwritable data must stay untouched and never cause repeated prompts.
fn advance(storage: &Path, version: &str) -> Option<()> {
    let current = Version::parse(version).ok()?;
    let path = identity::canonical(storage)?.join(FILE_NAME);
    let _lock = WriteLock::acquire(&path).ok()?;
    let open = || identity::open(&path, FILE_READ_DATA, FILE_SHARE_READ | FILE_SHARE_DELETE);
    let stamp = |file: &File| Some((identity::identify(file)?, identity::change_time(file)?));
    let previous = match open() {
        Ok(file) => {
            let before = stamp(&file)?;
            if !current.cmp_precedence(&read(&file)?).is_gt() {
                return None;
            }
            Some(before)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let mut tmp = tempfile::Builder::new()
        .prefix(".release-seen-")
        .tempfile_in(storage)
        .ok()?;
    write!(tmp, "{PREFIX}{current}").ok()?;
    tmp.as_file().sync_all().ok()?;
    if let Some(before) = previous {
        if stamp(&open().ok()?)? != before {
            return None;
        }
        tmp.persist(&path).ok()?;
    } else {
        tmp.persist_noclobber(&path).ok()?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf, thread};

    #[test]
    fn fresh_install_stays_quiet_after_setup_but_legacy_profiles_get_one_notice() {
        let fresh = tempfile::tempdir().unwrap();
        assert!(!claim(fresh.path(), false));
        assert!(!claim(fresh.path(), true));
        assert!(!fresh.path().join("settings.json").exists());

        let legacy = tempfile::tempdir().unwrap();
        let settings = legacy.path().join("settings.json");
        fs::write(&settings, b"keep unchanged").unwrap();
        assert!(claim(legacy.path(), true));
        assert!(!claim(legacy.path(), true));
        assert_eq!(fs::read(settings).unwrap(), b"keep unchanged");
    }

    #[test]
    fn numeric_prereleases_advance_once_and_downgrades_never_move_the_marker_back() {
        let dir = tempfile::tempdir().unwrap();
        let next = |version| advance(dir.path(), version).is_some();
        assert!(next("2.0.0-preview.9"));
        assert!(next("2.0.0-preview.10"));
        assert!(!next("2.0.0-preview.10+rebuild"));
        assert!(!next("2.0.0-preview.9"));
        assert!(!next("2.0.0-preview.10"));
        assert!(next("2.0.0"));
        assert!(!next("2.0.0-preview.156"));
    }

    #[test]
    fn concurrent_windows_share_one_claim() {
        let dir = tempfile::tempdir().unwrap();
        let count = thread::scope(|scope| {
            let jobs: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| claim(dir.path(), true)))
                .collect();
            jobs.into_iter()
                .filter_map(|job| job.join().unwrap().then_some(()))
                .count()
        });
        assert_eq!(count, 1);
    }

    #[test]
    fn only_owned_markers_are_removed_with_settings() {
        let dir = tempfile::tempdir().unwrap();
        let root = PathBuf::from(crate::clean_path(dir.path())).join("QingyuExplorer");
        let storage = root.join("Rust");
        let scoped = storage.join("Scopes/0123456789ABCDEF01234567");
        fs::create_dir_all(&scoped).unwrap();
        let foreign = scoped.join(FILE_NAME);
        fs::write(&foreign, "1.0.0").unwrap();
        assert!(!claim(&scoped, true));
        assert!(claim(&storage, true));
        let marker = storage.join(FILE_NAME);
        let plan = crate::profile_cleanup::inspect_at(&root).unwrap();
        plan.apply(true, false, false).unwrap();
        assert!(marker.exists());
        plan.apply(false, true, false).unwrap();
        assert!(!marker.exists());
        assert_eq!(fs::read_to_string(foreign).unwrap(), "1.0.0");
    }
}
