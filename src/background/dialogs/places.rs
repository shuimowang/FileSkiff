//! Short-lived Save As suggestions. The owner is the verified application
//! window, not the title of a browser tab or a process name. Only a directory
//! explicitly picked in this session is eligible, never a suggested filename.
use super::{Kind, Snapshot, target::Identity};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

const LIMIT: usize = 16;
const PLACES: usize = 3;
#[cfg(test)]
const ENV: &str = "FILESKIFF_DIALOG_SAVE_PLACES";

#[derive(Clone, PartialEq, Eq)]
struct Purpose {
    owner: Identity,
    format: String,
}

impl Purpose {
    fn new(owner: Identity, filter: Option<&str>) -> Self {
        // Native filters have already been parsed into normalized extension
        // patterns. A changed combobox ordering need not start a new history.
        let mut formats: Vec<_> = filter.unwrap_or("*.*").split(';').collect();
        formats.sort_unstable();
        Self {
            owner,
            format: formats.join(";"),
        }
    }
}

#[derive(Default)]
struct History(Vec<(Purpose, Vec<String>)>);

impl History {
    fn get(&self, key: &Purpose) -> &[String] {
        self.0
            .iter()
            .find(|(id, _)| id == key)
            .map_or(&[], |(_, dirs)| dirs)
    }
    fn clear(&mut self, key: &Purpose) {
        self.0.retain(|(id, _)| id != key);
    }
    fn add(&mut self, key: Purpose, selected: &str) {
        let Some(folder) = Path::new(selected)
            .parent()
            .and_then(Path::to_str)
            .filter(|dir| {
                dir.as_bytes().get(1) == Some(&b':')
                    && dir.len() <= 1536
                    && Path::new(dir).is_absolute()
                    && crate::picker::absolute(dir).is_ok()
            })
        else {
            return;
        };
        let mut dirs = self.get(&key).to_vec();
        self.clear(&key);
        dirs.retain(|dir| dir != folder);
        dirs.insert(0, folder.to_owned());
        dirs.truncate(PLACES);
        self.0.insert(0, (key, dirs));
        self.0.truncate(LIMIT);
    }
}

// A binding owns a dedicated message loop. Disabling it or closing the
// tray drops its history. An old reader cannot clear a newer session.
thread_local! {
    static RECENT: Arc<Mutex<History>> = Arc::default();
}

pub(super) struct Request {
    key: Purpose,
    history: Arc<Mutex<History>>,
}
impl Request {
    pub(super) fn start(before: &Snapshot) -> Option<Self> {
        if before.target.kind != Kind::Save {
            return None;
        }
        Some(Self {
            key: Purpose::new(before.target.caller()?, before.filter.as_deref()),
            history: RECENT.with(Arc::clone),
        })
    }
    pub(super) fn dirs(&self) -> Vec<String> {
        self.history
            .lock()
            .ok()
            .map(|h| h.get(&self.key).to_vec())
            .unwrap_or_default()
    }
    #[cfg(test)]
    pub(super) fn prepare(request: Option<&Self>, cmd: &mut std::process::Command) {
        cmd.env_remove(ENV);
        let Some(req) = request else { return };
        let Ok(history) = req.history.lock() else {
            return;
        };
        let dirs = history.get(&req.key);
        if !dirs.is_empty()
            && let Ok(value) = serde_json::to_string(dirs)
        {
            cmd.env(ENV, value);
        }
    }

    pub(super) fn same_owner(&self, owner: Option<Identity>) -> bool {
        Some(self.key.owner) == owner
    }

    // A native cancellation can close the original HWND before the picker
    // exits. Process this optional cleanup even when no reply can be applied.
    pub(super) fn clear_if_requested(&self, response: &[u8]) {
        if serde_json::from_slice::<serde_json::Value>(response)
            .is_ok_and(|receipt| receipt["clearSavePlaces"] == true)
            && let Ok(mut history) = self.history.lock()
        {
            history.clear(&self.key);
        }
    }
}

pub(super) fn handed_off(before: &Snapshot, caller: Option<Identity>, file: &str) {
    let Some(owner) = caller.filter(|_| before.target.kind == Kind::Save) else {
        return;
    };
    RECENT.with(|history| {
        if let Ok(mut history) = history.lock() {
            history.add(Purpose::new(owner, before.filter.as_deref()), file);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(window: isize, filter: Option<&str>) -> Purpose {
        Purpose::new(Identity::fixture(window), filter)
    }
    #[test]
    fn locations_are_session_scoped_by_owner_and_format_not_filename() {
        let images = key(1, Some("*.png;*.jpg"));
        let mut history = History::default();
        for folder in ["one", "two", "three", "four", "two"] {
            history.add(images.clone(), &format!(r"C:\{folder}\same\private.jpg"));
        }
        assert_eq!(
            history.get(&key(1, Some("*.jpg;*.png"))),
            [r"C:\two\same", r"C:\four\same", r"C:\three\same"]
        );
        assert!(history.get(&key(2, Some("*.jpg;*.png"))).is_empty());
        assert!(history.get(&key(1, Some("*.zip"))).is_empty());
        assert!(history.get(&key(1, None)).is_empty());
        history.add(images.clone(), r"\\server\folder\secret.jpg");
        history.add(images.clone(), r"C:\..\outside\test.jpg");
        assert_eq!(history.get(&images)[0], r"C:\two\same");
    }
    #[test]
    fn clear_is_local_to_this_owner_and_purpose_even_after_cancel() {
        let history = Arc::new(Mutex::new(History::default()));
        let req = Request {
            key: key(7, None),
            history: history.clone(),
        };
        let other = key(8, None);
        for k in [req.key.clone(), other.clone()] {
            history.lock().unwrap().add(k, r"C:\demo\sample.exe")
        }
        req.clear_if_requested(br#"{"clearSavePlaces":"true"}"#);
        assert_eq!(history.lock().unwrap().get(&req.key).len(), 1);
        req.clear_if_requested(br#"{"cancelled":true,"clearSavePlaces":true}"#);
        assert!(history.lock().unwrap().get(&req.key).is_empty());
        assert_eq!(history.lock().unwrap().get(&other), [r"C:\demo"]);
    }
}
