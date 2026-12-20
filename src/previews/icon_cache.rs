//! Shell extraction can take longer than a frame. Retain a bounded set of
//! recent successes; a large directory must never evict the whole desktop.
use std::{
    collections::HashMap,
    path::{Component, Path, Prefix},
};

const MAX_ENTRIES: usize = 800;
const MAX_BYTES: usize = 16 * 1024 * 1024;
#[derive(Default)]
pub(super) struct Icons {
    records: HashMap<String, Record>,
    bytes: usize,
    clock: u64,
}
struct Record {
    version: String,
    uri: String,
    last: u64,
}
impl Icons {
    pub(super) fn get(&mut self, key: &str, version: &str) -> Option<String> {
        let value = self.records.get_mut(key)?;
        if value.version != version {
            return None;
        }
        self.clock = self.clock.wrapping_add(1);
        value.last = self.clock;
        Some(value.uri.clone())
    }
    pub(super) fn put(&mut self, key: String, version: &str, uri: &str) {
        if uri.is_empty() || uri.len() > MAX_BYTES {
            return;
        }
        if let Some(old) = self.records.remove(&key) {
            self.bytes -= old.uri.len();
        }
        while self.records.len() >= MAX_ENTRIES || self.bytes + uri.len() > MAX_BYTES {
            let Some(cold) = self
                .records
                .iter()
                .min_by_key(|(_, v)| v.last)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(old) = self.records.remove(&cold) {
                self.bytes -= old.uri.len();
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.bytes += uri.len();
        self.records.insert(
            key,
            Record {
                version: version.to_owned(),
                uri: uri.to_owned(),
                last: self.clock,
            },
        );
    }
}

// Do not proactively touch remote or removable volumes. A visible request
// still follows the normal Shell icon path.
pub(super) fn local_drive(path: &Path) -> bool {
    let Some(Component::Prefix(p)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = p.kind() else {
        return false;
    };
    if !path.is_absolute() {
        return false;
    }
    let drive = [letter as u16, 58, 92, 0];
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(drive.as_ptr()) == 3 }
}

#[cfg(test)]
mod tests {
    use super::{Icons, MAX_ENTRIES, Path, local_drive};
    #[test]
    fn churn_retains_recent_icons_and_rejects_changed_shortcuts() {
        let mut c = Icons::default();
        c.put("p".into(), "1", "icon");
        for i in 0..MAX_ENTRIES + 80 {
            assert_eq!(c.get("p", "1").as_deref(), Some("icon"));
            c.put(i.to_string(), "v", "file");
        }
        assert!(c.get("0", "v").is_none());
        assert_eq!(c.records.len(), MAX_ENTRIES);
        assert!(c.get("p", "2").is_none());
        c.put("p".into(), "2", "updated");
        assert_eq!(c.get("p", "2").as_deref(), Some("updated"));
        assert_eq!(c.bytes, (MAX_ENTRIES - 1) * 4 + 7);
        assert!(!local_drive(Path::new(r"\\host\share\app.lnk")));
        assert!(!local_drive(Path::new("relative.exe")));
    }
}
