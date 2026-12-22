//! Session-local snapshots merged under a per-profile Windows mutex.
//! A window's baseline is what it last submitted, never another window's UI.
use crate::{files::path_key, i18n::t};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, mpsc::Receiver},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};

const MAX_BYTES: usize = 262_144;
const SETTINGS_FILE: &str = "settings.json";

fn invalid() -> String {
    t("无法读取设置。已保留原文件，本窗口的改动不会保存。",
      "Could not read settings. The original file is unchanged. Changes in this window will not be saved.").into()
}

fn busy() -> String {
    t("设置正忙。", "Settings are busy.").into()
}

fn save_error(error: io::Error) -> String {
    crate::i18n::fmt!("无法保存窗口状态：{error}", "Could not save window settings: {error}"; error)
}

// A crashed writer cannot strand a permanent lock file. An abandoned mutex
// grants ownership too; always re-read the published file after acquiring it.
pub(crate) struct WriteLock(HANDLE);

impl WriteLock {
    pub(crate) fn acquire(file: &Path) -> Result<Self, String> {
        let id = Sha256::digest(path_key(file).as_bytes());
        let name: Vec<_> = format!(r"Local\FileSkiff.Settings.{id:x}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(save_error(io::Error::last_os_error()));
        }
        if !matches!(
            unsafe { WaitForSingleObject(handle, 850) },
            WAIT_OBJECT_0 | WAIT_ABANDONED
        ) {
            unsafe { CloseHandle(handle) };
            return Err(busy());
        }
        Ok(Self(handle))
    }
}
impl Drop for WriteLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

fn valid(data: &Value) -> bool {
    data["prefs"].is_object()
        && data["active"].is_u64()
        && data["favorites"]
            .as_array()
            .is_some_and(|list| list.iter().all(|place| place["path"].is_string()))
        && data["tabs"]
            .as_array()
            .is_some_and(|tabs| tabs.iter().all(|tab| tab["left"]["path"].is_string()))
}

fn read(file: &Path) -> Result<Option<Value>, String> {
    let source = match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(file)
    {
        Ok(handle) => handle,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(invalid()),
    };
    let meta = source.metadata().map_err(|_| invalid())?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > MAX_BYTES as u64
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    source
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid());
    }
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(valid)
        .map(Some)
        .ok_or_else(invalid)
}

// CLI help and background tasks only need the last published setting. The desktop replaces
// settings atomically, so a reader needs neither a session nor a write lock.
pub(crate) fn saved_language(storage: &Path) -> Option<&'static str> {
    let state = read(&storage.join(SETTINGS_FILE)).ok()??;
    crate::i18n::supported_preference(state["prefs"]["language"].as_str()?)
}

// A background setting belongs to the profile, not to a particular tab
// snapshot. The GUI merge preserves this top-level field across windows.
pub(crate) fn background(storage: &Path) -> Result<Value, String> {
    Ok(read(&storage.join(SETTINGS_FILE))?
        .and_then(|mut v| v.as_object_mut()?.remove("background"))
        .unwrap_or_default())
}

pub(crate) fn replace_background(
    storage: &Path,
    expected: &Value,
    next: &Value,
) -> Result<(), String> {
    let file = storage.join(SETTINGS_FILE);
    let _lock = WriteLock::acquire(&file)?;
    let mut state = read(&file)?.ok_or_else(busy)?;
    if &state["background"] != expected {
        return Err(busy());
    }
    if next.is_null() {
        state.as_object_mut().unwrap().remove("background");
    } else {
        state["background"] = next.clone();
    }
    publish(&file, &state)
}

// A location belongs to the last closed browser, independent of tab restore.
// Merge only this field into the latest state, including for explicit --open.
pub(crate) fn record_window(
    storage: &Path,
    placement: Value,
    initial: impl FnOnce() -> Result<Value, String>,
) -> Result<(), String> {
    let file = storage.join(SETTINGS_FILE);
    let _lock = WriteLock::acquire(&file)?;
    let mut state = match read(&file)? {
        Some(current) => current,
        None => initial()?,
    };
    if state["windowPlacement"] == placement {
        return Ok(());
    }
    state["windowPlacement"] = placement;
    publish(&file, &state)
}

fn publish(path: &Path, data: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(data).map_err(|_| invalid())?;
    if bytes.len() > MAX_BYTES {
        return Err(t(
            "窗口状态超过保存上限。",
            "Window settings exceed the size limit.",
        )
        .into());
    }
    let mut pending = tempfile::Builder::new()
        .prefix(".settings-")
        .suffix(".tmp")
        .tempfile_in(path.parent().ok_or_else(invalid)?)
        .map_err(save_error)?;
    pending
        .write_all(&bytes)
        .and_then(|_| pending.as_file().sync_all())
        .map_err(save_error)?;
    pending.persist(path).map_err(|e| save_error(e.error))?;
    Ok(())
}

fn merge_fields(disk: &mut Value, old: &Value, new: &Value) {
    if old == new {
        return;
    }
    if let (Some(current), Some(before), Some(after)) =
        (disk.as_object_mut(), old.as_object(), new.as_object())
    {
        for key in before.keys().filter(|key| !after.contains_key(*key)) {
            current.remove(key);
        }
        for (key, value) in after {
            if before.get(key) == Some(value) {
                continue;
            }
            if let (Some(a), Some(b)) = (current.get_mut(key), before.get(key)) {
                merge_fields(a, b, value);
            } else {
                current.insert(key.clone(), value.clone());
            }
        }
    } else {
        *disk = new.clone();
    }
}

// Explicit removals win. Keep additions from other windows, and only
// reorder common entries if this window really changed their relative order.
fn favorites(disk: &[Value], old: &[Value], new: &[Value]) -> Vec<Value> {
    if disk == old {
        return new.to_vec();
    }
    let key = |v: &Value| path_key(Path::new(v["path"].as_str().unwrap_or_default()));
    let old_keys: HashSet<_> = old.iter().map(key).collect();
    let new_keys: HashSet<_> = new.iter().map(key).collect();
    // An add followed immediately by a drag can arrive in a single save.
    let reordered = old
        .iter()
        .map(key)
        .filter(|k| new_keys.contains(k))
        .chain(new.iter().map(key).filter(|k| !old_keys.contains(k)))
        .ne(new.iter().map(key));
    let mut included = HashSet::new();
    let mut merged: Vec<_> = disk
        .iter()
        .filter(|item| {
            let id = key(item);
            (!old_keys.contains(&id) || new_keys.contains(&id)) && included.insert(id)
        })
        .cloned()
        .collect();
    for item in new {
        let id = key(item);
        if !old_keys.contains(&id) && included.insert(id) {
            merged.push(item.clone());
        }
    }
    if reordered {
        let mut ordered = HashSet::new();
        let mut order = new.iter().filter(|v| {
            let id = key(v);
            included.contains(&id) && ordered.insert(id)
        });
        for v in &mut merged {
            if new_keys.contains(&key(v))
                && let Some(replacement) = order.next()
            {
                *v = replacement.clone();
            }
        }
    }
    merged
}

fn merge(mut disk: Value, old: &Value, next: &Value, preserve_tabs: bool) -> Value {
    let done = disk["prefs"]["setupPending"] == false;
    merge_fields(&mut disk["prefs"], &old["prefs"], &next["prefs"]);
    if done {
        disk["prefs"]["setupPending"] = false.into();
    }
    // Discard the retired per-window flag from older settings.
    if let Some(prefs) = disk["prefs"].as_object_mut() {
        prefs.remove("shareWindow");
    }
    if old["favorites"] != next["favorites"] {
        disk["favorites"] = Value::Array(favorites(
            disk["favorites"].as_array().unwrap(),
            old["favorites"].as_array().unwrap(),
            next["favorites"].as_array().unwrap(),
        ));
    }
    if !preserve_tabs {
        if old["tabs"] != next["tabs"] {
            disk["tabs"] = next["tabs"].clone();
            disk["active"] = next["active"].clone();
        } else if old["active"] != next["active"] && disk["tabs"] == old["tabs"] {
            disk["active"] = next["active"].clone();
        }
    }
    disk
}

#[derive(Default)]
struct Session {
    last: u64,
    base: Option<Value>,
    protected: bool,
}

#[derive(Default)]
struct Pending {
    initial: Option<Value>,
    last: Option<(u64, Value)>,
}

pub(crate) struct Preferences {
    path: PathBuf,
    preserve_tabs: bool,
    first_read: Mutex<Option<(Value, Option<String>)>>,
    session: Mutex<Session>,
    // Independent of disk I/O. The UI can record an accepted save while
    // all request workers are busy, and shutdown can still commit it.
    pending: Mutex<Pending>,
}

impl Preferences {
    pub(crate) fn new(storage: PathBuf, preserve_tabs: bool) -> Self {
        Self {
            path: storage.join(SETTINGS_FILE),
            preserve_tabs,
            first_read: Mutex::default(),
            session: Mutex::default(),
            pending: Mutex::default(),
        }
    }

    // Use one validated snapshot for both the very first native paint and
    // load_state. Keep read-error protection on the same Preferences instance.
    pub(crate) fn initial_theme(&self) -> Option<tao::window::Theme> {
        let snapshot = self.load();
        let theme = crate::startup::preference(&snapshot.0);
        *self.first_read.lock().unwrap() = Some(snapshot);
        theme
    }

    pub(crate) fn load(&self) -> (Value, Option<String>) {
        if let Some(saved) = self.first_read.lock().unwrap().take() {
            return saved;
        }
        match read(&self.path) {
            Ok(state) => (state.unwrap_or(Value::Null), None),
            Err(error) => {
                self.session
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .protected = true;
                // Only a genuinely missing file should trigger the setup UI.
                (json!({}), Some(error))
            }
        }
    }

    pub(crate) fn note(&self, id: u64, args: &Value) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if args["initial"] == true {
            pending.initial = Some(args.clone());
        } else {
            pending.last = Some((id, args.clone()));
        }
    }

    pub(crate) fn save(&self, id: u64, args: &Value) -> Result<Value, String> {
        let mut session = self.session.lock().map_err(|_| busy())?;
        if id <= session.last {
            return Ok(Value::Null);
        }
        let initial = args["initial"] == true;
        if session.protected {
            return if initial {
                Ok(Value::Null)
            } else {
                Err(invalid())
            };
        }
        if !valid(args) {
            return Err(invalid());
        }
        let mut next = args.clone();
        next.as_object_mut().unwrap().remove("initial");
        if let Some(prefs) = next["prefs"].as_object_mut() {
            prefs.remove("shareWindow");
        }
        if !initial && session.base.as_ref() == Some(&next) {
            session.last = id;
            return Ok(Value::Null);
        }
        let _lock = WriteLock::acquire(&self.path)?;
        let current = read(&self.path)?;
        let merged = if let Some(ref latest) = current {
            if initial {
                session.base = Some(next);
                session.last = id;
                return Ok(Value::Null);
            }
            // The final handshake can overtake the queued initial save.
            if session.base.is_none() {
                session.base = self
                    .pending
                    .lock()
                    .map_err(|_| busy())?
                    .initial
                    .clone()
                    .filter(valid);
            }
            let base = session.base.as_ref().ok_or_else(busy)?;
            merge(latest.clone(), base, &next, self.preserve_tabs)
        } else {
            let mut saved = next.clone();
            // An external file selection is not a session to restore.
            if self.preserve_tabs {
                saved["tabs"] = json!([]);
                saved["active"] = json!(0);
            }
            saved
        };
        if current.as_ref() != Some(&merged) {
            publish(&self.path, &merged)?;
        }
        session.base = Some(next);
        session.last = id;
        Ok(Value::Null)
    }

    pub(crate) fn finish(&self, reply: Receiver<String>) {
        let final_state = reply
            .recv_timeout(Duration::from_millis(750))
            .ok()
            .filter(|raw| raw.len() <= 1024 * 1024)
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter(valid);
        if let Some(state) = final_state
            && self.save(u64::MAX, &state).is_ok()
        {
            return;
        }
        let pending = {
            let mut queue = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            queue
                .last
                .take()
                .or_else(|| queue.initial.clone().map(|v| (u64::MAX, v)))
        };
        if let Some((id, args)) = pending {
            let _ = self.save(id, &args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn snapshot() -> Value {
        json!({
          "prefs":{"language":"zh-CN","theme":"system","setupPending":true,"preview":false},
          "favorites":[{"path":r"D:\a"},{"path":r"D:\b"}],
          "tabs":[{"left":{"path":r"D:\a"}}],"active":0
        })
    }

    #[test]
    fn geometry_and_preferences_do_not_replace_each_other() {
        let d = tempdir().unwrap();
        let before = snapshot();
        let prefs = initialize(d.path(), &before, true);
        let rect = json!({"x":42,"y":83,"width":960,"height":600});
        record_window(d.path(), rect.clone(), || panic!("existing settings")).unwrap();
        let mut changed = before.clone();
        changed["prefs"]["startupWindow"] = "centered".into();
        prefs.save(2, &changed).unwrap();
        let newer = read(&d.path().join(SETTINGS_FILE)).unwrap().unwrap();
        assert_eq!(newer["windowPlacement"], rect);
        assert_eq!(newer["prefs"]["startupWindow"], "centered");
        assert_eq!(newer["favorites"], before["favorites"]);
    }

    fn initialize(dir: &Path, data: &Value, external: bool) -> Preferences {
        let p = Preferences::new(dir.to_owned(), external);
        let mut v = data.clone();
        v["initial"] = true.into();
        p.note(1, &v);
        p.save(1, &v).unwrap();
        p
    }

    #[test]
    fn initial_palette_and_first_load_share_one_snapshot() {
        let dir = tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        let prefs = Preferences::new(dir.path().into(), false);
        let mut state = snapshot();
        state["prefs"]["theme"] = "dark".into();
        publish(&file, &state).unwrap();
        assert_eq!(prefs.initial_theme(), Some(tao::window::Theme::Dark));
        publish(&file, &snapshot()).unwrap();
        assert_eq!(prefs.load().0, state);
        assert_eq!(prefs.load().0, snapshot());
    }

    #[test]
    fn standby_settings_survive_an_older_window_saving_its_own_preferences() {
        let dir = tempdir().unwrap();
        let base = snapshot();
        let opened = initialize(dir.path(), &base, false);
        let cfg = json!({"owner":"local","hotkey":"Ctrl+Alt+E","tray":true});
        assert!(background(dir.path()).unwrap().is_null());
        replace_background(dir.path(), &Value::Null, &cfg).unwrap();
        let mut updated = base.clone();
        updated["prefs"]["shortcuts"] = json!({"newTab":["Ctrl+J"]});
        opened.save(2, &updated).unwrap();
        assert_eq!(background(dir.path()).unwrap(), cfg);
        assert!(replace_background(dir.path(), &Value::Null, &Value::Null).is_err());
        replace_background(dir.path(), &cfg, &Value::Null).unwrap();
        let saved = opened.load().0;
        assert_eq!(saved["prefs"]["shortcuts"], updated["prefs"]["shortcuts"]);
        assert!(saved.get("background").is_none());
    }

    #[test]
    fn cli_reads_the_published_language_without_altering_settings() {
        let dir = tempdir().unwrap();
        let storage = dir.path();
        assert_eq!(saved_language(&storage.join("absent")), None);
        assert_eq!(std::fs::read_dir(storage).unwrap().count(), 0);

        let path = storage.join(SETTINGS_FILE);
        let mut state = snapshot();
        for tag in ["system", "zh-CN", "en", "zh-TW", "ja", "ko"] {
            state["prefs"]["language"] = tag.into();
            publish(&path, &state).unwrap();
            assert_eq!(saved_language(storage), Some(tag));
            assert_eq!(read(&path).unwrap(), Some(state.clone()));
        }

        for invalid in [json!("de"), json!(null), json!(42)] {
            state["prefs"]["language"] = invalid;
            publish(&path, &state).unwrap();
            assert_eq!(saved_language(storage), None);
        }
        let mut oversized = serde_json::to_vec(&snapshot()).unwrap();
        oversized.resize(MAX_BYTES + 1, b' ');
        for bytes in [b"{".to_vec(), oversized] {
            std::fs::write(&path, &bytes).unwrap();
            assert_eq!(saved_language(storage), None);
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        assert_eq!(std::fs::read_dir(storage).unwrap().count(), 1);
    }

    #[test]
    fn windows_keep_independent_edits_without_reviving_a_completed_guide() {
        let dir = tempdir().unwrap();
        let original = snapshot();
        let a = initialize(dir.path(), &original, false);
        let b = initialize(dir.path(), &original, false);
        let mut first = original.clone();
        first["prefs"]["setupPending"] = false.into();
        first["prefs"]["language"] = "en".into();
        first["favorites"] = json!([{"path":r"D:\b"},{"path":r"D:\a"},{"path":r"D:\c"}]);
        first["tabs"][0]["left"]["path"] = json!(r"D:\c");
        a.save(2, &first).unwrap();
        let mut second = original;
        second["prefs"]["theme"] = "dark".into();
        second["favorites"] = json!([{"path":r"D:\a"},{"path":r"D:\b"},{"path":r"D:\d"}]);
        b.save(2, &second).unwrap();
        first["prefs"]["preview"] = true.into();
        a.save(3, &first).unwrap();
        let data = a.load().0;
        assert_eq!(
            data["prefs"],
            json!({"setupPending":false,"language":"en","theme":"dark","preview":true})
        );
        assert_eq!(
            data["favorites"],
            json!([{"path":r"D:\b"},{"path":r"D:\a"},{"path":r"D:\c"},{"path":r"D:\d"}])
        );
        assert_eq!(data["tabs"], first["tabs"]);
        second["favorites"].as_array_mut().unwrap().remove(0);
        b.save(3, &second).unwrap();
        a.save(4, &first).unwrap();
        assert_eq!(
            a.load().0["favorites"],
            json!([{"path":r"D:\b"},{"path":r"D:\c"},{"path":r"D:\d"}])
        );
    }

    #[test]
    fn concurrent_writers_keep_both_additions_and_immediate_reordering() {
        let dir = tempdir().unwrap();
        let original = snapshot();
        let a = initialize(dir.path(), &original, false);
        let b = initialize(dir.path(), &original, false);
        let mut left = original.clone();
        left["favorites"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"path":r"D:\first"}));
        let mut right = original;
        right["favorites"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":r"D:\last"}));
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                a.save(2, &left).unwrap();
            });
            scope.spawn(|| {
                start.wait();
                b.save(2, &right).unwrap();
            });
        });
        let saved = a.load().0;
        let rows = saved["favorites"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows.first().unwrap()["path"], r"D:\first");
        assert!(rows.iter().any(|item| item["path"] == r"D:\last"));
        assert!(rows.iter().any(|item| item["path"] == r"D:\a"));
        assert!(rows.iter().any(|item| item["path"] == r"D:\b"));
    }

    #[test]
    fn final_callback_wins_over_queued_saves_and_falls_back_when_webview_exits() {
        let dir = tempdir().unwrap();
        let mut v = snapshot();
        let a = initialize(dir.path(), &v, false);
        v["prefs"]["theme"] = "light".into();
        a.note(2, &v);
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        a.finish(rx);
        assert_eq!(a.load().0, v);
        let b = initialize(dir.path(), &v, false);
        let mut latest = v.clone();
        latest["prefs"]["theme"] = "dark".into();
        b.note(3, &v);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(latest.to_string()).unwrap();
        b.finish(rx);
        b.save(3, &v).unwrap();
        assert_eq!(b.load().0, latest);
    }

    #[test]
    fn broken_profile_is_not_first_run_and_never_overwritten() {
        let dir = tempdir().unwrap();
        let p = Preferences::new(dir.path().into(), false);
        for bad in [r#"{"prefs":{"theme":"dark"}"#, r#"{"prefs":[]}"#, "null"] {
            std::fs::write(&p.path, bad).unwrap();
            let (state, err) = p.load();
            assert!(!state.is_null() && err.is_some());
            assert!(p.save(2, &snapshot()).is_err());
            assert_eq!(std::fs::read_to_string(&p.path).unwrap(), bad);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn external_launch_keeps_the_saved_session_and_noop_save_does_not_rewrite() {
        let dir = tempdir().unwrap();
        let original = snapshot();
        let a = initialize(dir.path(), &original, false);
        let mut launched = original.clone();
        launched["tabs"][0]["left"]["path"] = json!(r"D:\temporary");
        let b = initialize(dir.path(), &launched, true);
        launched["prefs"]["theme"] = "dark".into();
        b.save(2, &launched).unwrap();
        let unchanged = a.load().0;
        assert_eq!(unchanged["tabs"], original["tabs"]);
        assert_eq!(unchanged["prefs"]["theme"], "dark");
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&a.path)
            .unwrap();
        a.save(2, &original).unwrap();
        drop(locked);
        assert_eq!(a.load().0, unchanged);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
