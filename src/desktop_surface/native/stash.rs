//! The desktop is another view of the profile's shelf. Only the worker
//! touches storage, source metadata and the clipboard. No paths live in
//! desktop.json and dropping the last widget never clears the shelf.
use super::*;
use crate::shelf::{self, stale};

const POLL: Duration = Duration::from_millis(800);
const RECHECK: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Stash {
    roots: Vec<String>,
    worker: Option<Worker>,
    revision: Option<u64>,
    rows: Vec<Value>,
    error: Option<String>,
}

struct Worker {
    profile: PathBuf,
    tx: mpsc::SyncSender<Command>,
    rx: mpsc::Receiver<Update>,
}

enum Command {
    Add(Vec<String>),
    Paste,
    Remove(Value),
    Refresh,
}
enum Update {
    View(u64, Vec<Value>),
    Failure(String),
}

impl Stash {
    pub(super) fn set_roots(&mut self, roots: &[String]) {
        if self.roots != roots {
            *self = Self {
                roots: roots.to_vec(),
                ..Default::default()
            };
        }
    }

    pub(super) fn rows(&self) -> &[Value] {
        &self.rows
    }

    pub(super) fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub(super) fn poll(&mut self, storage: &Path, enabled: bool) -> bool {
        let mut changed = false;
        if !enabled || self.worker.as_ref().is_some_and(|w| w.profile != storage) {
            self.worker = None;
            changed = self.revision.take().is_some();
            self.rows.clear();
            if !enabled {
                return changed;
            }
        }
        if self.worker.is_none() {
            match Worker::start(storage, &self.roots) {
                Ok(worker) => self.worker = Some(worker),
                Err(e) => {
                    self.error = Some(e.to_string());
                    return true;
                }
            }
        }
        let worker = self.worker.as_ref().unwrap();
        loop {
            match worker.rx.try_recv() {
                Ok(Update::View(revision, rows)) => {
                    if self.revision != Some(revision) || self.rows != rows {
                        self.revision = Some(revision);
                        self.rows = rows;
                        changed = true;
                    }
                }
                Ok(Update::Failure(e)) => self.error = Some(e),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.error = Some(stale());
                    break;
                }
            }
        }
        changed || self.error.is_some()
    }

    // IDs stay stable across refreshes. Bind the requested order to the
    // exact revision on screen, never to the next one the worker may read.
    pub(super) fn ticket(&self, ids: &[String]) -> Result<Value> {
        let revision = self.revision.ok_or_else(stale)?;
        if ids.is_empty() || ids.len() > self.rows.len() {
            return Err(stale());
        }
        let known: HashMap<_, _> = self
            .rows
            .iter()
            .map(|r| (strval(r, "id"), &r["shelfId"]))
            .collect();
        let mut seen = HashSet::new();
        let ids = ids
            .iter()
            .map(|id| {
                known
                    .get(id.as_str())
                    .filter(|_| seen.insert(id))
                    .copied()
                    .ok_or_else(stale)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"revision":revision,"ids":ids}))
    }

    fn send(&mut self, cmd: Command) {
        if !self
            .worker
            .as_ref()
            .is_some_and(|w| w.tx.try_send(cmd).is_ok())
        {
            self.error = Some(
                t(
                    "文件操作较多，请稍后重试。",
                    "Too many file operations. Try again shortly.",
                )
                .into(),
            );
        }
    }
    pub(super) fn add(&mut self, paths: Vec<String>) {
        self.send(Command::Add(paths));
    }
    pub(super) fn paste(&mut self) {
        self.send(Command::Paste);
    }
    pub(super) fn remove(&mut self, ids: &[String]) {
        match self.ticket(ids) {
            Ok(ticket) => self.send(Command::Remove(ticket)),
            Err(e) => self.error = Some(e),
        }
    }
    pub(super) fn clear(&mut self) {
        // Only remove the references actually displayed in this scope.
        let ids: Vec<_> = self
            .rows
            .iter()
            .map(|r| strval(r, "id").to_owned())
            .collect();
        if !ids.is_empty() {
            self.remove(&ids);
        }
    }
    pub(super) fn refresh(&mut self) {
        self.send(Command::Refresh);
    }
}

impl Worker {
    fn start(storage: &Path, roots: &[String]) -> std::io::Result<Self> {
        let (tx, requests) = mpsc::sync_channel(8);
        let (updates, rx) = mpsc::sync_channel(2);
        let profile = storage.to_owned();
        let mut allowed: Vec<_> = roots.iter().map(PathBuf::from).collect();
        if !roots.is_empty() {
            allowed.extend(["Desktop", "PublicDesktop"].map(|dir| storage.join(dir)));
        }
        let allowed: Vec<_> = allowed
            .iter()
            .map(|p| PathBuf::from(files::path_key(p)))
            .collect();
        thread::Builder::new()
            .name("fileskiff-desktop-shelf".into())
            .spawn(move || run(&profile, &allowed, requests, updates))?;
        Ok(Self {
            profile: storage.to_owned(),
            tx,
            rx,
        })
    }
}

fn in_scope(path: &str, roots: &[PathBuf]) -> bool {
    if roots.is_empty() {
        return true;
    }
    let key = files::path_key(Path::new(path));
    roots
        .iter()
        .any(|root| !root.as_os_str().is_empty() && Path::new(&key).starts_with(root))
}

fn add(profile: &Path, roots: &[PathBuf], paths: &[String]) -> Result<()> {
    if paths.iter().any(|p| !in_scope(p, roots)) {
        return Err(t(
            "文件不在指定范围内。",
            "File is outside the selected scope.",
        )
        .into());
    }
    // Add merges with the latest committed list under the shelf write lock.
    shelf::request_at(Some(profile), &json!({"action":"add","paths":paths})).map(drop)
}

fn apply(profile: &Path, roots: &[PathBuf], cmd: Command) -> Result<()> {
    match cmd {
        Command::Add(paths) => add(profile, roots, &paths),
        // Read CF_HDROP only. Even a cut selection is added by reference.
        Command::Paste => add(profile, roots, &files::paste_snapshot()?.paths),
        Command::Remove(mut ticket) => {
            ticket["action"] = "remove".into();
            shelf::request_at(Some(profile), &ticket).map(drop)
        }
        Command::Refresh => Ok(()),
    }
}

fn snapshot(
    profile: &Path,
    roots: &[PathBuf],
    known: Option<u64>,
) -> Result<Option<(u64, Vec<Value>)>> {
    let Some((revision, mut rows)) =
        shelf::desktop_snapshot(profile, known, |p| in_scope(p, roots))?
    else {
        return Ok(None);
    };
    for row in &mut rows {
        let id = row["id"].as_u64().ok_or_else(stale)?;
        row["shelfId"] = id.into();
        row["id"] = format!("stash:{id}").into();
        row["title"] = row["name"].clone();
        row["kind"] = if row["isDir"] == true {
            "folder"
        } else {
            "file"
        }
        .into();
        row["parent"] = Path::new(strval(row, "path"))
            .parent()
            .and_then(Path::to_str)
            .unwrap_or("")
            .into();
        // The desktop has no review dialog. Treat changed identities and
        // unavailable sources as unusable and retain the detailed reason.
        row["missing"] = (!strval(row, "issue").is_empty()).into();
    }
    Ok(Some((revision, rows)))
}

fn run(
    profile: &Path,
    roots: &[PathBuf],
    rx: mpsc::Receiver<Command>,
    tx: mpsc::SyncSender<Update>,
) {
    let mut known = None;
    let mut next_check = Instant::now();
    let mut failed = false;
    loop {
        // Idle polling normally checks just shelf.json's identity and stamp.
        // Recheck source identities on demand, on change and at a slower rate
        // for edits made in directories the desktop does not otherwise watch.
        let revision = known.filter(|_| Instant::now() < next_check);
        match snapshot(profile, roots, revision) {
            Ok(Some((revision, rows))) => {
                known = Some(revision);
                next_check = Instant::now() + RECHECK;
                let _ = tx.send(Update::View(revision, rows));
                failed = false;
            }
            Ok(None) => {}
            Err(e) => {
                known = None;
                if !failed {
                    let _ = tx.send(Update::Failure(e));
                }
                failed = true;
            }
        }
        match rx.recv_timeout(POLL) {
            Ok(cmd) => {
                if let Err(e) = apply(profile, roots, cmd) {
                    let _ = tx.send(Update::Failure(e));
                }
                known = None;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn wait_for(stash: &mut Stash, root: &Path, ready: impl Fn(&[Value]) -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            stash.poll(root, true);
            assert_eq!(stash.take_error(), None);
            if stash.revision.is_some() && ready(stash.rows()) {
                break;
            }
            assert!(Instant::now() < until, "shelf update timed out");
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn widget_and_browser_share_tickets_and_remove_only_references() {
        let _guard = shelf::fixture();
        let root = tempfile::tempdir().unwrap();
        let profile = root.path();
        shelf::set_storage(profile);
        let folder = profile.join("folder");
        let file = profile.join("原文.txt");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, "ABC").unwrap();
        let mut stash = Stash::default();
        wait_for(&mut stash, profile, <[Value]>::is_empty);
        assert!(!profile.join(shelf::FILE_NAME).exists());
        stash.add(vec![file.to_str().unwrap().to_owned()]);
        wait_for(&mut stash, profile, |rows| rows.len() == 1);
        let row = &stash.rows()[0];
        assert_eq!(row["kind"], "file");
        assert_eq!(row["id"], "stash:1");
        assert_eq!(row["name"], "原文.txt");
        assert_eq!(row["size"], 3);
        assert_eq!(row["missing"], false);
        let selected = vec!["stash:1".into()];
        let old = stash.ticket(&selected).unwrap();
        assert!(stash.ticket(&["stash:1".into(), "stash:1".into()]).is_err());
        assert!(stash.ticket(&["stash:42".into()]).is_err());
        shelf::request(&json!({"action":"add","paths":[folder]})).unwrap();
        assert!(apply(profile, &[], Command::Remove(old)).is_err());
        // Simulate an external writer: no explicit widget refresh.
        wait_for(&mut stash, profile, |rows| rows.len() == 2);
        assert_eq!(stash.rows()[1]["kind"], "folder");
        let reversed = stash.ticket(&["stash:2".into(), "stash:1".into()]).unwrap();
        assert_eq!(reversed["ids"], json!([2, 1]));
        stash.remove(&selected);
        wait_for(&mut stash, profile, |rows| {
            rows.len() == 1 && rows[0]["id"] == "stash:2"
        });
        stash.clear();
        wait_for(&mut stash, profile, <[Value]>::is_empty);
        stash.poll(profile, false);
        assert_eq!(
            shelf::request(&json!({"action":"status"})).unwrap()["items"],
            json!([])
        );
        assert_eq!(fs::read(&file).unwrap(), b"ABC");
        assert!(folder.is_dir());
    }

    #[test]
    fn stale_paths_are_flagged_and_hidden_scope_entries_are_not_cleared() {
        let _guard = shelf::fixture();
        let root = tempfile::tempdir().unwrap();
        let profile = root.path();
        shelf::set_storage(profile);
        let allowed = profile.join("root");
        fs::create_dir(&allowed).unwrap();
        let file = allowed.join("old");
        let hidden = profile.join("root-other");
        fs::write(&file, "old").unwrap();
        fs::write(&hidden, "other").unwrap();
        shelf::request(&json!({"action":"add","paths":[hidden,file]})).unwrap();
        let mut stash = Stash::default();
        stash.set_roots(&[allowed.to_str().unwrap().to_owned()]);
        wait_for(&mut stash, profile, |rows| rows.len() == 1);
        assert_eq!(stash.rows()[0]["path"], json!(file));
        assert!(stash.ticket(&["stash:1".into()]).is_err());
        fs::rename(&file, allowed.join("retained")).unwrap();
        fs::write(&file, "new").unwrap();
        stash.refresh();
        wait_for(&mut stash, profile, |rows| rows[0]["missing"] == true);
        assert_ne!(stash.rows()[0]["issue"], "");
        stash.clear();
        wait_for(&mut stash, profile, <[Value]>::is_empty);
        stash.poll(profile, false);
        let latest = shelf::request(&json!({"action":"status"})).unwrap();
        assert_eq!(latest["items"].as_array().unwrap().len(), 1);
        assert_eq!(latest["items"][0]["path"], json!(hidden));
        assert_eq!(fs::read(file).unwrap(), b"new");
        assert_eq!(fs::read(allowed.join("retained")).unwrap(), b"old");
        let other = tempfile::tempdir().unwrap();
        let paths = vec![hidden.to_str().unwrap().to_owned()];
        assert!(add(other.path(), &[], &paths).is_err());
        assert!(add(profile, &[PathBuf::from(files::path_key(&allowed))], &paths).is_err());
    }
}
