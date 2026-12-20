//! The native browser can remain open during transfers. Filter unpublished
//! output by the exact lifetime and location of our own temporary object,
//! never just by a filename pattern.
use super::path_key;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(crate) struct Pending(PathBuf);
fn key(path: &Path) -> PathBuf {
    let key = path_key(path);
    if let Some(unc) = key.strip_prefix(r"\\?\unc\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    PathBuf::from(key.strip_prefix(r"\\?\").unwrap_or(&key))
}
impl Pending {
    pub(crate) fn track(path: &Path) -> Self {
        let p = key(path);
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(p.clone());
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Release);
        Self(p)
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        let mut list = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = list.iter().position(|p| *p == self.0) {
            list.swap_remove(i);
            COUNT.fetch_sub(1, std::sync::atomic::Ordering::Release);
        }
    }
}
pub(crate) fn writing(path: &str) -> bool {
    // Most rows need no allocation and never take a lock.
    if COUNT.load(std::sync::atomic::Ordering::Acquire) == 0 {
        return false;
    }
    if !path.contains(".qingyu-") && !path.contains(".fileskiff-") {
        return false;
    }
    let path = key(Path::new(path));
    ACTIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|p| path.starts_with(p))
}
#[cfg(test)]
mod tests {
    use super::{Path, Pending, writing};
    #[test]
    fn only_registered_unpublished_paths_are_hidden() {
        let temp = r"D:\test\.qingyu-sample";
        assert!(!writing(temp));
        {
            let _stage = Pending::track(Path::new(temp));
            assert!(writing(r"d:\TEST\.qingyu-sample\sub\part.txt"));
            assert!(!writing(r"D:\test\.qingyu-sample.tmp"));
            assert!(!writing(r"D:\else\.qingyu-sample"));
            assert!(!writing(r"D:\test\.fileskiff-real.partial"));
        }
        assert!(!writing(temp));
        let _copy = Pending::track(Path::new(r"\\?\D:\test\.fileskiff-123.partial"));
        assert!(writing(r"D:\test\.fileskiff-123.partial"));
    }
}
